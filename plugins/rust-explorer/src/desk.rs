//! The desktop's own logic: icons stay where the user puts them (positions saved per name), dropping one onto a folder
//! icon moves it into the folder, and a host window for Wallpaper Engine (it draws behind the icons).
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;
use std::{cell::Cell, collections::{HashMap, HashSet}};
use windows_sys::Win32::Graphics::Gdi::{FillRect, HDC, ScreenToClient};

pub const SPAWN_WORKERW: u32 = 0x052C; // what wallpaper apps send to "Progman" to get a window behind the icons

thread_local! {
    static DRAG_FROM: Cell<Option<(i32, i32)>> = const { Cell::new(None) }; // our own icon drag: where it started (list coords)
    static DROP_AT: Cell<Option<(i32, i32)>> = const { Cell::new(None) }; // ...and where it was dropped (screen coords)
    static WORKERW: Cell<isize> = const { Cell::new(0) };
}

/// The live-wallpaper window follows the desktop's size (monitors added, removed or resized).
pub unsafe fn size_workerw(cw: i32, ch: i32) {
    let ww = WORKERW.get() as HWND;
    if !ww.is_null() && IsWindow(ww) != 0 {
        MoveWindow(ww, 0, 0, cw, ch, 1);
    }
}

pub fn pos_file() -> PathBuf {
    PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join(r"rust-explorer\desktop-icons.txt")
}

/// Saved icon positions: name -> (x, y), from the top left of the primary monitor's icon area.
fn saved() -> HashMap<String, (i32, i32)> {
    fs::read_to_string(pos_file()).unwrap_or_default().lines().filter_map(|l| {
        let mut p = l.splitn(3, '\t');
        Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.to_string()))
    }).map(|(x, y, n): (i32, i32, String)| (n, (x, y))).collect()
}

fn names() -> Vec<String> { ST.with_borrow(|st| st.rows.iter().map(|r| r.name.clone()).collect()) }

/// Where the primary monitor's icon area starts in list pixels. Positions are relative to it, so a monitor plugged in on
/// the left or a bar on top does not shift the saved icons.
fn origin() -> (i32, i32) {
    let (vx, vy, ..) = virt();
    (-vx + desk_sides().0, -vy + desk_top())
}

/// How far right of its cell an icon-view item's position lies: the list view puts the item's icon, not its cell, where
/// it is told, and centres the cell on the icon. Without this the cells of the primary's first column start left of
/// the monitor, and the tile and the label are drawn on the monitor next to it.
pub(super) fn cell_inset(cell_w: i32, icon_w: i32) -> i32 { ((cell_w - icon_w) / 2).max(0) }

fn inset(list: HWND) -> i32 {
    let cell_w = (put(list, LVM_GETITEMSPACING, 0, 0) as u32 & 0xFFFF) as i32;
    let il = put(list, LVM_GETIMAGELIST, LVSIL_NORMAL as usize, 0);
    let (mut iw, mut ih) = (0, 0);
    // no image list yet: the list view sizes its icons like the system does
    if il == 0 || unsafe { ImageList_GetIconSize(il as _, &mut iw, &mut ih) } == 0 { iw = unsafe { GetSystemMetrics(SM_CXICON) }; }
    cell_inset(cell_w, iw)
}

/// The cell an item is on, relative to the primary monitor's icon area.
fn pos(list: HWND, i: usize) -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    put(list, LVM_GETITEMPOSITION, i, &mut p as *mut _ as isize);
    let o = origin();
    (p.x - o.0 - inset(list), p.y - o.1)
}

fn set_pos(list: HWND, i: usize, (x, y): (i32, i32)) {
    let o = origin();
    let p = POINT { x: x + o.0 + inset(list), y: y + o.1 };
    put(list, LVM_SETITEMPOSITION32, i, &p as *const _ as isize);
}

pub fn snapshot(list: HWND) -> (String, Vec<String>) {
    let names = names();
    if names.is_empty() || put(list, LVM_GETITEMCOUNT, 0, 0) as usize != names.len() { return (String::new(), Vec::new()); }
    let lines: String = names.iter().enumerate().map(|(i, n)| { let (x, y) = pos(list, i); format!("{x}\t{y}\t{n}\n") }).collect();
    (lines, names)
}

pub fn save(list: HWND) {
    let (text, _) = snapshot(list);
    if !text.is_empty() { layouts::persist(list, &text); }
}

// Like relayout, do not pin a temporary fit while a monitor is unavailable.
pub fn temporary_fit(list: HWND, names: &[String]) -> bool {
    let (g, old) = (Grid::of(list), saved());
    let mut taken = HashSet::new();
    names.iter().filter_map(|n| old.get(n)).any(|&p| g.cell(p).is_none_or(|c| !taken.insert(c)))
}

/// The work area of the monitor at `m`; both in desktop window coordinates, (vx, vy) = the virtual screen's corner.
fn work_area(m: RECT, (vx, vy): (i32, i32)) -> RECT {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect};
    let screen = RECT { left: m.left + vx, top: m.top + vy, right: m.right + vx, bottom: m.bottom + vy };
    let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if unsafe { GetMonitorInfoW(MonitorFromRect(&screen, MONITOR_DEFAULTTONEAREST), &mut mi) } == 0 { return m; }
    let r = mi.rcWork;
    RECT { left: r.left - vx, top: r.top - vy, right: r.right - vx, bottom: r.bottom - vy }
}

/// The icon grid: cell size, and the cells that lie wholly on a monitor, in the order new icons take them.
struct Grid { cx: i32, cy: i32, cells: Vec<(i32, i32)> }

impl Grid {
    fn of(list: HWND) -> Grid {
        let s = put(list, LVM_GETITEMSPACING, 0, 0) as u32;
        let (cx, cy) = (((s & 0xFFFF) as i32).max(1), ((s >> 16) as i32).max(1));
        let (vx, vy, ..) = virt();
        let o = origin();
        let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        // the primary monitor first, without the bar's strips; of the others their work area (topbar has a bar there too)
        let (l, r) = desk_sides();
        let mut areas = vec![(0, 0, sw - l - r, sh - desk_top() - desk_bottom())];
        areas.extend(super::wall::monitors(vx, vy).iter().filter(|m| (m.left, m.top) != (-vx, -vy)).map(|m| {
            let w = work_area(*m, (vx, vy));
            (w.left - o.0, w.top - o.1, w.right - o.0, w.bottom - o.1)
        }));
        Grid::new(cx, cy, &areas)
    }
    /// `areas`: (left, top, right, bottom), the primary one first.
    fn new(cx: i32, cy: i32, areas: &[(i32, i32, i32, i32)]) -> Grid {
        let mut cells = vec![];
        for &(l, t, r, b) in areas {
            for c in (l + cx - 1).div_euclid(cx)..r.div_euclid(cx) {
                cells.extend(((t + cy - 1).div_euclid(cy)..b.div_euclid(cy)).map(|row| (c, row)));
            }
        }
        Grid { cx, cy, cells }
    }
    fn nearest(&self, (x, y): (i32, i32)) -> (i32, i32) { ((x + self.cx / 2).div_euclid(self.cx), (y + self.cy / 2).div_euclid(self.cy)) }
    /// Nearest cell to a position; None if it is on no monitor (one was unplugged or got smaller).
    fn cell(&self, p: (i32, i32)) -> Option<(i32, i32)> {
        Some(self.nearest(p)).filter(|c| self.cells.contains(c))
    }
    fn at(&self, (c, r): (i32, i32)) -> (i32, i32) { (c * self.cx, r * self.cy) }
    /// Free cell nearest to `want`; with no wish the first free one going down the columns, like Windows.
    fn free(&self, taken: &HashSet<(i32, i32)>, want: Option<(i32, i32)>) -> (i32, i32) {
        let mut all = self.cells.iter().copied().filter(|c| !taken.contains(c));
        match want {
            Some((wc, wr)) => all.min_by_key(|&(c, r)| (c - wc).pow(2) + (r - wr).pow(2)),
            None => all.next(),
        }
        .unwrap_or((0, 0))
    }
}

/// Fills the (non-virtual) desktop list with `n` rows and puts every icon on its saved cell, new ones on free cells.
pub fn fill(list: HWND, n: usize) {
    layouts::on_first_fill(list);
    for i in 0..n {
        let mut it: LVITEMW = unsafe { std::mem::zeroed() };
        it.mask = LVIF_TEXT | LVIF_IMAGE;
        it.iItem = i as i32;
        it.pszText = usize::MAX as *mut u16; // LPSTR_TEXTCALLBACKW: text and icon come from LVN_GETDISPINFO
        it.iImage = -1; // I_IMAGECALLBACK
        put(list, LVM_INSERTITEMW, 0, &it as *const _ as isize);
    }
    relayout(list);
    unsafe { desk_alpha::request_render(list) };
}

pub fn relayout(list: HWND) {
    let names = names();
    // not filled yet: saving now would wipe the saved positions
    if names.is_empty() || put(list, LVM_GETITEMCOUNT, 0, 0) as usize != names.len() { return; }
    let (g, old) = (Grid::of(list), saved());
    let mut taken = HashSet::new();
    let mut later = vec![];
    for (i, name) in names.iter().enumerate() {
        match old.get(name).and_then(|&p| g.cell(p)).filter(|c| !taken.contains(c)) {
            Some(c) => { taken.insert(c); set_pos(list, i, g.at(c)); }
            None => later.push(i),
        }
    }
    // a screen not settled yet (boot) must not overwrite the saved layout (#288)
    let only_new = !later.is_empty() && later.iter().all(|&i| !old.contains_key(&names[i]));
    for i in later {
        let c = g.free(&taken, None);
        taken.insert(c);
        set_pos(list, i, g.at(c));
    }
    if only_new { save(list); }
    unsafe { desk_alpha::request_render(list) };
}

// ---------- moving icons ----------

/// Our own drag of desktop icons starts (`from` in list coordinates).
pub fn drag_start(from: (i32, i32)) { DRAG_FROM.set(Some(from)); DROP_AT.set(None); }
/// Moves icons that OLE cannot drag: waits for the button, then places them.
pub fn drag_icon(h: HWND, list: HWND) {
    let first = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
    let sys_idx = usize::try_from(first).map_or(-1, row_icon);
    unsafe {
        SetCapture(h as _);
        let mut m: MSG = std::mem::zeroed();
        let mut dropped = false;
        while std::ptr::eq(GetCapture(), h) && GetMessageW(&mut m, 0 as _, 0, 0) > 0 {
            if m.message == WM_LBUTTONUP { dropped = true; break; }
            // Esc or a right click calls the drag off, as in OLE's own drags
            if m.message == WM_RBUTTONDOWN || (m.message == WM_KEYDOWN && m.wParam == 0x1B) { break; }
            if m.message == WM_MOUSEMOVE && sys_idx >= 0 {
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt); ScreenToClient(list, &mut pt);
                desk_alpha::set_drag_ghost(list, Some((sys_idx, pt.x, pt.y)));
            }
            DispatchMessageW(&m);
        }
        ReleaseCapture();
        desk_alpha::set_drag_ghost(list, None);
        if !dropped { DRAG_FROM.set(None); }
    }
    drag_end(h, list);
}
/// Call right after an OLE drag: with no drop on us, a button still held (or Esc) means it was cancelled, and the
/// icons must stay: not moved, and not recycled.
pub fn forget_if_cancelled() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
    // the physical buttons: VK_LBUTTON / VK_RBUTTON, swapped or not
    if DROP_AT.get().is_none() && (down(0x01) || down(0x02) || down(0x1B)) { DRAG_FROM.set(None); }
}
pub fn dragging() -> bool { DRAG_FROM.get().is_some() }
/// Called by the drop target: the drag ended on the desktop itself at screen point `at`.
pub fn dropped_here(at: (i32, i32)) { DROP_AT.set(Some(at)); }

/// After the drag: on a folder icon (not one of the dragged) the selection moves into that folder; anywhere else the
/// icons move by the drag distance, snapped to the grid, each to the nearest free cell. true = handled here.
pub fn drag_end(h: HWND, list: HWND) -> bool {
    let Some(from) = DRAG_FROM.take() else { return false };
    // normally our drop target recorded where it ended; over a live wallpaper OLE never reaches it (the wallpaper window of
    // another process is under the pointer), so then: the pointer is over our desktop window = the drop was on the desktop
    let at = DROP_AT.take().or_else(|| unsafe {
        let mut c = POINT { x: 0, y: 0 };
        GetCursorPos(&mut c);
        (GetAncestor(WindowFromPoint(c), GA_ROOT) == h).then_some((c.x, c.y))
    });
    let Some(at) = at else { return false };
    let mut pt = POINT { x: at.0, y: at.1 };
    unsafe { ScreenToClient(list, &mut pt) };
    let (_, dir, paths) = selected();
    let mut sel = vec![];
    let mut i = -1isize;
    loop {
        i = put(list, LVM_GETNEXTITEM, i as usize, LVNI_SELECTED as isize);
        if i < 0 { break; }
        sel.push(i as usize);
    }
    // onto a folder icon or a file icon
    let mut ht: LVHITTESTINFO = unsafe { std::mem::zeroed() };
    ht.pt = pt;
    let tgt = put(list, LVM_HITTEST, 0, &mut ht as *mut _ as isize);
    if winrust_common::shortcuts::current_mods() & winrust_common::shortcuts::MOD_ALT != 0 && !paths.is_empty() {
        // Alt+drag: a shortcut in the folder icon under the pointer, or in the desktop folder itself (#1017)
        let to = if tgt >= 0 && !sel.contains(&(tgt as usize)) {
            ST.with_borrow(|st| st.rows.get(tgt as usize).filter(|r| r.dir).map(|r| st.dir.join(&r.name)))
        } else {
            (tgt < 0).then(|| ST.with_borrow(|st| st.dir.clone()))
        };
        if let Some(to) = to.filter(|d| d.is_dir()) {
            let mut made = false;
            for p in &paths {
                match sh::create_shortcut(p, &to) {
                    Ok(_) => made = true,
                    Err(e) => warn(h, &e),
                }
            }
            if made {
                unsafe { PostMessageW(h, WM_APP, 0, 0) };
                return true;
            }
        }
    }
    if tgt >= 0 && !sel.contains(&(tgt as usize)) {
        let target = ST.with_borrow(|st| st.rows.get(tgt as usize).filter(|r| !r.hdr && (r.dir || r.name == BIN || sh::takes_files(std::path::Path::new(&r.name)))).map(|r| (st.dir.join(&r.name), r.dir)));
        if let Some((t, is_dir)) = target.filter(|_| !paths.is_empty()) {
            let _ = dir;
            use winrust_common::shortcuts::{current_mods, MOD_CONTROL};
            if is_bin(&t) { delete_in_background(h, &paths); } // onto the Recycle Bin icon: into the bin
            else if is_dir && current_mods() & MOD_CONTROL != 0 { shell_paste(h, false, &paths, &t); } // Ctrl: a copy
            else if is_dir { move_to(h, &paths, &t); }
            else {
                sh::open_with_files(windows::Win32::Foundation::HWND(h), &t, &paths); // onto a file: run it with the dropped files
                return true;
            }
            unsafe { PostMessageW(h, WM_APP, 0, 0) }; // reload: the moved icons are gone from here
            return true;
        }
    }
    let g = Grid::of(list);
    let n = put(list, LVM_GETITEMCOUNT, 0, 0).max(0) as usize;
    let mut taken: HashSet<(i32, i32)> = (0..n).filter(|i| !sel.contains(i)).filter_map(|i| g.cell(pos(list, i))).collect();
    let (dx, dy) = (pt.x - from.0, pt.y - from.1);
    for &i in &sel {
        let (x, y) = pos(list, i);
        // taken, or off every monitor: the nearest free cell
        let c = g.cell((x + dx, y + dy)).filter(|c| !taken.contains(c)).unwrap_or_else(|| g.free(&taken, Some(g.nearest((x + dx, y + dy)))));
        taken.insert(c);
        set_pos(list, i, g.at(c));
    }
    save(list);
    unsafe { desk_alpha::request_render(list) };
    true
}

// ---------- Wallpaper Engine (and other live wallpapers) ----------
//
// They look for the "Progman" window (our desktop's class), send it 0x052C and place their window into the
// "WorkerW" child behind the icons. While WorkerW holds a live wallpaper the icon list switches to a 32-bit
// premultiplied ARGB layered surface (UpdateLayeredWindowIndirect) so icons, shadowed labels, and marquee
// selection composite cleanly without color-key halos or click-through breakage.

pub unsafe fn spawn_workerw(h: HWND) {
    if WORKERW.get() != 0 && IsWindow(WORKERW.get() as HWND) != 0 { SetTimer(h, 9, 150, None); return; }
    let mut r: RECT = std::mem::zeroed();
    GetClientRect(h, &mut r);
    let ww = CreateWindowExW(0, w("WorkerW").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE, 0, 0, r.right, r.bottom, h, 0 as _, GetModuleHandleW(ptr::null()), ptr::null());
    SetWindowPos(ww, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); // under the icon list
    WORKERW.set(ww as isize);
    SetTimer(h, 9, 150, None);
}

/// A web wallpaper can consume right clicks when hiding the desktop list exposes WorkerW.
/// Use our otherwise empty DefView as a nearly transparent hit surface, like the live icon list.
/// Only cover wallpaper monitors, leaving smaller interactive widgets and uncovered screens alone.
unsafe fn wallpaper_input(h: HWND, list: HWND, screens: &[RECT], widgets: &[RECT]) {
    use windows_sys::Win32::Graphics::Gdi::{DeleteObject, SetWindowRgn};
    let view = FindWindowExW(h, ptr::null_mut(), w("SHELLDLL_DefView").as_ptr(), ptr::null());
    if view.is_null() { return; }
    if screens.is_empty() || GetWindowLongW(list, GWL_STYLE) as u32 & WS_VISIBLE != 0 {
        if IsWindowVisible(view) != 0 { ShowWindow(view, SW_HIDE); }
        return;
    }
    let region = wallpaper_region(screens, widgets);
    if region.is_null() { return; }
    let mut rc = RECT::default();
    GetClientRect(h, &mut rc);
    if SetWindowRgn(view, region, 0) == 0 { DeleteObject(region); return; }
    if SetLayeredWindowAttributes(view, 0, 1, LWA_ALPHA) != 0 {
        SetWindowPos(view, HWND_TOP, 0, 0, rc.right, rc.bottom, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

unsafe fn wallpaper_region(screens: &[RECT], widgets: &[RECT]) -> windows_sys::Win32::Graphics::Gdi::HRGN {
    use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, CreateRectRgnIndirect, DeleteObject, RGN_DIFF, RGN_OR};
    let region = CreateRectRgn(0, 0, 0, 0);
    if region.is_null() { return ptr::null_mut(); }
    for (rects, op) in [(screens, RGN_OR), (widgets, RGN_DIFF)] {
        for r in rects {
            let part = CreateRectRgnIndirect(r);
            if part.is_null() { DeleteObject(region); return ptr::null_mut(); }
            let ok = CombineRgn(region, region, part, op);
            DeleteObject(part);
            if ok == 0 { DeleteObject(region); return ptr::null_mut(); }
        }
    }
    region
}

unsafe fn web_wallpaper(child: HWND) -> bool {
    // Wallpaper Engine's native DX11 scene already forwards context menus. Its Chromium child consumes them.
    let mut class = [0u16; 64];
    let len = GetClassNameW(child, class.as_mut_ptr(), class.len() as i32) as usize;
    class[..len].iter().copied().eq("WPEDesktopCEFWindow".encode_utf16())
}

/// Checks for visible children inside WorkerW and updates live-alpha mode + non-fullscreen widget cutouts.
pub unsafe fn check_live(h: HWND, list: HWND) {
    let ww = WORKERW.get() as HWND;
    let (mut live, mut cutouts, mut screens) = (false, vec![], vec![]);
    if !ww.is_null() && IsWindow(ww) != 0 {
        let (vx, vy, ..) = virt();
        let mons = super::wall::monitors(vx, vy);
        let mut child = GetWindow(ww, GW_CHILD);
        while !child.is_null() {
            if IsWindowVisible(child) != 0 {
                live = true;
                let mut wr: RECT = std::mem::zeroed();
                if GetWindowRect(child, &mut wr) != 0 && wr.right > wr.left && wr.bottom > wr.top {
                    let (mut tl, mut br) = (POINT { x: wr.left, y: wr.top }, POINT { x: wr.right, y: wr.bottom });
                    ScreenToClient(h, &mut tl); ScreenToClient(h, &mut br);
                    let cr = RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y };
                    if !mons.iter().any(|&m| desk_alpha::covers_monitor(cr, m)) { cutouts.push(cr); }
                    else if web_wallpaper(child) { screens.push(cr); }
                }
            }
            child = GetWindow(child, GW_HWNDNEXT);
        }
    }
    wallpaper_input(h, list, &screens, &cutouts);
    desk_alpha::set_live(h, list, live, cutouts);
}

/// The desktop's static picture background. false = none to paint.
pub unsafe fn erase(dc: HDC, _h: HWND) -> bool {
    let (bmp, cw, ch) = WALL.get();
    if bmp != 0 { wall::paint(dc, bmp, cw, ch); true } else { false }
}

/// Route context-menu keys on the desktop's native list without intercepting the rename editor.
pub unsafe fn context_key(msg: &MSG) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_APPS, VK_F10, VK_SHIFT};
    let down = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN);
    if !down && !matches!(msg.message, WM_KEYUP | WM_SYSKEYUP) { return false; }
    let vk = msg.wParam as u16;
    if vk != VK_APPS && !(vk == VK_F10 && GetKeyState(VK_SHIFT as i32) < 0) { return false; }

    let list = ST.with_borrow(|st| st.list);
    let desktop = GetParent(list);
    if msg.hwnd != list && msg.hwnd != desktop { return false; }
    if down && msg.lParam & (1 << 30) == 0 {
        SendMessageW(desktop, WM_CONTEXTMENU, msg.hwnd as usize, -1);
    }
    true
}

/// The desktop's own context menu. An empty click is not an item click even if a previous selection remains.
pub unsafe fn context_menu(h: HWND, list: HWND, lp: LPARAM) {
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    let (row, at) = if lp == -1 {
        let mut row = -1;
        if IsWindowVisible(list) != 0 {
            row = put(list, LVM_GETNEXTITEM, usize::MAX, (LVNI_FOCUSED | LVNI_SELECTED) as isize);
            if row < 0 { row = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize); }
        }
        let mut rc = RECT { left: LVIR_LABEL as i32, ..Default::default() };
        let mut at = POINT { x: ui::sc(12), y: desk_top() };
        if row >= 0 && put(list, LVM_GETITEMRECT, row as usize, &mut rc as *mut _ as isize) != 0 {
            at = POINT { x: rc.left, y: rc.bottom };
            ClientToScreen(list, &mut at);
        } else {
            ClientToScreen(h, &mut at);
        }
        (row, at)
    } else {
        let at = POINT { x: lp as i16 as i32, y: (lp >> 16) as i16 as i32 };
        let mut hit = LVHITTESTINFO { pt: at, ..Default::default() };
        ScreenToClient(list, &mut hit.pt);
        let row = if IsWindowVisible(list) != 0 {
            let index = put(list, LVM_HITTEST, 0, &mut hit as *mut _ as isize);
            if hit.flags & (LVHT_ONITEMICON | LVHT_ONITEMLABEL | LVHT_ONITEMSTATEICON) != 0 { index } else { -1 }
        } else { -1 };
        (row, at)
    };
    if row < 0 {
        bg_menu(h, Some(at));
    } else if ST.with_borrow(|st| st.rows.get(row as usize).is_some_and(|r| r.name == BIN)) {
        if let Ok(sh::MenuChoice::Custom(MENU_PROPERTIES)) = sh::show(h, &[BIN.into()], &[], Some(at), false) { properties(&BIN.into()); }
    } else {
        if put(list, LVM_GETITEMSTATE, row as usize, LVIS_SELECTED as isize) == 0 {
            let mut item = LVITEMW { stateMask: LVIS_SELECTED | LVIS_FOCUSED, ..Default::default() };
            put(list, LVM_SETITEMSTATE, usize::MAX, &item as *const _ as isize);
            item.state = LVIS_SELECTED | LVIS_FOCUSED;
            put(list, LVM_SETITEMSTATE, row as usize, &item as *const _ as isize);
        }
        let (_, dir, paths) = selected();
        if !paths.is_empty() { item_menu(h, &dir, &paths, Some(at)); }
    }
}

/// WorkerW without a wallpaper in it shows the picture wallpaper, like the desktop behind it.
pub unsafe extern "system" fn workerw_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // the arrow over the desktop: neither this window nor a live wallpaper's window in it (Wallpaper Engine's) has a
    // cursor of its own, so the one left from the logon (the hourglass) stayed there for good
    if m == WM_SETCURSOR && (lp & 0xffff) as u32 == HTCLIENT {
        SetCursor(LoadCursorW(ptr::null_mut(), IDC_ARROW));
        return 1;
    }
    if m == WM_ERASEBKGND {
        let (bmp, cw, ch) = WALL.get();
        if bmp != 0 { wall::paint(wp as _, bmp, cw, ch); } else { let mut r: RECT = std::mem::zeroed(); GetClientRect(h, &mut r); FillRect(wp as _, &r, windows_sys::Win32::Graphics::Gdi::GetSysColorBrush(1) as _); }
        return 1;
    }
    DefWindowProcW(h, m, wp, lp)
}

#[cfg(test)]
mod tests {
    use super::Grid;
    use std::collections::HashSet;

    #[test]
    fn wallpaper_input_leaves_widgets_and_other_displays_alone() {
        use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::{DeleteObject, PtInRegion}};
        let screens = [RECT { left: 0, top: 0, right: 2560, bottom: 1440 }, RECT { left: 4480, top: 0, right: 6400, bottom: 1080 }];
        let widget = RECT { left: 50, top: 40, right: 400, bottom: 300 };
        unsafe {
            let r = super::wallpaper_region(&screens, &[widget]);
            assert!(!r.is_null());
            assert_ne!(PtInRegion(r, 2000, 800), 0);
            assert_ne!(PtInRegion(r, 5000, 800), 0);
            assert_eq!(PtInRegion(r, 3000, 800), 0);
            assert_eq!(PtInRegion(r, 100, 100), 0);
            assert_eq!(PtInRegion(r, 5000, 1200), 0);
            DeleteObject(r);
        }
    }

    #[test]
    fn grid_cells() {
        let g = Grid::new(100, 90, &[(0, 0, 500, 360)]);
        assert_eq!(g.cell((0, 0)), Some((0, 0)));
        assert_eq!(g.cell((149, 44)), Some((1, 0))); // rounds to the nearest cell
        assert_eq!(g.cell((900, 0)), None); // off the grid
        let mut taken: HashSet<_> = [(0, 0), (0, 1)].into();
        assert_eq!(g.free(&taken, None), (0, 2)); // down the first column first
        taken.insert((2, 2));
        assert_eq!(g.free(&taken, Some((2, 2))), (1, 2)); // nearest free to the wish (ties: lowest)
    }

    #[test]
    fn grid_spans_monitors() {
        // primary 200x180, one monitor left of it that does not start on a cell edge
        let g = Grid::new(100, 90, &[(0, 0, 200, 180), (-250, 0, -10, 90)]);
        assert_eq!(g.cell((-200, 0)), Some((-2, 0)));
        assert_eq!(g.cell((-300, 0)), None); // that cell would stick out of the left monitor
        assert_eq!(g.cell((200, 0)), None); // right of the primary there is nothing
        let mut taken = HashSet::new();
        for want in [(0, 0), (0, 1), (1, 0), (1, 1), (-2, 0)] {
            assert_eq!(g.free(&taken, None), want); // the primary fills first
            taken.insert(want);
        }
    }

    #[test]
    fn first_column_tiles_stay_on_the_primary() {
        // a monitor left of the primary: the primary's icon area starts at list x 1920, and nothing clips at that edge
        let left = 1920;
        for (icon, cell) in [(32, 76), (40, 76), (48, 78), (64, 92), (72, 117), (96, 156)] {
            // the list view puts the icon where it is told and centres the tile on it
            let cx = left + super::cell_inset(cell, icon) + icon / 2;
            let (tile, ..) = crate::desk_alpha::compute_tile_rect(cx, 100, icon, cell, 98, 20, 6, 5, 6, 10_000, 10_000);
            assert!(tile.left >= left, "{icon}px icon in a {cell}px cell: tile starts at {}, left of {left}", tile.left);
            assert!(tile.right <= left + cell, "{icon}px icon in a {cell}px cell: tile ends past its cell");
        }
    }
}
