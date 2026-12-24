//! topbar: the Windows 10 taskbar menu's window arrangements: cascade, stacked, side by side — and "undo".
//!
//! Only the open, not minimized app windows of the work area take part: those a taskbar button could hold.
//! Their placements are kept before the arrangement, so the menu's "Undo <arrangement>" (Windows 10 has it too)
//! puts every window back exactly as it was, maximized ones included. The menu can also be rearranged while an
//! undo is waiting; the undo stays for the arrangement it names until another is made or it is carried out.
//!
//! "Lock the taskbar" stops the bar's buttons from being dragged into a new order (the pins' Move left / right
//! in their own menus follow it). It is a file like the snapping one (`topbar-lock.txt`), read once, written on
//! each change. The pure parts (the filter, the rectangles) sit here for the host's tests.

use super::*;

pub(crate) static LOCK: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0xFF); // 0 off, 1 on, 0xFF not read yet

thread_local! {
    static UNDO: RefCell<Option<(barmenu::Item, Vec<(HWND, WINDOWPLACEMENT)>)>> = const { RefCell::new(None) };
}

pub(crate) fn lock_file() -> PathBuf {
    appdata_file("topbar-lock.txt")
}

pub(crate) fn locked() -> bool {
    if LOCK.load(Relaxed) == 0xFF {
        LOCK.store(std::fs::read_to_string(lock_file()).is_ok_and(|s| s.trim() == "1") as u8, Relaxed);
    }
    LOCK.load(Relaxed) == 1
}

pub(crate) fn set_locked(on: bool) {
    LOCK.store(on as u8, Relaxed);
    let _ = std::fs::write(lock_file(), if on { "1" } else { "0" });
}

/// Would Windows take `w` for one of the taskbar's arrangements? Only app windows: visible, not minimized, not
/// cloaked (a suspended Store app behind its frame), no tool window (a tray helper's), not ours, not the shell's.
pub(crate) fn arrangeable(ours: bool, visible: bool, iconic: bool, cloaked: bool, tool: bool, appwindow: bool, class: &str) -> bool {
    if ours || !visible || iconic || cloaked {
        return false;
    }
    if tool && !appwindow {
        return false;
    }
    // the desktop is a rust-explorer window of its own process and as big as the screen: never arrange it. Ours the
    // pid filter already keeps out; the Argus strip is a child window, which EnumWindows never lists.
    !matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "RustExplorer" | "WinRustClip" | "WinRustBarSettings")
}

/// The windows an arrangement moves: EnumWindows walks them in z-order, so a cascade reads the way switching to
/// them would.
unsafe fn collect() -> Vec<HWND> {
    let mut v: Vec<HWND> = Vec::new();
    EnumWindows(Some(keep), &mut v as *mut _ as isize);
    v
}

unsafe extern "system" fn keep(w: HWND, lp: isize) -> i32 {
    let v = &mut *(lp as *mut Vec<HWND>);
    let mut cls = [0u16; 64];
    let n = GetClassNameW(w, cls.as_mut_ptr(), 64).max(0) as usize;
    let class = String::from_utf16_lossy(&cls[..n]);
    let mut pid = 0;
    GetWindowThreadProcessId(w, &mut pid);
    let mut cloaked = 0u32;
    DwmGetWindowAttribute(w, 14, &mut cloaked as *mut _ as *mut _, 4);
    let exs = GetWindowLongW(w, GWL_EXSTYLE) as u32;
    if arrangeable(
        pid == windows_sys::Win32::System::Threading::GetCurrentProcessId(),
        IsWindowVisible(w) != 0,
        IsIconic(w) != 0,
        cloaked != 0,
        exs & WS_EX_TOOLWINDOW != 0,
        exs & WS_EX_APPWINDOW != 0,
        &class,
    ) {
        v.push(w);
    }
    1
}

/// The rectangle of the i-th of n windows in the work area, Windows 10 style. Cascade: every window a caption's
/// height further down and right, so each title bar stays visible; the offset shrinks when there are too many
/// windows to keep the last one's frame at least a quarter of the work area.
pub(crate) fn cascade_rect(work: [i32; 4], i: i32, n: i32, dx: i32, dy: i32) -> [i32; 2] {
    let w = work[2] - work[0];
    let steps = (n - 1).max(1);
    // one step for both axes: the cascade stays a diagonal, x and y shrink together
    let step = dx.max(0).min(dy.max(0)).min(w.max(1) / 2 / steps);
    [work[0] + i * step, work[1] + i * step]
}

/// Stacked: n full-width bands; side by side: n full-height columns. The last one takes what a rounding left.
pub(crate) fn band_rect(work: [i32; 4], i: i32, n: i32, side: bool) -> [i32; 4] {
    let (x0, y0, x1, y1) = (work[0], work[1], work[2], work[3]);
    let last = i == n - 1;
    if side {
        let w = (x1 - x0) / n.max(1);
        [x0 + i * w, y0, if last { x1 } else { x0 + (i + 1) * w }, y1]
    } else {
        let h = (y1 - y0) / n.max(1);
        [x0, y0 + i * h, x1, if last { y1 } else { y0 + (i + 1) * h }]
    }
}

/// One of the three arrangements. Every window that moves gets its old placement back from "Undo".
pub(crate) unsafe fn arrange(kind: barmenu::Item) {
    let kind = match kind {
        barmenu::Item::Cascade | barmenu::Item::Stacked | barmenu::Item::SideBySide => kind,
        _ => return,
    };
    let wins = collect();
    if wins.is_empty() {
        UNDO.take();
        return;
    }
    let mut placements: Vec<(HWND, WINDOWPLACEMENT)> = Vec::new();
    for &w in &wins {
        let mut wp: WINDOWPLACEMENT = zeroed();
        wp.length = size_of::<WINDOWPLACEMENT>() as u32;
        if GetWindowPlacement(w, &mut wp) != 0 {
            placements.push((w, wp));
        }
        if IsZoomed(w) != 0 {
            ShowWindow(w, SW_RESTORE); // a maximized window ignores SetWindowPos's size
        }
    }
    let mut work: RECT = zeroed();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut _, 0);
    let wa = [work.left, work.top, work.right, work.bottom];
    let n = wins.len() as i32;
    let dy = GetSystemMetrics(SM_CYCAPTION) + GetSystemMetrics(SM_CYSIZEFRAME);
    for (i, &w) in wins.iter().enumerate() {
        let (x, y, cw, ch) = match kind {
            barmenu::Item::Cascade => {
                let [x, y] = cascade_rect(wa, i as i32, n, dy, dy);
                (x, y, (wa[2] - x).max(wa[2] / 4), (wa[3] - y).max(wa[3] / 4))
            }
            barmenu::Item::Stacked => {
                let [x0, y0, x1, y1] = band_rect(wa, i as i32, n, false);
                (x0, y0, x1 - x0, y1 - y0)
            }
            _ => {
                let [x0, y0, x1, y1] = band_rect(wa, i as i32, n, true);
                (x0, y0, x1 - x0, y1 - y0)
            }
        };
        SetWindowPos(w, null_mut(), x, y, cw, ch, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
    UNDO.replace(Some((kind, placements)));
}

/// True while the last arrangement can be undone (the menu names it: "Undo cascade" and so on).
pub(crate) fn undo_kind() -> Option<barmenu::Item> {
    UNDO.with_borrow(|u| u.as_ref().map(|(k, _)| *k))
}

/// Puts every window of the last arrangement back where it was: the same placement, its maximized state included.
pub(crate) unsafe fn undo() {
    let Some((_, placements)) = UNDO.take() else { return };
    for (w, wp) in placements {
        if IsWindow(w) == 0 {
            continue;
        }
        // the placement as it was kept, its maximized state included: showCmd does the restoring
        let _ = SetWindowPlacement(w, &wp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: [i32; 4] = [0, 0, 1920, 1040];

    #[test]
    fn cascade_offsets_shrink_when_windows_crowd() {
        // one window: at the work area's corner
        assert_eq!(cascade_rect(W, 0, 1, 30, 30), [0, 0]);
        // three windows 30 px apart: the third stands 60 in
        assert_eq!(cascade_rect(W, 2, 3, 30, 30), [60, 60]);
        // plenty of room: the offset stays what was asked for
        assert_eq!(cascade_rect(W, 10, 11, 30, 30), [300, 300]);
        // 65 windows of 1920: the offset shrinks to 15 so the last title bar still shows
        assert_eq!(cascade_rect(W, 64, 65, 30, 30), [960, 960]);
        assert_eq!(cascade_rect(W, 64, 65, 30, 30)[0], (W[2] / 2 / 64).min(30) * 64);
    }

    #[test]
    fn bands_fill_the_work_area_without_gaps_or_overlap() {
        let n = 3;
        let mut covers = 0;
        for i in 0..n {
            let [x0, y0, x1, y1] = band_rect(W, i, n, false);
            assert_eq!(x0, W[0]);
            assert_eq!(x1, W[2]);
            assert_eq!(y0, covers);
            assert!(y1 > y0);
            covers = y1;
        }
        assert_eq!(covers, W[3]); // the last band takes the rounding's remainder
        let mut covers = 0;
        for i in 0..4 {
            let [x0, y0, x1, y1] = band_rect(W, i, 4, true);
            assert_eq!(y0, W[1]);
            assert_eq!(y1, W[3]);
            assert_eq!(x0, covers);
            assert!(x1 > x0);
            covers = x1;
        }
        assert_eq!(covers, W[2]);
    }

    #[test]
    fn the_filter_keeps_app_windows_only() {
        // our own windows, the desktop, the shell's bars, tool windows and suspended Store apps stay out
        assert!(!arrangeable(true, true, false, false, false, false, "chrome"));
        assert!(!arrangeable(false, false, false, false, false, false, "chrome"));
        assert!(!arrangeable(false, true, true, false, false, false, "chrome")); // minimized
        assert!(!arrangeable(false, true, false, true, false, false, "ApplicationFrameWindow")); // cloaked
        assert!(!arrangeable(false, true, false, false, true, false, "SomeTrayHelper")); // tool window
        assert!(arrangeable(false, true, false, false, true, true, "appwindowed tool")); // APPWINDOW marks a real app
        assert!(!arrangeable(false, true, false, false, false, false, "Progman"));
        assert!(!arrangeable(false, true, false, false, false, false, "Shell_TrayWnd"));
        assert!(arrangeable(false, true, false, false, false, false, "Chrome_WidgetWin_1"));
    }
}
