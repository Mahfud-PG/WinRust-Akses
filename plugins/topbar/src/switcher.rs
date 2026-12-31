//! topbar: the Alt+Tab grid.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

thread_local! {
    pub(super) static SWWND: Cell<HWND> = const { Cell::new(null_mut()) }; // the Alt+Tab switcher
    pub(super) static SW: RefCell<(Vec<HWND>, usize)> = const { RefCell::new((Vec::new(), 0)) }; // its windows (z-order) and selection
    pub(super) static SW_MON: Cell<RECT> = const { Cell::new(RECT { left: 0, top: 0, right: 0, bottom: 0 }) }; // the monitor it is shown on
    pub(super) static SW_CARDS: RefCell<(Vec<RECT>, Vec<Option<thumbs::Thumbnail>>)> = const { RefCell::new((Vec::new(), Vec::new())) }; // card rects, DWM previews
    pub(super) static SW_HOVER: Cell<Option<usize>> = const { Cell::new(None) };
    pub(super) static SW_CLOSE_PRESS: Cell<Option<HWND>> = const { Cell::new(None) };
    // where the pointer was when the cards were laid out: a window appearing under a still pointer gets a WM_MOUSEMOVE,
    // which must not pick the card under it (#183, #116); None once the pointer really moved
    pub(super) static SW_PT: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    // a game's cursor clip when the switcher opened, and its window: put back on close when we return to it
    pub(super) static SW_CLIP: Cell<Option<(RECT, HWND)>> = const { Cell::new(None) };
}

/// Per-monitor Alt+Tab: which of `wins` (in switcher order) the grid lists, in that order, and the monitor it goes on.
/// Off: all of them and no monitor, without asking for any monitor. On: the monitor of `foreground` when it is listed,
/// else the pointer's (`pointer`, asked only then); only the windows on it, also when that is one or none. No monitor
/// known (the foreground's or the pointer's): nothing, never another monitor's windows. Kept free of Windows calls
/// (`monitor_of` and `pointer` bring them) so it is tested on the host.
pub(super) fn per_monitor<W: Copy + PartialEq, M: Copy + PartialEq>(
    wins: &[W], foreground: Option<W>, monitor_of: impl Fn(W) -> Option<M>, pointer: impl FnOnce() -> Option<M>, on: bool,
) -> (Vec<W>, Option<M>) {
    if !on {
        return (wins.to_vec(), None);
    }
    let target = match foreground.filter(|f| wins.contains(f)) {
        Some(f) => monitor_of(f),
        None => pointer(),
    };
    let Some(m) = target else { return (Vec::new(), None) };
    (wins.iter().copied().filter(|&w| monitor_of(w) == Some(m)).collect(), Some(m))
}

pub(super) unsafe fn alt_tab(back: bool) {
    let sw = SWWND.get();
    if IsWindowVisible(sw) == 0 {
        let mut v: Vec<HWND> = Vec::new();
        EnumWindows(Some(collect), &mut v as *mut _ as LPARAM); // z-order: the active window first, then the one before it
        // ... but the topmost band (always-on-top overlays) comes before every normal window there: tier it back (#549)
        let with_topmost: Vec<(HWND, bool)> = v.iter().map(|&w| (w, GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0)).collect();
        let front = GetForegroundWindow(); // one snapshot: the order and the per-monitor pick must agree on the active window
        v = alt_order::switcher_order(&with_topmost, Some(front));
        // per monitor: only the windows on the active window's monitor (the pointer's when the active window is not listed,
        // e.g. the desktop or the bar), shown on that monitor; one window or none too, never another monitor's. A minimized
        // window counts on the monitor of its restore rectangle (MonitorFromWindow uses it), where it comes back.
        let [ml, mt, mr, mb] = crate::barmon::rect();
        let mut mon = RECT { left: ml, top: mt, right: mr, bottom: mb };
        let known = |m: HMONITOR| Some(m).filter(|m| !m.is_null());
        let pointer = || {
            let mut p: POINT = zeroed();
            if GetCursorPos(&mut p) != 0 { known(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST)) } else { known(crate::barmon::hmon()) }
        };
        let of = |w: HWND| known(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST));
        let (listed, target) = per_monitor(&v, Some(front), of, pointer, i18n::style::alttab_per_monitor());
        v = listed;
        if let Some(m) = target {
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(m, &mut mi) != 0 {
                mon = mi.rcMonitor;
            } else {
                v.clear(); // no rectangle to show it on: nothing, rather than another monitor's windows on the bar's one
            }
        }
        let n = v.len();
        if n == 0 {
            if GetAsyncKeyState(VK_MENU as i32) < 0 {
                keys(&[0xE8]); // the hook ate the Tab: a lone Alt release would open the active app's menu bar
            }
            return SWITCHING.store(false, Relaxed);
        }
        SW.set((v, if n == 1 { 0 } else if back { n - 1 } else { 1 }));
        SW_MON.set(mon);
        // a game in mouse-look clips the pointer to a pixel at its center and re-clips it while it keeps the focus, so the
        // pointer snaps back the moment it leaves the cards. Take the focus (as the system switcher does) so the game lets
        // the pointer go anywhere, and release the clip too in case it keeps it without the focus.
        let mut c: RECT = zeroed();
        let fg = GetForegroundWindow();
        SW_CLIP.set(None);
        if GetClipCursor(&mut c) != 0 && clipped(&c) {
            SW_CLIP.set(Some((c, fg)));
            ClipCursor(null());
            SetTimer(sw, SW_CLIP_TIMER, 10, None);
        }
        sw_layout(sw);
        if SW_CLIP.get().is_some() {
            let ex = GetWindowLongW(sw, GWL_EXSTYLE) as u32;
            SetWindowLongW(sw, GWL_EXSTYLE, (ex & !WS_EX_NOACTIVATE) as i32);
            force_fg(sw);
        }
    } else {
        SW.with_borrow_mut(|(v, i)| *i = if back { (*i + v.len() - 1) % v.len() } else { (*i + 1) % v.len() });
    }
    // Announce the selected card while Alt is still down: a live region speaks plain text without NVDA also naming the
    // grid window ("Switch windows window").
    crate::sw_a11y::set_visible(true);
    crate::sw_a11y::update();
    InvalidateRect(sw, null(), 0);
}

/// Sizes the switcher for its windows (centered on its monitor) and puts the live previews on the cards.
pub(super) unsafe fn sw_layout(sw: HWND) {
    SW_HOVER.set(None);
    SW_PT.set(Some(cursor()));
    let mon = SW_MON.get();
    let (scr, sch) = (mon.right - mon.left, mon.bottom - mon.top);
    let pad = sc(thumbs::GAP) + sc(4);
    let wins = SW.with_borrow(|(v, _)| v.clone());
    let k = if opt(Opt::BigAltTab) != 0 { 5 } else { 3 }; // halves: bigger than the hover previews (#190)
    let (mut rects, tw, th) = thumbs::grid(wins.len(), scr * 9 / 10 - 2 * pad, sch * 8 / 10 - 2 * pad, sc(thumbs::CARD_W * k / 2), sc(thumbs::CARD_H * k / 2), sc(thumbs::GAP));
    rects.iter_mut().for_each(|r| *r = RECT { left: r.left + pad, top: r.top + pad, right: r.right + pad, bottom: r.bottom + pad });
    let (w, h) = (tw + 2 * pad, th + 2 * pad);
    SW_CARDS.with_borrow_mut(|(_, ids)| thumbs::unregister(sw, ids));
    SetWindowRgn(sw, CreateRoundRectRgn(0, 0, w + 1, h + 1, rr(18), rr(18)), 1);
    SetWindowPos(sw, HWND_TOPMOST, mon.left + (scr - w) / 2, mon.top + (sch - h) / 2, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    let ids = thumbs::register(sw, &wins, &rects);
    SW_CARDS.set((rects, ids));
}

/// Request a normal close without activating the target. The app may cancel, so wait for its window to go away.
pub(super) unsafe fn alt_close(index: usize) {
    let w = SW.with_borrow(|(v, _)| v.get(index).copied());
    if let Some(w) = w {
        PostMessageW(w, WM_CLOSE, 0, 0);
    }
}

pub(super) unsafe fn sw_remove_window(w: HWND) {
    let empty = SW.with_borrow_mut(|(v, i)| {
        let index = v.iter().position(|&candidate| candidate == w)?;
        v.remove(index);
        *i = (*i - usize::from(index < *i)).min(v.len().saturating_sub(1));
        Some(v.is_empty())
    });
    if empty == Some(true) {
        alt_done(true);
        SWITCHING.store(false, Relaxed);
    } else if empty == Some(false) {
        sw_layout(SWWND.get());
        InvalidateRect(SWWND.get(), null(), 0);
        if IsWindowVisible(SWWND.get()) != 0 {
            crate::sw_a11y::update();
        }
    }
}

/// Alt released: switch to the selected window (restored if minimized). Esc: just close.
pub(super) unsafe fn alt_done(cancel: bool) {
    ShowWindow(SWWND.get(), SW_HIDE);
    crate::sw_a11y::set_visible(false); // clear the live region: the next opening announces again, even the same card
    KillTimer(SWWND.get(), SW_CLIP_TIMER);
    KillTimer(SWWND.get(), SW_OUTSIDE_TIMER);
    SW_HOVER.set(None);
    SW_CLOSE_PRESS.set(None);
    SW_CARDS.with_borrow_mut(|(r, ids)| {
        thumbs::unregister(SWWND.get(), ids);
        r.clear();
    });
    let (v, i) = SW.take();
    crate::sw_a11y::update(); // publish the cleared live region and the empty card list
    let target = v.get(i).copied().filter(|&w| !cancel && IsWindowVisible(w) != 0);
    if let Some(w) = target {
        if w as isize != FS_WND.get() {
            FS_LEFT.set(now_ms()); // the user left the fullscreen window: no settling wait (#269)
        }
        bring(w);
    }
    // we took the focus and made the switcher activatable because a game was clipping the pointer: put the style back,
    // return the focus to that game on Esc, and give it its mouse-look clip back when we stay on / return to it
    if let Some((c, fg)) = SW_CLIP.take() {
        let sw = SWWND.get();
        let ex = GetWindowLongW(sw, GWL_EXSTYLE) as u32;
        SetWindowLongW(sw, GWL_EXSTYLE, (ex | WS_EX_NOACTIVATE) as i32);
        let return_to_game = cancel && IsWindowVisible(fg) != 0;
        if return_to_game {
            force_fg(fg);
        }
        if return_to_game || target == Some(fg) {
            ClipCursor(&c);
        }
    }
}

pub(super) unsafe extern "system" fn sw_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_GETOBJECT {
        if let Some(r) = crate::sw_a11y::get_object(wp, lp) {
            return r;
        }
    }
    if msg == crate::sw_a11y::WM_A11Y {
        crate::sw_a11y::on_action(hwnd, wp);
        return 0;
    }
    let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
    let at = || SW_CARDS.with_borrow(|(r, _)| thumbs::card_at(r, x, y));
    let close_at = |k| SW_CARDS.with_borrow(|(r, _)| {
        let c = thumbs::close_rect(&r[k]);
        x >= c.left && x < c.right && y >= c.top && y < c.bottom
    });
    let close_shown = |k| SW_HOVER.get() == Some(k) || SW.with_borrow(|(_, i)| *i == k);
    match msg {
        WM_PAINT => SW.with_borrow(|(v, sel)| SW_CARDS.with_borrow(|(r, ids)| thumbs::paint(hwnd, v, r, ids, Some(*sel), SW_HOVER.get()))),
        thumbs::CARD_ICON_READY => thumbs::take_exe_icons(),
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
        WM_MOUSEMOVE => {
            if SW_PT.get().is_some_and(|p| nudged(p, cursor(), sc(10))) {
                return 0;
            }
            SW_PT.set(None);
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            TrackMouseEvent(&mut tme);
            let hit = at();
            let hover_changed = SW_HOVER.replace(hit) != hit;
            // Even when hovering does not pick a window, show which card can be closed.
            let selection_changed = opt(Opt::NoAltHover) == 0 && hit.is_some_and(|k|
                SW.with_borrow_mut(|(_, i)| std::mem::replace(i, k)) != k);
            // the close box turns red under the pointer: repaint when it enters or leaves it, not only on a new card (#862)
            thread_local!(static ON_X: Cell<bool> = const { Cell::new(false) });
            let on_x = hit.is_some_and(close_at);
            if ON_X.replace(on_x) != on_x || hover_changed || selection_changed {
                if selection_changed {
                    crate::sw_a11y::update(); // the pointer picked another card
                }
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_MOUSELEAVE => {
            if SW_HOVER.take().is_some() { InvalidateRect(hwnd, null(), 0); }
        }
        WM_LBUTTONDOWN => {
            let hit = at().filter(|&k| close_at(k) && close_shown(k));
            SW_CLOSE_PRESS.set(hit.and_then(|k| SW.with_borrow(|(v, _)| v.get(k).copied())));
        }
        WM_LBUTTONUP => {
            let pressed = SW_CLOSE_PRESS.take();
            let Some(k) = at() else { return 0 };
            if let Some(w) = pressed {
                if close_at(k) && SW.with_borrow(|(v, _)| v.get(k) == Some(&w)) {
                    alt_close(k);
                }
            } else {
                SW.with_borrow_mut(|(_, i)| *i = k);
                SWITCHING.store(false, Relaxed);
                if GetAsyncKeyState(VK_MENU as i32) < 0 {
                    keys(&[0xE8]); // Alt is still down: its release must not open the menu bar of the app we switch to
                }
                alt_done(false);
            }
        }
        WM_MBUTTONUP => { if let Some(k) = at() { alt_close(k); } }
        WM_MOUSEWHEEL => alt_tab((wp >> 16) as i16 > 0),
        WM_TIMER if wp == SW_CLIP_TIMER => { ClipCursor(null()); }
        // shortcut: polled, so a touchpad tap under 30 ms can be missed; use a mouse hook if that shows up
        WM_TIMER if wp == SW_OUTSIDE_TIMER => {
            let (p, mut r) = (cursor(), zeroed::<RECT>());
            GetWindowRect(hwnd, &mut r);
            let outside = p.0 < r.left || p.0 >= r.right || p.1 < r.top || p.1 >= r.bottom;
            // the Task View button closes it itself: closing here too would let its release open the grid again
            if outside && HOT.get() != TASKVIEW && thumbs::mouse_down() {
                SWITCHING.store(false, Relaxed);
                alt_done(true);
            }
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::per_monitor;
    use std::cell::Cell;

    // windows are numbers, monitors letters: 'P' the primary, 'S' a secondary
    fn on(wins: &[(u32, char)], foreground: Option<u32>, pointer: Option<char>) -> (Vec<u32>, Option<char>) {
        let ids: Vec<u32> = wins.iter().map(|w| w.0).collect();
        per_monitor(&ids, foreground, |w| wins.iter().find(|x| x.0 == w).map(|x| x.1), || pointer, true)
    }

    // the pointer must not be asked when the foreground window is listed
    fn on_foreground(wins: &[(u32, char)], foreground: u32) -> (Vec<u32>, Option<char>) {
        let ids: Vec<u32> = wins.iter().map(|w| w.0).collect();
        let asked = Cell::new(false);
        let r = per_monitor(&ids, Some(foreground), |w| wins.iter().find(|x| x.0 == w).map(|x| x.1), || { asked.set(true); Some('P') }, true);
        assert!(!asked.get(), "the pointer was asked although the foreground window is listed");
        r
    }

    #[test]
    fn off_lists_every_window_in_order_without_asking_for_monitors() {
        let wins = [3, 1, 4, 2];
        let r = per_monitor(&wins, Some(3), |_| -> Option<char> { panic!("monitor asked when off") }, || panic!("pointer asked when off"), false);
        assert_eq!(r, (vec![3, 1, 4, 2], None));
        let r = per_monitor(&[] as &[u32], None, |_| -> Option<char> { panic!("monitor asked when off") }, || panic!("pointer asked when off"), false);
        assert_eq!(r, (vec![], None));
    }

    #[test]
    fn foreground_on_the_primary_keeps_its_windows_in_order() {
        let wins = [(1, 'P'), (2, 'S'), (3, 'P'), (4, 'S'), (5, 'P')];
        assert_eq!(on_foreground(&wins, 1), (vec![1, 3, 5], Some('P')));
    }

    #[test]
    fn foreground_alone_on_the_primary_lists_only_itself() {
        let wins = [(1, 'P'), (2, 'S'), (3, 'S')];
        assert_eq!(on_foreground(&wins, 1), (vec![1], Some('P')));
    }

    #[test]
    fn foreground_alone_on_a_secondary_lists_only_itself() {
        let wins = [(1, 'S'), (2, 'P'), (3, 'P')];
        assert_eq!(on_foreground(&wins, 1), (vec![1], Some('S')));
    }

    #[test]
    fn foreground_on_a_secondary_keeps_its_windows_in_order() {
        let wins = [(1, 'S'), (2, 'P'), (3, 'S'), (4, 'P'), (5, 'S')];
        assert_eq!(on_foreground(&wins, 1), (vec![1, 3, 5], Some('S')));
    }

    #[test]
    fn the_pointer_cannot_override_a_listed_foreground() {
        let wins = [(1, 'S'), (2, 'P'), (3, 'S')];
        assert_eq!(on(&wins, Some(1), Some('P')), (vec![1, 3], Some('S')));
        // also when the foreground is not first (no foreground tiering by the caller)
        assert_eq!(on(&wins, Some(3), Some('P')), (vec![1, 3], Some('S')));
    }

    #[test]
    fn unlisted_foreground_takes_the_pointers_monitor_not_the_first_windows() {
        // the desktop or the bar (99) is active, the pointer is on the primary, the first window is on a secondary
        let wins = [(1, 'S'), (2, 'P'), (3, 'S'), (4, 'P')];
        assert_eq!(on(&wins, Some(99), Some('P')), (vec![2, 4], Some('P')));
        assert_eq!(on(&wins, None, Some('P')), (vec![2, 4], Some('P')));
    }

    #[test]
    fn unlisted_foreground_with_nothing_on_the_pointers_monitor_lists_nothing() {
        let wins = [(1, 'S'), (2, 'S')];
        assert_eq!(on(&wins, Some(99), Some('P')), (vec![], Some('P')));
    }

    #[test]
    fn no_windows_list_nothing() {
        assert_eq!(on(&[], Some(99), Some('P')), (vec![], Some('P')));
        assert_eq!(on(&[], None, None), (vec![], None));
    }

    #[test]
    fn an_unknown_monitor_fails_closed() {
        let wins = [(1, 'S'), (2, 'P')];
        // no pointer monitor (cursor and bar monitor both failed)
        assert_eq!(on(&wins, Some(99), None), (vec![], None));
        // the foreground window's monitor is gone (window destroyed): the pointer does not stand in for it
        let ids = [1, 2, 3];
        let r = per_monitor(&ids, Some(1), |w| [(2, 'P'), (3, 'S')].iter().find(|x| x.0 == w).map(|x| x.1), || Some('P'), true);
        assert_eq!(r, (vec![], None));
        // a window without a monitor is never listed
        let r = per_monitor(&ids, Some(2), |w| [(1, 'P'), (2, 'P')].iter().find(|x| x.0 == w).map(|x| x.1), || None, true);
        assert_eq!(r, (vec![1, 2], Some('P')));
    }

    #[test]
    fn the_alt_order_tiers_survive_the_filter() {
        // z-order: a topmost overlay (1) first; the foreground (3) on a secondary, as are 4 and the overlay
        let z = [(1, true, 'S'), (2, false, 'P'), (3, false, 'S'), (4, false, 'S')];
        let order = super::super::alt_order::switcher_order(&z.map(|w| (w.0, w.1)), Some(3));
        let r = per_monitor(&order, Some(3), |w| z.iter().find(|x| x.0 == w).map(|x| x.2), || Some('P'), true);
        assert_eq!(r, (vec![3, 4, 1], Some('S')));
    }
}
