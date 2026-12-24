//! Single-finger vertical touch panning (`WM_GESTURE` / `GID_PAN`) for custom-drawn scrollable windows.
//! Windows that draw their own scrollbars have no `WS_VSCROLL`, so `DefWindowProcW` does not scroll them on touch.
//! Handle `WM_GESTURENOTIFY` with [`allow_vertical_pan`] (then fall through to `DefWindowProcW`), and `WM_GESTURE` with
//! [`vertical_pan`], [`vertical_pan_logical`], or [`vertical_pan_steps`] (returning `0` on `Some`, else forwarding to `DefWindowProcW`).
use std::{cell::RefCell, mem::size_of};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::{
        Input::Touch::{CloseGestureInfoHandle, GESTURECONFIG, GESTUREINFO, GID_PAN, GetGestureInfo, HGESTUREINFO, SetGestureConfig},
        WindowsAndMessaging::{GF_BEGIN, GF_END},
    },
};

pub use windows_sys::Win32::UI::WindowsAndMessaging::{WM_GESTURE, WM_GESTURENOTIFY};

const GC_PAN: u32 = 0x0000_0001;
const GC_PAN_WITH_SINGLE_FINGER_VERTICALLY: u32 = 0x0000_0002;
const GC_PAN_WITH_SINGLE_FINGER_HORIZONTALLY: u32 = 0x0000_0004;
const GC_PAN_WITH_GUTTER: u32 = 0x0000_0008;
const GC_PAN_WITH_INERTIA: u32 = 0x0000_0010;

#[derive(Default)]
struct PanState {
    active: Option<(usize, i32)>,
    rem: i32,
}

impl PanState {
    /// Returns vertical scroll delta in physical pixels (positive = finger moved up = scroll down).
    fn pan_px(&mut self, hwnd_key: usize, y: i32, flags: u32) -> i32 {
        let dy = match self.active {
            Some((h, last_y)) if flags & GF_BEGIN == 0 && h == hwnd_key => {
                self.active = Some((hwnd_key, y));
                last_y.saturating_sub(y)
            }
            _ => {
                self.rem = 0;
                self.active = Some((hwnd_key, y));
                0
            }
        };
        if flags & GF_END != 0 {
            self.active = None;
            self.rem = 0;
        }
        dy
    }

    /// Returns vertical scroll delta in 96-DPI logical pixels, accumulating sub-pixel remainders across events.
    fn pan_logical(&mut self, hwnd_key: usize, y: i32, flags: u32, dpi: u32) -> i32 {
        let dpi = dpi.max(96).min(i32::MAX as u32) as i32;
        let prev_rem = self.rem;
        let dy = self.pan_px(hwnd_key, y, flags);
        if dy == 0 {
            return 0;
        }
        let num = (if flags & GF_END != 0 { prev_rem } else { self.rem }).saturating_add(dy.saturating_mul(96));
        let log = num / dpi;
        self.rem = if flags & GF_END != 0 { 0 } else { num - log * dpi };
        log
    }

    /// Accumulates vertical pixel deltas and returns whole steps of `step_px` (positive = scroll down).
    fn pan_steps(&mut self, hwnd_key: usize, y: i32, flags: u32, step_px: i32) -> i32 {
        let step_px = step_px.max(1);
        let prev_rem = self.rem;
        let dy = self.pan_px(hwnd_key, y, flags);
        if dy == 0 {
            return 0;
        }
        let total = if flags & GF_END != 0 { prev_rem.saturating_add(dy) } else { self.rem.saturating_add(dy) };
        let steps = total / step_px;
        self.rem = if flags & GF_END != 0 { 0 } else { total - steps * step_px };
        steps
    }
}

thread_local! {
    static PAN: RefCell<PanState> = RefCell::new(PanState::default());
}

/// Opts `hwnd` into single-finger vertical panning with inertia. Call on `WM_GESTURENOTIFY`, then fall through to
/// `DefWindowProcW` (or `DefSubclassProc`).
///
/// # Safety
/// `hwnd` must be a valid window handle owned by the calling thread.
pub unsafe fn allow_vertical_pan(hwnd: HWND) {
    let cfg = GESTURECONFIG {
        dwID: GID_PAN,
        dwWant: GC_PAN | GC_PAN_WITH_SINGLE_FINGER_VERTICALLY | GC_PAN_WITH_GUTTER | GC_PAN_WITH_INERTIA,
        dwBlock: GC_PAN_WITH_SINGLE_FINGER_HORIZONTALLY,
    };
    unsafe {
        SetGestureConfig(hwnd, 0, 1, &cfg, size_of::<GESTURECONFIG>() as u32);
    }
}

unsafe fn read_pan(lp: LPARAM) -> Option<(i32, u32)> {
    let mut gi: GESTUREINFO = unsafe { std::mem::zeroed() };
    gi.cbSize = size_of::<GESTUREINFO>() as u32;
    if unsafe { GetGestureInfo(lp as HGESTUREINFO, &mut gi) } == 0 || gi.dwID != GID_PAN {
        return None;
    }
    unsafe { CloseGestureInfoHandle(lp as HGESTUREINFO) };
    Some((i32::from(gi.ptsLocation.y), gi.dwFlags))
}

/// Handles a `WM_GESTURE` message if it is `GID_PAN`, returning `Some(dy)` in physical pixels (positive = scroll down).
/// Returns `None` for non-pan gestures without closing the handle so the caller can forward to `DefWindowProcW`.
///
/// # Safety
/// `lp` must be the `LPARAM` (`HGESTUREINFO`) of an active `WM_GESTURE` message for `hwnd`.
pub unsafe fn vertical_pan(hwnd: HWND, lp: LPARAM) -> Option<i32> {
    let (y, flags) = unsafe { read_pan(lp)? };
    Some(PAN.with_borrow_mut(|st| st.pan_px(hwnd as usize, y, flags)))
}

/// Like [`vertical_pan`], but converts physical pixels to 96-DPI logical pixels for windows whose scroll state is logical.
///
/// # Safety
/// `lp` must be the `LPARAM` (`HGESTUREINFO`) of an active `WM_GESTURE` message for `hwnd`.
pub unsafe fn vertical_pan_logical(hwnd: HWND, lp: LPARAM, dpi: u32) -> Option<i32> {
    let (y, flags) = unsafe { read_pan(lp)? };
    Some(PAN.with_borrow_mut(|st| st.pan_logical(hwnd as usize, y, flags, dpi)))
}

/// Like [`vertical_pan`], but accumulates pixels into whole steps of `step_px` (positive = scroll down).
///
/// # Safety
/// `lp` must be the `LPARAM` (`HGESTUREINFO`) of an active `WM_GESTURE` message for `hwnd`.
pub unsafe fn vertical_pan_steps(hwnd: HWND, lp: LPARAM, step_px: i32) -> Option<i32> {
    let (y, flags) = unsafe { read_pan(lp)? };
    Some(PAN.with_borrow_mut(|st| st.pan_steps(hwnd as usize, y, flags, step_px)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertical_pan_tracks_finger_deltas_and_resets_on_end() {
        let mut st = PanState::default();
        assert_eq!(st.pan_px(1, 500, GF_BEGIN), 0);
        // Finger moves up (y decreases) -> positive scroll down
        assert_eq!(st.pan_px(1, 470, 0), 30);
        // Finger moves down (y increases) -> negative scroll up
        assert_eq!(st.pan_px(1, 490, 0), -20);
        // End still reports final delta and clears state
        assert_eq!(st.pan_px(1, 480, GF_END), 10);
        assert!(st.active.is_none());
        // Next gesture without GF_BEGIN re-anchors cleanly without jumping
        assert_eq!(st.pan_px(1, 100, 0), 0);
        assert_eq!(st.pan_px(1, 85, 0), 15);
    }

    #[test]
    fn switching_windows_reanchors_without_jump() {
        let mut st = PanState::default();
        assert_eq!(st.pan_px(1, 500, GF_BEGIN), 0);
        assert_eq!(st.pan_px(2, 100, 0), 0);
        assert_eq!(st.pan_px(2, 80, 0), 20);
    }

    #[test]
    fn pan_logical_scales_physical_pixels_without_dropping_remainder() {
        let mut st = PanState::default();
        assert_eq!(st.pan_logical(1, 300, GF_BEGIN, 144), 0);
        assert_eq!(st.pan_logical(1, 299, 0, 144), 0); // 1px @ 150% -> 96/144
        assert_eq!(st.pan_logical(1, 298, 0, 144), 1); // 2px -> 192/144 = 1, rem 48
        assert_eq!(st.pan_logical(1, 297, 0, 144), 1); // 3px -> 144/144 = 1, rem 0
        assert_eq!(st.pan_logical(1, 297, GF_END, 144), 0);
        assert_eq!(st.rem, 0);

        assert_eq!(st.pan_logical(1, 200, GF_BEGIN, 192), 0);
        assert_eq!(st.pan_logical(1, 180, 0, 192), 10); // 20px @ 200% -> 10 logical px
        assert_eq!(st.pan_logical(1, 180, GF_END, 192), 0);
    }

    #[test]
    fn pan_steps_accumulates_fractional_pixels() {
        let mut st = PanState::default();
        assert_eq!(st.pan_steps(1, 300, GF_BEGIN, 24), 0);
        assert_eq!(st.pan_steps(1, 290, 0, 24), 0); // +10px
        assert_eq!(st.pan_steps(1, 270, 0, 24), 1); // +20px -> 30px = 1 step, 6px rem
        assert_eq!(st.pan_steps(1, 250, 0, 24), 1); // +20px -> 26px = 1 step, 2px rem
        assert_eq!(st.pan_steps(1, 280, 0, 24), -1); // -30px -> -28px = -1 step, -4px rem
        assert_eq!(st.pan_steps(1, 280, GF_END, 24), 0);
        assert_eq!(st.rem, 0);
    }
}
