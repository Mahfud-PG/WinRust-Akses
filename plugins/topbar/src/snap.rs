//! topbar: snapping, sticking and tiling windows.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

pub(super) static STICK: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0xFF); // 0 off, 1 on, 0xFF not read yet
thread_local! {
    pub(super) static DRAG_SIZE: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
}

/// Puts the open, not minimized windows side by side in the work area.
/// A window dropped with the pointer on the screen edge snaps (Windows 11 style): left / right edge = that half of the monitor's
/// work area, top edge = maximized. Only resizable windows; without Explorer nothing else does this. While the window is
/// dragged, snapview shows where it will land (the same rule, snapview::edge_target).
pub(super) unsafe extern "system" fn snap_proc(_: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK, ev: u32, w: HWND, id: i32, _: i32, _: u32, _: u32) {
    if id != 0 || w.is_null() {
        return;
    }
    drag_watch(ev == 0x000A);
    if ev == 0x000A {
        // the drag starts: its size, so that the end can tell a move (magnet) from a resize (left alone)
        let r = frame(w);
        DRAG_SIZE.set((r.right - r.left, r.bottom - r.top));
        snapview::start(w);
        return;
    }
    snapview::stop(); // the preview goes before the snap
    if IsWindowVisible(w) == 0 || IsZoomed(w) != 0 {
        return;
    }
    if stick() && !edge_snap(w) {
        let r = frame(w);
        if DRAG_SIZE.get() == (r.right - r.left, r.bottom - r.top) {
            magnet_window(w, r);
        }
        snap_group::refresh();
        return;
    }
    // resizable, pointer on an edge; physical pixels (topbar itself is only system aware)
    match snapview::edge_target(w) {
        Some((snapview::Edge::Max, _)) => _ = ShowWindow(w, SW_MAXIMIZE),
        Some((_, r)) => snapview::put(w, r),
        None => {}
    }
    snap_group::refresh();
}

pub(super) fn stick_file() -> PathBuf {
    appdata_file("topbar-stick.txt")
}

pub(crate) fn stick() -> bool {
    if STICK.load(Relaxed) == 0xFF {
        STICK.store(std::fs::read_to_string(stick_file()).is_ok_and(|s| s.trim() == "1") as u8, Relaxed);
    }
    STICK.load(Relaxed) == 1
}

pub(crate) fn set_stick(on: bool) {
    STICK.store(on as u8, Relaxed);
    let _ = std::fs::write(stick_file(), if on { "1" } else { "0" });
}

/// Would the edge snap above take this drop (the pointer on a screen edge)?
pub(super) unsafe fn edge_snap(w: HWND) -> bool {
    snapview::edge_target(w).is_some()
}

/// The window's visible frame (without the invisible resize borders Windows 10/11 add around it).
pub(super) unsafe fn frame(w: HWND) -> RECT {
    let mut r: RECT = zeroed();
    if DwmGetWindowAttribute(w, 9, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32) != 0 {
        GetWindowRect(w, &mut r); // DWMWA_EXTENDED_FRAME_BOUNDS failed
    }
    r
}

/// How far to move `r` so that its nearest edge within `d` px lands on one of the edges (0 when none is that close).
/// `xs`/`ys`: the vertical / horizontal lines it may stick to.
pub(super) fn magnet(r: RECT, xs: &[i32], ys: &[i32], d: i32) -> (i32, i32) {
    let best = |a: i32, b: i32, es: &[i32]| es.iter().flat_map(|&e| [e - a, e - b]).filter(|v| v.abs() <= d).min_by_key(|v| v.abs()).unwrap_or(0);
    (best(r.left, r.right, xs), best(r.top, r.bottom, ys))
}

pub(super) unsafe fn magnet_window(w: HWND, r: RECT) {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 {
        return;
    }
    let a = mi.rcWork;
    let (mut xs, mut ys) = (vec![a.left, a.right], vec![a.top, a.bottom]);
    // the other windows' edges: only those beside this one (overlapping along the other axis), so a far window does not pull
    let mut v: Vec<HWND> = Vec::new();
    EnumWindows(Some(collect), &mut v as *mut _ as LPARAM);
    for o in v.into_iter().filter(|&o| o != w && IsIconic(o) == 0 && IsZoomed(o) == 0) {
        let f = frame(o);
        if f.top < r.bottom && f.bottom > r.top {
            xs.extend([f.left, f.right]);
        }
        if f.left < r.right && f.right > r.left {
            ys.extend([f.top, f.bottom]);
        }
    }
    let (dx, dy) = magnet(r, &xs, &ys, sc(14));
    if (dx, dy) != (0, 0) {
        let mut wr: RECT = zeroed();
        GetWindowRect(w, &mut wr);
        SetWindowPos(w, null_mut(), wr.left + dx, wr.top + dy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Win+1..9: opens the n-th app button's pin, or brings its window up (a second press on the only window minimizes it,
/// with several windows each press moves on to the next one).
pub(super) unsafe fn win_num(n: usize) {
    let Some((wins, pin)) = BTNS.with_borrow(|b| b.get(n + 1).map(|b| (b.wins.clone(), b.pin))) else { return };
    if wins.is_empty() {
        if let Some(l) = pin.and_then(|p| PINS.with_borrow(|p2| p2.get(p).map(|x| x.lnk.clone()))) {
            open(&l);
        }
        return;
    }
    let i = wins.iter().position(|&w| w == GetForegroundWindow());
    let w = i.map_or(wins[0], |i| wins[(i + 1) % wins.len()]);
    if wins.len() == 1 && i.is_some() {
        note_minimize(w);
        ShowWindowAsync(w, SW_MINIMIZE);
    } else {
        bring(w);
    }
}

pub(super) unsafe fn tile_windows() {
    let wins: Vec<HWND> = BTNS.with_borrow(|b| b.iter().flat_map(|b| b.wins.iter().copied()).filter(|&w| IsIconic(w) == 0).collect());
    if wins.is_empty() {
        return;
    }
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(crate::barmon::hmon(), &mut mi);
    let wa = mi.rcWork;
    for &w in &wins {
        ShowWindow(w, SW_RESTORE); // a maximized window ignores tiling
    }
    TileWindows(null_mut(), MDITILE_VERTICAL, &wa, wins.len() as u32, wins.as_ptr());
}

/// The end of what was typed (the pill is narrow), with a caret.
pub(super) fn pill_text(q: &str) -> String {
    let skip = q.chars().count().saturating_sub(16);
    format!("{}|", q.chars().skip(skip).collect::<String>())
}

// ---------- Win+arrow keys, Win+M, Win+Shift+M, Win+Home without Explorer (Explorer's shell does these itself) ----------

thread_local! {
    static BEFORE_SNAP: RefCell<Vec<(HWND, RECT)>> = const { RefCell::new(Vec::new()) }; // a window's rectangle before Win+arrow snapped or maximized it
    static MINIMIZED_ALL: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) }; // what Win+M minimized, front first (Win+Shift+M)
    static MINIMIZED_OTHERS: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) }; // what Win+Home minimized (its second press)
}

fn arr(r: RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

/// The windows that have a button on the bars (the bar's own filter), front first; never the desktop.
unsafe fn app_windows() -> Vec<HWND> {
    let mut v: Vec<HWND> = Vec::new();
    EnumWindows(Some(collect), &mut v as *mut _ as LPARAM);
    v.retain(|&w| {
        let mut cls = [0u16; 32];
        let n = GetClassNameW(w, cls.as_mut_ptr(), cls.len() as i32) as usize;
        !matches!(String::from_utf16_lossy(&cls[..n]).as_str(), "Progman" | "WorkerW")
    });
    v
}

/// The work areas of all monitors and the one `w` is on.
unsafe fn work_areas_of(w: HWND) -> Option<([i32; 4], Vec<[i32; 4]>)> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> i32 {
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(m, &mut mi) != 0 {
            (*(lp as *mut Vec<[i32; 4]>)).push(arr(mi.rcWork));
        }
        1
    }
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 {
        return None;
    }
    let mut all: Vec<[i32; 4]> = Vec::new();
    EnumDisplayMonitors(null_mut(), null(), Some(each), &mut all as *mut _ as LPARAM);
    Some((arr(mi.rcWork), all))
}

/// Puts the visible frame of `w` at `target`. Twice: a move onto a monitor with another DPI makes the app resize itself
/// (WM_DPICHANGED) and changes its invisible border, the second pass corrects for both.
unsafe fn place_frame(w: HWND, target: [i32; 4]) {
    if IsZoomed(w) != 0 || IsIconic(w) != 0 {
        ShowWindow(w, SW_RESTORE);
    }
    for _ in 0..2 {
        let mut wr: RECT = zeroed();
        GetWindowRect(w, &mut wr);
        let [l, t, r, b] = crate::winkeys::with_border(target, arr(wr), arr(frame(w)));
        SetWindowPos(w, null_mut(), l, t, r - l, b - t, SWP_NOZORDER | SWP_NOACTIVATE);
        // let the app finish what the move started (its own resize for the new DPI) before the next pass measures it.
        SendMessageTimeoutW(w, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 200, null_mut());
    }
}

/// Keeps the rectangle a window had before the first Win+arrow snap or maximize, for the way back.
unsafe fn remember(w: HWND) {
    let mut r: RECT = zeroed();
    GetWindowRect(w, &mut r);
    BEFORE_SNAP.with_borrow_mut(|v| {
        v.retain(|&(x, _)| IsWindow(x) != 0 && x != w);
        v.push((w, r));
    });
}

/// Win+Left/Right/Up/Down (`key` 0..3), with Shift: Left/Right move the window to the next monitor.
/// Only the window in front, and only one that has a button on a bar.
pub(super) unsafe fn win_arrow(key: usize, shift: bool) {
    // real pixels of every monitor: the bar runs system-DPI-aware, and in that mode a window on a monitor with another scale
    // (the side monitor at 175 %) is read and placed in scaled coordinates: it came out the wrong size
    let ctx = windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(-4isize as _); // PER_MONITOR_AWARE_V2
    arrow(key, shift);
    windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(ctx);
    snap_group::refresh();
}

unsafe fn arrow(key: usize, shift: bool) {
    use crate::winkeys::{Arrow, State, Step, neighbour, slot_rect, state_of};
    let Some(key) = [Arrow::Left, Arrow::Right, Arrow::Up, Arrow::Down].get(key).copied() else { return };
    let w = GetForegroundWindow();
    if w.is_null() || IsIconic(w) != 0 || !app_windows().contains(&w) {
        return;
    }
    let Some((work, all)) = work_areas_of(w) else { return };
    let style = GetWindowLongW(w, GWL_STYLE) as u32;
    let sizable = style & WS_THICKFRAME != 0;
    let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(w).max(96) as i32;
    let state = state_of(IsZoomed(w) != 0, arr(frame(w)), work, 16 * dpi / 96);
    if shift {
        // Win+Shift+Left/Right: the same window on the next monitor, maximized stays maximized, a half stays that half
        let Some(next) = neighbour(work, &all, key).map(|i| all[i]) else { return };
        match state {
            State::Maximized => {
                ShowWindow(w, SW_RESTORE);
                place_frame(w, crate::winkeys::move_to(arr(frame(w)), work, next));
                ShowWindow(w, SW_MAXIMIZE);
            }
            State::Snapped(s) => place_frame(w, slot_rect(s, next)),
            State::Normal => place_frame(w, crate::winkeys::move_to(arr(frame(w)), work, next)),
        }
        return;
    }
    match crate::winkeys::step(state, key) {
        Step::Snap(s) if sizable => {
            if state == State::Maximized {
                ShowWindow(w, SW_RESTORE); // its normal rectangle is the way back, unless an earlier snap left one
                if BEFORE_SNAP.with_borrow(|v| !v.iter().any(|&(x, _)| x == w)) {
                    remember(w);
                }
            } else if state == State::Normal {
                remember(w); // a window moved by hand since an earlier snap: its place now is the way back
            }
            place_frame(w, slot_rect(s, work));
        }
        Step::SnapNext(s) if sizable => {
            if let Some(next) = neighbour(work, &all, key).map(|i| all[i]) {
                place_frame(w, slot_rect(s, next));
            }
        }
        Step::Maximize if style & WS_MAXIMIZEBOX != 0 => {
            if state == State::Normal {
                remember(w);
            }
            ShowWindow(w, SW_MAXIMIZE);
        }
        Step::Restore => {
            if state == State::Maximized {
                ShowWindow(w, SW_RESTORE);
            } else if let Some((_, r)) = BEFORE_SNAP.with_borrow_mut(|v| v.iter().position(|&(x, _)| x == w).map(|i| v.swap_remove(i))) {
                SetWindowPos(w, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        Step::Minimize if style & WS_MINIMIZEBOX != 0 => {
            note_minimize(w);
            ShowWindow(w, SW_MINIMIZE);
        }
        _ => {}
    }
}

/// `what` 0: Win+M minimizes every window with a button. 1: Win+Shift+M brings back what Win+M minimized.
/// 2: Win+Home minimizes all but the window in front; pressed again it brings them back.
/// Puts the keyboard focus on the desktop, as Windows does after Win+M / Win+D: the minimized window stays the foreground
/// window otherwise (SW_SHOWMINNOACTIVE), so a screen reader went on reading the app that was just put away.
pub(crate) unsafe fn focus_desktop() {
    let mut d = FindWindowW(wide("Progman").as_ptr(), wide("rs-desktop").as_ptr());
    if d.is_null() {
        d = FindWindowW(wide("Progman").as_ptr(), wide("Program Manager").as_ptr());
    }
    if d.is_null() {
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(d, &mut pid);
    AllowSetForegroundWindow(pid);
    SetForegroundWindow(d);
}

pub(super) unsafe fn min_windows(what: usize) {
    let restore = |list: Vec<HWND>| {
        // back to front, so the window that was in front ends up in front again
        for &w in list.iter().rev() {
            if IsWindow(w) != 0 && IsIconic(w) != 0 {
                ShowWindow(w, SW_RESTORE);
            }
        }
    };
    let minimize = |list: &[HWND]| {
        for &w in list {
            note_minimize(w);
            ShowWindow(w, SW_SHOWMINNOACTIVE);
        }
    };
    match what {
        0 => {
            let fg = GetForegroundWindow();
            let v: Vec<HWND> = app_windows().into_iter().filter(|&w| IsIconic(w) == 0).collect();
            minimize(&v);
            if !v.is_empty() {
                MINIMIZED_ALL.set(v);
                if IsIconic(fg) != 0 {
                    focus_desktop();
                }
            }
        }
        1 => restore(MINIMIZED_ALL.take()),
        _ => {
            let kept = MINIMIZED_OTHERS.take();
            if kept.iter().any(|&w| IsWindow(w) != 0 && IsIconic(w) != 0) {
                return restore(kept);
            }
            let front = GetForegroundWindow();
            let v: Vec<HWND> = app_windows().into_iter().filter(|&w| w != front && IsIconic(w) == 0).collect();
            minimize(&v);
            MINIMIZED_OTHERS.set(v);
        }
    }
}
