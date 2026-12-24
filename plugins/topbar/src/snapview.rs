//! Drag-to-edge snap (snap_proc in snap.rs): the rule that decides where a dropped window goes, and a translucent
//! rectangle that shows that place while the window is still being dragged, before the button is released (as Windows
//! does). The drop and the preview both ask `edge_target`, so the preview always shows what the drop will do.
//! topbar is only system aware: on a monitor whose scale differs from the primary's, its coordinates are scaled
//! (virtualized). The rule therefore runs in a per-monitor (PMv2) scope, where the cursor, the monitors and the target
//! are all in physical pixels; the preview window is per-monitor aware too.
use super::*;
use windows_sys::Win32::{
    Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmGetColorizationColor},
    UI::HiDpi::{DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext},
};

/// RECT as a tuple: windows-sys gives it neither PartialEq nor Debug.
type Rt = (i32, i32, i32, i32);

fn t(r: RECT) -> Rt {
    (r.left, r.top, r.right, r.bottom)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Edge {
    /// top edge: maximized (the preview shows the work area)
    Max,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Four corners tile the corresponding quarter of the work area. The top and side bands retain their existing
/// maximize and half-screen behavior away from corners. Use this rule for both the preview and the drop.
pub(crate) fn edge_rule(pt: POINT, m: RECT, a: RECT) -> Option<(Edge, RECT)> {
    let mid_x = a.left + (a.right - a.left) / 2;
    let mid_y = a.top + (a.bottom - a.top) / 2;
    let left_edge = pt.x <= m.left + 1;
    let right_edge = pt.x >= m.right - 2;
    let top_edge = pt.y <= m.top + 1;
    let bottom_edge = pt.y >= m.bottom - 2;
    let r = |left, top, right, bottom| RECT { left, top, right, bottom };
    match (left_edge, right_edge, top_edge, bottom_edge) {
        (true, _, true, _) => Some((Edge::TopLeft, r(a.left, a.top, mid_x, mid_y))),
        (_, true, true, _) => Some((Edge::TopRight, r(mid_x, a.top, a.right, mid_y))),
        (true, _, _, true) => Some((Edge::BottomLeft, r(a.left, mid_y, mid_x, a.bottom))),
        (_, true, _, true) => Some((Edge::BottomRight, r(mid_x, mid_y, a.right, a.bottom))),
        (_, _, true, _) => Some((Edge::Max, a)),
        (true, _, _, _) => Some((Edge::Left, r(a.left, a.top, mid_x, a.bottom))),
        (_, true, _, _) => Some((Edge::Right, r(mid_x, a.top, a.right, a.bottom))),
        _ => None,
    }
}

/// `edge_rule` for a window: only a resizable window that is not maximized snaps.
pub(crate) fn decide(pt: POINT, m: RECT, a: RECT, resizable: bool, maximized: bool) -> Option<(Edge, RECT)> {
    if !resizable || maximized {
        return None;
    }
    edge_rule(pt, m, a)
}

/// The pointer must stay on one target this long before the preview appears: a slow drag across the shared edge of two
/// monitors passes through both bands and must not flash.
pub(crate) const DWELL_MS: u64 = 150;
/// A drag never lasts this long: the preview gives up (it must never stay on screen).
pub(crate) const CAP_MS: u64 = 120_000;
/// The preview sits this far inside the target, like Windows'.
pub(crate) const INSET: i32 = 8;
const TICK_MS: u32 = 16;
const TIMER: usize = 1;
/// Opacity of the whole preview (fill and border).
const ALPHA: u8 = 0x70;

pub(crate) fn inset(r: RECT, d: i32) -> RECT {
    RECT { left: r.left + d, top: r.top + d, right: r.right - d, bottom: r.bottom - d }
}

/// The preview's memory between ticks: the target the pointer is on and since when.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Dwell {
    on: Option<(Edge, Rt, u64)>,
}

/// One tick of the preview: the target under the pointer now (None: on no edge, or no snap for this window) and the time
/// in ms. Returns the rectangle to show, or None to hide. A new or changed target starts the dwell again.
pub(crate) fn tick(d: &mut Dwell, target: Option<(Edge, RECT)>, now: u64) -> Option<RECT> {
    let Some((e, r)) = target else {
        d.on = None;
        return None;
    };
    let since = match d.on {
        Some((pe, pr, s)) if pe == e && pr == t(r) => s,
        _ => now,
    };
    d.on = Some((e, t(r), since));
    (now.saturating_sub(since) >= DWELL_MS).then(|| inset(r, INSET))
}

/// Should the preview keep running? `age`: ms since the drag started; `exists`: the window is still there; `moving`: its
/// thread is still in the move/size loop; `hung`: it stopped answering.
pub(crate) fn alive(age: u64, exists: bool, moving: bool, hung: bool) -> bool {
    age <= CAP_MS && exists && moving && !hung
}

/// A per-monitor DPI scope on this thread: physical pixels until it is dropped.
struct Pmv2(DPI_AWARENESS_CONTEXT);

impl Pmv2 {
    unsafe fn enter() -> Pmv2 {
        Pmv2(SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2))
    }
}

impl Drop for Pmv2 {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

/// The pointer, its monitor and that monitor's work area, in physical pixels.
unsafe fn here() -> Option<(POINT, RECT, RECT)> {
    let _pm = Pmv2::enter();
    let mut pt: POINT = zeroed();
    if GetCursorPos(&mut pt) == 0 {
        return None;
    }
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    (GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut mi) != 0).then_some((pt, mi.rcMonitor, mi.rcWork))
}

/// Where a drop of window `w` with the pointer where it is now would put it, in physical pixels (None: no snap).
pub(crate) unsafe fn edge_target(w: HWND) -> Option<(Edge, RECT)> {
    if crate::opt(crate::Opt::NoDragSnap) != 0 {
        return None;
    }
    let (pt, m, a) = here()?;
    decide(pt, m, a, GetWindowLongW(w, GWL_STYLE) as u32 & WS_THICKFRAME != 0, IsZoomed(w) != 0)
}

/// Puts window `w`'s rectangle on `r` (physical pixels), as the drop always has (the full rectangle, not the frame).
pub(crate) unsafe fn put(w: HWND, r: RECT) {
    let _pm = Pmv2::enter();
    SetWindowPos(w, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
}

thread_local! {
    static PREVIEW: Cell<HWND> = const { Cell::new(null_mut()) };
    /// the dragged window and when its drag started (GetTickCount64)
    static DRAG: Cell<Option<(isize, u64)>> = const { Cell::new(None) };
    static DWELL: Cell<Dwell> = const { Cell::new(Dwell { on: None }) };
    /// what the preview shows now: the window it sits under and the rectangle
    static SHOWN: Cell<Option<(isize, Rt)>> = const { Cell::new(None) };
}

/// The preview window, made once (per-monitor aware, click-through, never active, no taskbar button).
unsafe fn window() -> HWND {
    let p = PREVIEW.get();
    if !p.is_null() && IsWindow(p) != 0 {
        return p;
    }
    let _pm = Pmv2::enter();
    let cls = wide("winrust_snap_preview");
    let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: GetModuleHandleW(null()), lpszClassName: cls.as_ptr(), ..zeroed() };
    RegisterClassW(&wc); // fails harmlessly when already registered
    let p = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        cls.as_ptr(),
        null(),
        WS_POPUP,
        0,
        0,
        0,
        0,
        null_mut(),
        null_mut(),
        wc.hInstance,
        null(),
    );
    if p.is_null() {
        return p;
    }
    SetLayeredWindowAttributes(p, 0, ALPHA, LWA_ALPHA);
    let round = DWMWCP_ROUND;
    DwmSetWindowAttribute(p, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &round as *const _ as *const _, size_of::<i32>() as u32);
    PREVIEW.set(p);
    p
}

/// A window starts moving or resizing (EVENT_SYSTEM_MOVESIZESTART): watch it.
pub(crate) unsafe fn start(w: HWND) {
    let p = window();
    if p.is_null() {
        return;
    }
    hide(p);
    DRAG.set(Some((w as isize, GetTickCount64())));
    DWELL.set(Dwell::default());
    SetTimer(p, TIMER, TICK_MS, None);
}

/// The drag ended (or must be given up): the preview goes away and the watch stops.
pub(crate) unsafe fn stop() {
    DRAG.set(None);
    DWELL.set(Dwell::default());
    let p = PREVIEW.get();
    if !p.is_null() {
        KillTimer(p, TIMER);
        hide(p);
    }
}

unsafe fn hide(p: HWND) {
    SHOWN.set(None);
    if IsWindowVisible(p) != 0 {
        ShowWindow(p, SW_HIDE);
    }
}

/// Is `w`'s thread still in its move/size loop?
unsafe fn moving(w: HWND) -> bool {
    let tid = GetWindowThreadProcessId(w, null_mut());
    let mut gi: GUITHREADINFO = zeroed();
    gi.cbSize = size_of::<GUITHREADINFO>() as u32;
    tid != 0 && GetGUIThreadInfo(tid, &mut gi) != 0 && gi.flags & GUI_INMOVESIZE != 0
}

unsafe fn on_tick() {
    let Some((w, t0)) = DRAG.get() else { return stop() };
    let w = w as HWND;
    let now = GetTickCount64();
    let exists = IsWindow(w) != 0;
    if !alive(now.saturating_sub(t0), exists, exists && moving(w), exists && IsHungAppWindow(w) != 0) {
        return stop();
    }
    let target = if IsWindowVisible(w) != 0 { edge_target(w) } else { None };
    let mut d = DWELL.get();
    let r = tick(&mut d, target, now);
    DWELL.set(d);
    match r {
        Some(r) => show_at(w, r),
        None => hide(PREVIEW.get()),
    }
}

/// Shows the preview on `r` (physical pixels), just below window `w` in the z-order (topmost too when `w` is).
pub(crate) unsafe fn show_at(w: HWND, r: RECT) {
    let p = window();
    if p.is_null() || SHOWN.get() == Some((w as isize, t(r))) {
        return;
    }
    let _pm = Pmv2::enter();
    let topmost = |h: HWND| GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
    let top = topmost(w);
    // twice at most: one live run (not reproduced) left the preview below a topmost window without topmost itself
    for _ in 0..2 {
        if top != topmost(p) {
            SetWindowPos(p, if top { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        SetWindowPos(p, w, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
        if top == topmost(p) {
            break;
        }
    }
    if IsWindowVisible(p) == 0 {
        ShowWindow(p, SW_SHOWNOACTIVATE);
    }
    InvalidateRect(p, null(), 0);
    SHOWN.set(Some((w as isize, t(r))));
}

/// The Windows accent colour (COLORREF), or a neutral grey when DWM has none.
unsafe fn accent() -> u32 {
    let (mut c, mut opaque) = (0u32, 0);
    if DwmGetColorizationColor(&mut c, &mut opaque) == 0 {
        rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
    } else {
        rgb(128, 128, 128)
    }
}

unsafe fn paint(h: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(h, &mut ps);
    let mut cr: RECT = zeroed();
    GetClientRect(h, &mut cr);
    let fill = accent();
    let edge = mix(fill, rgb(255, 255, 255), 0.45);
    let dpi = GetDpiForWindow(h).max(96) as i32;
    let (bw, rad) = ((2 * dpi / 96).max(1), 16 * dpi / 96);
    let brush = CreateSolidBrush(fill);
    let pen = CreatePen(PS_INSIDEFRAME, bw, edge);
    let (ob, op) = (SelectObject(dc, brush as _), SelectObject(dc, pen as _));
    RoundRect(dc, cr.left, cr.top, cr.right, cr.bottom, rad, rad);
    SelectObject(dc, ob);
    SelectObject(dc, op);
    DeleteObject(brush as _);
    DeleteObject(pen as _);
    EndPaint(h, &ps);
}

unsafe extern "system" fn proc_(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_TIMER if wp == TIMER => {
            on_tick();
            0
        }
        WM_PAINT => {
            paint(h);
            0
        }
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => DefWindowProcW(h, m, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }
    // two monitors as measured in a PMv2 scope: a 3840x2160 primary at 150 % (bar at the bottom) and a 1440x2560
    // portrait monitor at 125 % to its right
    const PRI: (RECT, RECT) = (RECT { left: 0, top: 0, right: 3840, bottom: 2160 }, RECT { left: 0, top: 0, right: 3840, bottom: 2076 });
    const POR: (RECT, RECT) = (RECT { left: 3840, top: -196, right: 5280, bottom: 2364 }, RECT { left: 3840, top: -196, right: 5280, bottom: 2364 });
    // the same two monitors as topbar (system aware, 144 dpi) sees them: the portrait one scaled by 144/120 = 1.2
    const POR_SYS: (RECT, RECT) = (RECT { left: 4608, top: -235, right: 6336, bottom: 2837 }, RECT { left: 4608, top: -235, right: 6336, bottom: 2837 });

    /// MonitorFromPoint(.., NEAREST) for a list: the monitor holding the point, else the nearest.
    fn pick(mons: &[(RECT, RECT)], pt: POINT) -> (RECT, RECT) {
        let dist = |m: &RECT| {
            let dx = (m.left - pt.x).max(0).max(pt.x - (m.right - 1));
            let dy = (m.top - pt.y).max(0).max(pt.y - (m.bottom - 1));
            dx * dx + dy * dy
        };
        *mons.iter().min_by_key(|(m, _)| dist(m)).unwrap()
    }
    fn at(mons: &[(RECT, RECT)], pt: POINT) -> Option<(Edge, Rt)> {
        let (m, a) = pick(mons, pt);
        decide(pt, m, a, true, false).map(|(e, r)| (e, t(r)))
    }

    #[test]
    fn primary_edges_snap_in_its_work_area() {
        let mons = [PRI, POR];
        assert_eq!(at(&mons, p(1000, 0)), Some((Edge::Max, (0, 0, 3840, 2076))));
        assert_eq!(at(&mons, p(1000, 1)), Some((Edge::Max, (0, 0, 3840, 2076))));
        assert_eq!(at(&mons, p(1000, 2)), None);
        assert_eq!(at(&mons, p(0, 900)), Some((Edge::Left, (0, 0, 1920, 2076))));
        assert_eq!(at(&mons, p(1, 900)), Some((Edge::Left, (0, 0, 1920, 2076))));
        assert_eq!(at(&mons, p(2, 900)), None);
        assert_eq!(at(&mons, p(3838, 900)), Some((Edge::Right, (1920, 0, 3840, 2076))));
        assert_eq!(at(&mons, p(3839, 900)), Some((Edge::Right, (1920, 0, 3840, 2076))));
        assert_eq!(at(&mons, p(3837, 900)), None);
    }

    #[test]
    fn four_corners_partition_an_odd_work_area_on_a_negative_monitor() {
        let m = RECT { left: -1600, top: -850, right: 1, bottom: 51 };
        let a = RECT { left: -1570, top: -841, right: -3, bottom: 12 };
        let mons = [(m, a)];
        assert_eq!(at(&mons, p(-1600, -850)), Some((Edge::TopLeft, (-1570, -841, -787, -415))));
        assert_eq!(at(&mons, p(0, -850)), Some((Edge::TopRight, (-787, -841, -3, -415))));
        assert_eq!(at(&mons, p(-1600, 50)), Some((Edge::BottomLeft, (-1570, -415, -787, 12))));
        assert_eq!(at(&mons, p(0, 50)), Some((Edge::BottomRight, (-787, -415, -3, 12))));
        assert_eq!(at(&mons, p(-800, -850)), Some((Edge::Max, t(a))));
        assert_eq!(at(&mons, p(0, -400)), Some((Edge::Right, (-787, -841, -3, 12))));
        assert_eq!(at(&mons, p(-800, 50)), None);
        assert_eq!(at(&mons, p(-1599, -848)), Some((Edge::Left, (-1570, -841, -787, 12))));
    }

    #[test]
    fn portrait_monitor_with_negative_coordinates() {
        let mons = [PRI, POR];
        assert_eq!(at(&mons, p(4500, -196)), Some((Edge::Max, (3840, -196, 5280, 2364))));
        assert_eq!(at(&mons, p(4500, -195)), Some((Edge::Max, (3840, -196, 5280, 2364))));
        assert_eq!(at(&mons, p(4500, -194)), None);
        assert_eq!(at(&mons, p(3840, 100)), Some((Edge::Left, (3840, -196, 4560, 2364))));
        assert_eq!(at(&mons, p(3841, -100)), Some((Edge::Left, (3840, -196, 4560, 2364))));
        assert_eq!(at(&mons, p(3842, 100)), None);
        assert_eq!(at(&mons, p(5279, 2000)), Some((Edge::Right, (4560, -196, 5280, 2364))));
        assert_eq!(at(&mons, p(5278, 2000)), Some((Edge::Right, (4560, -196, 5280, 2364))));
        assert_eq!(at(&mons, p(5277, 2000)), None);
    }

    #[test]
    fn fixed_size_and_maximized_windows_never_snap() {
        let (m, a) = PRI;
        for pt in [p(1000, 0), p(0, 900), p(3839, 900)] {
            assert!(decide(pt, m, a, false, false).is_none());
            assert!(decide(pt, m, a, true, true).is_none());
            assert!(decide(pt, m, a, true, false).is_some());
        }
        let mut d = Dwell::default();
        for i in 0..20 {
            assert_eq!(tick(&mut d, decide(p(0, 900), m, a, false, false), i * 16).map(t), None);
        }
    }

    #[test]
    fn the_preview_waits_for_the_dwell_and_shows_the_inset_target() {
        let (m, a) = PRI;
        let mut d = Dwell::default();
        let left = decide(p(0, 900), m, a, true, false);
        assert_eq!(tick(&mut d, left, 1000).map(t), None);
        assert_eq!(tick(&mut d, left, 1000 + DWELL_MS - 1).map(t), None);
        assert_eq!(tick(&mut d, left, 1000 + DWELL_MS).map(t), Some((8, 8, 1912, 2068)));
        // off the edge: hidden at once; back on it: the dwell starts again
        assert_eq!(tick(&mut d, None, 1200).map(t), None);
        assert_eq!(tick(&mut d, left, 1216).map(t), None);
        assert_eq!(tick(&mut d, left, 1216 + DWELL_MS).map(t), Some((8, 8, 1912, 2068)));
        // A corner and the center of the top edge are distinct targets.
        let corner = decide(p(0, 0), m, a, true, false);
        assert_eq!(tick(&mut d, corner, 1300).map(t), None);
        assert_eq!(tick(&mut d, corner, 1300 + DWELL_MS).map(t), Some((8, 8, 1912, 1030)));
        let top = decide(p(1000, 0), m, a, true, false);
        assert_eq!(tick(&mut d, top, 1500).map(t), None);
        assert_eq!(tick(&mut d, top, 1500 + DWELL_MS).map(t), Some((8, 8, 3832, 2068)));
    }

    #[test]
    fn crossing_the_shared_edge_does_not_flash_but_a_pause_there_does() {
        let mons = [PRI, POR];
        let tick_at = |d: &mut Dwell, x: i32, now: u64| {
            let pt = p(x, 900);
            let (m, a) = pick(&mons, pt);
            tick(d, decide(pt, m, a, true, false), now).map(t)
        };
        // a slow drag, 1 px every 16 ms tick, from the primary to the portrait monitor: 4 ticks in the bands, nothing shown
        let mut d = Dwell::default();
        for (i, x) in (3830..3850).enumerate() {
            assert_eq!(tick_at(&mut d, x, i as u64 * 16), None, "x {x}");
        }
        // the same drag resting 200 ms on the primary's last pixel: its right half, then the portrait's left half after
        // its own dwell (never both at once, never the old one on the new monitor)
        let mut d = Dwell::default();
        let mut now = 0;
        let mut seen = Vec::new();
        for x in 3830..3850 {
            let stay = if x == 3839 || x == 3840 { 200 } else { 16 };
            let end = now + stay;
            while now < end {
                if let Some(r) = tick_at(&mut d, x, now)
                    && seen.last().map(|s: &(i32, Rt)| s.1) != Some(r)
                {
                    seen.push((x, r));
                }
                now += 16;
            }
        }
        let rects: Vec<_> = seen.iter().map(|&(_, r)| r).collect();
        assert_eq!(rects, vec![(1928, 8, 3832, 2068), (3848, -188, 4552, 2356)]);
        assert_eq!(seen[0].0, 3839);
        assert_eq!(seen[1].0, 3840);
    }

    #[test]
    fn system_aware_rectangles_are_not_mixed_with_physical_ones() {
        // topbar's own (system-aware) view of the portrait monitor starts at x 4608, physical x 3840. A
        // physical pointer on the portrait's left edge against those rectangles lands on the primary's right edge: the
        // wrong monitor. That is why edge_target reads pointer and monitors in one PMv2 scope.
        let mixed = [PRI, POR_SYS];
        assert_eq!(at(&mixed, p(3840, 900)), Some((Edge::Right, (1920, 0, 3840, 2076))));
        let physical = [PRI, POR];
        assert_eq!(at(&physical, p(3840, 900)), Some((Edge::Left, (3840, -196, 4560, 2364))));
        // and the drop lands where today's system-aware drop put it: its target, scaled back by 120/144, is the same
        // half within a pixel
        let (_, old) = at(&mixed, p(4608, 900)).unwrap();
        assert_eq!(old, (4608, -235, 5472, 2837));
        let back = |v: i32| (v as f64 * 120.0 / 144.0).round() as i32;
        let (l, tp, rt, b) = (back(old.0), back(old.1), back(old.2), back(old.3));
        let new = (3840, -196, 4560, 2364);
        assert!((l - new.0).abs() <= 1 && (tp - new.1).abs() <= 1 && (rt - new.2).abs() <= 1 && (b - new.3).abs() <= 1, "{:?}", (l, tp, rt, b));
    }

    #[test]
    fn the_watch_gives_up() {
        assert!(alive(0, true, true, false));
        assert!(alive(CAP_MS, true, true, false));
        assert!(!alive(CAP_MS + 1, true, true, false));
        assert!(!alive(10, false, false, false));
        assert!(!alive(10, true, false, false));
        assert!(!alive(10, true, true, true));
    }

    /// Live: shows the preview for every target on every monitor under a scratch window of this test, in a process that
    /// is system aware like topbar, and measures it from a screen copy. Never activates anything and never moves the
    /// pointer. SNAPVIEW_OUT = a folder for the captures (BMP, reduced) and the log.
    /// cargo test -p topbar --release live_preview -- --ignored --nocapture --test-threads=1
    #[test]
    #[ignore]
    fn live_preview() {
        unsafe { live::run() }
    }

    mod live {
        use super::super::*;
        use std::fmt::Write as _;

        struct Shot {
            rect: RECT,
            px: Vec<u32>,
        }

        impl Shot {
            /// A screen copy (BitBlt from the screen, physical pixels).
            unsafe fn take(rect: RECT) -> Shot {
                let _pm = Pmv2::enter();
                let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
                let sdc = GetDC(null_mut());
                let mdc = CreateCompatibleDC(sdc);
                let bmp = CreateCompatibleBitmap(sdc, w, h);
                let old = SelectObject(mdc, bmp as _);
                BitBlt(mdc, 0, 0, w, h, sdc, rect.left, rect.top, SRCCOPY);
                SelectObject(mdc, old);
                let mut bi: BITMAPINFO = zeroed();
                bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..zeroed() };
                let mut px = vec![0u32; (w * h) as usize];
                GetDIBits(mdc, bmp, 0, h as u32, px.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
                DeleteObject(bmp as _);
                DeleteDC(mdc);
                ReleaseDC(null_mut(), sdc);
                Shot { rect, px }
            }
            fn at(&self, x: i32, y: i32) -> u32 {
                let w = self.rect.right - self.rect.left;
                self.px[((y - self.rect.top) * w + (x - self.rect.left)) as usize] & 0xFF_FFFF
            }
            /// Saved at a quarter of its size as a 24-bit BMP.
            fn save(&self, path: &std::path::Path) {
                let (w, h) = ((self.rect.right - self.rect.left) / 4, (self.rect.bottom - self.rect.top) / 4);
                let row = (w * 3 + 3) & !3;
                let mut b = Vec::with_capacity((54 + row * h) as usize);
                let le = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
                b.extend_from_slice(b"BM");
                le(&mut b, (54 + row * h) as u32);
                le(&mut b, 0);
                le(&mut b, 54);
                le(&mut b, 40);
                le(&mut b, w as u32);
                le(&mut b, h as u32);
                b.extend_from_slice(&1u16.to_le_bytes());
                b.extend_from_slice(&24u16.to_le_bytes());
                for _ in 0..6 {
                    le(&mut b, 0);
                }
                for y in (0..h).rev() {
                    let start = b.len();
                    for x in 0..w {
                        let c = self.at(self.rect.left + x * 4, self.rect.top + y * 4);
                        b.extend_from_slice(&[c as u8, (c >> 8) as u8, (c >> 16) as u8]);
                    }
                    b.resize(start + row as usize, 0);
                }
                let _ = std::fs::write(path, b);
            }
        }

        fn differs(a: u32, b: u32) -> bool {
            let ch = |s: u32| ((a >> s) & 255).abs_diff((b >> s) & 255);
            ch(0) + ch(8) + ch(16) > 24
        }

        /// The changed run through `mid` along a row (y fixed) or a column (x fixed) of the two copies, within
        /// `from..to`: it ends where 6 pixels in a row are unchanged (other changes on the screen further along that line,
        /// the user's own work, do not count).
        fn span(a: &Shot, b: &Shot, fixed: i32, mid: i32, from: i32, to: i32, row: bool) -> Option<(i32, i32)> {
            let ch = |v: i32| if row { differs(a.at(v, fixed), b.at(v, fixed)) } else { differs(a.at(fixed, v), b.at(fixed, v)) };
            if !ch(mid) {
                return None;
            }
            let walk = |step: i32| {
                let (mut v, mut last, mut gap) = (mid, mid, 0);
                while gap < 6 && v + step >= from && v + step < to {
                    v += step;
                    if ch(v) { (last, gap) = (v, 0) } else { gap += 1 }
                }
                last
            };
            Some((walk(-1), walk(1) + 1))
        }

        /// Class name and process id of a window, for the log.
        unsafe fn who(h: HWND) -> String {
            let mut c = [0u16; 64];
            let n = GetClassNameW(h, c.as_mut_ptr(), 64).max(0) as usize;
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid);
            format!("{} pid {pid}{}", String::from_utf16_lossy(&c[..n]), if pid == std::process::id() { " (this test)" } else { "" })
        }

        unsafe fn pump(ms: u64) {
            let end = GetTickCount64() + ms;
            while GetTickCount64() < end {
                let mut m: MSG = zeroed();
                while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> windows_sys::core::BOOL {
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(m, &mut mi);
            (*(l as *mut Vec<(RECT, RECT)>)).push((mi.rcMonitor, mi.rcWork));
            1
        }

        pub(super) unsafe fn run() {
            SetProcessDPIAware(); // like topbar: system aware
            let out = std::env::var_os("SNAPVIEW_OUT").map(PathBuf::from);
            let mut log = String::new();
            let mut fails = 0;
            let mons = {
                let _pm = Pmv2::enter();
                let mut v: Vec<(RECT, RECT)> = Vec::new();
                EnumDisplayMonitors(null_mut(), null(), Some(collect), &mut v as *mut _ as LPARAM);
                v
            };
            let _ = writeln!(log, "monitors (PMv2): {:?}", mons.iter().map(|&(m, a)| (t(m), t(a))).collect::<Vec<_>>());
            // the scratch "dragged" window: created system aware, like most apps' windows would be to topbar
            let cls = wide("snapview_test");
            let wc = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: GetModuleHandleW(null()), lpszClassName: cls.as_ptr(), hbrBackground: GetStockObject(WHITE_BRUSH) as _, ..zeroed() };
            RegisterClassW(&wc);
            let scratch = CreateWindowExW(0, cls.as_ptr(), cls.as_ptr(), WS_OVERLAPPEDWINDOW, 0, 0, 300, 200, null_mut(), null_mut(), wc.hInstance, null());
            let fg0 = GetForegroundWindow();
            for (mi, &(m, a)) in mons.iter().enumerate() {
                // the scratch window in the bottom-right corner of the work area, away from the scan lines
                {
                    let _pm = Pmv2::enter();
                    SetWindowPos(scratch, null_mut(), a.right - 420, a.bottom - 320, 300, 200, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                ShowWindow(scratch, SW_SHOWNOACTIVATE);
                pump(300);
                let cy = (m.top + m.bottom) / 2;
                for (name, pt) in [("top", POINT { x: (m.left + m.right) / 2, y: m.top }), ("left", POINT { x: m.left, y: cy }), ("right", POINT { x: m.right - 1, y: cy })] {
                    let (_, target) = edge_rule(pt, m, a).expect("an edge point");
                    let want = inset(target, INSET);
                    stop(); // the previous target's preview must not be in the copy taken before
                    pump(200);
                    let before = Shot::take(m);
                    show_at(scratch, want);
                    pump(250);
                    let after = Shot::take(m);
                    let p = PREVIEW.get();
                    let mut wr: RECT = zeroed();
                    {
                        let _pm = Pmv2::enter();
                        GetWindowRect(p, &mut wr);
                    }
                    // measured from the copies: a row a quarter down and a column a quarter across the preview
                    let (qy, qx) = (want.top + (want.bottom - want.top) / 4, want.left + (want.right - want.left) / 4);
                    let h = span(&before, &after, qy, (want.left + want.right) / 2, m.left, m.right, true);
                    let v = span(&before, &after, qx, (want.top + want.bottom) / 2, m.top, m.bottom, false);
                    let measured = h.zip(v).map(|((l, r), (tp, b))| (l, tp, r, b));
                    let corner = differs(before.at(want.left, want.top), after.at(want.left, want.top));
                    let inner = differs(before.at(want.left + 24, want.top + 24), after.at(want.left + 24, want.top + 24));
                    let hit = {
                        let _pm = Pmv2::enter();
                        WindowFromPoint(POINT { x: qx, y: qy })
                    };
                    let below = GetWindow(scratch, GW_HWNDNEXT);
                    let fg = GetForegroundWindow();
                    let topmost = GetWindowLongW(p, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
                    let ok = measured == Some(t(want)) && t(wr) == t(want) && fg != p && hit != p && below == p && !topmost && inner;
                    if !ok {
                        fails += 1;
                    }
                    let _ = writeln!(
                        log,
                        "mon {mi} {name:<5} target {:?} want {:?} window {:?} measured {:?} corner-pixel changed {corner} inner changed {inner} \
                         foreground-is-preview {} hit-is-preview {} below-scratch-is-preview {} topmost {topmost} -> {}",
                        t(target), t(want), t(wr), measured, fg == p, hit == p, below == p, if ok { "OK" } else { "FAIL" }
                    );
                    if let Some(dir) = &out {
                        after.save(&dir.join(format!("snap-preview-mon{mi}-{name}.bmp")));
                    }
                }
                stop();
                pump(100);
            }
            // a topmost dragged window: the preview goes topmost, still just below it
            {
                let _pm = Pmv2::enter();
                SetWindowPos(scratch, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            let (m, a) = mons[0];
            let want = inset(edge_rule(POINT { x: m.left, y: (m.top + m.bottom) / 2 }, m, a).unwrap().1, INSET);
            show_at(scratch, want);
            pump(200);
            let p = PREVIEW.get();
            let (topmost, below) = (GetWindowLongW(p, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0, GetWindow(scratch, GW_HWNDNEXT));
            let st = GetWindowLongW(scratch, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            let ok = st && topmost && below == p;
            fails += !ok as i32;
            let _ = writeln!(log, "topmost dragged window (scratch topmost {st}): preview topmost {topmost}, just below it {} -> {}", below == p, if ok { "OK" } else { "FAIL" });
            stop();
            pump(100);
            let ok = IsWindowVisible(p) == 0;
            fails += !ok as i32;
            let _ = writeln!(log, "after stop: preview visible {} -> {}", !ok, if ok { "OK" } else { "FAIL" });
            // the guard: a watch on a window that is not in a move/size loop gives up at its first tick
            start(scratch);
            pump(200);
            let ok = DRAG.get().is_none() && IsWindowVisible(p) == 0;
            fails += !ok as i32;
            let _ = writeln!(log, "watch on a window not being dragged: stopped {} hidden {} -> {}", DRAG.get().is_none(), IsWindowVisible(p) == 0, if ok { "OK" } else { "FAIL" });
            // the foreground may change by the user's hand while this runs: it fails only when it went to this test's windows
            let fg1 = GetForegroundWindow();
            let mut pid = 0;
            GetWindowThreadProcessId(fg1, &mut pid);
            let ok = pid != std::process::id();
            fails += !ok as i32;
            let _ = writeln!(log, "foreground at start {}, at end {} -> {}", who(fg0), who(fg1), if ok { "OK" } else { "FAIL" });
            DestroyWindow(scratch);
            print!("{log}");
            if let Some(dir) = &out {
                let _ = std::fs::write(dir.join("snap-preview-live.log"), &log);
            }
            assert_eq!(fails, 0, "live checks failed");
        }
    }
}
