//! Audio and video through Media Foundation (MFPlay), so whatever codecs Windows has. The playlist is the file's folder,
//! or what was dropped / loaded from .m3u. Subtitles come from .srt files and show in a strip under the picture.
//! The window is hand-painted in the WinRust palette (draw.rs, theme.rs): it takes the style picked in the bar live.
use crate::{draw, gui::*, theme};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, StructuredStorage::PROPVARIANT},
    },
    core::{GUID, PCWSTR},
};
use windows_sys::Win32::{
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP},
};
use winrust_common::{
    style::{self, card, mix, pal},
    t, tf,
};

/// Anti-aliased shapes through GDI+ for the hand-painted Player: plain GDI rounds and glyphs look jagged at small sizes.
mod g {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Graphics::GdiPlus::*;

    pub fn start() {
        unsafe {
            let (mut token, mut input): (usize, GdiplusStartupInput) = (0, std::mem::zeroed());
            input.GdiplusVersion = 1;
            GdiplusStartup(&mut token, &input, null_mut());
        }
    }

    fn argb(c: u32) -> u32 {
        0xFF00_0000 | ((c & 255) << 16) | (c & 0xFF00) | (c >> 16 & 255)
    }

    fn paint(dc: HDC, f: impl FnOnce(*mut GpGraphics)) -> bool {
        unsafe {
            let mut gr: *mut GpGraphics = null_mut();
            if GdipCreateFromHDC(dc, &mut gr) != 0 || gr.is_null() {
                return false;
            }
            GdipSetSmoothingMode(gr, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(gr, PixelOffsetModeHalf);
            f(gr);
            GdipDeleteGraphics(gr);
            true
        }
    }

    fn rr_path(x: f32, y: f32, w: f32, h: f32, d: f32) -> *mut GpPath {
        unsafe {
            let mut path: *mut GpPath = null_mut();
            GdipCreatePath(FillModeAlternate, &mut path);
            let d = d.min(w).min(h).max(0.0);
            if d <= 0.0 {
                GdipAddPathRectangle(path, x, y, w, h);
            } else {
                GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
                GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
                GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
                GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
                GdipClosePathFigure(path);
            }
            path
        }
    }

    unsafe fn fill_path(gr: *mut GpGraphics, path: *mut GpPath, colour: u32) {
        unsafe {
            let mut br: *mut GpSolidFill = null_mut();
            if GdipCreateSolidFill(argb(colour), &mut br) == 0 && !br.is_null() {
                GdipFillPath(gr, br as *mut GpBrush, path);
                GdipDeleteBrush(br as *mut GpBrush);
            }
        }
    }

    /// Filled rounded rectangle; `d` is the corner diameter. Square styles get sharp corners.
    pub fn round_fill(dc: HDC, rc: RECT, colour: u32, d: i32) {
        let (w, h) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let d = if style::style().square() { 0.0 } else { d.min(rc.right - rc.left).min(rc.bottom - rc.top).max(0) as f32 };
        let ok = paint(dc, |gr| unsafe {
            let path = rr_path(rc.left as f32, rc.top as f32, w, h, d);
            fill_path(gr, path, colour);
            GdipDeletePath(path);
        });
        if !ok {
            draw::fill(dc, &rc, colour);
        }
    }

    /// A rounded rectangle with an optional 1 px border inside its bounds.
    pub fn panel(dc: HDC, rc: RECT, fill: u32, border: Option<u32>, d: i32) {
        match border {
            Some(b) => {
                round_fill(dc, rc, b, d);
                round_fill(dc, inset(rc, 1, 1), fill, (d - 2).max(0));
            }
            None => round_fill(dc, rc, fill, d),
        }
    }

    pub fn circle(dc: HDC, cx: f32, cy: f32, diam: f32, colour: u32) {
        if diam <= 0.0 {
            return;
        }
        let ok = paint(dc, |gr| unsafe {
            let mut br: *mut GpSolidFill = null_mut();
            if GdipCreateSolidFill(argb(colour), &mut br) == 0 && !br.is_null() {
                GdipFillEllipse(gr, br as *mut GpBrush, cx - diam / 2.0, cy - diam / 2.0, diam, diam);
                GdipDeleteBrush(br as *mut GpBrush);
            }
        });
        if !ok {
            let h = (diam / 2.0).round() as i32;
            let (x, y) = (cx.round() as i32, cy.round() as i32);
            draw::fill(dc, &r(x - h, y - h, x + h, y + h), colour);
        }
    }

    /// Filled polygon with rounded corners (`round` = corner radius in pixels).
    pub fn poly(dc: HDC, pts: &[(f32, f32)], colour: u32, round: f32) {
        if pts.len() < 3 {
            return;
        }
        paint(dc, |gr| unsafe {
            let pf: Vec<PointF> = pts.iter().map(|&(x, y)| PointF { X: x, Y: y }).collect();
            let mut path: *mut GpPath = null_mut();
            GdipCreatePath(FillModeWinding, &mut path);
            GdipAddPathPolygon(path, pf.as_ptr(), pf.len() as i32);
            if round > 0.0 {
                let mut pen: *mut GpPen = null_mut();
                if GdipCreatePen1(argb(colour), round * 2.0, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                    GdipSetPenLineJoin(pen, LineJoinRound);
                    let mut wide: *mut GpPath = null_mut();
                    if GdipClonePath(path, &mut wide) == 0 && !wide.is_null() {
                        GdipWidenPath(wide, pen, null_mut(), 0.25);
                        fill_path(gr, wide, colour);
                        GdipDeletePath(wide);
                    }
                    GdipDeletePen(pen);
                }
            } else {
                fill_path(gr, path, colour);
            }
            GdipDeletePath(path);
        });
    }

    pub fn arc(dc: HDC, cx: f32, cy: f32, radius: f32, colour: u32, width: f32, start: f32, sweep: f32) {
        if radius <= 0.0 {
            return;
        }
        paint(dc, |gr| unsafe {
            let mut path: *mut GpPath = null_mut();
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathArc(path, cx - radius, cy - radius, radius * 2.0, radius * 2.0, start, sweep);
            let mut pen: *mut GpPen = null_mut();
            if GdipCreatePen1(argb(colour), width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                GdipSetPenStartCap(pen, LineCapRound);
                GdipSetPenEndCap(pen, LineCapRound);
                GdipDrawPath(gr, pen, path);
                GdipDeletePen(pen);
            }
            GdipDeletePath(path);
        });
    }

    pub fn line(dc: HDC, x1: f32, y1: f32, x2: f32, y2: f32, colour: u32, width: f32) {
        paint(dc, |gr| unsafe {
            let mut pen: *mut GpPen = null_mut();
            if GdipCreatePen1(argb(colour), width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                GdipSetPenStartCap(pen, LineCapRound);
                GdipSetPenEndCap(pen, LineCapRound);
                GdipDrawLine(gr, pen, x1, y1, x2, y2);
                GdipDeletePen(pen);
            }
        });
    }

    /// Soft vertical gradient (for the audio stage). False when GDI+ is not available.
    pub fn gradient(dc: HDC, rc: RECT, top: u32, bottom: u32) -> bool {
        paint(dc, |gr| unsafe {
            let (p1, p2) = (Point { X: rc.left, Y: rc.top }, Point { X: rc.left, Y: rc.bottom });
            let mut br: *mut GpLineGradient = null_mut();
            if GdipCreateLineBrushI(&p1, &p2, argb(top), argb(bottom), WrapModeTile, &mut br) == 0 && !br.is_null() {
                GdipFillRectangleI(gr, br as *mut GpBrush, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top);
                GdipDeleteBrush(br as *mut GpBrush);
            }
        })
    }
}

const EXTS: [&str; 16] = ["mp3", "wav", "wma", "m4a", "aac", "flac", "ogg", "opus", "mp4", "m4v", "mkv", "avi", "wmv", "mov", "webm", "3gp"];
const VIDEO: [&str; 8] = ["mp4", "m4v", "mkv", "avi", "wmv", "mov", "webm", "3gp"];
const FILTER: &str = "Media|*.mp3;*.wav;*.wma;*.m4a;*.aac;*.flac;*.ogg;*.opus;*.mp4;*.m4v;*.mkv;*.avi;*.wmv;*.mov;*.webm;*.3gp|*.*|*.*|";
const TICKS: i64 = 10_000_000; // MFPlay times are in 100 ns

/// Part of the painted window under the pointer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    None,
    Menu(usize),
    Open,
    Prev,
    Play,
    Next,
    Seek,
    Volume,
    Row(usize),
}

const fn r(l: i32, t: i32, rr: i32, b: i32) -> RECT {
    RECT { left: l, top: t, right: rr, bottom: b }
}

/// Where everything sits, in client pixels, worked out in `layout`.
#[derive(Clone, Copy)]
struct Geom {
    bar: RECT,
    menu: [RECT; 4],
    screen: RECT,
    subs: RECT,
    seek: RECT,
    open_btn: RECT,
    prev_btn: RECT,
    play_btn: RECT,
    next_btn: RECT,
    vol_icon: RECT,
    vol: RECT,
    time: RECT,
    playlist: RECT,
    list_shown: bool,
    full: bool,
    visible: usize, // playlist rows in view
}

const EMPTY_GEOM: Geom = Geom {
    bar: r(0, 0, 0, 0),
    menu: [r(0, 0, 0, 0); 4],
    screen: r(0, 0, 0, 0),
    subs: r(0, 0, 0, 0),
    seek: r(0, 0, 0, 0),
    open_btn: r(0, 0, 0, 0),
    prev_btn: r(0, 0, 0, 0),
    play_btn: r(0, 0, 0, 0),
    next_btn: r(0, 0, 0, 0),
    vol_icon: r(0, 0, 0, 0),
    vol: r(0, 0, 0, 0),
    time: r(0, 0, 0, 0),
    playlist: r(0, 0, 0, 0),
    list_shown: false,
    full: false,
    visible: 0,
};

struct UiState {
    hot: Part,
    open: Option<usize>,
    pressed: Option<Part>,
    drag: Option<Part>,
    tracking: bool,
    scroll: usize,
}

/// What the video surface shows while no video frame is there.
#[derive(Clone, PartialEq)]
enum ScreenKind {
    Empty,
    Audio(String, String), // title, second line
    Video,
}

thread_local! {
    static PLAYER: RefCell<Option<IMFPMediaPlayer>> = const { RefCell::new(None) };
    static FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static SCREEN: RefCell<ScreenKind> = const { RefCell::new(ScreenKind::Empty) };
    static GEOM: RefCell<Geom> = const { RefCell::new(EMPTY_GEOM) };
    static UI: RefCell<UiState> = const { RefCell::new(UiState { hot: Part::None, open: None, pressed: None, drag: None, tracking: false, scroll: 0 }) };
    static SCREEN_HWND: Cell<isize> = const { Cell::new(0) };
    static PROG: Cell<f32> = const { Cell::new(0.0) }; // 0..1 of the track
    static POS: Cell<i64> = const { Cell::new(0) };
    static DUR: Cell<i64> = const { Cell::new(0) };
    static PLAYING: Cell<bool> = const { Cell::new(false) };
    static PENDING: Cell<u32> = const { Cell::new(0) }; // timer ticks left in which the play button keeps the state its click asked for
    static VOL: Cell<f32> = const { Cell::new(0.8) };
    static WAIT: Cell<u32> = const { Cell::new(0) }; // timer ticks since open with nothing loaded
    static LIST: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    static SUBS: RefCell<Vec<Cue>> = const { RefCell::new(Vec::new()) };
    static SUB_LINE: RefCell<String> = const { RefCell::new(String::new()) };
    static RATE: Cell<f32> = const { Cell::new(1.0) };
    static LIST_SHOWN: Cell<bool> = const { Cell::new(false) };
    static FULL: Cell<Option<RECT>> = const { Cell::new(None) }; // window rect to come back to
    static MENUS: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) }; // the drop-downs of the painted top bar
    static TITLES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) }; // their labels
}

const RATES: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

/// (start, end, text), times in MFPlay ticks.
pub type Cue = (i64, i64, String);

/// SubRip. Blocks without a readable time line are skipped; <i> and {\an8} tags are dropped.
pub fn srt(text: &str) -> Vec<Cue> {
    let time = |t: &str| {
        let (hms, ms) = t.trim().split_once([',', '.'])?;
        let s = hms.split(':').try_fold(0i64, |a, p| a.checked_mul(60)?.checked_add(p.parse().ok()?))?;
        s.checked_mul(TICKS)?.checked_add(ms.get(..3)?.parse::<i64>().ok()? * (TICKS / 1000))
    };
    let plain = |l: &str| {
        let mut tag = false;
        l.chars().filter(|&c| {
            tag |= c == '<' || c == '{';
            let keep = !tag;
            tag &= c != '>' && c != '}';
            keep
        }).collect::<String>()
    };
    text.replace('\r', "").split("\n\n").filter_map(|block| {
        let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
        let (a, b) = lines.next()?.split_once("-->")?;
        let body = lines.map(plain).collect::<Vec<_>>().join("\r\n");
        Some((time(a)?, time(b.split_whitespace().next()?)?, body))
    }).collect()
}

/// The entries of an .m3u list; relative ones start at the list's folder.
pub fn m3u(text: &str, dir: &Path) -> Vec<PathBuf> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.contains("://")).map(|l| dir.join(l)).collect()
}

fn player() -> Option<IMFPMediaPlayer> {
    PLAYER.with_borrow(Clone::clone) // COM calls may pump messages: never call under the borrow
}

fn is_media(p: &Path) -> bool {
    p.extension().is_some_and(|e| EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn is_video(p: &Path) -> bool {
    p.extension().is_some_and(|e| VIDEO.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The media files of a folder, sorted.
fn folder_of(file: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = file.parent().and_then(|d| std::fs::read_dir(d).ok()).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.retain(|f| is_media(f));
    files.sort_by_key(|f| f.to_string_lossy().to_lowercase());
    files
}

/// The neighbour of `cur` in the playlist, wrapping around.
pub fn neighbour(files: &[PathBuf], cur: &Path, step: isize) -> Option<PathBuf> {
    let i = files.iter().position(|f| f == cur)?;
    Some(files[(i as isize + step).rem_euclid(files.len() as isize) as usize].clone())
}

fn volume() -> f32 {
    VOL.get().clamp(0.0, 1.0)
}

fn set_vol(v: f32) {
    let v = v.clamp(0.0, 1.0);
    VOL.set(v);
    if let Some(p) = player() {
        unsafe {
            let _ = p.SetVolume(v);
        }
    }
}

fn redraw(h: HWND) {
    unsafe { InvalidateRect(h, std::ptr::null(), 0) };
}

fn geom() -> Geom {
    GEOM.with_borrow(|g| *g)
}

fn open(h: HWND, p: PathBuf) {
    let Ok(p) = std::path::absolute(&p) else { return };
    if let Some(old) = PLAYER.take() {
        unsafe {
            let _ = old.Shutdown();
        }
    }
    let url = w(&p.display().to_string());
    let mut new = None;
    let r = unsafe { MFPCreateMediaPlayer(PCWSTR(url.as_ptr()), true, MFP_OPTION_NONE, None, Some(windows::Win32::Foundation::HWND(SCREEN_HWND.get() as *mut std::ffi::c_void)), Some(&mut new)) };
    if let Err(e) = r {
        SCREEN.with_borrow_mut(|s| *s = ScreenKind::Empty);
        if SCREEN_HWND.get() != 0 {
            unsafe { InvalidateRect(SCREEN_HWND.get() as HWND, std::ptr::null(), 0) };
        }
        return info(h, &format!("{}: {e}", p.display()));
    }
    if let Some(n) = &new {
        unsafe {
            let _ = n.SetVolume(volume());
        }
    }
    PLAYER.set(new);
    if RATE.get() != 1.0 {
        set_rate(RATE.get());
    }
    if !LIST.with_borrow(|l| l.contains(&p)) {
        set_list(folder_of(&p));
    }
    let at = LIST.with_borrow(|l| l.iter().position(|f| f == &p));
    FILE.set(Some(p.clone()));
    let kind = if is_video(&p) {
        ScreenKind::Video
    } else {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let total = LIST.with_borrow(Vec::len);
        let ext = p.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default();
        let sub = if total > 1 { format!("{} / {}", at.unwrap_or(0) + 1, total) } else { ext };
        ScreenKind::Audio(name, sub)
    };
    SCREEN.with_borrow_mut(|s| *s = kind);
    if SCREEN_HWND.get() != 0 {
        unsafe { InvalidateRect(SCREEN_HWND.get() as HWND, std::ptr::null(), 0) };
    }
    load_subs(h, &p.with_extension("srt"));
    set_text(h, &format!("{} — {}", p.file_name().unwrap_or_default().to_string_lossy(), t!("Плеер", "Player", tw: "媒體播放器")));
    WAIT.set(1);
}

fn step(h: HWND, by: isize) {
    let Some(cur) = FILE.with_borrow(Clone::clone) else { return };
    let files = LIST.with_borrow(Clone::clone);
    if let Some(p) = neighbour(&files, &cur, by) {
        open(h, p);
    }
}

fn set_list(files: Vec<PathBuf>) {
    LIST.set(files);
    UI.with_borrow_mut(|u| u.scroll = 0);
}

fn read_text(p: &Path) -> Option<String> {
    let small = std::fs::metadata(p).is_ok_and(|m| m.len() < 4 << 20);
    small.then(|| std::fs::read(p).ok()).flatten().and_then(|b| crate::notepad::decode(&b)).map(|d| d.0)
}

fn load_subs(h: HWND, p: &Path) {
    let cues = read_text(p).map(|t| srt(&t)).unwrap_or_default();
    SUBS.set(cues);
    SUB_LINE.with_borrow_mut(|s| s.clear());
    layout(h);
}

/// Several files make a playlist of their own; one .m3u is read as a list; one file brings its folder.
fn open_all(h: HWND, mut files: Vec<PathBuf>) {
    if files.len() == 1 && files[0].extension().is_some_and(|e| e.eq_ignore_ascii_case("m3u") || e.eq_ignore_ascii_case("m3u8")) {
        let dir = files[0].parent().map(Path::to_path_buf).unwrap_or_default();
        files = read_text(&files[0]).map(|t| m3u(&t, &dir)).unwrap_or_default();
        files.retain(|f| is_media(f));
        if files.is_empty() {
            return info(h, t!("В списке нет файлов", "The list has no files", tw: "播放清單中沒有檔案"));
        }
    } else if files.len() < 2 {
        set_list(vec![]);
        if let Some(p) = files.pop() {
            open(h, p);
        }
        return;
    }
    set_list(files.clone());
    open(h, files.swap_remove(0));
}

fn save_list(h: HWND) {
    let Some(mut to) = save_file(h, "", "*.m3u8|*.m3u8|") else { return };
    if to.extension().is_none() {
        to.set_extension("m3u8");
    }
    let body: String = LIST.with_borrow(|l| l.iter().map(|f| format!("{}\r\n", f.display())).collect());
    if let Err(e) = crate::notepad::write_atomic(&to, body.as_bytes()) {
        info(h, &format!("{}: {e}", to.display()));
    }
}

fn set_rate(rate: f32) {
    RATE.set(rate);
    if let Some(p) = player() {
        unsafe {
            let _ = p.SetRate(rate);
        }
    }
}

fn fullscreen(h: HWND, on: bool) {
    use windows_sys::Win32::Graphics::Gdi::*;
    if on == FULL.get().is_some() {
        return;
    }
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        if on {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            let mut m: MONITORINFO = std::mem::zeroed();
            m.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m);
            FULL.set(Some(r));
            SetWindowLongPtrW(h, GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW as isize));
            let s = m.rcMonitor;
            SetWindowPos(h, HWND_TOP, s.left, s.top, s.right - s.left, s.bottom - s.top, SWP_FRAMECHANGED);
        } else if let Some(r) = FULL.take() {
            SetWindowLongPtrW(h, GWL_STYLE, style | WS_OVERLAPPEDWINDOW as isize);
            SetWindowPos(h, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_NOZORDER);
        }
    }
    layout(h);
}

fn layout(h: HWND) {
    let screen = SCREEN_HWND.get() as HWND;
    if screen.is_null() {
        return;
    }
    let (cx, cy) = client(h);
    let full = FULL.get().is_some();
    let has_subs = !SUBS.with_borrow(Vec::is_empty);
    let list_shown = LIST_SHOWN.get() && !full;
    let sq = style::style().square();
    let pad = px(14);
    let mut g = EMPTY_GEOM;
    g.full = full;
    g.list_shown = list_shown;
    if full {
        let subs_h = if has_subs { px(110) } else { 0 };
        g.screen = r(0, 0, cx, cy - subs_h);
        g.subs = r(0, cy - subs_h, cx, cy);
    } else {
        let bar_h = px(38);
        g.bar = r(0, 0, cx, bar_h);
        unsafe {
            let dc = GetDC(h);
            let f = draw::Font::new(theme::ui_face(), 9, 400);
            let mut x = px(8);
            let (my, mh) = (px(6), px(26));
            for i in 0..4 {
                let tw = TITLES.with_borrow(|v| v.get(i).map(|s| draw::width(dc, s, &f)).unwrap_or(0));
                let w = tw + px(24);
                g.menu[i] = r(x, my, x + w, my + mh);
                x += w + px(2);
            }
            ReleaseDC(h, dc);
        }
        let row_h = px(52);
        let row_top = cy - pad - row_h;
        let row_mid = row_top + row_h / 2;
        let seek_top = row_top - px(6) - px(26);
        let content_bottom = seek_top - px(8);
        let content_top = bar_h + px(4);
        let screen_right = if list_shown { cx - pad - px(264) - px(12) } else { cx - pad };
        let subs_h = if has_subs { px(56) } else { 0 };
        let screen_bottom = content_bottom - subs_h;
        g.screen = r(pad, content_top, screen_right.max(pad + px(80)), screen_bottom.max(content_top + px(60)));
        g.subs = r(pad, g.screen.bottom, screen_right.max(pad + px(80)), g.screen.bottom + subs_h);
        g.playlist = r(cx - pad - px(264), content_top, cx - pad, content_bottom);
        g.seek = r(pad, seek_top, cx - pad, seek_top + px(26));
        g.open_btn = r(pad, row_mid - px(19), pad + px(118), row_mid + px(19));
        // the transport sits in the middle of the window
        let mid = cx / 2;
        g.play_btn = r(mid - px(24), row_mid - px(24), mid + px(24), row_mid + px(24));
        g.prev_btn = r(g.play_btn.left - px(8) - px(38), row_mid - px(19), g.play_btn.left - px(8), row_mid + px(19));
        g.next_btn = r(g.play_btn.right + px(8), row_mid - px(19), g.play_btn.right + px(8) + px(38), row_mid + px(19));
        // right end: time, then volume
        g.time = r(cx - pad - px(112), row_top, cx - pad, row_top + row_h);
        let vol_right = g.time.left - px(10);
        g.vol = r(vol_right - px(92), row_mid - px(12), vol_right, row_mid + px(12));
        g.vol_icon = r(g.vol.left - px(6) - px(26), row_mid - px(14), g.vol.left - px(6), row_mid + px(14));
    }
    if list_shown {
        let top = g.playlist.top + px(45);
        g.visible = (((g.playlist.bottom - px(6) - top) / px(32)).max(0)) as usize;
        let count = LIST.with_borrow(Vec::len);
        let cur = FILE.with_borrow(|f| f.as_ref().and_then(|f| LIST.with_borrow(|l| l.iter().position(|x| x == f))));
        let vis = g.visible;
        UI.with_borrow_mut(|u| {
            if let Some(i) = cur {
                if i < u.scroll {
                    u.scroll = i;
                } else if vis > 0 && i >= u.scroll + vis {
                    u.scroll = i + 1 - vis;
                }
            }
            u.scroll = u.scroll.min(count.saturating_sub(vis));
        });
    }
    GEOM.with_borrow_mut(|x| *x = g);
    place(screen, g.screen.left, g.screen.top, g.screen.right - g.screen.left, g.screen.bottom - g.screen.top);
    // rounded picture corners on the modern styles (the screen window itself is clipped to the region)
    let rad = if g.full || sq { 0 } else { px(16) };
    unsafe {
        let rgn = if rad > 0 && g.screen.right > g.screen.left && g.screen.bottom > g.screen.top {
            CreateRoundRectRgn(0, 0, g.screen.right - g.screen.left + 1, g.screen.bottom - g.screen.top + 1, rad, rad)
        } else {
            std::ptr::null_mut()
        };
        SetWindowRgn(screen, rgn, 1);
    }
    if let Some(p) = player() {
        unsafe {
            let _ = p.UpdateVideo();
        }
    }
    redraw(h);
    redraw(screen);
}

fn state(p: &IMFPMediaPlayer) -> MFP_MEDIAPLAYER_STATE {
    unsafe { p.GetState() }.unwrap_or(MFP_MEDIAPLAYER_STATE_EMPTY)
}

fn toggle(h: HWND) {
    if let Some(p) = player() {
        // the button follows the click at once; MFPlay changes state a little later and `tick` catches up
        let playing = PLAYING.get();
        unsafe {
            let _ = if playing { p.Pause() } else { p.Play() };
        }
        PLAYING.set(!playing);
        PENDING.set(6);
        redraw(h);
    }
}

fn time(get: windows::core::Result<PROPVARIANT>) -> i64 {
    get.ok().and_then(|v| i64::try_from(&v).ok()).unwrap_or(0)
}

fn position_and_duration(p: &IMFPMediaPlayer) -> (i64, i64) {
    let t100ns: *const GUID = &MFP_POSITIONTYPE_100NS;
    unsafe { (time(p.GetPosition(t100ns)), time(p.GetDuration(t100ns))) }
}

pub fn clock(ticks: i64) -> String {
    let s = ticks / TICKS;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn tick(h: HWND) {
    let Some(p) = player() else { return };
    let (pos, len) = position_and_duration(&p);
    let seek_drag = UI.with_borrow(|u| u.drag == Some(Part::Seek));
    let line = SUBS.with_borrow(|s| s.iter().find(|c| c.0 <= pos && pos < c.1).map(|c| c.2.clone()).unwrap_or_default());
    let sub_changed = SUB_LINE.with_borrow_mut(|cur| {
        if *cur != line {
            *cur = line;
            true
        } else {
            false
        }
    });
    POS.set(pos);
    DUR.set(len);
    if len > 0 && !seek_drag {
        PROG.set((pos as f64 / len as f64).clamp(0.0, 1.0) as f32);
    }
    let st = state(&p);
    if PENDING.get() > 0 {
        PENDING.set(PENDING.get() - 1);
    } else {
        PLAYING.set(st == MFP_MEDIAPLAYER_STATE_PLAYING);
    }
    // MFPlay reports a bad file only through a callback; nothing loaded after 5 s means the same
    if WAIT.get() > 0 {
        if state(&p) != MFP_MEDIAPLAYER_STATE_EMPTY || len > 0 {
            WAIT.set(0);
        } else {
            WAIT.set(WAIT.get() + 1);
            if WAIT.get() > 20 {
                WAIT.set(0);
                info(h, &tf!("Не получается воспроизвести этот файл (нет кодека?)", "This file cannot be played (missing codec?)", tw: "無法播放此檔案 (是否缺少轉碼器？)"));
            }
        }
    } else if len > 0 && pos >= len - TICKS / 4 && state(&p) == MFP_MEDIAPLAYER_STATE_STOPPED {
        step(h, 1);
    }
    if sub_changed || len > 0 || WAIT.get() > 0 {
        redraw(h);
    }
}

fn frac(r: &RECT, x: i32) -> f32 {
    let w = (r.right - r.left).max(1);
    ((x - r.left) as f32 / w as f32).clamp(0.0, 1.0)
}

fn seek_to(f: f32) {
    let f = f.clamp(0.0, 1.0);
    PROG.set(f);
    let len = DUR.get();
    let to = (len as f64 * f as f64) as i64;
    POS.set(to);
    if let Some(p) = player() {
        if len > 0 {
            unsafe {
                let _ = p.SetPosition(&MFP_POSITIONTYPE_100NS, &PROPVARIANT::from(to));
            }
        }
    }
}

fn hit(g: &Geom, x: i32, y: i32) -> Part {
    if g.full {
        return Part::None;
    }
    let pt = (x, y);
    if y < g.bar.bottom {
        for i in 0..g.menu.len() {
            if draw::inside(&g.menu[i], pt) {
                return Part::Menu(i);
            }
        }
    }
    if draw::inside(&g.play_btn, pt) {
        return Part::Play;
    }
    if draw::inside(&g.prev_btn, pt) {
        return Part::Prev;
    }
    if draw::inside(&g.next_btn, pt) {
        return Part::Next;
    }
    if draw::inside(&g.open_btn, pt) {
        return Part::Open;
    }
    if draw::inside(&g.seek, pt) {
        return Part::Seek;
    }
    if draw::inside(&g.vol, pt) {
        return Part::Volume;
    }
    if g.list_shown && draw::inside(&g.playlist, pt) {
        let top = g.playlist.top + px(45);
        if y >= top {
            let idx = ((y - top) / px(32)) as usize;
            if idx < g.visible {
                let i = UI.with_borrow(|u| u.scroll) + idx;
                if i < LIST.with_borrow(Vec::len) {
                    return Part::Row(i);
                }
            }
        }
    }
    Part::None
}

/// The drop-downs of the top bar; drawn by theme.rs like the old native menu items.
fn make_menus() {
    let defs: Vec<(String, Vec<(usize, String)>)> = vec![
        (t!("Файл", "File", tw: "檔案").to_string(), vec![(3, t!("Открыть…\tCtrl+O", "Open…\tCtrl+O", tw: "開啟…\tCtrl+O").to_string()), (20, t!("Сохранить список…", "Save playlist…", tw: "儲存播放清單…").to_string())]),
        (t!("Вид", "View", tw: "檢視").to_string(), vec![(21, t!("Во весь экран\tF11", "Full screen\tF11", tw: "全螢幕\tF11").to_string()), (22, t!("Список воспроизведения\tL", "Playlist\tL", tw: "播放清單\tL").to_string())]),
        (t!("Скорость", "Speed", tw: "速度").to_string(), vec![(30, "0.5×".to_string()), (31, "0.75×".to_string()), (32, "1×".to_string()), (33, "1.25×".to_string()), (34, "1.5×".to_string()), (35, "2×".to_string())]),
        (t!("Субтитры", "Subtitles", tw: "字幕").to_string(), vec![(23, t!("Загрузить .srt…", "Load .srt…", tw: "載入 .srt…").to_string()), (24, t!("Выключить", "Off", tw: "關閉").to_string())]),
    ];
    unsafe {
        for (title, sub) in defs {
            let m = CreatePopupMenu();
            for (id, label) in sub {
                let kind = MF_OWNERDRAW | if id == 0 { MF_SEPARATOR } else { 0 };
                AppendMenuW(m, kind, id, theme::add_menu_label(&label) as *const u16);
            }
            MENUS.with_borrow_mut(|v| v.push(m as isize));
            TITLES.with_borrow_mut(|v| v.push(title));
        }
    }
}

fn open_menu(h: HWND, i: usize) {
    let g = geom();
    let rc = g.menu[i];
    let mut pt = POINT { x: rc.left, y: rc.bottom + px(2) };
    unsafe { ClientToScreen(h, &mut pt) };
    let m = MENUS.with_borrow(|v| v.get(i).copied().unwrap_or(0)) as HMENU;
    if m.is_null() {
        return;
    }
    UI.with_borrow_mut(|u| u.open = Some(i));
    redraw(h);
    theme::menu_bg(m);
    let cmd = unsafe { TrackPopupMenu(m, TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD, pt.x, pt.y, 0, h, std::ptr::null()) };
    UI.with_borrow_mut(|u| u.open = None);
    redraw(h);
    if cmd != 0 {
        unsafe { PostMessageW(h, WM_COMMAND, cmd as usize, 0) };
    }
}

fn activate(h: HWND, part: Part) {
    match part {
        Part::Menu(i) => open_menu(h, i),
        Part::Open => {
            if let Some(p) = open_file(h, FILTER) {
                open_all(h, vec![p]);
            }
        }
        Part::Prev => step(h, -1),
        Part::Play => toggle(h),
        Part::Next => step(h, 1),
        Part::Row(i) => {
            if let Some(p) = LIST.with_borrow(|l| l.get(i).cloned()) {
                open(h, p);
            }
        }
        _ => {}
    }
}

/// One line of interface text in the style's face. `pt` is the point size, as in draw::Font.
fn label(dc: HDC, s: &str, rect: RECT, colour: u32, pt: i32, weight: i32, format: u32) {
    let f = draw::Font::new(theme::ui_face(), pt, weight);
    draw::text(dc, s, rect, colour, &f, format);
}

fn inset(rect: RECT, dx: i32, dy: i32) -> RECT {
    r(rect.left + dx, rect.top + dy, rect.right - dx, rect.bottom - dy)
}

/// The video surface's own paint: the audio placeholder, the empty hint, or black behind the video.
fn paint_screen(dc: HDC, rc: RECT) {
    let c = pal();
    let kind = SCREEN.with_borrow(Clone::clone);
    if kind == ScreenKind::Video {
        draw::fill(dc, &rc, 0);
        return;
    }
    let sq = style::style().square();
    if sq || !g::gradient(dc, rc, mix(c.bg, c.accent, 0.07), c.bg) {
        draw::fill(dc, &rc, c.bg);
    }
    let (cx, cy) = (rc.right / 2, rc.bottom / 2);
    if rc.bottom - rc.top < px(60) || rc.right - rc.left < px(90) {
        return;
    }
    let tile = px(108).min(rc.bottom - px(104)).max(px(48));
    let tc = cy - px(24);
    let tr = r(cx - tile / 2, tc - tile / 2, cx + tile / 2, tc + tile / 2);
    let rad = if sq { 0 } else { px(28) };
    g::panel(dc, tr, mix(c.bg, c.accent, 0.16), Some(mix(c.bg, c.accent, 0.42)), rad);
    let (title, sub) = match &kind {
        ScreenKind::Empty => {
            let s = px(30) as f32;
            let tx = (tr.left + tr.right) as f32 / 2.0 + s * 0.05;
            let ty = (tr.top + tr.bottom) as f32 / 2.0;
            g::poly(dc, &[(tx - s * 0.32, ty - s * 0.46), (tx - s * 0.32, ty + s * 0.46), (tx + s * 0.50, ty)], c.accent, px(2) as f32);
            (
                t!("Откройте медиафайл", "Open a media file", ja: "メディアファイルを開く", pt: "Abra um arquivo de mídia", zh: "打开媒体文件", es: "Abre un archivo multimedia", de: "Mediendatei öffnen", fr: "Ouvrir un fichier multimédia", tr: "Bir medya dosyası aç", tw: "開啟媒體檔案").to_string(),
                t!("…или перетащите его сюда", "or drop it here", ja: "またはここへドロップ", pt: "ou solte-o aqui", zh: "或将其拖放到这里", es: "o suéltalo aquí", de: "oder hierher ziehen", fr: "ou déposez-le ici", tr: "veya buraya bırakın", tw: "或將它拖放到這裡").to_string(),
            )
        }
        ScreenKind::Audio(name, line) => {
            label(dc, "♫", tr, c.accent, 32, 400, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            (name.clone(), line.clone())
        }
        ScreenKind::Video => return,
    };
    let y = tr.bottom + px(16);
    if y + px(24) < rc.bottom {
        label(dc, &title, r(rc.left + px(20), y, rc.right - px(20), y + px(24)), c.text, 11, 600, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    if !sub.is_empty() && y + px(48) < rc.bottom {
        label(dc, &sub, r(rc.left + px(20), y + px(26), rc.right - px(20), y + px(46)), c.dim, 9, 400, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
}

fn paint_caption(dc: HDC, rect: RECT, s: &str, full: bool) {
    let c = pal();
    let f = draw::Font::new(theme::ui_face(), if full { 16 } else { 11 }, 400);
    let mut box_r = inset(rect, px(24), px(4));
    let width = (box_r.right - box_r.left).max(1);
    let height = draw::height(dc, s, width, &f, DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL);
    if height < box_r.bottom - box_r.top {
        let off = ((box_r.bottom - box_r.top) - height) / 2;
        box_r.top += off;
        box_r.bottom = box_r.top + height + px(2);
    }
    draw::text(dc, s, box_r, c.text, &f, DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL);
}

fn paint_playlist(dc: HDC, g: &Geom) {
    let c = pal();
    let sq = style::style().square();
    let rad = if sq { 0 } else { px(12) };
    let surface = if sq { mix(c.bg, c.text, 0.04) } else { card() };
    g::panel(dc, g.playlist, surface, Some(c.line), rad);
    let hdr = r(g.playlist.left + px(14), g.playlist.top + px(9), g.playlist.right - px(14), g.playlist.top + px(39));
    let count = LIST.with_borrow(Vec::len);
    label(dc, t!("Список", "Playlist", ja: "プレイリスト", pt: "Lista", zh: "播放列表", es: "Lista", de: "Wiedergabeliste", fr: "Liste de lecture", tr: "Oynatma listesi", tw: "播放清單"), hdr, c.text, 9, 600, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    label(dc, &count.to_string(), hdr, c.dim, 9, 400, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    draw::fill(dc, &r(g.playlist.left + px(12), g.playlist.top + px(39), g.playlist.right - px(12), g.playlist.top + px(40)), c.line);
    let top = g.playlist.top + px(45);
    if count == 0 {
        label(dc, t!("Нет файлов", "No tracks", ja: "曲がありません", pt: "Nenhuma faixa", zh: "没有曲目", es: "Sin pistas", de: "Keine Titel", fr: "Aucune piste", tr: "Parça yok", tw: "沒有曲目"), r(g.playlist.left, top, g.playlist.right, top + px(48)), c.dim, 9, 400, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        return;
    }
    let cur = FILE.with_borrow(|f| f.as_ref().and_then(|f| LIST.with_borrow(|l| l.iter().position(|x| x == f))));
    let hot = UI.with_borrow(|u| u.hot);
    let scroll = UI.with_borrow(|u| u.scroll);
    let rh = px(32);
    for row_i in 0..g.visible {
        let i = scroll + row_i;
        if i >= count {
            break;
        }
        let row = r(g.playlist.left + px(8), top + row_i as i32 * rh, g.playlist.right - px(8), top + (row_i as i32 + 1) * rh - px(3));
        let is_cur = Some(i) == cur;
        let is_hot = hot == Part::Row(i);
        let rr = if sq { 0 } else { px(8) };
        if is_cur {
            g::round_fill(dc, row, mix(surface, c.accent, 0.16), rr);
            g::round_fill(dc, r(row.left + px(4), row.top + px(7), row.left + px(7), row.bottom - px(7)), c.accent, if sq { 0 } else { px(3) });
        } else if is_hot {
            g::round_fill(dc, row, c.hover, rr);
        }
        label(dc, &(i + 1).to_string(), r(row.left + px(12), row.top, row.left + px(38), row.bottom), if is_cur { c.accent } else { c.dim }, 9, 400, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let name = LIST.with_borrow(|l| l.get(i).map(|f| f.file_name().unwrap_or_default().to_string_lossy().into_owned()).unwrap_or_default());
        label(dc, &name, r(row.left + px(46), row.top, row.right - px(8), row.bottom), c.text, 9, 400, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    if count > g.visible && g.visible > 0 {
        let track = r(g.playlist.right - px(7), top, g.playlist.right - px(4), top + g.visible as i32 * rh - px(3));
        let track_h = (track.bottom - track.top).max(1);
        let thumb_h = ((track_h * g.visible as i32 / count as i32).max(px(24))).min(track_h);
        let max_scroll = (count - g.visible).max(1) as i32;
        let ty = track.top + (track_h - thumb_h) * scroll as i32 / max_scroll;
        let srad = if sq { 0 } else { px(3) };
        g::round_fill(dc, track, c.line, srad);
        g::round_fill(dc, r(track.left, ty, track.right, ty + thumb_h), c.dim, srad);
    }
}

/// Previous / next: a bar and a triangle drawn as anti-aliased shapes. `dir`: -1 previous, 1 next.
fn prev_next_icon(dc: HDC, cx: f32, cy: f32, dir: f32, colour: u32) {
    let u = px(13) as f32 / 10.0;
    // the bar sits at the outer edge, the triangle points away from it
    let (bx0, bx1) = (cx + dir * 5.5 * u, cx + dir * 8.5 * u);
    g::round_fill(dc, r(bx0.min(bx1).round() as i32, (cy - 7.5 * u).round() as i32, bx0.max(bx1).round() as i32, (cy + 7.5 * u).round() as i32), colour, px(2));
    let tip = cx + dir * 2.4 * u;
    let base = cx - dir * 5.0 * u;
    let half = 6.8 * u;
    g::poly(dc, &[(tip, cy), (base, cy - half), (base, cy + half)], colour, 0.9 * u);
}

/// Play triangle or pause bars, centred on (cx, cy), as anti-aliased shapes.
fn play_pause_icon(dc: HDC, cx: f32, cy: f32, playing: bool, colour: u32) {
    if playing {
        let (bw, bh, gap) = (px(5) as f32, px(18) as f32, px(6) as f32);
        let left = cx - (bw * 2.0 + gap) / 2.0;
        for k in 0..2 {
            let x = left + k as f32 * (bw + gap);
            g::round_fill(dc, r(x.round() as i32, (cy - bh / 2.0).round() as i32, (x + bw).round() as i32, (cy + bh / 2.0).round() as i32), colour, px(4));
        }
    } else {
        let s = px(18) as f32;
        let ox = s * 0.07;
        g::poly(dc, &[(cx - s * 0.30 + ox, cy - s * 0.44), (cx - s * 0.30 + ox, cy + s * 0.44), (cx + s * 0.48 + ox, cy)], colour, px(2) as f32);
    }
}

/// A small folder silhouette for the Open button.
fn folder_icon(dc: HDC, rect: RECT, colour: u32) {
    let w = px(15) as f32;
    let h = px(12) as f32;
    let x = (rect.left + rect.right) as f32 / 2.0 - w / 2.0;
    let y = (rect.top + rect.bottom) as f32 / 2.0 - h / 2.0;
    g::round_fill(dc, r(x.round() as i32, y.round() as i32, (x + w * 0.48).round() as i32, (y + h * 0.36).round() as i32), colour, px(2));
    g::round_fill(dc, r(x.round() as i32, (y + h * 0.24).round() as i32, (x + w).round() as i32, (y + h).round() as i32), colour, px(3));
}

fn speaker_icon(dc: HDC, rect: RECT, colour: u32, vol: f32) {
    let cx = (rect.left + rect.right) as f32 / 2.0 - px(1) as f32;
    let cy = (rect.top + rect.bottom) as f32 / 2.0;
    let s = px(16) as f32;
    let pts = [
        (cx - s * 0.46, cy - s * 0.18),
        (cx - s * 0.20, cy - s * 0.18),
        (cx + s * 0.12, cy - s * 0.50),
        (cx + s * 0.12, cy + s * 0.50),
        (cx - s * 0.20, cy + s * 0.18),
        (cx - s * 0.46, cy + s * 0.18),
    ];
    g::poly(dc, &pts, colour, px(1) as f32);
    if vol > 0.001 {
        let waves = if vol < 0.45 { 1 } else { 2 };
        for k in 0..waves {
            let rad = s * (0.26 + 0.24 * k as f32);
            g::arc(dc, cx + s * 0.18, cy, rad, colour, px(2) as f32 * 0.8, -52.0, 104.0);
        }
    } else {
        let (lx, ly) = (cx + s * 0.30, cy - s * 0.24);
        g::line(dc, lx, ly, lx + s * 0.34, ly + s * 0.48, colour, px(2) as f32 * 0.8);
    }
}

/// The painted top bar: the menu titles, with a soft pill under the pointer or the open one.
fn paint_bar(dc: HDC, g: &Geom) {
    let c = pal();
    let sq = style::style().square();
    let (hot, open) = UI.with_borrow(|u| (u.hot, u.open));
    TITLES.with_borrow(|titles| {
        for (i, title) in titles.iter().enumerate() {
            let rc = g.menu[i];
            let is_open = open == Some(i);
            if is_open {
                g::round_fill(dc, rc, c.active, if sq { 0 } else { px(8) });
            } else if hot == Part::Menu(i) {
                g::round_fill(dc, rc, c.hover, if sq { 0 } else { px(8) });
            }
            label(dc, title, rc, c.text, 9, 400, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
    });
}

fn paint_main(dc: HDC, rc: RECT) {
    let c = pal();
    let sq = style::style().square();
    draw::fill(dc, &rc, c.bg);
    let g = geom();
    if !g.full {
        paint_bar(dc, &g);
    }
    let caption = SUB_LINE.with_borrow(Clone::clone);
    if g.subs.bottom > g.subs.top && !caption.is_empty() {
        paint_caption(dc, g.subs, &caption, g.full);
    }
    if g.full {
        return;
    }
    if g.list_shown {
        paint_playlist(dc, &g);
    }
    let (hot, pressed, drag) = UI.with_borrow(|u| (u.hot, u.pressed, u.drag));
    let line_h = px(4);
    let track_col = mix(c.line, c.text, 0.18);
    let kn = |d: i32| if sq { 0 } else { d };

    // ---- seek bar ----
    let mid = (g.seek.top + g.seek.bottom) / 2;
    let track = r(g.seek.left, mid - line_h / 2, g.seek.right, mid + line_h / 2);
    g::round_fill(dc, track, track_col, line_h);
    let p = PROG.get().clamp(0.0, 1.0);
    let kx = g.seek.left as f32 + (g.seek.right - g.seek.left) as f32 * p;
    if kx > g.seek.left as f32 + 2.0 {
        g::round_fill(dc, r(track.left, track.top, kx.round() as i32, track.bottom), c.accent, line_h);
    }
    let hot_seek = hot == Part::Seek || drag == Some(Part::Seek) || pressed == Some(Part::Seek);
    let kd = if hot_seek { px(15) } else { px(12) } as f32;
    let ky = mid as f32;
    if sq {
        let (xi, h) = (kx.round() as i32, (kd / 2.0).round() as i32);
        draw::fill(dc, &r(xi - h - 1, mid - h - 1, xi + h + 1, mid + h + 1), c.text);
        draw::fill(dc, &r(xi - h, mid - h, xi + h, mid + h), c.accent);
    } else {
        g::circle(dc, kx, ky, kd + 4.0, c.bg); // a clean gap between the knob and the line
        g::circle(dc, kx, ky, kd, if hot_seek { mix(c.accent, c.text, 0.15) } else { c.accent });
    }

    // ---- time: current time in text colour, the length dimmed ----
    let len = DUR.get();
    let ft = draw::Font::new(theme::ui_face(), 9, 400);
    let total = format!("/ {}", clock(len));
    let tw = draw::width(dc, &total, &ft);
    let t_right = g.time.right - px(2);
    let tr = r(t_right - tw - px(4), g.time.top, t_right, g.time.bottom);
    draw::text(dc, &total, tr, c.dim, &ft, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    let cr = r(g.time.left, g.time.top, tr.left - px(4), g.time.bottom);
    draw::text(dc, &clock(POS.get()), cr, c.text, &ft, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);

    // ---- Open pill ----
    let hot_open = hot == Part::Open;
    let press_open = pressed == Some(Part::Open);
    let back = if press_open { c.active } else if hot_open { c.hover } else { mix(c.bg, c.text, 0.03) };
    let border = if hot_open || press_open { mix(c.line, c.accent, 0.55) } else { c.line };
    g::panel(dc, g.open_btn, back, Some(border), kn(px(11)));
    folder_icon(dc, r(g.open_btn.left + px(10), g.open_btn.top, g.open_btn.left + px(32), g.open_btn.bottom), c.text);
    label(dc, t!("Открыть…", "Open…", ja: "開く…", pt: "Abrir…", zh: "打开…", es: "Abrir…", de: "Öffnen…", fr: "Ouvrir…", tr: "Aç…", tw: "開啟…"), r(g.open_btn.left + px(34), g.open_btn.top, g.open_btn.right - px(8), g.open_btn.bottom), c.text, 9, 400, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

    // ---- previous / next ----
    for (part, rect, dir) in [(Part::Prev, g.prev_btn, -1.0f32), (Part::Next, g.next_btn, 1.0f32)] {
        let (bx, by) = ((rect.left + rect.right) as f32 / 2.0, (rect.top + rect.bottom) as f32 / 2.0);
        if hot == part || pressed == Some(part) {
            let col = if pressed == Some(part) { c.active } else { c.hover };
            if sq {
                draw::fill(dc, &rect, col);
            } else {
                g::circle(dc, bx, by, (rect.right - rect.left) as f32, col);
            }
        }
        prev_next_icon(dc, bx, by, dir, if hot == part { c.text } else { mix(c.text, c.dim, 0.25) });
    }

    // ---- play / pause ----
    let ink = draw::on(c.accent);
    let (pcx, pcy) = ((g.play_btn.left + g.play_btn.right) as f32 / 2.0, (g.play_btn.top + g.play_btn.bottom) as f32 / 2.0);
    let play_back = mix(c.accent, ink, if pressed == Some(Part::Play) { 0.24 } else if hot == Part::Play { 0.13 } else { 0.0 });
    if sq {
        draw::fill(dc, &g.play_btn, play_back);
        draw::fill(dc, &inset(g.play_btn, 1, 1), play_back);
    } else {
        g::circle(dc, pcx, pcy, (g.play_btn.right - g.play_btn.left) as f32, play_back);
    }
    play_pause_icon(dc, pcx, pcy, PLAYING.get(), ink);

    // ---- volume ----
    let vol = volume();
    let hot_vol = hot == Part::Volume || drag == Some(Part::Volume);
    speaker_icon(dc, g.vol_icon, if hot_vol { c.text } else { c.dim }, vol);
    let vmid = (g.vol.top + g.vol.bottom) / 2;
    let vtrack = r(g.vol.left, vmid - line_h / 2, g.vol.right, vmid + line_h / 2);
    g::round_fill(dc, vtrack, track_col, line_h);
    let vx = g.vol.left as f32 + (g.vol.right - g.vol.left) as f32 * vol;
    if vx > g.vol.left as f32 + 2.0 {
        g::round_fill(dc, r(vtrack.left, vtrack.top, vx.round() as i32, vtrack.bottom), c.accent, line_h);
    }
    let vkd = if hot_vol { px(13) } else { px(10) } as f32;
    let vy = vmid as f32;
    if sq {
        let (xi, h) = (vx.round() as i32, (vkd / 2.0).round() as i32);
        draw::fill(dc, &r(xi - h - 1, vmid - h - 1, xi + h + 1, vmid + h + 1), c.text);
        draw::fill(dc, &r(xi - h, vmid - h, xi + h, vmid + h), c.accent);
    } else {
        g::circle(dc, vx, vy, vkd + 4.0, c.bg);
        g::circle(dc, vx, vy, vkd, if hot_vol { mix(c.accent, c.text, 0.15) } else { c.accent });
    }
}

unsafe extern "system" fn screen_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            draw::paint(h, paint_screen);
            0
        }
        WM_LBUTTONDOWN => {
            unsafe { SetFocus(GetParent(h)) };
            0
        }
        WM_LBUTTONDBLCLK => {
            let parent = unsafe { GetParent(h) };
            unsafe { PostMessageW(parent, WM_COMMAND, 21, 0) };
            0
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let screen = unsafe {
                let inst = GetModuleHandleW(std::ptr::null());
                let cls = w("wintools-player-screen");
                let wc = WNDCLASSW {
                    style: CS_DBLCLKS,
                    lpfnWndProc: Some(screen_proc),
                    hInstance: inst,
                    hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                    lpszClassName: cls.as_ptr(),
                    ..std::mem::zeroed()
                };
                RegisterClassW(&wc);
                CreateWindowExW(0, cls.as_ptr(), w("").as_ptr(), WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS, 0, 0, 0, 0, h, std::ptr::null_mut(), inst, std::ptr::null())
            };
            SCREEN_HWND.set(screen as isize);
            make_menus();
            unsafe {
                DragAcceptFiles(h, 1);
                SetTimer(h, 1, 250, None);
            }
        }
        WM_GETMINMAXINFO if FULL.get().is_none() => {
            let mm = unsafe { &mut *(lp as *mut MINMAXINFO) };
            mm.ptMinTrackSize = POINT { x: px(700), y: px(420) };
        }
        WM_SIZE if SCREEN_HWND.get() != 0 => {
            layout(h);
        }
        WM_PAINT => {
            draw::paint(h, paint_main);
        }
        WM_ERASEBKGND => {}
        WM_TIMER => {
            tick(h);
        }
        WM_MOUSEMOVE => {
            let (x, y) = draw::point(lp);
            let g = geom();
            let part = hit(&g, x, y);
            let drag = UI.with_borrow(|u| u.drag);
            match drag {
                Some(Part::Seek) => PROG.set(frac(&g.seek, x)),
                Some(Part::Volume) => set_vol(frac(&g.vol, x)),
                _ => {}
            }
            let tracking = UI.with_borrow(|u| u.tracking);
            if !tracking {
                draw::track_leave(h);
            }
            let mut changed = false;
            UI.with_borrow_mut(|u| {
                u.tracking = true;
                if u.hot != part {
                    u.hot = part;
                    changed = true;
                }
            });
            if changed || drag.is_some() {
                redraw(h);
            }
        }
        WM_MOUSELEAVE => {
            UI.with_borrow_mut(|u| {
                u.tracking = false;
                if u.drag.is_none() {
                    u.hot = Part::None;
                }
            });
            redraw(h);
        }
        WM_LBUTTONDOWN => {
            let (x, y) = draw::point(lp);
            let g = geom();
            let part = hit(&g, x, y);
            unsafe { SetFocus(h) };
            match part {
                Part::Seek => {
                    UI.with_borrow_mut(|u| {
                        u.drag = Some(Part::Seek);
                        u.pressed = None;
                    });
                    PROG.set(frac(&g.seek, x));
                    unsafe { SetCapture(h) };
                }
                Part::Volume => {
                    UI.with_borrow_mut(|u| {
                        u.drag = Some(Part::Volume);
                        u.pressed = None;
                    });
                    set_vol(frac(&g.vol, x));
                    unsafe { SetCapture(h) };
                }
                Part::None => UI.with_borrow_mut(|u| u.pressed = None),
                p => UI.with_borrow_mut(|u| u.pressed = Some(p)),
            }
            redraw(h);
        }
        WM_LBUTTONUP => {
            let (x, y) = draw::point(lp);
            let g = geom();
            let drag = UI.with_borrow(|u| u.drag);
            match drag {
                Some(Part::Seek) => {
                    UI.with_borrow_mut(|u| u.drag = None);
                    unsafe { ReleaseCapture() };
                    seek_to(frac(&g.seek, x));
                }
                Some(Part::Volume) => {
                    set_vol(frac(&g.vol, x));
                    UI.with_borrow_mut(|u| u.drag = None);
                    unsafe { ReleaseCapture() };
                }
                _ => {
                    let pressed = UI.with_borrow_mut(|u| u.pressed.take());
                    if let Some(p) = pressed {
                        if p != Part::None && p == hit(&g, x, y) {
                            activate(h, p);
                        }
                    }
                }
            }
            redraw(h);
        }
        WM_CAPTURECHANGED => {
            UI.with_borrow_mut(|u| {
                u.drag = None;
                u.pressed = None;
            });
            redraw(h);
        }
        WM_MOUSEWHEEL => {
            let g = geom();
            let (sx, sy) = draw::point(lp);
            let mut pt = POINT { x: sx, y: sy };
            unsafe { ScreenToClient(h, &mut pt) };
            if g.list_shown && draw::inside(&g.playlist, (pt.x, pt.y)) {
                let delta = (wp >> 16) as i16 as i32;
                let by = if delta > 0 { -3 } else { 3 };
                let count = LIST.with_borrow(Vec::len);
                let max = count.saturating_sub(g.visible) as i32;
                UI.with_borrow_mut(|u| u.scroll = (u.scroll as i32 + by).clamp(0, max) as usize);
                redraw(h);
                return 0;
            }
            return unsafe { DefWindowProcW(h, msg, wp, lp) };
        }
        WM_SETCURSOR if wp as HWND == h && (lp & 0xffff) == HTCLIENT as isize => {
            let mut pt = POINT { x: 0, y: 0 };
            unsafe { GetCursorPos(&mut pt); ScreenToClient(h, &mut pt) };
            let g = geom();
            if hit(&g, pt.x, pt.y) != Part::None {
                draw::hand();
                return 1;
            }
            return unsafe { DefWindowProcW(h, msg, wp, lp) };
        }
        WM_COMMAND => {
            match wp & 0xffff {
            3 => {
                if let Some(p) = open_file(h, FILTER) {
                    open_all(h, vec![p]);
                }
            }
            4 => step(h, -1),
            5 => toggle(h),
            6 => step(h, 1),
            20 => save_list(h),
            21 => fullscreen(h, FULL.get().is_none()),
            22 => {
                LIST_SHOWN.set(!LIST_SHOWN.get());
                layout(h);
            }
            23 => {
                if let Some(p) = open_file(h, "*.srt|*.srt|") {
                    load_subs(h, &p);
                    if SUBS.with_borrow(Vec::is_empty) {
                        info(h, t!("В файле нет субтитров", "No subtitles in that file", tw: "該檔案中沒有字幕"));
                    }
                }
            }
            24 => {
                SUBS.set(vec![]);
                SUB_LINE.with_borrow_mut(|s| s.clear());
                layout(h);
            }
            25 => fullscreen(h, false),
            id @ 30..=35 => set_rate(RATES[id - 30]),
            _ => {}
            }
        }
        WM_DROPFILES => {
            let drop = wp as HDROP;
            let mut b = vec![0u16; 32768];
            let count = unsafe { DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0) };
            let files = (0..count)
                .filter_map(|i| (unsafe { DragQueryFileW(drop, i, b.as_mut_ptr(), b.len() as u32) } > 0).then(|| from_w(&b).into()))
                .collect();
            unsafe { DragFinish(drop) };
            open_all(h, files);
        }
        WM_DESTROY => {
            unsafe {
                KillTimer(h, 1);
                MENUS.with_borrow_mut(|v| for m in v.drain(..) {
                    DestroyMenu(m as HMENU);
                });
                TITLES.with_borrow_mut(Vec::clear);
                if let Some(p) = PLAYER.take() {
                    let _ = p.Shutdown();
                }
                PostQuitMessage(0)
            }
        }
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    0
}

pub fn run(path: Option<PathBuf>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    g::start();
    let h = window("wintools-player", t!("Плеер", "Player", tw: "媒體播放器"), 900, 580, proc, MAIN, 0);
    if let Some(p) = path {
        open_all(h, vec![p]);
    }
    crate::gui::run(h, &[(false, VK_SPACE, 5), (true, b'O' as u16, 3), (false, VK_PRIOR, 4), (false, VK_NEXT, 6), (false, VK_F11, 21), (false, b'F' as u16, 21), (false, VK_ESCAPE, 25), (false, b'L' as u16, 22)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_subrip() {
        let cues = srt("1\r\n00:00:01,500 --> 00:00:02,000\r\n<i>Привет</i>\r\n{\\an8}мир\r\n\r\nbroken\r\n\r\n2\r\n01:00:00.000 --> 01:00:01.000 X1:10\r\nb");
        assert_eq!(cues, [(15 * TICKS / 10, 2 * TICKS, "Привет\r\nмир".to_string()), (3600 * TICKS, 3601 * TICKS, "b".to_string())]);
        assert!(srt("9999999999999999999:00:00,000 --> 1,0").is_empty());
    }

    #[test]
    fn playlist_wraps_and_skips_other_files() {
        let f = |n: &str| PathBuf::from(n);
        let all = vec![f("b.MP3"), f("a.mp4"), f("c.txt")];
        assert_eq!(neighbour(&all, &f("b.MP3"), 1), Some(f("a.mp4")));
        assert_eq!(neighbour(&all, &f("a.mp4"), -1), Some(f("b.MP3")));
        assert_eq!(neighbour(&all, &f("z"), 1), None);
        assert_eq!(m3u("#EXTM3U\r\na.mp3\r\nhttp://x/y\r\n", &f("d")), [f("d").join("a.mp3")]);
        assert_eq!(clock(3723 * TICKS), "1:02:03");
    }
}
