//! topbar: getting out of the way of full screen windows.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

thread_local! {
    pub(super) static DESK_T: Cell<u64> = const { Cell::new(0) }; // last moment the bar had a reason to stay on the desktop
    pub(super) static FS_OFF: Cell<u64> = const { Cell::new(0) }; // when a fullscreen window was last missing, ms (0 = it is there)
    pub(super) static FS_POLL: Cell<bool> = const { Cell::new(true) }; // timer 3 runs (set in main)
    static FS_FRONT: Cell<(isize, u64)> = const { Cell::new((0, 0)) }; // the window that holds the front and since when, ms
}

/// How long another program's window must have held the front before a minimized full screen window counts as left.
const FRONT_STABLE_MS: u64 = 200;

/// A full screen window that is minimized or hidden while another program's window holds the front has been left (Win key,
/// Win+D, the game stepped aside): no game mode switch looks like that, so the bar need not wait out the settling time.
/// `stable_ms` is how long that other window has held the front.
pub(super) fn left_for_real(minimized: bool, other_program_in_front: bool, stable_ms: u64) -> bool {
    minimized && other_program_in_front && stable_ms >= FRONT_STABLE_MS
}

/// How long `fg` has held the front, when it is an ordinary shown window of another program than `w`.
unsafe fn front_of_another_program(w: HWND, fg: HWND) -> Option<u64> {
    let now = now_ms();
    let (was, since) = FS_FRONT.get();
    let since = if was == fg as isize {
        since
    } else {
        FS_FRONT.set((fg as isize, now));
        now
    };
    let (mut mine, mut theirs) = (0u32, 0u32);
    GetWindowThreadProcessId(w, &mut mine);
    GetWindowThreadProcessId(fg, &mut theirs);
    (!fg.is_null() && IsWindowVisible(fg) != 0 && IsIconic(fg) == 0 && theirs != mine).then(|| now.saturating_sub(since))
}

/// True when the foreground window covers whole the monitor of the bar (game, F11 video, presentation).
/// A maximized window does not: the bar's reserved strip keeps it below the bar.
pub(super) unsafe fn fullscreen_now(bar: HWND) -> bool {
    fullscreen_monitors(bar).iter().any(|&m| m == crate::barmon::rect())
}

fn quns_is_fullscreen(state: i32) -> bool {
    matches!(state, 2..=4) // QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE
}

/// True when Windows reports a fullscreen game, video, or presentation via `SHQueryUserNotificationState`.
pub(crate) unsafe fn quns_fullscreen() -> bool {
    let mut q = 0;
    windows_sys::Win32::UI::Shell::SHQueryUserNotificationState(&mut q) >= 0 && quns_is_fullscreen(q)
}

/// Does a fullscreen window keep its monitor while `fg` has the focus? Yes unless something else was brought up on that
/// very monitor: working on another screen does not end a video or a game on this one.
pub(super) fn keeps_fullscreen(is_fg: bool, fg_is_desktop: bool, fg_on_its_monitor: bool) -> bool {
    is_fg || fg_is_desktop || !fg_on_its_monitor
}

/// Every monitor a fullscreen window covers: the foreground one's, and those of windows seen fullscreen that still are.
pub(crate) unsafe fn fullscreen_monitors(bar: HWND) -> Vec<[i32; 4]> {
    thread_local!(static HELD: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) });
    let now = fg_covers(bar);
    let fg = GetForegroundWindow();
    let mut cls = [0u16; 16];
    let n = GetClassNameW(fg, cls.as_mut_ptr(), 16).max(0) as usize;
    let desktop = fg.is_null() || fg == GetShellWindow() || matches!(String::from_utf16_lossy(&cls[..n]).as_str(), "Progman" | "WorkerW");
    let fg_mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
    let mut found: Vec<[i32; 4]> = now.iter().map(|m| [m.left, m.top, m.right, m.bottom]).collect();
    HELD.with_borrow_mut(|held| {
        if now.is_some() && !fg.is_null() && !held.contains(&(fg as isize)) {
            held.push(fg as isize);
        }
        held.retain(|&h| {
            let w = h as HWND;
            let mut cloaked = 0u32;
            if IsWindow(w) == 0 || IsWindowVisible(w) == 0 || IsIconic(w) != 0 {
                return false;
            }
            DwmGetWindowAttribute(w, 14, &mut cloaked as *mut _ as *mut _, 4);
            let mon = MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(mon, &mut mi) == 0 { return false; }
            let m = mi.rcMonitor;
            let keep = cloaked == 0 && window_covers_monitor(w, m, GetWindowLongW(w, GWL_STYLE) as u32, IsZoomed(w) != 0) && keeps_fullscreen(w == fg, desktop, mon == fg_mon);
            if keep {
                found.push([m.left, m.top, m.right, m.bottom]);
            }
            keep
        });
    });
    found
}

/// The monitor the foreground window covers whole, if it covers one.
pub(super) unsafe fn fg_covers(bar: HWND) -> Option<RECT> {
    let fg = GetForegroundWindow();
    if fg.is_null() || fg == bar || IsWindowVisible(fg) == 0 {
        return None;
    }
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 { return None; }
    let m = mi.rcMonitor;
    // A fullscreen game brought back with Alt+Tab gets the foreground while still minimized and only then switches the screen
    // over: if the bar stayed on top then, the game lost fullscreen again. The window that was fullscreen counts as such
    // while it comes back, and so does any Direct3D game Windows itself reports as fullscreen.
    let mut quns = 0;
    if windows_sys::Win32::UI::Shell::SHQueryUserNotificationState(&mut quns) >= 0 && quns == 3 {
        return Some(m); // QUNS_RUNNING_D3D_FULL_SCREEN
    }
    if IsIconic(fg) != 0 {
        return (fg as isize == FS_WND.get()).then_some(m);
    }
    let mut cls = [0u16; 64];
    let n = GetClassNameW(fg, cls.as_mut_ptr(), 64).max(0) as usize;
    if matches!(String::from_utf16_lossy(&cls[..n]).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "RustExplorer" | "WinRustClip" | "WinRustBarSettings") {
        return None; // the desktop itself is full size (rs-shell's desktop is a rust-explorer window; a file manager is never "fullscreen")
    }
    // a maximized window that fills the screen under the macOS dock is an app, not a game: the dock decides for itself.
    // Not one that dropped its whole frame, though: that is a browser's video or a player gone full screen
    let style = GetWindowLongW(fg, GWL_STYLE) as u32;
    let zoomed = IsZoomed(fg) != 0;
    let fs = window_covers_monitor(fg, m, style, zoomed) && !(zoomed && mac_dock() && mac::floats() && !bare(style));
    // Screen-capture tools keep their own full-screen overlay (topmost, borderless, usually a tool window) up while
    // the selection is made: the bar sliding away under it flickered (#224) and, for overlays held for the whole
    // capture, the bar sat the capture out and only came back ~1.5 s after it. Keep the bar in place for them.
    // Known exes first (portable builds rename the exe, so Sniplite is matched by its file-name prefix), then any
    // borderless topmost tool/layered window: a fullscreen game or video is neither while covering the screen.
    let exe = if fs { exe_of(fg).to_lowercase() } else { String::new() };
    let file = exe.rsplit('\\').next().unwrap_or("");
    let capture = file.starts_with("sniplite")
        || [
            "snippingtool.exe", "screenclippinghost.exe", "snipaste.exe", "pixpin.exe", "fscapture.exe",
            "greenshot.exe", "sharex.exe", "screentogif.exe", "flameshot.exe", "winshuncapture.exe",
            "picpick.exe",
        ].contains(&file);
    let exs = GetWindowLongW(fg, GWL_EXSTYLE) as u32;
    let overlay = exs & WS_EX_TOPMOST != 0
        && exs & WS_EX_APPWINDOW == 0
        && exs & (WS_EX_TOOLWINDOW | WS_EX_LAYERED) != 0;
    if capture || overlay {
        return None;
    }
    if fs {
        FS_WND.set(fg as isize);
    }
    fs.then_some(m)
}

/// A game switching into fullscreen leaves the screen without any foreground window for a moment, again and again until it
/// settles: the bar must not come back in that moment (it would land on top and knock the game out of fullscreen, which then
/// tries again, in a loop). So the bar returns only once fullscreen has been gone for 1.5 s without a break.
pub(super) unsafe fn fs_settled(now_fs: bool) -> bool {
    if now_fs {
        FS_OFF.set(0);
        return true;
    }
    if !FULLSCREEN.load(Relaxed) {
        return false;
    }
    if now_ms().saturating_sub(FS_LEFT.get()) < 1500 {
        FS_OFF.set(0);
        return false;
    }
    // the same window back with a frame (video left fullscreen) or gone: no game switching, no wait (#269)
    let w = FS_WND.get() as HWND;
    if !w.is_null() && (IsWindow(w) == 0 || (GetForegroundWindow() == w && IsIconic(w) == 0 && GetWindowLongW(w, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION)) {
        FS_OFF.set(0);
        return false;
    }
    // minimized or hidden, and another program's window has held the front for a moment: the user left it, no waiting (a
    // game that only switches modes keeps its window shown)
    let front = front_of_another_program(w, GetForegroundWindow());
    if !w.is_null() && left_for_real(IsIconic(w) != 0 || IsWindowVisible(w) == 0, front.is_some(), front.unwrap_or(0)) {
        FS_OFF.set(0);
        return false;
    }
    let now = now_ms();
    if FS_OFF.get() == 0 {
        FS_OFF.set(now);
    }
    if now.saturating_sub(FS_OFF.get()) < 1500 {
        return true;
    }
    FS_OFF.set(0);
    false
}

/// A window with no frame left at all, neither a title nor a sizing border. Maximized and as big as the monitor it is
/// an app in full screen: Chromium browsers and some players stay "maximized" when their video takes the screen,
/// and they take off both. An app that is frameless by design keeps the sizing border while it is merely maximized.
pub(crate) fn bare(style: u32) -> bool {
    style & WS_CAPTION != WS_CAPTION && style & WS_THICKFRAME == 0
}

unsafe fn window_covers_monitor(w: HWND, monitor: RECT, style: u32, zoomed: bool) -> bool {
    let mut outer: RECT = zeroed();
    if GetWindowRect(w, &mut outer) == 0 {
        return false;
    }
    covers_monitor(outer, monitor, style & WS_CAPTION == WS_CAPTION, zoomed, || {
        let mut client: RECT = zeroed();
        let mut origin = POINT { x: 0, y: 0 };
        if GetClientRect(w, &mut client) == 0 || ClientToScreen(w, &mut origin) == 0 {
            return None;
        }
        Some(RECT { left: origin.x, top: origin.y, right: origin.x + client.right, bottom: origin.y + client.bottom })
    })
}

/// A framed maximized window overhangs the monitor (#88). A windowed game can also place its
/// title bar above the screen, but in that case the client area itself covers the monitor.
pub(super) fn covers_monitor(outer: RECT, monitor: RECT, caption: bool, zoomed: bool, client: impl FnOnce() -> Option<RECT>) -> bool {
    let covers = |r: RECT| r.left <= monitor.left && r.top <= monitor.top && r.right >= monitor.right && r.bottom >= monitor.bottom;
    if !covers(outer) || (caption && zoomed) {
        return false;
    }
    if caption && (outer.left < monitor.left - 1 || outer.top < monitor.top - 1) {
        return client().is_some_and(covers);
    }
    true
}

/// The hidden icons are open, or a menu (a tray app's) is: auto-hide waits (#345).
pub(super) unsafe fn tray_in_use() -> bool {
    IsWindowVisible(TRAYFLY.get()) != 0 || IsWindowVisible(FindWindowW(wide("#32768").as_ptr(), null())) != 0
}

/// A window in the way of a bar at `bar` ([left, top, right, bottom]). Our file manager and the desktop share a class
/// and the desktop is as big as the screen, so those count only maximized.
pub(super) fn in_the_way(class: &str, zoomed: bool, win: [i32; 4], bar: [i32; 4]) -> bool {
    if matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "WinRustClip") {
        return false;
    }
    zoomed || (class != "RustExplorer" && win[0] < bar[2] && win[2] > bar[0] && win[1] < bar[3] && win[3] > bar[1])
}

/// Smart auto-hide: the foreground window on the bar's monitor is maximized or reaches under the bar (#458).
pub(crate) unsafe fn front_covers(bar_wnd: HWND, bar: [i32; 4]) -> bool {
    let fg = GetForegroundWindow();
    if fg.is_null() || fg == bar_wnd || IsIconic(fg) != 0 || IsWindowVisible(fg) == 0
        || MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) != crate::barmon::hmon() {
        return false;
    }
    let mut cls = [0u16; 64];
    let n = GetClassNameW(fg, cls.as_mut_ptr(), 64).max(0) as usize;
    let mut r: RECT = zeroed();
    GetWindowRect(fg, &mut r);
    in_the_way(&String::from_utf16_lossy(&cls[..n]), IsZoomed(fg) != 0, [r.left, r.top, r.right, r.bottom], bar)
}

/// Where the shown main bar is.
pub(super) unsafe fn bar_area() -> [i32; 4] {
    if vert() {
        let left = crate::barmon::left();
        let x = if i18n::style::side() == i18n::style::Side::Left { left } else { left + crate::barmon::width() - bar_h() };
        [x, crate::barmon::top(), x + bar_h(), crate::barmon::top() + crate::barmon::height()]
    } else {
        let (x, w) = bar_x_w();
        [x, bar_top(), x + w, bar_top() + bar_h()]
    }
}

// Start is an explicit request to see the bar, even during the fullscreen settling delay.
pub(super) fn hide_for_fullscreen(fullscreen: bool, start_open: bool) -> bool {
    fullscreen && !start_open
}

/// The pointer is on the primary screen. `sw` / `sh` themselves count: when Windows scales coordinates for this process,
/// the last pixel at the right or bottom edge rounds up to them, and auto-hide never came back there (#1036).
fn on_primary(x: i32, y: i32, sw: i32, sh: i32) -> bool {
    x >= 0 && x <= sw && y >= 0 && y <= sh
}

#[cfg(test)]
#[test]
fn a_pointer_rounded_to_the_far_edge_is_still_on_the_screen() {
    assert!(on_primary(1365, 300, 1365, 768)); // 2047 of 2048 pixels seen at 150 %
    assert!(on_primary(600, 768, 1365, 768));
    assert!(!on_primary(1366, 300, 1365, 768));
    assert!(!on_primary(-1, 300, 1365, 768));
}

pub(super) unsafe fn fs_update(hwnd: HWND) {
    update_remote_fg(GetForegroundWindow());
    second::update(hwnd);
    let fs = hide_for_fullscreen(fs_settled(fullscreen_now(hwnd)), fly::is_open(fly::Kind::Start));
    // a fullscreen game keeps the screen: the pointer at the bottom edge does not bring the bar (games park it at the
    // edges all the time); Win opens Start, which brings the bar with it
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    // auto-hide: the bar leaves 2 s after the pointer does and comes back at the bottom edge (an open flyout keeps it)
    let now = now_ms();
    let [ml, mt, mr, mb] = crate::barmon::rect();
    let (sw, sh) = (mr - ml, mb - mt);
    let (left, top) = (ml, mt);
    let on_main = on_primary(pt.x - ml, pt.y - mt, sw, sh);
    let over = (on_main && if vert() {
        if i18n::style::side() == i18n::style::Side::Left { pt.x <= left || (pt.x < left + bar_h() && BAR_P.get() > 0.0) } else { pt.x >= left + sw - 1 || (pt.x >= left + sw - bar_h() && BAR_P.get() > 0.0) }
    } else if at_top() { pt.y <= top || (pt.y < top + bar_h() && BAR_P.get() > 0.0) } else { pt.y >= top + sh - 1 || (pt.y >= top + sh - bar_h() - dock_gap() && BAR_P.get() > 0.0) }) || shelf::under(pt);
    if mac_dock() {
        mac::fit_app(GetForegroundWindow()); // a window just maximized gets its app's height without waiting for the 1 s tick
    }
    let mac_cov = mac_dock() && mac::covered(hwnd);
    let hides = mac_cov || match i18n::style::autohide_mode() {
        i18n::style::AutoHide::Always => true,
        i18n::style::AutoHide::Smart => !fly::any_open() && front_covers(hwnd, bar_area()),
        i18n::style::AutoHide::Off => dock_covered(),
    };
    if fs || !hides || fly::any_open() || over || tray_in_use() {
        DESK_T.set(now);
    }
    // out of a full-screen app's way at once; auto-hide waits for the pointer to be gone a while
    let delay = if mac_cov { 250 } else { match opt(Opt::HideDelay) { 0 if mac_dock() => 500, 0 => 2000, ms => ms as u64 } }; // #321
    if mac_dock() && !vert() && !at_top() {
        let watch = !fs && hides;
        if watch && !EDGE.get().0 {
            SetTimer(hwnd, 44, 20, None);
        } else if !watch && EDGE.get().0 {
            KillTimer(hwnd, 44);
        }
        EDGE.set((watch, delay));
    } else if EDGE.get().0 {
        KillTimer(hwnd, 44);
        EDGE.set((false, 0));
    }
    let desk = !fs && hides && now.saturating_sub(DESK_T.get()) >= delay;
    if DESK_HIDE.swap(desk, Relaxed) != desk {
        bar_anim(hwnd);
    }
    if FULLSCREEN.swap(fs, Relaxed) != fs {
        island::wake(); // hides over a fullscreen app, comes back after it
        if fs {
            mac::corner_hide(); // at once: the screen's corner is the film's (its "leave full screen" is often there)
            fly::close_now();
            hide_tip(hwnd);
            thumbs::hide_preview();
        } else {
            // coming back: re-assert the appbar strip and the work area at once. A fullscreen app can leave the
            // work area reset on the way out (#601), and Explorer's answer to our last correction is then the
            // only word — with the drift gate quiet, maximized windows sat under the bar for up to a minute
            // (the "windows under the taskbar after a fullscreen video" report). One place() now, and the gate
            // is fresh for whatever Explorer answers with.
            reset_drift_gate();
            place(hwnd);
        }
        bar_anim(hwnd);
    }
    // the 250 ms watch is only needed while the pointer decides (auto-hide, dock, bar away); otherwise
    // the foreground event, ABN_FULLSCREENAPP and the 1 s tick call this
    let poll = i18n::style::autohide() || dock() || DESK_HIDE.load(Relaxed) || FS_OFF.get() != 0;
    if FS_POLL.replace(poll) != poll {
        if poll {
            SetTimer(hwnd, 3, 250, None);
        } else {
            KillTimer(hwnd, 3);
        }
    }
}

/// The dock is in the way of the window in front (one dragged down under it): it hides like over the
/// desktop and comes back when the pointer touches the bottom edge.
pub(super) unsafe fn dock_covered() -> bool {
    if !dock() || mac_dock() {
        return false;
    }
    let fg = GetForegroundWindow();
    // a maximized window never hides the dock (it could stay gone until the window was restored)
    if fg.is_null() || IsIconic(fg) != 0 || IsZoomed(fg) != 0 || fg == BAR.load(Relaxed) as HWND || fly::any_open() {
        return false;
    }
    let mut r: RECT = zeroed();
    GetWindowRect(fg, &mut r);
    let (x, w) = bar_x_w();
    let top = crate::barmon::top() + crate::barmon::height() - bar_h() - dock_gap();
    r.bottom > top && r.right > x && r.left < x + w
}

/// A bar that should be on screen but is hidden or off its edge (a late display change at boot) is put back (#287).
pub(super) unsafe fn keep_in_place(hwnd: HWND) {
    let mut r: RECT = zeroed();
    GetWindowRect(hwnd, &mut r);
    // A content-fit bar has to take its new width even while it is slid away: with auto-hide "always" the bar is off
    // screen most of the time and no window event would re-place it, so it kept the width of an earlier content and
    // the row ran over the tray and the widget pills (#540). Never touch it over a fullscreen game.
    let wrong_height = vert() && r.bottom - r.top != crate::barmon::height();
    let wrong_width = !vert() && r.right - r.left != bar_x_w().1;
    if !FULLSCREEN.load(Relaxed) && (wrong_height || wrong_width) {
        place(hwnd);
        return;
    }
    if FULLSCREEN.load(Relaxed) || DESK_HIDE.load(Relaxed) || i18n::style::autohide_mode() == i18n::style::AutoHide::Always {
        return;
    }
    if BAR_P.get() < 1.0 {
        bar_anim(hwnd);
        return;
    }
    if IsWindowVisible(hwnd) == 0 || (r.left, r.top) != bar_pos() {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        place(hwnd);
    }
}

#[cfg(test)]
mod quns_tests {
    use super::quns_is_fullscreen;

    #[test]
    fn matches_fullscreen_and_presentation_states() {
        assert!(!quns_is_fullscreen(1)); // QUNS_NOT_PRESENT
        assert!(quns_is_fullscreen(2));  // QUNS_BUSY
        assert!(quns_is_fullscreen(3));  // QUNS_RUNNING_D3D_FULL_SCREEN
        assert!(quns_is_fullscreen(4));  // QUNS_PRESENTATION_MODE
        assert!(!quns_is_fullscreen(5)); // QUNS_ACCEPTS_NOTIFICATIONS
        assert!(!quns_is_fullscreen(6)); // QUNS_QUIET_TIME
        assert!(!quns_is_fullscreen(7)); // QUNS_APP
    }
}
