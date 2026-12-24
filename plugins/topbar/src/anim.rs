//! topbar: easing, hover and press animation, the bar sliding in and out.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

// the dock answers the pointer: in in a fifth of a second, out in a seventh (WinRust's bar keeps its calmer pace).
// The wall-clock slide keeps these per style: same curve, the durations the two styles always had.
const DOCK_SHOW_MS: f32 = 200.0;
const DOCK_HIDE_MS: f32 = 150.0;
const BAR_SHOW_MS: f32 = 380.0;
const BAR_HIDE_MS: f32 = 240.0;
const BAR_TIMER_MS: u32 = 4;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct BarSlide {
    t0: u64,
    p0: f32,
    target: f32,
    show_ms: f32,
    hide_ms: f32,
    last_pos: Option<(i32, i32)>,
}

impl BarSlide {
    fn progress(self, now: u64) -> f32 {
        let span = (self.target - self.p0).abs();
        if span <= f32::EPSILON {
            return self.target;
        }
        let dur = span * if self.target > self.p0 { self.show_ms } else { self.hide_ms };
        let t = (now.saturating_sub(self.t0) as f32 / dur).clamp(0.0, 1.0);
        self.p0 + (self.target - self.p0) * t
    }
}

thread_local! {
    pub(super) static BAR_SLIDE: Cell<Option<BarSlide>> = const { Cell::new(None) };
    pub(super) static PRESS: Cell<(i32, u64)> = const { Cell::new((i32::MIN, 0)) }; // last clicked element and when
}

pub(super) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        (x + (y - x) * t) as u32
    };
    ch(0) | ch(8) << 8 | ch(16) << 16
}

pub(super) fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

static CLOCK_EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
const CLOCK_BASE_MS: u64 = 1_000_000;

/// Monotonic millisecond clock with 1 ms resolution (backed by QueryPerformanceCounter via Instant).
/// Starts above zero so zero-initialized timestamp sentinels never look recent at startup.
pub(super) unsafe fn now_ms() -> u64 {
    CLOCK_BASE_MS + CLOCK_EPOCH.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// Eased 0..1 hover value of one element: glides toward `on` (1) / off (0) instead of jumping. Sets BUSY while it moves,
/// the painter then schedules another frame. With Windows' animation effects off it is there at once.
pub(super) unsafe fn hv(key: i32, on: bool) -> f32 {
    let target = if on { 1.0 } else { 0.0 };
    if !winrust_common::motion::enabled() {
        return target;
    }
    let now = now_ms();
    let v = HV.with_borrow_mut(|m| {
        let e = m.entry(key).or_insert((0.0, now));
        let dt = now.saturating_sub(e.1).min(50) as f32; // a long pause must not make the first frame jump
        e.1 = now;
        let (up, down) = if mac() { (85.0, 150.0) } else { (130.0, 180.0) };
        e.0 = if e.0 < target { (e.0 + dt / up).min(target) } else { (e.0 - dt / down).max(target) };
        e.0
    });
    if v != target {
        BUSY.set(true);
    }
    ease(v)
}

/// Rounded highlight that fades in and out; `from` is the colour it sits on. A click also flashes it in the accent colour.
pub(super) unsafe fn glow(dc: HDC, key: i32, on: bool, r: RECT, from: u32, to: u32, rad: i32) {
    // The notification area is a single selection. Never retain a trail across cells.
    let tray = (TAPP..TAPP + 100).contains(&key);
    let t = if tray { on as u8 as f32 } else { hv(key, on) };
    let p = if tray && !on { 0.0 } else { press_t(key) };
    if t > 0.01 || p > 0.0 {
        fill(dc, r, mix(mix(from, to, t), pal().accent, 0.5 * p), rad);
    }
}

/// Marks `key` as just clicked / dropped on: its highlight flashes and its icon squeezes for a moment.
pub(super) unsafe fn press(key: i32) {
    PRESS.set((key, now_ms()));
}

/// 1.0 right after the click, easing to 0 over 320 ms (keeps the painter running meanwhile). No flash with Windows'
/// animation effects off.
pub(super) unsafe fn press_t(key: i32) -> f32 {
    if !winrust_common::motion::enabled() {
        return 0.0;
    }
    let (k, t0) = PRESS.get();
    let t = now_ms().saturating_sub(t0) as f32 / 320.0;
    if k != key || t >= 1.0 {
        return 0.0;
    }
    BUSY.set(true);
    (1.0 - t) * (1.0 - t)
}

/// How far the bar sits below its place: it rises in at start and drops out of the way (and back) when a fullscreen
/// window takes the screen.
pub(super) fn bar_off() -> i32 {
    // the dock decelerates into place and accelerates away (a pointer at the edge sees it move at once)
    if leans() {
        return 0; // it lies down where it stands
    }
    let p = BAR_P.get();
    let e = if mac_dock() { 1.0 - (1.0 - p) * (1.0 - p) * (1.0 - p) } else { ease(p) };
    ((1.0 - e) * (bar_h() + dock_gap()) as f32) as i32
}

/// The dock gets out of an app's way by lying down into its notch instead of sliding off the screen (the setting).
/// A fullscreen game or video still makes it slide: nothing of it is to be left there.
fn leans() -> bool {
    shelf::on() && !FULLSCREEN.load(Relaxed)
}

/// How far the dock lies down (0 it stands, 1 flat) when its way out or in is `p` done.
pub(crate) fn lie(p: f32) -> f32 {
    (1.0 - p) * (1.0 - p)
}

/// 0 below `a`, 1 above `b`, smooth between.
pub(crate) fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

thread_local! {
    static SLID_ONCE: Cell<bool> = const { Cell::new(false) }; // the dock has slid in before (it has a frame to show)
    pub(super) static EDGE: Cell<(bool, u64)> = const { Cell::new((false, 0)) }; // (the dock hides where it is now, after this many ms): for edge_watch
}

/// The pointer at the screen's edge brings a hidden dock back, and a pointer gone from it sends it away: looked at
/// 50 times a second while either can happen. fs_update's own look, four times a second, made the dock answer up to a
/// quarter of a second late. It only reads the pointer; what lies under the dock is fs_update's to find out.
pub(super) unsafe fn edge_watch(hwnd: HWND) {
    let (hides, delay) = EDGE.get();
    if !hides || FULLSCREEN.load(Relaxed) {
        KillTimer(hwnd, 44);
        EDGE.set((false, delay)); // fs_update starts it again
        return;
    }
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    let (ml, mt, mr, mb) = (crate::barmon::left(), crate::barmon::top(), crate::barmon::left() + crate::barmon::width(), crate::barmon::top() + crate::barmon::height());
    let now = now_ms();
    let on_main = pt.x >= ml && pt.x < mr && pt.y >= mt && pt.y < mb;
    // hidden: the last rows of the screen; shown: anywhere over the dock's strip
    let over = (on_main && (pt.y >= mb - sc(2).max(1) || (pt.y >= mb - bar_h() - dock_gap() && BAR_P.get() > 0.0))) || shelf::under(pt);
    if over || fly::any_open() || tray_in_use() || thumbs::preview_of() != NONE {
        DESK_T.set(now); // (previews close by themselves once the pointer has left them)
    }
    let desk = now.saturating_sub(DESK_T.get()) >= delay;
    if DESK_HIDE.swap(desk, Relaxed) != desk {
        bar_anim(hwnd);
        bar_step(hwnd); // the first step now, not a timer tick later
    }
}

fn slide_durations() -> (f32, f32) {
    if !winrust_common::motion::enabled() { return (1.0, 1.0); } // Windows' animation effects off: there at once
    if mac_dock() { (DOCK_SHOW_MS, DOCK_HIDE_MS) } else { (BAR_SHOW_MS, BAR_HIDE_MS) }
}

pub(super) fn bar_target() -> f32 {
    // hides for a fullscreen game or video, and with "auto-hide" on while the pointer is away (never otherwise: not over the desktop,
    // not in any style) — and the macOS dock while it lies over an app that fills the screen (fs_update sets DESK_HIDE for mac::covered)
    if FULLSCREEN.load(Relaxed) || ((i18n::style::autohide() || mac_dock()) && DESK_HIDE.load(Relaxed)) { 0.0 } else { 1.0 }
}

pub(super) fn bar_sliding() -> bool {
    BAR_SLIDE.get().is_some()
}

pub(super) fn should_start_slide(active: Option<BarSlide>, cur: f32, target: f32) -> bool {
    cur != target && !active.is_some_and(|s| s.target == target)
}

unsafe fn set_hi_res_timer(on: bool) {
    thread_local!(static ACTIVE: Cell<bool> = const { Cell::new(false) });
    if ACTIVE.replace(on) == on {
        return;
    }
    type TimePeriod = unsafe extern "system" fn(u32) -> u32;
    static FNS: std::sync::OnceLock<(Option<TimePeriod>, Option<TimePeriod>)> = std::sync::OnceLock::new();
    let (begin, end) = *FNS.get_or_init(|| {
        let dll = LoadLibraryW(wide("winmm.dll").as_ptr());
        if dll.is_null() {
            return (None, None);
        }
        let load = |name: &[u8]| GetProcAddress(dll, name.as_ptr()).map(|f| std::mem::transmute::<_, TimePeriod>(f));
        (load(b"timeBeginPeriod\0"), load(b"timeEndPeriod\0"))
    });
    if let Some(f) = if on { begin } else { end } {
        f(1);
    }
}

unsafe fn finish_bar_slide(hwnd: HWND) {
    BAR_SLIDE.set(None);
    set_hi_res_timer(false);
    KillTimer(hwnd, 5);
    if WIN_DIRTY.get() {
        SetTimer(hwnd, 8, 1, None);
    }
}

pub(super) unsafe fn bar_anim(hwnd: HWND) {
    let target = bar_target();
    let cur = BAR_P.get();
    if !should_start_slide(BAR_SLIDE.get(), cur, target) {
        if cur == target {
            finish_bar_slide(hwnd);
        }
        return;
    }
    let (show_ms, hide_ms) = slide_durations();
    BAR_SLIDE.set(Some(BarSlide { t0: now_ms(), p0: cur, target, show_ms, hide_ms, last_pos: None }));
    set_hi_res_timer(true);
    SetTimer(hwnd, 5, BAR_TIMER_MS, None);
}

pub(super) unsafe fn bar_step(hwnd: HWND) {
    let target = bar_target();
    let now = now_ms();
    let Some(mut slide) = BAR_SLIDE.get() else {
        KillTimer(hwnd, 5);
        set_hi_res_timer(false);
        return;
    };
    if slide.target != target {
        let (show_ms, hide_ms) = slide_durations();
        slide = BarSlide { t0: now, p0: BAR_P.get(), target, show_ms, hide_ms, last_pos: slide.last_pos };
    }
    let p = slide.progress(now);
    BAR_P.set(p);
    if mac_dock() {
        // lying down or standing up, as far as it has come (before anything is painted: the first frame leans too)
        liquid::tilt(hwnd, if leans() && winrust_common::motion::enabled() { lie(p) } else { 0.0 });
    }
    let shown = p > 0.0 && IsWindowVisible(hwnd) == 0;
    if shown {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    let (px, py) = bar_pos();
    if shown || p == target || slide.last_pos != Some((px, py)) {
        // on top of the other topmost windows only when it comes back, and never while a fullscreen window is up:
        // raising the bar there knocks it out of fullscreen, which then tries again — the bar flapping in and out
        // for no reason (the flicker reports). Sliding away never raises it.
        SetWindowPos(hwnd, HWND_TOPMOST, px, py, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | if shown && !FULLSCREEN.load(Relaxed) { 0 } else { SWP_NOZORDER });
        slide.last_pos = Some((px, py));
    }
    if shown && mac_dock() && !SLID_ONCE.replace(true) {
        // the first time it has no frame to slide in with: drawn before it moves
        liquid::refresh(hwnd);
        RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_UPDATENOW);
    }
    shelf::update(); // the notch comes as the dock goes
    if mac_dock() && (shown || p == target) {
        mac::corner_place(hwnd); // the desktop corner comes and goes with the dock, not a second later
    }
    if p == target {
        finish_bar_slide(hwnd);
        if p == 1.0 && mac_dock() {
            // It came back over something else than it left: the glass looks at what is behind it again. Only now:
            // looking and bending take 50 ms, which the slide used to wait for before its first step.
            liquid::refresh(hwnd);
        }
        InvalidateRect(hwnd, null(), 0); // a bar first painted off screen got no WM_PAINT: per-pixel it would stay blank
        if p == 0.0 {
            ShowWindow(hwnd, SW_HIDE); // not just moved away: a hidden bar cannot cover a game
            mac::corner_hide();
        }
    } else {
        BAR_SLIDE.set(Some(slide));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_slide_tracks_wall_clock_without_frame_cap_or_reset() {
        let slide = BarSlide { t0: 1000, p0: 0.0, target: 1.0, show_ms: 380.0, hide_ms: 240.0, last_pos: None };
        // A 150 ms DWM stall jumps to the real elapsed ratio rather than clamping dt to 50 ms.
        assert!((slide.progress(1190) - 0.5).abs() < 0.01);
        assert_eq!(slide.progress(1380), 1.0);
        // Re-triggering toward the same target while in flight must not reset t0.
        assert!(!should_start_slide(Some(slide), 0.5, 1.0));
        // Reversing mid-slide restarts from the current progress with proportional remaining duration.
        assert!(should_start_slide(Some(slide), 0.5, 0.0));
        let rev = BarSlide { t0: 2000, p0: 0.5, target: 0.0, show_ms: 380.0, hide_ms: 240.0, last_pos: None };
        assert!((rev.progress(2060) - 0.25).abs() < 0.01);
        assert_eq!(rev.progress(2120), 0.0);
        // The dock keeps its faster timing: in in a fifth of a second, out in a seventh.
        let dock = BarSlide { t0: 1000, p0: 0.0, target: 1.0, show_ms: 200.0, hide_ms: 150.0, last_pos: None };
        assert!((dock.progress(1100) - 0.5).abs() < 0.01);
        assert_eq!(dock.progress(1200), 1.0);
        let dock_out = BarSlide { t0: 2000, p0: 1.0, target: 0.0, show_ms: 200.0, hide_ms: 150.0, last_pos: None };
        assert!((dock_out.progress(2075) - 0.5).abs() < 0.01);
        assert_eq!(dock_out.progress(2150), 0.0);
    }

    #[test]
    fn now_ms_is_monotonic_and_non_zero() {
        let a = unsafe { now_ms() };
        let b = unsafe { now_ms() };
        assert!(a >= CLOCK_BASE_MS);
        assert!(b >= a);
    }
}
