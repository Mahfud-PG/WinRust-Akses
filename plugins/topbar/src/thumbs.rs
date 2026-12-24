//! topbar: window cards with live DWM previews: the Alt+Tab grid and the previews above an app button (#92).
//! (split out of main.rs; shares its items through `super::*`)
use super::*;
use std::{collections::HashSet, sync::{OnceLock, mpsc}};
use windows_sys::Win32::{
    Foundation::SIZE,
    Graphics::Dwm::{DWM_THUMBNAIL_PROPERTIES, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties},
};

/// Card size and spacing before scaling (sc()).
pub(crate) const CARD_W: i32 = 220;
pub(crate) const CARD_H: i32 = 160;
pub(crate) const GAP: i32 = 10;
const TITLE: i32 = 28;
const MEDIA_H: i32 = 34; // bottom transport strip for media-playing apps (#572)
const PV_MEDIA_REFRESH: u32 = WM_APP + 52; // background SMTC read finished while preview is open
pub(crate) const CARD_ICON_READY: u32 = WM_APP + 53; // the icon worker finished one (sent to either popup)
const EXE_CARD_CAP: usize = 128; // more programs than anyone has open; past that they are loaded again

/// `n` cards of `cw` x `ch` in rows that fit `aw` x `ah`: the rows are balanced, a short last row is centered, and the
/// cards shrink (down to a third) when there are too many. Returns the card rects from (0,0) and the total width / height.
pub(crate) fn grid(n: usize, aw: i32, ah: i32, cw: i32, ch: i32, gap: i32) -> (Vec<RECT>, i32, i32) {
    if n == 0 {
        return (vec![], 0, 0);
    }
    let mut s = 1.0f32;
    let (w, h, rows, cols) = loop {
        let (w, h) = ((cw as f32 * s) as i32, (ch as f32 * s) as i32);
        let fit = ((aw + gap) / (w + gap)).max(1) as usize;
        let rows = n.div_ceil(fit);
        if rows as i32 * (h + gap) - gap <= ah || s < 0.35 {
            break (w, h, rows, n.div_ceil(rows));
        }
        s *= 0.9;
    };
    let (tw, th) = (cols as i32 * (w + gap) - gap, rows as i32 * (h + gap) - gap);
    let mut out = Vec::with_capacity(n);
    for r in 0..rows {
        let count = cols.min(n - r * cols);
        let x0 = (tw - (count as i32 * (w + gap) - gap)) / 2;
        for c in 0..count {
            let (x, y) = (x0 + c as i32 * (w + gap), r as i32 * (h + gap));
            out.push(RECT { left: x, top: y, right: x + w, bottom: y + h });
        }
    }
    (out, tw, th)
}

/// The little × in a card's top right corner.
pub(crate) fn close_rect(r: &RECT) -> RECT {
    let s = sc(TITLE) - sc(8);
    RECT { left: r.right - s - sc(4), top: r.top + sc(4), right: r.right - sc(4), bottom: r.top + sc(4) + s }
}

/// The pointer is on the close box of card `c`.
unsafe fn close_hot(host: HWND, c: &RECT) -> bool {
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    windows_sys::Win32::Graphics::Gdi::ScreenToClient(host, &mut pt);
    let x = close_rect(c);
    pt.x >= x.left && pt.x < x.right && pt.y >= x.top && pt.y < x.bottom
}

/// Where the preview goes inside a card: under the title row (and above the media strip when present).
fn preview_area_with(r: &RECT, media: bool) -> RECT {
    let bottom_pad = sc(8) + if media { sc(MEDIA_H) } else { 0 };
    RECT { left: r.left + sc(8), top: r.top + sc(TITLE), right: r.right - sc(8), bottom: r.bottom - bottom_pad }
}

/// Previous / Play-Pause / Next button rects in the bottom `MEDIA_H` strip of card `r`.
fn media_rects(r: &RECT) -> [RECT; 3] {
    let mh = sc(MEDIA_H);
    let cy = r.bottom - mh / 2;
    let cx = (r.left + r.right) / 2;
    let bh = sc(24);
    let bw = sc(30);
    let mid_w = sc(34);
    let step = sc(40);
    let mk = |x: i32, w: i32| RECT { left: x - w / 2, top: cy - bh / 2, right: x - w / 2 + w, bottom: cy - bh / 2 + bh };
    [mk(cx - step, bw), mk(cx, mid_w), mk(cx + step, bw)]
}

fn media_hit(r: &RECT, x: i32, y: i32) -> Option<u8> {
    media_rects(r).iter().position(|b| x >= b.left && x < b.right && y >= b.top && y < b.bottom).map(|i| i as u8)
}

pub(crate) fn card_at(rects: &[RECT], x: i32, y: i32) -> Option<usize> {
    rects.iter().position(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
}

/// A card's icon: the program's own at card size once `EXE_CARDS` has it, until then (or when the shell has none) `own`.
struct CardIcon {
    exe: String, // "" = a generic host: the window's icon stays
    own: HICON,  // a copy, destroyed with the popup's cards
}

type ExeIcon = (String, i32); // exe path, pixels

thread_local! {
    // Each popup owns copies of its windows' icons until it is relaid out or closed.
    static CARD_ICONS: RefCell<HashMap<usize, Vec<CardIcon>>> = RefCell::new(HashMap::new());
    // Card-size icons by program, kept between popups: asking the shell takes milliseconds per icon, far more on a slow disk.
    static EXE_CARDS: RefCell<HashMap<ExeIcon, HICON>> = RefCell::new(HashMap::new());
    static EXE_ASKED: RefCell<HashSet<ExeIcon>> = RefCell::new(HashSet::new()); // with the worker now
}
static EXE_DONE: Mutex<Vec<(ExeIcon, isize)>> = Mutex::new(Vec::new());

/// Loads `key` on the icon thread; `host` then gets CARD_ICON_READY.
unsafe fn ask_exe_icon(host: HWND, key: ExeIcon) {
    static WORK: OnceLock<mpsc::Sender<(isize, ExeIcon)>> = OnceLock::new();
    let tx = WORK.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(isize, ExeIcon)>();
        thread::spawn(move || {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for (host, key) in rx {
                let icon = item_icon(&key.0, key.1);
                EXE_DONE.lock().unwrap().push((key, icon as isize));
                PostMessageW(host as HWND, CARD_ICON_READY, 0, 0);
            }
        });
        tx
    });
    if EXE_ASKED.with_borrow_mut(|a| a.insert(key.clone())) && tx.send((host as isize, key.clone())).is_err() {
        EXE_ASKED.with_borrow_mut(|a| a.remove(&key));
    }
}

/// CARD_ICON_READY: keeps what the worker loaded and repaints the open popups. An icon the shell does not have is not
/// kept, so the next popup asks again.
pub(crate) unsafe fn take_exe_icons() {
    let done = std::mem::take(&mut *EXE_DONE.lock().unwrap());
    if done.is_empty() { return; }
    for (key, icon) in done {
        EXE_ASKED.with_borrow_mut(|a| a.remove(&key));
        if icon != 0 { keep_exe_icon(key, icon as HICON); }
    }
    for host in [SWWND.get(), PVWND.get()] {
        if !host.is_null() && IsWindowVisible(host) != 0 { InvalidateRect(host, null(), 0); }
    }
}

unsafe fn keep_exe_icon(key: ExeIcon, icon: HICON) {
    EXE_CARDS.with_borrow_mut(|m| {
        if m.len() >= EXE_CARD_CAP {
            for (_, old) in m.drain() { DestroyIcon(old); }
        }
        if let Some(old) = m.insert(key, icon) { DestroyIcon(old); }
    });
}

unsafe fn load_card_icon(host: HWND, w: HWND) -> CardIcon {
    // A window that names its own icon (the tools of wintools share one exe) keeps it, as the bar button does.
    let res = win_relaunch_icon(w);
    if !res.is_empty() {
        let ic = relaunch_icon(&res, sc(48));
        if !ic.is_null() { return CardIcon { exe: String::new(), own: ic }; }
    }
    let exe = exe_of(w);
    if is_app_frame(&exe) {
        let ic = store_icon_at(w, &win_aumid(w), sc(48));
        if !ic.is_null() { return CardIcon { exe: String::new(), own: ic }; }
    }
    // Generic hosts represent many unrelated applications; preserve the window's icon.
    let exe = if is_host(&exe) { String::new() } else { exe };
    if !exe.is_empty() {
        let key = (exe.clone(), sc(48));
        if EXE_CARDS.with_borrow(|m| m.contains_key(&key)) { return CardIcon { exe, own: null_mut() }; }
        ask_exe_icon(host, key);
    }
    // the bar's icon of this window is at hand; asking the window itself can wait 40 ms twice for a busy one
    let mut pid = 0u32;
    GetWindowThreadProcessId(w, &mut pid);
    let bar = META.with_borrow(|m| m.get(&(w as usize)).filter(|e| e.0 == pid).map_or(null_mut(), |e| e.3));
    let icon = if bar.is_null() { icon_of(w) } else { bar };
    CardIcon { exe, own: if icon.is_null() { null_mut() } else { CopyIcon(icon) } }
}

/// The icon to draw for card `k` of `host` now, null if there is none. Not the caller's to destroy.
fn card_icon(host: HWND, k: usize) -> HICON {
    CARD_ICONS.with_borrow(|all| {
        let Some(c) = all.get(&(host as usize)).and_then(|icons| icons.get(k)) else { return null_mut() };
        resolve_icon(c)
    })
}

fn resolve_icon(c: &CardIcon) -> HICON {
    EXE_CARDS.with_borrow(|m| m.get(&(c.exe.clone(), sc(48))).copied()).unwrap_or(c.own)
}

pub(crate) struct Thumbnail {
    id: isize,
    destination: RECT,
}

fn fit_thumbnail(area: RECT, src: SIZE) -> Option<RECT> {
    let (w, h) = (area.right - area.left, area.bottom - area.top);
    if w <= 0 || h <= 0 || src.cx <= 0 || src.cy <= 0 { return None; }
    let k = (w as f32 / src.cx as f32).min(h as f32 / src.cy as f32).min(1.0);
    let (dw, dh) = (((src.cx as f32 * k) as i32).max(1), ((src.cy as f32 * k) as i32).max(1));
    let (x, y) = (area.left + (w - dw) / 2, area.top + (h - dh) / 2);
    Some(RECT { left: x, top: y, right: x + dw, bottom: y + dh })
}

/// DWM may draw a live or retained frame over a card. A successful registration alone does not mean a frame exists.
pub(crate) unsafe fn register(host: HWND, wins: &[HWND], rects: &[RECT]) -> Vec<Option<Thumbnail>> {
    register_cards(host, wins, rects, &[])
}

unsafe fn register_cards(host: HWND, wins: &[HWND], rects: &[RECT], media: &[bool]) -> Vec<Option<Thumbnail>> {
    let icons = wins.iter().map(|&w| load_card_icon(host, w)).collect();
    CARD_ICONS.with_borrow_mut(|all| { all.insert(host as usize, icons); });
    wins.iter().zip(rects).enumerate().map(|(k, (&w, r))| {
        let mut affinity = WDA_NONE;
        if GetWindowDisplayAffinity(w, &mut affinity) != 0 && affinity != WDA_NONE { return None; }
        let mut id = 0isize;
        if DwmRegisterThumbnail(host, w, &mut id) != 0 { return None; }
        let mut src = SIZE { cx: 0, cy: 0 };
        let destination = (DwmQueryThumbnailSourceSize(id, &mut src) >= 0).then(|| fit_thumbnail(preview_area_with(r, media.get(k).copied().unwrap_or(false)), src)).flatten();
        let Some(destination) = destination else {
            DwmUnregisterThumbnail(id);
            return None;
        };
        let p = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: destination,
            rcSource: zeroed(),
            opacity: 255,
            fVisible: 1,
            fSourceClientAreaOnly: 0,
        };
        if DwmUpdateThumbnailProperties(id, &p) < 0 {
            DwmUnregisterThumbnail(id);
            None
        } else {
            Some(Thumbnail { id, destination })
        }
    }).collect()
}

pub(crate) unsafe fn unregister(host: HWND, ids: &mut Vec<Option<Thumbnail>>) {
    if let Some(icons) = CARD_ICONS.with_borrow_mut(|all| all.remove(&(host as usize))) {
        for c in icons { if !c.own.is_null() { DestroyIcon(c.own); } }
    }
    ids.drain(..).flatten().for_each(|thumb| {
        DwmUnregisterThumbnail(thumb.id);
    });
}

/// Paints the cards (background, title row with icon and close box, big icon where DWM shows no preview) of `host`.
/// `sel` gets the accent ring; a separately hovered Alt+Tab card also shows its close box.
pub(crate) unsafe fn paint(host: HWND, wins: &[HWND], rects: &[RECT], ids: &[Option<Thumbnail>], sel: Option<usize>, hover: Option<usize>) {
    paint_cards(host, wins, rects, ids, sel, hover, &[], None);
}

/// `media` says which cards belong to the playing media session and carry the transport strip (#572).
unsafe fn paint_cards(host: HWND, wins: &[HWND], rects: &[RECT], ids: &[Option<Thumbnail>], sel: Option<usize>, hover: Option<usize>, media: &[bool], media_hot: Option<(usize, u8)>) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(host, &mut ps);
    let mut r: RECT = zeroed();
    GetClientRect(host, &mut r);
    let Some(frame) = preview_material::Frame::new(host, dc, r, opt(Opt::PreviewGlass) != 0) else {
        EndPaint(host, &ps);
        return;
    };
    let mem = frame.dc();
    fill(mem, r, pal().line, sc(18));
    fill(mem, RECT { left: 1, top: 1, right: r.right - 1, bottom: r.bottom - 1 }, pal().bg, sc(18));
    let f = CreateFontW(-sc(12), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(ui_face()).as_ptr());
    let of = SelectObject(mem, f);
    SetBkMode(mem, TRANSPARENT as i32);
    for (k, (&w, c)) in wins.iter().zip(rects).enumerate() {
        let on = sel == Some(k);
        let pointed = hover == Some(k);
        let media_here = media.get(k).copied().unwrap_or(false);
        let inner = RECT { left: c.left + sc(2), top: c.top + sc(2), right: c.right - sc(2), bottom: c.bottom - sc(2) };
        if on {
            fill(mem, *c, pal().accent, sc(12));
        } else if pointed {
            fill(mem, *c, mix(pal().hover, pal().text, 0.25), sc(12));
            frame.opaque(*c, sc(12));
        } else {
            frame.opaque(inner, sc(10));
        }
        fill(mem, inner, if on { pal().active } else { pal().hover }, sc(10));
        let ic = card_icon(host, k);
        let ic = if ic.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { ic };
        let t = sc(TITLE);
        DrawIconEx(mem, c.left + sc(8), c.top + (t - sc(16)) / 2, ic, sc(16), sc(16), 0, null_mut(), DI_NORMAL);
        let x = close_rect(c);
        text(mem, &win_title(w), RECT { left: c.left + sc(30), top: c.top, right: x.left - sc(4), bottom: c.top + t }, pal().text, 0);
        if on || pointed {
            // red under the pointer, like every Windows close box (#610)
            let hot = close_hot(host, c);
            if hot {
                fill(mem, x, 0x001C_2BC4, sc(4));
                frame.opaque(x, sc(4));
            }
            text(mem, "\u{2715}", x, if hot { 0x00FF_FFFF } else { pal().text }, DT_CENTER);
        }
        // Some windows register a thumbnail without supplying pixels. Paint the large icon anyway,
        // entirely under the destination so a frame, when available, covers it without a second icon showing.
        let a = ids.get(k).and_then(Option::as_ref).map_or_else(|| preview_area_with(c, media_here), |thumb| thumb.destination);
        let s = sc(48).min(a.right - a.left).min(a.bottom - a.top);
        if s > 0 {
            DrawIconEx(mem, (a.left + a.right - s) / 2, (a.top + a.bottom - s) / 2, ic, s, s, 0, null_mut(), DI_NORMAL);
        }
        if media_here {
            let playing = crate::quick::MEDIA.lock().unwrap().as_ref().is_some_and(|m| m.playing);
            let sep_y = c.bottom - sc(MEDIA_H);
            fill(mem, RECT { left: c.left + sc(8), top: sep_y, right: c.right - sc(8), bottom: sep_y + 1 }, pal().line, 0);
            let fg = CreateFontW(-sc(13), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::icon_face()).as_ptr());
            SelectObject(mem, fg);
            for (j, br) in media_rects(c).into_iter().enumerate() {
                let hot_btn = media_hot == Some((k, j as u8));
                let bg = if hot_btn && j == 1 {
                    Some(pal().accent)
                } else if hot_btn {
                    Some(mix(pal().hover, pal().text, 0.14))
                } else if j == 1 {
                    Some(mix(pal().hover, pal().text, 0.07))
                } else {
                    None
                };
                if let Some(bg) = bg {
                    fill(mem, br, bg, sc(6));
                }
                let glyph = match j { 0 => "\u{E892}", 2 => "\u{E893}", _ if playing => "\u{E769}", _ => "\u{E768}" };
                let ink = if hot_btn && j == 1 { on_accent() } else { pal().text };
                text(mem, glyph, br, ink, DT_CENTER);
            }
            SelectObject(mem, f);
            DeleteObject(fg);
        }
    }
    SelectObject(mem, of);
    DeleteObject(f);
    frame.present(dc);
    EndPaint(host, &ps);
}

// ---------- previews above an app button ----------

#[derive(Clone)]
enum PreviewCard {
    Window(HWND),
    Group {
        members: Vec<(HWND, RECT)>,
        work: RECT,
        focus: HWND,
    },
}

impl PreviewCard {
    fn is_group(&self) -> bool {
        matches!(self, PreviewCard::Group { .. })
    }

    fn window_hwnd(&self) -> Option<HWND> {
        match *self {
            PreviewCard::Window(w) => Some(w),
            PreviewCard::Group { .. } => None,
        }
    }
}

#[derive(Default)]
struct PvState {
    cards: Vec<PreviewCard>,
    rects: Vec<RECT>,
    thumbs: Vec<Vec<Option<Thumbnail>>>,
    icons: Vec<Vec<CardIcon>>,
    sep_y: Option<i32>,
    sel: Option<usize>,
    media: Vec<bool>,
    media_hot: Option<(usize, u8)>,
    cx: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PreviewHold {
    Hover, // hides 300 ms after the pointer leaves both the preview and its button
    WaitingRelease, // opened from a menu header: ignore releasing the click that opened it
    Pinned(isize), // stays up until hovered, Escape, another flyout, focus change, or an outside click
}

#[derive(Clone, Copy)]
struct HoldInput {
    inside: bool,
    on_btn: bool,
    down: bool,
    esc: bool,
    fly_open: bool,
    fg: isize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HoldStep {
    Keep(PreviewHold, u64),
    Hide,
}

fn step_hold(hold: PreviewHold, away: u64, now: u64, i: HoldInput) -> HoldStep {
    if i.fly_open {
        return HoldStep::Hide; // never leave a preview sitting behind an open menu or flyout
    }
    match hold {
        PreviewHold::Hover => {
            if i.inside || i.on_btn {
                HoldStep::Keep(PreviewHold::Hover, 0)
            } else if away == 0 {
                HoldStep::Keep(PreviewHold::Hover, now)
            } else if now.saturating_sub(away) > 300 {
                HoldStep::Hide // a short grace period: the pointer crosses the gap between the button and the previews
            } else {
                HoldStep::Keep(PreviewHold::Hover, away)
            }
        }
        PreviewHold::WaitingRelease => {
            if i.esc {
                HoldStep::Hide
            } else if i.down {
                HoldStep::Keep(PreviewHold::WaitingRelease, 0)
            } else if i.inside || i.on_btn {
                HoldStep::Keep(PreviewHold::Hover, 0)
            } else {
                HoldStep::Keep(PreviewHold::Pinned(i.fg), 0)
            }
        }
        PreviewHold::Pinned(saved_fg) => {
            if i.esc || (!i.inside && (i.down || i.fg != saved_fg)) {
                HoldStep::Hide
            } else if i.inside || i.on_btn {
                HoldStep::Keep(PreviewHold::Hover, 0)
            } else {
                HoldStep::Keep(PreviewHold::Pinned(saved_fg), 0)
            }
        }
    }
}

pub(crate) unsafe fn mouse_down() -> bool {
    (GetAsyncKeyState(VK_LBUTTON as i32) | GetAsyncKeyState(VK_RBUTTON as i32) | GetAsyncKeyState(VK_MBUTTON as i32)) < 0
}

thread_local! {
    pub(crate) static PVWND: Cell<HWND> = const { Cell::new(null_mut()) };
    static PV: RefCell<PvState> = RefCell::new(PvState::default());
    static PV_GEN: Cell<u64> = const { Cell::new(0) }; // bumped on every layout/hide so WM_PAINT never overwrites newer state
    static PV_BTN: Cell<i32> = const { Cell::new(NONE) };
    static PV_AWAY: Cell<u64> = const { Cell::new(0) };
    static PV_HOLD: Cell<PreviewHold> = const { Cell::new(PreviewHold::Hover) };
}

/// Which of `wins` belong to the active SMTC media session: only these cards carry the transport strip, so the
/// controls never sit on a window the media does not belong to. The session names its app (an AppUserModelID or exe);
/// when several windows of that app could be the player and the track title is distinctive, only the windows whose own
/// title carries the track count.
unsafe fn media_for(wins: &[HWND]) -> Vec<bool> {
    let Some(m) = crate::quick::MEDIA.lock().ok().and_then(|g| g.clone()) else {
        return vec![false; wins.len()];
    };
    let matched: Vec<bool> = wins.iter().map(|&w| crate::quick::media_matches_app(&m.app_id, &exe_of(w), &win_aumid(w))).collect();
    if matched.iter().filter(|&&on| on).count() > 1 && m.title.trim().len() >= 4 {
        let titles: Vec<String> = wins.iter().map(|&w| win_title(w)).collect();
        narrow_by_title(&matched, &titles, &m.title)
    } else {
        matched
    }
}

/// Narrows `matched` to the windows whose title carries the track, when that leaves some but not all of them out
/// (none: the player names the track differently than the window does; all: it is no distinction). `matched` and
/// `titles` run parallel.
fn narrow_by_title(matched: &[bool], titles: &[String], track: &str) -> Vec<bool> {
    let needle = track.trim().to_lowercase();
    let narrowed: Vec<bool> = matched.iter().zip(titles).map(|(&on, t)| on && t.to_lowercase().contains(&needle)).collect();
    let of = matched.iter().filter(|&&on| on).count();
    let with = narrowed.iter().filter(|&&on| on).count();
    if with > 0 && with < of { narrowed } else { matched.to_vec() }
}

/// The session's flags lifted to card order: a group card never carries the transport strip, a window card
/// carries it when its window belongs to the session. Runs parallel to `cards`, so the painter, the hit tests
/// and the refresh all index by card.
fn media_flags(cards: &[PreviewCard]) -> Vec<bool> {
    let flags = unsafe { media_for(&pv_window_hwnds(cards)) };
    let mut k = 0;
    cards.iter().map(|c| if c.window_hwnd().is_some() { k += 1; flags[k - 1] } else { false }).collect()
}

fn pv_window_hwnds(cards: &[PreviewCard]) -> Vec<HWND> {
    cards.iter().filter_map(PreviewCard::window_hwnd).collect()
}

/// Pure layout for preview popup cards: group cards (if any) on top, optional horizontal divider, window cards below.
/// Returns `(card_rects, sep_y, total_w, total_h)` with `pad` included on all four sides.
fn layout_pv_rects(group_n: usize, win_n: usize, aw: i32, ah: i32, cw: i32, group_ch: i32, win_ch: i32, gap: i32, pad: i32) -> (Vec<RECT>, Option<i32>, i32, i32) {
    if group_n == 0 {
        let (mut rects, tw, th) = grid(win_n, aw, ah, cw, win_ch, gap);
        for r in &mut rects {
            *r = RECT { left: r.left + pad, top: r.top + pad, right: r.right + pad, bottom: r.bottom + pad };
        }
        return (rects, None, tw + 2 * pad, th + 2 * pad);
    }
    if win_n == 0 {
        let (mut rects, tw, th) = grid(group_n, aw, ah, cw, group_ch, gap);
        for r in &mut rects {
            *r = RECT { left: r.left + pad, top: r.top + pad, right: r.right + pad, bottom: r.bottom + pad };
        }
        return (rects, None, tw + 2 * pad, th + 2 * pad);
    }
    let half_h = ((ah - gap) / 2).max(1);
    let (mut g_rects, gw, gh) = grid(group_n, aw, half_h, cw, group_ch, gap);
    let (mut w_rects, ww, wh) = grid(win_n, aw, half_h, cw, win_ch, gap);
    let tw = gw.max(ww);
    let gx0 = pad + (tw - gw) / 2;
    let wx0 = pad + (tw - ww) / 2;
    let wy0 = pad + gh + gap;
    for r in &mut g_rects {
        *r = RECT { left: r.left + gx0, top: r.top + pad, right: r.right + gx0, bottom: r.bottom + pad };
    }
    for r in &mut w_rects {
        *r = RECT { left: r.left + wx0, top: r.top + wy0, right: r.right + wx0, bottom: r.bottom + wy0 };
    }
    let sep_y = pad + gh + gap / 2;
    g_rects.extend(w_rects);
    (g_rects, Some(sep_y), tw + 2 * pad, gh + gap + wh + 2 * pad)
}

fn group_canvas(card: &RECT, work: RECT) -> Option<RECT> {
    let area = preview_area_with(card, false);
    fit_thumbnail(area, SIZE { cx: work.right - work.left, cy: work.bottom - work.top })
}

fn group_pane_rect(canvas: RECT, work: RECT, pane: RECT, gap: i32) -> Option<RECT> {
    let c = [canvas.left, canvas.top, canvas.right, canvas.bottom];
    let w = [work.left, work.top, work.right, work.bottom];
    let p = [pane.left, pane.top, pane.right, pane.bottom];
    snap_group::project_pane(c, w, p, gap).map(|r| RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] })
}

fn app_label(exe: &str, title: &str) -> String {
    if exe.is_empty() || is_host(exe) {
        return title.trim().to_string();
    }
    let stem = std::path::Path::new(exe).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if stem.is_empty() {
        return title.trim().to_string();
    }
    let mut chars = stem.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().collect::<String>() + chars.as_str())
}

unsafe fn group_title(members: &[(HWND, RECT)]) -> String {
    let mut names: Vec<String> = Vec::new();
    for &(w, _) in members {
        let exe = exe_of(w);
        let name = app_label(&exe, &win_title(w));
        if !name.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            names.push(name);
        }
    }
    let base = t!("Группа", "Group", ja: "グループ", pt: "Grupo", zh: "组", tw: "群組");
    if names.is_empty() {
        format!("{base} ({})", members.len())
    } else if names.len() == 1 {
        format!("{base} · {} ({})", names[0], members.len())
    } else {
        format!("{base} · {}", names.join(", "))
    }
}

unsafe fn release_pv(state: &mut PvState) {
    for group in state.icons.drain(..) {
        for c in group {
            if !c.own.is_null() {
                DestroyIcon(c.own);
            }
        }
    }
    for group in state.thumbs.drain(..) {
        for thumb in group.into_iter().flatten() {
            DwmUnregisterThumbnail(thumb.id);
        }
    }
}

unsafe fn register_one_thumb(host: HWND, w: HWND, area: RECT) -> Option<Thumbnail> {
    let mut affinity = WDA_NONE;
    if GetWindowDisplayAffinity(w, &mut affinity) != 0 && affinity != WDA_NONE {
        return None;
    }
    let mut id = 0isize;
    if DwmRegisterThumbnail(host, w, &mut id) != 0 {
        return None;
    }
    let mut src = SIZE { cx: 0, cy: 0 };
    let destination = (DwmQueryThumbnailSourceSize(id, &mut src) >= 0).then(|| fit_thumbnail(area, src)).flatten();
    let Some(destination) = destination else {
        DwmUnregisterThumbnail(id);
        return None;
    };
    let p = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY,
        rcDestination: destination,
        rcSource: zeroed(),
        opacity: 255,
        fVisible: 1,
        fSourceClientAreaOnly: 0,
    };
    if DwmUpdateThumbnailProperties(id, &p) < 0 {
        DwmUnregisterThumbnail(id);
        None
    } else {
        Some(Thumbnail { id, destination })
    }
}

unsafe fn register_pv_cards(host: HWND, cards: &[PreviewCard], rects: &[RECT], media: &[bool]) -> (Vec<Vec<Option<Thumbnail>>>, Vec<Vec<CardIcon>>) {
    let mut thumbs = Vec::with_capacity(cards.len());
    let mut icons = Vec::with_capacity(cards.len());
    for (k, (card, r)) in cards.iter().zip(rects).enumerate() {
        match card {
            PreviewCard::Window(w) => {
                icons.push(vec![load_card_icon(host, *w)]);
                thumbs.push(vec![register_one_thumb(host, *w, preview_area_with(r, media.get(k).copied().unwrap_or(false)))]);
            }
            PreviewCard::Group { members, work, .. } => {
                let mut m_icons = Vec::with_capacity(members.len());
                let mut m_thumbs = Vec::with_capacity(members.len());
                let canvas = group_canvas(r, *work);
                let gap = sc(1).max(1);
                for &(mw, mr) in members {
                    m_icons.push(load_card_icon(host, mw));
                    let thumb = canvas
                        .and_then(|cv| group_pane_rect(cv, *work, mr, gap))
                        .and_then(|slot| register_one_thumb(host, mw, slot));
                    m_thumbs.push(thumb);
                }
                icons.push(m_icons);
                thumbs.push(m_thumbs);
            }
        }
    }
    (thumbs, icons)
}

unsafe fn draw_snap_icon(dc: HDC, x: i32, y: i32, size: i32, work: RECT, members: &[(HWND, RECT)], col: u32) {
    let canvas = RECT { left: x, top: y, right: x + size, bottom: y + size };
    for &(_, mr) in members {
        if let Some(p) = group_pane_rect(canvas, work, mr, sc(1).max(1)) {
            fill(dc, p, col, sc(1));
        }
    }
}

unsafe fn paint_pv(host: HWND, p: &PvState) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(host, &mut ps);
    let mut r: RECT = zeroed();
    GetClientRect(host, &mut r);
    let Some(frame) = preview_material::Frame::new(host, dc, r, opt(Opt::PreviewGlass) != 0) else {
        EndPaint(host, &ps);
        return;
    };
    let mem = frame.dc();
    fill(mem, r, pal().line, sc(18));
    fill(mem, RECT { left: 1, top: 1, right: r.right - 1, bottom: r.bottom - 1 }, pal().bg, sc(18));
    let f = CreateFontW(-sc(12), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(ui_face()).as_ptr());
    let of = SelectObject(mem, f);
    SetBkMode(mem, TRANSPARENT as i32);
    if let Some(sy) = p.sep_y {
        let sep = RECT { left: sc(GAP) + sc(6), top: sy, right: r.right - sc(GAP) - sc(6), bottom: sy + 1 };
        fill(mem, sep, pal().line, 0);
        frame.opaque(sep, 0);
    }
    for (k, (card, c)) in p.cards.iter().zip(&p.rects).enumerate() {
        let on = p.sel == Some(k);
        let inner = RECT { left: c.left + sc(2), top: c.top + sc(2), right: c.right - sc(2), bottom: c.bottom - sc(2) };
        if on {
            fill(mem, *c, pal().accent, sc(12));
        } else {
            frame.opaque(inner, sc(10));
        }
        fill(mem, inner, if on { pal().active } else { pal().hover }, sc(10));
        let t = sc(TITLE);
        let x = close_rect(c);
        match card {
            PreviewCard::Window(w) => {
                let ic = p.icons.get(k).and_then(|v| v.first()).map_or(null_mut(), resolve_icon);
                let ic = if ic.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { ic };
                DrawIconEx(mem, c.left + sc(8), c.top + (t - sc(16)) / 2, ic, sc(16), sc(16), 0, null_mut(), DI_NORMAL);
                text(mem, &win_title(*w), RECT { left: c.left + sc(30), top: c.top, right: x.left - sc(4), bottom: c.top + t }, pal().text, 0);
                if on {
                    let hot = close_hot(host, c);
                    if hot {
                        fill(mem, x, 0x001C_2BC4, sc(4));
                        frame.opaque(x, sc(4));
                    }
                    text(mem, "\u{2715}", x, if hot { 0x00FF_FFFF } else { pal().text }, DT_CENTER);
                }
                let a = p.thumbs.get(k).and_then(|v| v.first()).and_then(Option::as_ref).map_or_else(|| preview_area_with(c, p.media.get(k).copied().unwrap_or(false)), |thumb| thumb.destination);
                let s = sc(48).min(a.right - a.left).min(a.bottom - a.top);
                if s > 0 {
                    DrawIconEx(mem, (a.left + a.right - s) / 2, (a.top + a.bottom - s) / 2, ic, s, s, 0, null_mut(), DI_NORMAL);
                }
                if p.media.get(k).copied().unwrap_or(false) {
                    let playing = crate::quick::MEDIA.lock().unwrap().as_ref().is_some_and(|m| m.playing);
                    let sep_y = c.bottom - sc(MEDIA_H);
                    fill(mem, RECT { left: c.left + sc(8), top: sep_y, right: c.right - sc(8), bottom: sep_y + 1 }, pal().line, 0);
                    let fg = CreateFontW(-sc(13), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::icon_face()).as_ptr());
                    SelectObject(mem, fg);
                    for (j, br) in media_rects(c).into_iter().enumerate() {
                        let hot_btn = p.media_hot == Some((k, j as u8));
                        let bg = if hot_btn && j == 1 {
                            Some(pal().accent)
                        } else if hot_btn {
                            Some(mix(pal().hover, pal().text, 0.14))
                        } else if j == 1 {
                            Some(mix(pal().hover, pal().text, 0.07))
                        } else {
                            None
                        };
                        if let Some(bg) = bg {
                            fill(mem, br, bg, sc(6));
                        }
                        let glyph = match j { 0 => "\u{E892}", 2 => "\u{E893}", _ if playing => "\u{E769}", _ => "\u{E768}" };
                        let ink = if hot_btn && j == 1 { on_accent() } else { pal().text };
                        text(mem, glyph, br, ink, DT_CENTER);
                    }
                    SelectObject(mem, f);
                    DeleteObject(fg);
                }
            }
            PreviewCard::Group { members, work, .. } => {
                let icon_sz = sc(14).max(10);
                draw_snap_icon(mem, c.left + sc(8), c.top + (t - icon_sz) / 2, icon_sz, *work, members, if on { pal().accent } else { pal().dim });
                let title = group_title(members);
                text(mem, &title, RECT { left: c.left + sc(30), top: c.top, right: x.left - sc(4), bottom: c.top + t }, pal().text, 0);
                if on {
                    let hot = close_hot(host, c);
                    if hot {
                        fill(mem, x, 0x001C_2BC4, sc(4));
                        frame.opaque(x, sc(4));
                    }
                    text(mem, "\u{2715}", x, if hot { 0x00FF_FFFF } else { pal().text }, DT_CENTER);
                }
                if let Some(canvas) = group_canvas(c, *work) {
                    let recess = mix(pal().bg, pal().line, 0.35);
                    fill(mem, canvas, recess, sc(6));
                    let gap = sc(1).max(1);
                    let pane_bg = mix(pal().hover, pal().bg, 0.35);
                    for (mi, &(_, mr)) in members.iter().enumerate() {
                        let Some(slot) = group_pane_rect(canvas, *work, mr, gap) else { continue };
                        fill(mem, slot, pal().line, sc(3));
                        let inner_slot = RECT { left: slot.left + 1, top: slot.top + 1, right: (slot.right - 1).max(slot.left + 1), bottom: (slot.bottom - 1).max(slot.top + 1) };
                        fill(mem, inner_slot, pane_bg, sc(2));
                        let ic = p.icons.get(k).and_then(|v| v.get(mi)).map_or(null_mut(), resolve_icon);
                        let ic = if ic.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { ic };
                        let a = p.thumbs.get(k).and_then(|v| v.get(mi)).and_then(Option::as_ref).map_or(slot, |thumb| thumb.destination);
                        let s = sc(28).min(a.right - a.left).min(a.bottom - a.top);
                        if s > 0 {
                            DrawIconEx(mem, (a.left + a.right - s) / 2, (a.top + a.bottom - s) / 2, ic, s, s, 0, null_mut(), DI_NORMAL);
                        }
                    }
                }
            }
        }
    }
    SelectObject(mem, of);
    DeleteObject(f);
    frame.present(dc);
    EndPaint(host, &ps);
}

/// Shows the windows (and any snap groups containing them) of app button `btn` as live previews above it.
/// False when it has no windows (the caller shows the tip).
pub(crate) unsafe fn show_preview(btn: i32, cx: i32) -> bool {
    show_preview_inner(btn, cx, false)
}

/// Same as `show_preview`, but waits for the pointer to reach it (instead of hiding after 300 ms) so triggering from a tall menu header works (#713).
pub(crate) unsafe fn show_preview_pinned(btn: i32, cx: i32) -> bool {
    show_preview_inner(btn, cx, true)
}

unsafe fn show_preview_inner(btn: i32, cx: i32, pinned: bool) -> bool {
    let mut wins: Vec<HWND> = BTNS.with_borrow(|b| b.get(btn as usize).map(|b| b.wins.clone()).unwrap_or_default()).into_iter().filter(|&w| IsWindow(w) != 0).collect();
    crate::buttons::in_seen_order(&mut wins);
    let pv = PVWND.get();
    if wins.is_empty() || pv.is_null() || btn <= 0 {
        return false;
    }
    let groups = snap_group::groups_for_windows(&wins);
    let mut cards: Vec<PreviewCard> = Vec::with_capacity(groups.len() + wins.len());
    for g in groups {
        let focus = g.members.iter().map(|m| m.hwnd).find(|w| wins.contains(w)).unwrap_or(g.members[0].hwnd);
        let members = g.members.into_iter().map(|m| (m.hwnd, m.rect)).collect();
        cards.push(PreviewCard::Group { members, work: g.work, focus });
    }
    for w in wins {
        cards.push(PreviewCard::Window(w));
    }
    let hold = if pinned {
        if mouse_down() { PreviewHold::WaitingRelease } else { PreviewHold::Pinned(GetForegroundWindow() as isize) }
    } else {
        PreviewHold::Hover
    };
    PV_BTN.set(btn);
    PV_AWAY.set(0);
    PV_HOLD.set(hold);
    layout_cards(pv, cards, cx);
    SetTimer(pv, 1, if pinned { 50 } else { 150 }, None); // hides it once the pointer has left (or the user clicks away when pinned)
    // Refresh SMTC in the background so media controls work even when Dynamic Island / Quick Settings haven't polled yet.
    let pv_raw = pv as usize;
    std::thread::spawn(move || {
        crate::quick::read_media();
        unsafe { PostMessageW(pv_raw as HWND, PV_MEDIA_REFRESH, 0, 0); }
    });
    true
}

unsafe fn layout_cards(pv: HWND, cards: Vec<PreviewCard>, cx: i32) {
    let media = media_flags(&cards);
    let group_n = cards.iter().filter(|c| c.is_group()).count();
    let win_n = cards.len() - group_n;
    let pad = sc(GAP);
    let (ml, mt, scw, sch) = (crate::barmon::left(), crate::barmon::top(), crate::barmon::width(), crate::barmon::height());
    let group_ch = sc(CARD_H);
    let win_ch = sc(CARD_H + if media.iter().any(|&b| b) { MEDIA_H } else { 0 });
    let (rects, sep_y, w, h) = layout_pv_rects(group_n, win_n, scw - sc(16) - 2 * pad, sch / 2, sc(CARD_W), group_ch, win_ch, sc(GAP), pad);
    let mut old = PV.take();
    let epoch = PV_GEN.get().wrapping_add(1);
    PV_GEN.set(epoch);
    release_pv(&mut old);
    SetWindowRgn(pv, CreateRoundRectRgn(0, 0, w + 1, h + 1, rr(18), rr(18)), 1);
    if vert() {
        let y = (cx - h / 2).min(mt + sch - h - sc(4)).max(mt + sc(4));
        SetWindowPos(pv, HWND_TOPMOST, side_x(w), y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    } else {
        let x = (cx - w / 2).min(ml + scw - w - sc(4)).max(ml + sc(4));
        SetWindowPos(pv, HWND_TOPMOST, x, if at_top() { mt + bar_h() - bar_off() + sc(6) } else { bar_top() + bar_off() - h - sc(6) }, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    let (thumbs, icons) = register_pv_cards(pv, &cards, &rects, &media);
    if PV_GEN.get() == epoch {
        PV.set(PvState { cards, rects, thumbs, icons, sep_y, sel: None, media, media_hot: None, cx });
        InvalidateRect(pv, null(), 0);
    } else {
        let mut stale = PvState { thumbs, icons, ..PvState::default() };
        release_pv(&mut stale);
    }
}

/// The app button whose previews are open (NONE: none are).
pub(crate) fn preview_of() -> i32 {
    PV_BTN.get()
}

pub(crate) unsafe fn hide_preview() {
    let pv = PVWND.get();
    if !pv.is_null() && IsWindowVisible(pv) != 0 {
        KillTimer(pv, 1);
        ShowWindow(pv, SW_HIDE);
    }
    let mut old = PV.take();
    PV_GEN.set(PV_GEN.get().wrapping_add(1));
    release_pv(&mut old);
    PV_BTN.set(NONE);
    PV_AWAY.set(0);
    PV_HOLD.set(PreviewHold::Hover);
}

pub(crate) unsafe extern "system" fn pv_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
    match msg {
        WM_PAINT => {
            let epoch = PV_GEN.get();
            let mut state = PV.take();
            paint_pv(hwnd, &state);
            if PV_GEN.get() == epoch {
                PV.set(state);
            } else {
                release_pv(&mut state);
            }
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
        CARD_ICON_READY => take_exe_icons(),
        PV_MEDIA_REFRESH => {
            if IsWindowVisible(hwnd) == 0 { return 0; }
            let (cards, had_media, cx) = PV.with_borrow(|p| (p.cards.clone(), p.media.clone(), p.cx));
            if cards.is_empty() { return 0; }
            if media_flags(&cards) != had_media {
                layout_cards(hwnd, cards, cx);
            } else if had_media.iter().any(|&b| b) {
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_MOUSEMOVE => {
            let changed = PV.with_borrow_mut(|p| {
                let k = card_at(&p.rects, x, y);
                let mh = k.filter(|&idx| p.media.get(idx).copied().unwrap_or(false)).and_then(|idx| media_hit(&p.rects[idx], x, y).map(|b| (idx, b)));
                let c = p.sel != k || p.media_hot != mh;
                p.sel = k;
                p.media_hot = mh;
                c
            });
            thread_local!(static ON_X: Cell<bool> = const { Cell::new(false) });
            let on_x = PV.with_borrow(|p| card_at(&p.rects, x, y).is_some_and(|k| close_hot(hwnd, &p.rects[k])));
            if ON_X.replace(on_x) != on_x || changed {
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_LBUTTONUP | WM_MBUTTONUP => {
            if msg == WM_LBUTTONUP && PV_HOLD.get() == PreviewHold::WaitingRelease {
                // a header click released over a card (e.g. top bar or multi-row grid) must not pick or close that window
                PV_HOLD.set(PreviewHold::Hover);
                PV_AWAY.set(0);
                SetTimer(hwnd, 1, 150, None);
                return 0;
            }
            let Some((k, card, r, media)) = PV.with_borrow(|p| card_at(&p.rects, x, y).map(|k| (k, p.cards[k].clone(), p.rects[k], p.media.get(k).copied().unwrap_or(false)))) else { return 0 };
            if msg == WM_LBUTTONUP && media {
                if let Some(j) = media_hit(&r, x, y) {
                    crate::quick::media(j);
                    InvalidateRect(hwnd, null(), 0);
                    return 0;
                }
            }
            let c = close_rect(&r);
            let is_close = msg == WM_MBUTTONUP || (x >= c.left && x < c.right && y >= c.top && y < c.bottom);
            match card {
                PreviewCard::Group { members, focus, .. } => {
                    let member_hwnds: Vec<HWND> = members.iter().map(|&(w, _)| w).collect();
                    if is_close {
                        for &w in &member_hwnds {
                            close_window(w);
                        }
                        let mut rest = PV.with_borrow(|p| p.cards.clone());
                        if k < rest.len() && rest[k].is_group() {
                            rest.remove(k);
                        }
                        rest.retain(|card| match card {
                            PreviewCard::Window(w) => !member_hwnds.contains(w),
                            PreviewCard::Group { .. } => true,
                        });
                        if rest.is_empty() {
                            hide_preview();
                        } else {
                            let mut wr: RECT = zeroed();
                            GetWindowRect(hwnd, &mut wr);
                            layout_cards(hwnd, rest, if vert() { (wr.top + wr.bottom) / 2 } else { (wr.left + wr.right) / 2 });
                        }
                    } else {
                        hide_preview();
                        bring_group(&member_hwnds, Some(focus));
                    }
                }
                PreviewCard::Window(w) => {
                    if is_close {
                        close_window(w);
                        let mut rest = PV.with_borrow(|p| p.cards.clone());
                        if rest.is_empty() {
                            return 0;
                        }
                        if k < rest.len() && rest[k].window_hwnd() == Some(w) {
                            rest.remove(k);
                        } else {
                            rest.retain(|card| card.window_hwnd() != Some(w));
                        }
                        let mut pruned = Vec::with_capacity(rest.len());
                        for card in rest {
                            match card {
                                PreviewCard::Group { mut members, work, focus } => {
                                    members.retain(|&(mw, _)| mw != w);
                                    if members.len() >= 2 {
                                        let next_focus = if members.iter().any(|&(mw, _)| mw == focus) { focus } else { members[0].0 };
                                        pruned.push(PreviewCard::Group { members, work, focus: next_focus });
                                    }
                                }
                                other => pruned.push(other),
                            }
                        }
                        if pruned.is_empty() {
                            hide_preview();
                        } else {
                            let mut wr: RECT = zeroed();
                            GetWindowRect(hwnd, &mut wr);
                            layout_cards(hwnd, pruned, if vert() { (wr.top + wr.bottom) / 2 } else { (wr.left + wr.right) / 2 });
                        }
                    } else {
                        hide_preview();
                        bring(w);
                    }
                }
            }
        }
        WM_TIMER if wp == 1 => {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let mut wr: RECT = zeroed();
            GetWindowRect(hwnd, &mut wr);
            let inside = pt.x >= wr.left && pt.x < wr.right && pt.y >= wr.top && pt.y < wr.bottom;
            let hold = PV_HOLD.get();
            let input = HoldInput {
                inside,
                on_btn: HOT.get() == PV_BTN.get(),
                down: hold != PreviewHold::Hover && mouse_down(),
                esc: hold != PreviewHold::Hover && GetAsyncKeyState(VK_ESCAPE as i32) < 0,
                fly_open: fly::any_open(),
                fg: if hold != PreviewHold::Hover { GetForegroundWindow() as isize } else { 0 },
            };
            match step_hold(hold, PV_AWAY.get(), now_ms(), input) {
                HoldStep::Keep(next, away) => {
                    PV_HOLD.set(next);
                    PV_AWAY.set(away);
                    if hold != PreviewHold::Hover && next == PreviewHold::Hover {
                        SetTimer(hwnd, 1, 150, None);
                    }
                }
                HoldStep::Hide => hide_preview(),
            }
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::{RECT, SIZE, fit_thumbnail, grid};

    #[test]
    fn native_frame_is_centered_and_can_hide_the_icon_underneath() {
        let area = RECT { left: 10, top: 28, right: 210, bottom: 128 };
        let skinny = fit_thumbnail(area, SIZE { cx: 30, cy: 300 }).unwrap();
        assert_eq!((skinny.left, skinny.top, skinny.right, skinny.bottom), (105, 28, 115, 128));
        assert!(fit_thumbnail(area, SIZE { cx: 0, cy: 0 }).is_none());
        let small = fit_thumbnail(area, SIZE { cx: 20, cy: 20 }).unwrap();
        assert_eq!((small.left, small.top, small.right, small.bottom), (100, 68, 120, 88));
    }

    #[test]
    fn closing_a_popup_releases_its_icon_copies() {
        unsafe {
            use super::*;
            let host = 1usize as HWND;
            let icon = CopyIcon(LoadIconW(null_mut(), IDI_APPLICATION));
            assert!(!icon.is_null());
            CARD_ICONS.with_borrow_mut(|all| { all.insert(host as usize, vec![CardIcon { exe: String::new(), own: icon }]); });
            unregister(host, &mut Vec::new());
            assert!(CARD_ICONS.with_borrow(|all| !all.contains_key(&(host as usize))));
            let mut info: ICONINFO = zeroed();
            assert_eq!(GetIconInfo(icon, &mut info), 0);
        }
    }

    #[test]
    fn a_programs_card_icon_outlives_the_popup_and_wins_over_the_window_icon() {
        unsafe {
            use super::*;
            let host = 2usize as HWND;
            let copy = || CopyIcon(LoadIconW(null_mut(), IDI_APPLICATION));
            let (own, crisp) = (copy(), copy());
            CARD_ICONS.with_borrow_mut(|all| { all.insert(host as usize, vec![CardIcon { exe: r"c:\a.exe".into(), own }]); });
            assert_eq!(card_icon(host, 0), own, "until the worker is done");
            keep_exe_icon((r"c:\a.exe".into(), sc(48)), crisp);
            assert_eq!(card_icon(host, 0), crisp);
            unregister(host, &mut Vec::new());
            assert!(card_icon(host, 0).is_null());
            let mut info: ICONINFO = zeroed();
            assert_eq!(GetIconInfo(own, &mut info), 0);
            assert_eq!(EXE_CARDS.with_borrow(|m| m.get(&(r"c:\a.exe".to_string(), sc(48))).copied()), Some(crisp));
        }
    }

    #[test]
    fn grid_balances_rows_and_centers_the_last_one() {
        // 5 cards of 100 in 350 px: at most 3 fit per row -> 2 rows of 3 + 2, the 2 centered under the 3
        let (r, tw, th) = grid(5, 350, 1000, 100, 50, 10);
        assert_eq!((tw, th), (320, 110));
        assert_eq!(r[0].left, 0);
        assert_eq!(r[3].left, 55);
        assert_eq!(r[4].top, 60);
    }

    #[test]
    fn grid_shrinks_cards_when_they_do_not_fit() {
        let (r, _, th) = grid(40, 500, 200, 100, 50, 10);
        assert_eq!(r.len(), 40);
        assert!(th <= 200, "{th}");
        assert!(r[0].right < 100);
    }

    #[test]
    fn media_strip_sits_below_preview_area_without_overlap() {
        use super::{CARD_H, CARD_W, MEDIA_H, media_hit, media_rects, preview_area_with};
        let card = RECT { left: 10, top: 10, right: 10 + CARD_W, bottom: 10 + CARD_H + MEDIA_H };
        let pv = preview_area_with(&card, true);
        let btns = media_rects(&card);
        assert!(btns[0].right <= btns[1].left && btns[1].right <= btns[2].left);
        for (i, b) in btns.iter().enumerate() {
            assert!(b.top >= pv.bottom, "button {i} overlaps preview area");
            assert!(b.bottom <= card.bottom && b.left >= card.left && b.right <= card.right);
            assert_eq!(media_hit(&card, (b.left + b.right) / 2, (b.top + b.bottom) / 2), Some(i as u8));
        }
        assert_eq!(media_hit(&card, card.left + 2, card.top + 2), None);
    }

    #[test]
    fn grid_of_nothing_is_empty() {
        assert_eq!(grid(0, 100, 100, 10, 10, 1).0.len(), 0);
    }

    #[test]
    fn pinned_preview_waits_for_release_then_dismisses_cleanly() {
        use super::{HoldInput, HoldStep, PreviewHold, step_hold};
        let idle = HoldInput { inside: false, on_btn: false, down: false, esc: false, fly_open: false, fg: 42 };
        // while the opening click is still held, wait without hiding even outside the popup
        assert_eq!(step_hold(PreviewHold::WaitingRelease, 0, 100, HoldInput { down: true, ..idle }), HoldStep::Keep(PreviewHold::WaitingRelease, 0));
        // released inside hands straight off to normal hover; released outside pins with the current foreground window
        assert_eq!(step_hold(PreviewHold::WaitingRelease, 0, 120, HoldInput { inside: true, ..idle }), HoldStep::Keep(PreviewHold::Hover, 0));
        assert_eq!(step_hold(PreviewHold::WaitingRelease, 0, 120, idle), HoldStep::Keep(PreviewHold::Pinned(42), 0));
        // pinned stays visible well past the 300 ms hover grace period until the pointer enters or the user dismisses it
        assert_eq!(step_hold(PreviewHold::Pinned(42), 0, 5_000, idle), HoldStep::Keep(PreviewHold::Pinned(42), 0));
        assert_eq!(step_hold(PreviewHold::Pinned(42), 0, 5_100, HoldInput { down: true, ..idle }), HoldStep::Hide);
        assert_eq!(step_hold(PreviewHold::Pinned(42), 0, 5_100, HoldInput { fg: 99, ..idle }), HoldStep::Hide);
        assert_eq!(step_hold(PreviewHold::Pinned(42), 0, 5_100, HoldInput { esc: true, ..idle }), HoldStep::Hide);
        assert_eq!(step_hold(PreviewHold::Pinned(42), 0, 5_100, HoldInput { fly_open: true, ..idle }), HoldStep::Hide);
        // clicking or hovering inside (or back on the bar button) switches to hover instead of hiding
        assert_eq!(step_hold(PreviewHold::Pinned(42), 0, 5_100, HoldInput { inside: true, down: true, ..idle }), HoldStep::Keep(PreviewHold::Hover, 0));
        assert_eq!(step_hold(PreviewHold::Pinned(42), 0, 5_100, HoldInput { on_btn: true, ..idle }), HoldStep::Keep(PreviewHold::Hover, 0));
        // once in hover mode, the 300 ms grace period hides it after leaving, and any open flyout hides it at once
        assert_eq!(step_hold(PreviewHold::Hover, 0, 5_200, idle), HoldStep::Keep(PreviewHold::Hover, 5_200));
        assert_eq!(step_hold(PreviewHold::Hover, 5_200, 5_500, idle), HoldStep::Keep(PreviewHold::Hover, 5_200));
        assert_eq!(step_hold(PreviewHold::Hover, 5_200, 5_501, idle), HoldStep::Hide);
        assert_eq!(step_hold(PreviewHold::Hover, 0, 5_200, HoldInput { inside: true, fly_open: true, ..idle }), HoldStep::Hide);
    }

    #[test]
    fn layout_pv_rects_places_groups_above_windows_with_separator() {
        use super::layout_pv_rects;
        // 1 group card + 2 window cards: group centered on top row, separator between, 2 windows below.
        let (rects, sep, tw, th) = layout_pv_rects(1, 2, 1000, 600, 220, 160, 160, 10, 10);
        assert_eq!(rects.len(), 3);
        let sep_y = sep.expect("divider expected when both groups and windows exist");
        assert_eq!(tw, 470); // 10 + 220 + 10 + 220 + 10
        assert_eq!(th, 350); // 10 + 160 + 10 + 160 + 10
        assert!(rects[0].bottom <= sep_y && sep_y <= rects[1].top);
        assert_eq!(rects[0].left, 125); // centered over 450px width
        assert_eq!(rects[1].left, 10);
        assert_eq!(rects[2].left, 240);
        // No group cards: no separator.
        let (only_wins, no_sep, _, _) = layout_pv_rects(0, 2, 1000, 600, 220, 160, 160, 10, 10);
        assert_eq!(only_wins.len(), 2);
        assert!(no_sep.is_none());
    }

    #[test]
    fn app_label_uses_window_title_for_generic_hosts() {
        use super::app_label;
        assert_eq!(app_label(r"c:\windows\system32\applicationframehost.exe", "Calculator"), "Calculator");
        assert_eq!(app_label(r"c:\program files\code\code.exe", "main.rs - VS Code"), "Code");
        assert_eq!(app_label("", "Untitled"), "Untitled");
    }

    #[test]
    fn dwm_allows_two_thumbnails_for_same_host_and_source() {
        unsafe {
            use super::*;
            let hi = GetModuleHandleW(null());
            let host = CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(), WS_POPUP, -28000, -26000, 240, 160, null_mut(), null_mut(), hi, null());
            let src = CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), wide("ThumbSrc").as_ptr(), WS_POPUP | WS_VISIBLE, -27000, -26000, 200, 120, null_mut(), null_mut(), hi, null());
            assert!(!host.is_null() && !src.is_null());
            let mut id1 = 0isize;
            let mut id2 = 0isize;
            let hr1 = DwmRegisterThumbnail(host, src, &mut id1);
            let hr2 = DwmRegisterThumbnail(host, src, &mut id2);
            if hr1 == 0 { DwmUnregisterThumbnail(id1); }
            if hr2 == 0 { DwmUnregisterThumbnail(id2); }
            DestroyWindow(src);
            DestroyWindow(host);
            assert_eq!(hr1, 0, "first DwmRegisterThumbnail failed: {hr1:#x}");
            assert_eq!(hr2, 0, "second DwmRegisterThumbnail for same pair failed: {hr2:#x}");
            assert_ne!(id1, id2);
        }
    }

    #[test]
    fn the_track_title_picks_the_window_it_plays_in() {
        use super::narrow_by_title;
        let matched = [true, true];
        let titles = vec!["Neon River - YouTube — Chrome".to_string(), "Downloads — Chrome".to_string()];
        assert_eq!(narrow_by_title(&matched, &titles, "Neon River"), vec![true, false]);
        // no window carries the track (the player names it differently): the whole app keeps the transport
        assert_eq!(narrow_by_title(&matched, &titles, "Some other song"), matched.to_vec());
        let both = vec!["Neon River".to_string(), "Neon River (live)".to_string()];
        assert_eq!(narrow_by_title(&matched, &both, "Neon River"), matched.to_vec());
        // one window of the app is never narrowed: the session already belongs to that app alone
        assert_eq!(narrow_by_title(&[true], &["Downloads — Chrome".to_string()], "Neon River"), vec![true]);
        assert_eq!(narrow_by_title(&[false, false], &titles, "Neon River"), vec![false, false]);
    }
}
