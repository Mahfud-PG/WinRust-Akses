//! topbar: Argus's taskbar readings on the bar.
//!
//! Argus (the task manager) can put its hardware readings on the taskbar: a layered child window
//! ("ArgusTaskbarMonitor") of Explorer's taskbar, beside the notification area. Under the bar, Explorer's
//! taskbar is hidden — Argus finds it all the same, attaches to it, and the readings stay invisible with it.
//! The bar takes the monitor over: it becomes a child of the bar itself, and an invisible "TrayNotifyWnd"
//! stand-in over the bar's system group stands for the tray, so Argus puts the strip left of it just like it
//! would on the real taskbar. The layout reserves the strip's width the way it reserves the widgets' pills.
//! On the way out (the bar closes, a side bar takes over, Argus took its monitor away) the monitor goes back
//! under the taskbar it came from. Argus keeps full control of its strip: it measures, lays out, draws and
//! re-places it itself every half second; the bar only clears the room for it.
//!
//! Argus reads the stand-in's rectangle only. The class name is process-local (RegisterClassW), and the stub is
//! never visible, so nothing that looks for Explorer's own tray can see it; Argus finds it only through its
//! parent — the bar.

use super::*;

const MONITOR_CLASS: &str = "ArgusTaskbarMonitor";
const TRAY_CLASS: &str = "TrayNotifyWnd";

thread_local! {
    static ARGUS: Cell<isize> = const { Cell::new(0) }; // the monitor we host (0 = none)
    static HOME: Cell<isize> = const { Cell::new(0) }; // the taskbar it came from
    static TRAY: Cell<HWND> = const { Cell::new(null_mut()) }; // the tray stand-in Argus measures from
    static TRAY_KEY: Cell<(i32, i32, i32, i32)> = const { Cell::new((0, 0, 0, 0)) }; // the rect it was placed at
    static SLOT_W: Cell<i32> = const { Cell::new(0) }; // the strip's width, latched at its widest so far
}

/// The class name of a window ("" when it has none).
unsafe fn class_of(w: HWND) -> String {
    let mut cls = [0u16; 64];
    let n = GetClassNameW(w, cls.as_mut_ptr(), 64).max(0) as usize;
    String::from_utf16_lossy(&cls[..n])
}

/// Once a second (the status tick): take an Argus monitor that is invisible because its taskbar is, follow its
/// width, and let the stand-in track the layout. Everything is cheap window queries; Argus does the rest.
pub(crate) unsafe fn poll(hwnd: HWND) {
    // a side bar takes no strip (like the widgets): give one back if the bar was horizontal before
    if vert() {
        if ARGUS.get() != 0 {
            release(hwnd);
        }
        return;
    }
    let m = ARGUS.get() as HWND;
    if !m.is_null() {
        if IsWindow(m) == 0 || GetParent(m) != hwnd {
            release(hwnd); // Argus closed its monitor, took it back, or moved it: the room goes free
        } else {
            follow(m);
        }
        return;
    }
    let m = FindWindowW(wide(MONITOR_CLASS).as_ptr(), null());
    if m.is_null() {
        return;
    }
    let home = GetAncestor(m, GA_PARENT);
    // only a monitor that is invisible because its taskbar is: a visible one stays where Argus put it, and a
    // stand-in (Argus's own test taskbar) is none of ours to take
    if home.is_null() || IsWindowVisible(home) != 0 || class_of(home) != "Shell_TrayWnd" {
        return;
    }
    if SetParent(m, hwnd).is_null() {
        return; // elevation or a lost race: leave it alone, the next tick looks again
    }
    HOME.set(home as isize);
    ARGUS.set(m as isize);
    make_tray(hwnd);
    follow(m);
    InvalidateRect(hwnd, null(), 0);
}

/// The invisible tray stand-in over the bar's system group: the rect Argus reads the notification area from.
unsafe fn make_tray(hwnd: HWND) {
    if !TRAY.get().is_null() {
        return;
    }
    let cls = wide(TRAY_CLASS);
    let hi = GetModuleHandleW(null());
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: hi, lpszClassName: cls.as_ptr(), ..zeroed() });
    // never visible: an invisible child takes no input and draws nothing, and its rect is all Argus needs
    TRAY.set(CreateWindowExW(0, cls.as_ptr(), null(), WS_CHILD, 0, 0, 1, 1, hwnd, null_mut(), hi, null()));
    TRAY_KEY.set((0, 0, 0, 0));
}

/// Puts the stand-in over the system group, where the layout says it is now. Called on every paint of the
/// right group and after an adoption, so Argus always measures the tray where it is.
pub(crate) unsafe fn place_tray(sys0: i32, sys1: i32, top: i32, bot: i32) {
    let t = TRAY.get();
    if t.is_null() || sys1 <= sys0 {
        return;
    }
    let key = (sys0, top, sys1, bot);
    if TRAY_KEY.get() == key {
        return;
    }
    TRAY_KEY.set(key);
    SetWindowPos(t, null_mut(), sys0, top, sys1 - sys0, bot - top, SWP_NOZORDER | SWP_NOACTIVATE);
}

/// The width the strip takes on the bar (0 without one, or on a side bar). Latched at its widest so far, the
/// way the widgets' pills keep their size: a reading that gains a digit must not move the row on the bar.
pub(crate) fn width() -> i32 {
    if vert() || ARGUS.get() == 0 {
        return 0;
    }
    SLOT_W.get() + sc(6)
}

/// The strip's width, as it is now (never smaller than what it has already taken this run).
unsafe fn follow(m: HWND) {
    let mut r: RECT = zeroed();
    if GetWindowRect(m, &mut r) != 0 && r.right > r.left && r.right - r.left > SLOT_W.get() {
        SLOT_W.set(r.right - r.left);
    }
}

/// Gives the monitor back to the taskbar it came from and takes the stand-in and the room away. Argus lays its
/// strip out there again on its own (the taskbar it came from is visible again by then).
pub(crate) unsafe fn release(hwnd: HWND) {
    let m = ARGUS.replace(0) as HWND;
    let home = HOME.replace(0) as HWND;
    SLOT_W.set(0);
    let t = TRAY.get();
    if !t.is_null() {
        DestroyWindow(t);
        TRAY.set(null_mut());
        TRAY_KEY.set((0, 0, 0, 0));
    }
    if !m.is_null() && IsWindow(m) != 0 {
        // the monitor is a child of the bar now: back under the taskbar it came from (or, if that is gone,
        // wherever its parent is — Argus re-attaches it itself)
        let from = if !home.is_null() && IsWindow(home) != 0 { home } else { GetParent(m) };
        SetParent(m, from);
    }
    if !hwnd.is_null() {
        InvalidateRect(hwnd, null(), 0);
    }
}
