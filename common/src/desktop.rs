//! Win+D without Explorer: minimize every app window, press again to bring the same windows back. `toggle_primary` does
//! the same for the primary monitor's windows only; `toggle_shortcut` is what the Show desktop shortcut runs, one or the
//! other by the user's choice. Used by reshell and topbar (keyboard hook) and rs-shell (when it is the shell).
use std::{path::{Path, PathBuf}, sync::Mutex};
use crate::window_list;
use windows_sys::{
    core::BOOL,
    Win32::{Foundation::{HWND, LPARAM}, Graphics::{Dwm::DwmGetWindowAttribute, Gdi::{GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONULL, MonitorFromWindow}}, UI::WindowsAndMessaging::*},
};

/// The windows the last press minimized, and the ones that stayed open through it (a window that refuses to minimize).
static HIDDEN: Mutex<(Vec<isize>, Vec<isize>)> = Mutex::new((Vec::new(), Vec::new()));

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Windows hands the keyboard focus to the desktop after Win+D / Win+M; without it the minimized window stayed the foreground
/// window and a screen reader went on reading that app.
unsafe fn focus_desktop(fg: HWND) {
    unsafe {
        if fg.is_null() || IsIconic(fg) == 0 {
            return;
        }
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
}

/// The next press brings the windows back if nothing changed since: they are all still minimized and no window was
/// opened meanwhile. Anything else on screen means "minimize": after a window was brought back by hand the old list
/// must not turn the next press into a silent "restore". A window that stays open however often it is minimized (a
/// background app's helper window) does not count as "something opened": it kept every press from restoring.
pub fn toggle() {
    toggle_report();
}

/// `toggle`, and what it did: (windows minimized, windows brought back).
pub fn toggle_report() -> (usize, usize) {
    let mut st = HIDDEN.lock().unwrap();
    unsafe {
        let v = open_windows();
        let untouched = !st.0.is_empty() && st.0.iter().all(|&h| IsWindow(h as HWND) == 0 || IsIconic(h as HWND) != 0) && v.iter().all(|h| st.1.contains(h));
        if untouched || v.is_empty() {
            // back in the order they lay in: the lowest first, so the one that was in front ends in front
            st.0.iter().rev().for_each(|&h| { if IsWindow(h as HWND) != 0 { ShowWindow(h as HWND, SW_RESTORE); } });
            let n = st.0.len();
            *st = (Vec::new(), Vec::new());
            (0, n)
        } else {
            let fg = GetForegroundWindow();
            v.iter().for_each(|&h| { ShowWindow(h as HWND, SW_MINIMIZE); });
            let stayed = open_windows();
            *st = (v.into_iter().filter(|h| !stayed.contains(h)).collect(), stayed);
            focus_desktop(fg);
            (st.0.len(), 0)
        }
    }
}

/// The primary-monitor toggle's own list, apart from `HIDDEN`: neither toggle restores what the other minimized.
static PRIMARY: Mutex<Shown> = Mutex::new(Shown { hidden: Vec::new(), stayed: Vec::new() });

/// What the last primary-monitor press did.
#[derive(Default)]
struct Shown {
    /// minimized by it, front first
    hidden: Vec<isize>,
    /// open on the primary monitor right after it (windows that refuse to minimize)
    stayed: Vec<isize>,
}

/// A window as the primary-monitor toggle sees it right now.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    /// open app window on the primary monitor
    Open,
    /// minimized app window that comes back on the primary monitor
    Iconic,
    /// closed, no longer an app window, or on another (or no) monitor
    Other,
}

/// What the primary-monitor toggle needs from the windows, so the rule runs on fakes in tests.
trait Desk {
    /// Open app windows on every monitor, front first.
    fn open(&self) -> Vec<isize>;
    fn place(&self, h: isize) -> Place;
    fn minimize(&mut self, h: isize);
    fn restore(&mut self, h: isize);
}

/// `toggle` for the primary monitor's windows only. Windows on other monitors are never touched and never decide
/// anything; which window has focus does not matter either. Every window is checked again right before it is minimized
/// or brought back, since it may have closed, been restored by hand, stopped being an app window or moved to another
/// monitor since it was listed. Only windows this toggle really minimized come back.
pub fn toggle_primary() {
    toggle_primary_report();
}

/// `toggle_primary`, and what it did: (windows minimized, windows brought back).
pub fn toggle_primary_report() -> (usize, usize) {
    unsafe {
        let fg = GetForegroundWindow();
        let r = primary_press(&mut PRIMARY.lock().unwrap(), &mut Live);
        if r.0 > 0 {
            focus_desktop(fg);
        }
        r
    }
}

/// The rule of `toggle`, on the primary monitor: the list comes back when every window open there now is one that
/// stayed open through the last press; a new window, one moved over from another monitor or one brought back by hand
/// means "minimize".
fn primary_press(st: &mut Shown, d: &mut impl Desk) -> (usize, usize) {
    let open = open_on_primary(d);
    if !st.hidden.is_empty() && open.iter().all(|h| st.stayed.contains(h)) {
        // back in the order they lay in: the lowest first, so the one that was in front ends in front
        let mut back = 0;
        for &h in st.hidden.iter().rev() {
            if d.place(h) == Place::Iconic {
                d.restore(h);
                back += 1;
            }
        }
        *st = Shown::default();
        return (0, back);
    }
    let mut tried = vec![];
    for h in open {
        if d.place(h) == Place::Open {
            d.minimize(h);
            tried.push(h);
        }
    }
    let stayed = open_on_primary(d);
    st.hidden = tried.into_iter().filter(|&h| d.place(h) == Place::Iconic).collect();
    st.stayed = stayed;
    (st.hidden.len(), 0)
}

fn open_on_primary(d: &impl Desk) -> Vec<isize> {
    d.open().into_iter().filter(|&h| d.place(h) == Place::Open).collect()
}

/// The real windows.
struct Live;

impl Desk for Live {
    fn open(&self) -> Vec<isize> {
        open_windows()
    }

    fn place(&self, h: isize) -> Place {
        let h = h as HWND;
        if unsafe { IsWindow(h) } == 0 || !eligible(h) || !on_primary(h) {
            Place::Other
        } else if unsafe { IsIconic(h) } != 0 {
            Place::Iconic
        } else {
            Place::Open
        }
    }

    fn minimize(&mut self, h: isize) {
        unsafe { ShowWindow(h as HWND, SW_MINIMIZE) };
    }

    fn restore(&mut self, h: isize) {
        unsafe { ShowWindow(h as HWND, SW_RESTORE) };
    }
}

/// On the primary monitor now. For a minimized window MonitorFromWindow uses its rectangle from before the minimize,
/// which is where SW_RESTORE puts it back. No monitor or no answer: not primary.
fn on_primary(h: HWND) -> bool {
    unsafe {
        let m = MonitorFromWindow(h, MONITOR_DEFAULTTONULL);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        !m.is_null() && GetMonitorInfoW(m, &mut mi) != 0 && mi.dwFlags & MONITORINFOF_PRIMARY != 0
    }
}

/// `%APPDATA%\winrust-desktop-primary.txt`: when it exists, the Show desktop shortcut (Win+D or its remap) shows the
/// primary monitor's desktop only (the bar's choice). The menu, the bar's corner and the touchpad always use every
/// monitor.
fn primary_marker() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("winrust-desktop-primary.txt"))
}

/// True when the Show desktop shortcut works on the primary monitor only.
pub fn primary_only() -> bool {
    primary_marker().is_some_and(|f| marked(&f))
}

pub fn set_primary_only(on: bool) {
    if let Some(f) = primary_marker() {
        mark(&f, on);
    }
}

fn marked(f: &Path) -> bool {
    f.exists()
}

fn mark(f: &Path, on: bool) {
    let _ = if on { std::fs::write(f, "1") } else { std::fs::remove_file(f) };
}

/// What the Show desktop shortcut runs: every monitor, or the primary one only.
pub fn shortcut_action(primary_only: bool) -> fn() {
    if primary_only { toggle_primary } else { toggle }
}

/// The Show desktop shortcut. The choice is read at every press, so a change in the settings applies at the next one.
pub fn toggle_shortcut() {
    shortcut_action(primary_only())();
}

/// Open app windows on every monitor, front first.
fn open_windows() -> Vec<isize> {
    let mut v: Vec<isize> = vec![];
    unsafe { EnumWindows(Some(collect), &mut v as *mut _ as LPARAM) };
    v
}

unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> BOOL {
    unsafe {
        if IsIconic(h) == 0 && eligible(h) {
            (*(lp as *mut Vec<isize>)).push(h as isize);
        }
        1
    }
}

/// An app window the toggles may minimize (minimized or not): what the bar lists, never the desktop.
fn eligible(h: HWND) -> bool {
    unsafe {
        let mut cloaked = 0u32; // DWMWA_CLOAKED: UWP ghosts that are "visible" but not on screen
        DwmGetWindowAttribute(h, 14, &mut cloaked as *mut _ as _, 4);
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        IsWindowVisible(h) != 0 && window_list::app_style(ex) && cloaked == 0 && window_list::owner_allows(!GetWindow(h, GW_OWNER).is_null(), ex) && window_list::listed(GetWindowTextLengthW(h) > 0, ex, GetWindowLongW(h, GWL_STYLE) as u32) && !is_desktop(h)
    }
}

/// The desktop itself (Explorer's, or the rust-explorer one, which also registers as "Progman") must never be minimized.
fn is_desktop(h: HWND) -> bool {
    let mut cls = [0u16; 32];
    let n = unsafe { GetClassNameW(h, cls.as_mut_ptr(), cls.len() as i32) } as usize;
    is_desktop_class(&String::from_utf16_lossy(&cls[..n]))
}

fn is_desktop_class(c: &str) -> bool {
    matches!(c, "Progman" | "WorkerW")
}

#[cfg(test)]
mod tests {
    use super::{Desk, Place, Shown, primary_press};

    #[test]
    fn desktop_classes() {
        assert!(super::is_desktop_class("Progman"));
        assert!(!super::is_desktop_class("Notepad"));
    }

    #[test]
    fn the_shortcut_runs_the_chosen_toggle() {
        let all: fn() = super::toggle;
        let primary: fn() = super::toggle_primary;
        assert!(std::ptr::fn_addr_eq(super::shortcut_action(false), all));
        assert!(std::ptr::fn_addr_eq(super::shortcut_action(true), primary));
        assert!(!std::ptr::fn_addr_eq(super::shortcut_action(false), primary));
        assert!(!std::ptr::fn_addr_eq(super::shortcut_action(true), all));
    }

    #[test]
    fn the_marker_file_is_the_choice() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("winrust-desktop-primary-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&dir).unwrap(); // fails if it already exists: never reuse or clear someone else's directory
        let f = dir.join("winrust-desktop-primary.txt");
        assert!(!super::marked(&f)); // every monitor by default
        super::mark(&f, true);
        assert!(super::marked(&f));
        super::mark(&f, true); // again: still on
        assert!(super::marked(&f));
        super::mark(&f, false);
        assert!(!super::marked(&f));
        super::mark(&f, false); // nothing to remove: still off
        assert!(!super::marked(&f));
        std::fs::remove_dir(&dir).unwrap(); // mark(false) removed the marker, so only the empty directory is left
    }

    /// A fake window: on the primary monitor (its restore spot when minimized), an app window the toggles may touch,
    /// minimized, closed, refuses to minimize.
    #[derive(Clone, Copy)]
    struct W {
        h: isize,
        primary: bool,
        app: bool,
        iconic: bool,
        closed: bool,
        stubborn: bool,
    }

    /// Fake windows in z-order, front first. `on_act` runs once, at the next minimize or restore: another window
    /// changing between the listing and its own action. `focus` is the foreground window (the rule must not care).
    #[derive(Default)]
    struct Fake {
        ws: Vec<W>,
        on_act: Option<fn(&mut Vec<W>)>,
        focus: isize,
        log: Vec<(char, isize)>,
    }

    fn w(h: isize, primary: bool) -> W {
        W { h, primary, app: true, iconic: false, closed: false, stubborn: false }
    }

    impl Fake {
        fn new(ws: Vec<W>) -> Self {
            Fake { ws, ..Default::default() }
        }
        fn get(&mut self, h: isize) -> &mut W {
            self.ws.iter_mut().find(|w| w.h == h).unwrap()
        }
        fn iconic(&self, h: isize) -> bool {
            self.ws.iter().any(|w| w.h == h && w.iconic)
        }
        fn take_log(&mut self) -> Vec<(char, isize)> {
            std::mem::take(&mut self.log)
        }
    }

    impl Desk for Fake {
        fn open(&self) -> Vec<isize> {
            self.ws.iter().filter(|w| !w.closed && w.app && !w.iconic).map(|w| w.h).collect()
        }
        fn place(&self, h: isize) -> Place {
            match self.ws.iter().find(|w| w.h == h) {
                Some(w) if !w.closed && w.app && w.primary => if w.iconic { Place::Iconic } else { Place::Open },
                _ => Place::Other,
            }
        }
        fn minimize(&mut self, h: isize) {
            self.log.push(('m', h));
            if let Some(f) = self.on_act.take() {
                f(&mut self.ws);
            }
            let w = self.get(h);
            w.iconic |= !w.stubborn;
            if self.focus == h {
                self.focus = 0;
            }
        }
        fn restore(&mut self, h: isize) {
            self.log.push(('r', h));
            if let Some(f) = self.on_act.take() {
                f(&mut self.ws);
            }
            self.get(h).iconic = false;
            self.focus = h;
        }
    }

    #[test]
    fn minimizes_only_primary_windows_and_brings_the_same_back_whatever_has_focus() {
        for focus in [0, 1, 3] {
            let mut st = Shown::default();
            let mut d = Fake::new(vec![w(1, true), w(2, true), w(3, false)]);
            d.focus = focus; // 1 is on the primary monitor, 3 on the other, 0 none
            assert_eq!(primary_press(&mut st, &mut d), (2, 0));
            assert_eq!(d.take_log(), [('m', 1), ('m', 2)]);
            assert!(!d.iconic(3));
            d.focus = 3; // clicking the other monitor in between changes nothing
            assert_eq!(primary_press(&mut st, &mut d), (0, 2));
            assert_eq!(d.take_log(), [('r', 2), ('r', 1)]); // the lowest first, the front one ends in front
            assert!(!d.iconic(3));
            assert_eq!(primary_press(&mut st, &mut d), (2, 0)); // and again
        }
    }

    #[test]
    fn nothing_on_the_primary_monitor_touches_nothing() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(3, false), w(4, false)]);
        for _ in 0..3 {
            assert_eq!(primary_press(&mut st, &mut d), (0, 0));
        }
        assert!(d.log.is_empty());
        let mut d = Fake::new(vec![]);
        assert_eq!(primary_press(&mut st, &mut d), (0, 0));
        assert!(d.log.is_empty());
    }

    #[test]
    fn already_minimized_windows_are_not_tracked_or_restored() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), W { iconic: true, ..w(2, true) }]);
        assert_eq!(primary_press(&mut st, &mut d), (1, 0));
        assert_eq!(primary_press(&mut st, &mut d), (0, 1));
        assert_eq!(d.take_log(), [('m', 1), ('r', 1)]);
        assert!(d.iconic(2));
    }

    #[test]
    fn a_window_moved_off_primary_between_listing_and_minimize_is_left_alone() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true)]);
        d.on_act = Some(|ws| ws[1].primary = false); // minimizing 1 moves 2
        assert_eq!(primary_press(&mut st, &mut d), (1, 0));
        assert_eq!(d.take_log(), [('m', 1)]);
        assert_eq!(primary_press(&mut st, &mut d), (0, 1)); // 2 is on the other monitor now: no say
        assert_eq!(d.take_log(), [('r', 1)]);
        assert!(!d.iconic(2));
    }

    #[test]
    fn a_window_moved_onto_primary_during_a_press_counts_as_one_that_stayed() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, false)]);
        d.on_act = Some(|ws| ws[1].primary = true); // minimizing 1 moves 2 over: it was not listed, so not minimized
        assert_eq!(primary_press(&mut st, &mut d), (1, 0));
        assert_eq!(d.take_log(), [('m', 1)]);
        assert_eq!(primary_press(&mut st, &mut d), (0, 1)); // it was on screen right after the press, like now
        assert_eq!(d.take_log(), [('r', 1)]);
        assert!(!d.iconic(2));
    }

    #[test]
    fn a_window_closed_between_listing_and_minimize_is_skipped() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true)]);
        d.on_act = Some(|ws| ws[1].closed = true); // minimizing 1 closes 2
        assert_eq!(primary_press(&mut st, &mut d), (1, 0));
        assert_eq!(d.take_log(), [('m', 1)]);
    }

    #[test]
    fn a_window_minimized_elsewhere_between_listing_and_minimize_is_not_tracked() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true)]);
        d.on_act = Some(|ws| ws[1].iconic = true); // 2 is minimized by its app or the user meanwhile
        assert_eq!(primary_press(&mut st, &mut d), (1, 0));
        assert_eq!(d.take_log(), [('m', 1)]);
        assert_eq!(primary_press(&mut st, &mut d), (0, 1));
        assert_eq!(d.take_log(), [('r', 1)]);
        assert!(d.iconic(2));
    }

    #[test]
    fn a_window_that_stops_being_an_app_window_is_neither_minimized_nor_restored() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true)]);
        d.on_act = Some(|ws| ws[1].app = false); // minimizing 1 hides or cloaks 2
        assert_eq!(primary_press(&mut st, &mut d), (1, 0));
        assert_eq!(d.take_log(), [('m', 1)]);

        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true)]);
        assert_eq!(primary_press(&mut st, &mut d), (2, 0));
        d.take_log();
        d.get(1).app = false; // minimized, then no longer a window the toggles may touch
        assert_eq!(primary_press(&mut st, &mut d), (0, 1));
        assert_eq!(d.take_log(), [('r', 2)]);
        assert!(d.iconic(1));
    }

    #[test]
    fn a_minimized_window_whose_restore_spot_moved_off_primary_stays_minimized() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true)]);
        primary_press(&mut st, &mut d);
        d.take_log();
        d.get(1).primary = false; // still minimized, now comes back on the other monitor
        assert_eq!(primary_press(&mut st, &mut d), (0, 1));
        assert_eq!(d.take_log(), [('r', 2)]);
        assert!(d.iconic(1));
    }

    #[test]
    fn a_window_moved_off_primary_right_before_restore_is_not_restored() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true)]);
        primary_press(&mut st, &mut d);
        d.take_log();
        d.on_act = Some(|ws| ws[0].primary = false); // restoring 2 moves 1
        assert_eq!(primary_press(&mut st, &mut d), (0, 1));
        assert_eq!(d.take_log(), [('r', 2)]);
        assert!(d.iconic(1));
    }

    #[test]
    fn a_window_restored_by_hand_during_the_restore_is_not_restored_again() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true)]);
        primary_press(&mut st, &mut d);
        d.take_log();
        d.on_act = Some(|ws| ws[0].iconic = false); // restoring 2 races with the user bringing 1 back
        assert_eq!(primary_press(&mut st, &mut d), (0, 1));
        assert_eq!(d.take_log(), [('r', 2)]);
    }

    #[test]
    fn closed_or_restored_by_hand_windows_are_not_restored() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true), w(3, true)]);
        primary_press(&mut st, &mut d);
        d.take_log();
        d.get(1).closed = true;
        d.get(2).iconic = false; // brought back by hand, then moved to the other monitor
        d.get(2).primary = false;
        assert_eq!(primary_press(&mut st, &mut d), (0, 1));
        assert_eq!(d.take_log(), [('r', 3)]);
    }

    #[test]
    fn restored_by_hand_on_primary_means_minimize_again() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true)]);
        primary_press(&mut st, &mut d);
        d.take_log();
        d.get(1).iconic = false;
        assert_eq!(primary_press(&mut st, &mut d), (1, 0));
        assert_eq!(d.take_log(), [('m', 1)]);
        assert_eq!(primary_press(&mut st, &mut d), (0, 1)); // only 1: 2 was minimized two presses ago
        assert_eq!(d.take_log(), [('r', 1)]);
        assert!(d.iconic(2));
    }

    #[test]
    fn a_new_primary_window_while_the_list_exists_is_minimized_not_a_restore() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(5, false)]);
        primary_press(&mut st, &mut d);
        d.take_log();
        d.ws.insert(0, w(2, true));
        assert_eq!(primary_press(&mut st, &mut d), (1, 0));
        assert_eq!(d.take_log(), [('m', 2)]);
        d.get(5).primary = true; // a window moved over from the other monitor counts as new too
        assert_eq!(primary_press(&mut st, &mut d), (1, 0));
        assert_eq!(d.take_log(), [('m', 5)]);
        assert_eq!(primary_press(&mut st, &mut d), (0, 1)); // the list is the last press's: only 5 comes back
        assert_eq!(d.take_log(), [('r', 5)]);
        assert!(d.iconic(1) && d.iconic(2));
    }

    #[test]
    fn new_windows_on_other_monitors_do_not_block_the_restore() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true)]);
        primary_press(&mut st, &mut d);
        d.ws.push(w(6, false));
        assert_eq!(primary_press(&mut st, &mut d), (0, 1));
        assert!(!d.iconic(6));
    }

    #[test]
    fn a_window_that_refuses_to_minimize_does_not_block_the_restore() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), W { stubborn: true, ..w(2, true) }]);
        assert_eq!(primary_press(&mut st, &mut d), (1, 0)); // only real minimizes count
        assert_eq!(d.take_log(), [('m', 1), ('m', 2)]);
        assert_eq!(primary_press(&mut st, &mut d), (0, 1));
        assert_eq!(d.take_log(), [('r', 1)]);
        let mut d = Fake::new(vec![W { stubborn: true, ..w(2, true) }]); // nothing else there: a press is a try, not a restore
        assert_eq!(primary_press(&mut st, &mut d), (0, 0));
        assert_eq!(primary_press(&mut st, &mut d), (0, 0));
        assert_eq!(d.take_log(), [('m', 2), ('m', 2)]);
    }

    /// The all-monitor toggle acts on the same windows with its own list: here it is played by hand on the fake.
    #[test]
    fn it_never_restores_what_the_all_monitor_toggle_minimized() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true), w(3, false)]);
        for h in [1, 2, 3] {
            d.get(h).iconic = true; // Show desktop from the menu
        }
        assert_eq!(primary_press(&mut st, &mut d), (0, 0)); // nothing open on primary, no list: nothing to bring back
        assert!(d.log.is_empty() && d.iconic(1) && d.iconic(2) && d.iconic(3));
    }

    #[test]
    fn the_all_monitor_toggle_in_between_does_not_confuse_its_list() {
        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true), w(3, false)]);
        assert_eq!(primary_press(&mut st, &mut d), (2, 0));
        d.take_log();
        d.get(3).iconic = true; // the menu's toggle minimizes what was left, on the other monitor
        assert_eq!(primary_press(&mut st, &mut d), (0, 2));
        assert_eq!(d.take_log(), [('r', 2), ('r', 1)]);
        assert!(d.iconic(3)); // the other toggle's window stays for the other toggle

        let mut st = Shown::default();
        let mut d = Fake::new(vec![w(1, true), w(2, true), w(3, false)]);
        primary_press(&mut st, &mut d);
        d.take_log();
        for h in [1, 2] {
            d.get(h).iconic = false; // the menu's toggle brought everything back meanwhile
        }
        assert_eq!(primary_press(&mut st, &mut d), (2, 0)); // what is on screen now decides: minimize
        assert_eq!(d.take_log(), [('m', 1), ('m', 2)]);
    }
}
