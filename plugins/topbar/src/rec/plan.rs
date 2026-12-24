//! Screen recording: sizes, rates, the clock and where its little window goes (pure: host-tested).

pub(crate) type Rt = (i32, i32, i32, i32); // left, top, right, bottom

pub(crate) const FPS: i64 = 30;
pub(crate) const HZ: i64 = 48_000; // sound: 16-bit stereo at this rate
/// Smaller pictures are refused by some graphics cards' encoders.
pub(crate) const MIN_SIDE: i32 = 160;
const MAX_W: i32 = 4096; // H.264 level 5.2, what Windows' own encoder takes
const MAX_H: i32 = 2304;

/// `r` at least MIN_SIDE a side (grown around its middle) and inside `bounds`.
pub(crate) fn grow(r: Rt, bounds: Rt) -> Rt {
    let side = |a: i32, b: i32, lo: i32, hi: i32| {
        let len = (b - a).max(MIN_SIDE).min(hi - lo);
        let from = (a + (b - a - len) / 2).clamp(lo, hi - len);
        (from, from + len)
    };
    let (l, rr) = side(r.0, r.2, bounds.0, bounds.2);
    let (t, b) = side(r.1, r.3, bounds.1, bounds.3);
    (l, t, rr, b)
}

/// The video's size for a region: even sides (H.264 wants them), scaled down when it is over the encoder's limit.
pub(crate) fn video_size(w: i32, h: i32) -> (i32, i32) {
    let k = (MAX_W as f64 / w as f64).min(MAX_H as f64 / h as f64).min(1.0);
    let even = |v: i32| ((v as f64 * k) as i32 & !1).max(2);
    (even(w), even(h))
}

/// Bits per second for a picture of this size: sharp text without huge files.
pub(crate) fn bitrate(w: i32, h: i32) -> u32 {
    (w as i64 * h as i64 * FPS / 10).clamp(2_000_000, 25_000_000) as u32
}

const GAP: i64 = 30_000_000; // 3 s

/// Time in the recording, in 100 ns. A gap (the computer slept) is left out: nobody wants hours of a still picture.
#[derive(Default)]
pub(crate) struct Clock {
    last: i64,
    now: i64,
}

impl Clock {
    /// `real`: time since the start as the system counts it. Returns the time in the recording.
    pub(crate) fn tick(&mut self, real: i64) -> i64 {
        let d = real - self.last;
        self.last = real;
        if (0..GAP).contains(&d) {
            self.now += d;
        }
        self.now
    }
}

/// Windows delivers no sound while nothing plays, so the hole is filled with silence: how many sound frames to add at
/// time `now` (100 ns) when `written` are there. A short lag is only what is still on its way.
pub(crate) fn silence(now: i64, written: i64) -> i64 {
    let behind = now * HZ / 10_000_000 - written;
    if behind > HZ * 70 / 1000 { behind - HZ * 20 / 1000 } else { 0 }
}

/// "0:07", "12:30", "1:02:03".
pub(crate) fn time_text(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Where the window with the time and Stop goes: under the recorded region, above it when there is no room, else inside it
/// at the bottom. It never leaves the monitor's work area.
pub(crate) fn pill_at(r: Rt, work: Rt, w: i32, h: i32, gap: i32) -> (i32, i32) {
    let x = (r.0 + (r.2 - r.0 - w) / 2).clamp(work.0 + gap, (work.2 - w - gap).max(work.0 + gap));
    let y = if r.3 + gap + h <= work.3 {
        r.3 + gap
    } else if r.1 - gap - h >= work.1 {
        r.1 - gap - h
    } else {
        r.3.min(work.3) - gap - h
    };
    (x, y.max(work.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: Rt = (0, 0, 1920, 1080);

    #[test]
    fn a_small_region_grows_inside_the_screen() {
        assert_eq!(grow((100, 100, 500, 400), MON), (100, 100, 500, 400));
        assert_eq!(grow((100, 100, 120, 400), MON), (30, 100, 190, 400));
        assert_eq!(grow((0, 1070, 20, 1080), MON), (0, 920, 160, 1080));
        assert_eq!(grow((-1900, 10, -1890, 20), (-1920, 0, 0, 1080)), (-1920, 0, -1760, 160));
    }

    #[test]
    fn video_sides_are_even_and_within_the_encoder() {
        assert_eq!(video_size(1920, 1080), (1920, 1080));
        assert_eq!(video_size(641, 333), (640, 332));
        assert_eq!(video_size(5120, 2880), (4096, 2304));
        assert_eq!(video_size(1440, 2560), (1296, 2304));
    }

    #[test]
    fn bitrate_follows_the_size_within_limits() {
        assert_eq!(bitrate(160, 160), 2_000_000);
        assert_eq!(bitrate(1920, 1080), 6_220_800);
        assert_eq!(bitrate(4096, 2304), 25_000_000);
    }

    #[test]
    fn the_clock_leaves_sleep_out() {
        let mut c = Clock::default();
        assert_eq!(c.tick(0), 0);
        assert_eq!(c.tick(10_000_000), 10_000_000);
        assert_eq!(c.tick(36_000_000_000), 10_000_000); // an hour asleep
        assert_eq!(c.tick(36_010_000_000), 20_000_000);
    }

    #[test]
    fn silence_fills_holes_but_not_the_usual_lag() {
        assert_eq!(silence(10_000_000, HZ), 0);
        assert_eq!(silence(10_000_000, HZ - 2400), 0); // 50 ms behind
        assert_eq!(silence(10_000_000, 0), HZ - 960); // nothing played for a second
        assert_eq!(silence(10_000_000, HZ * 2), 0);
    }

    #[test]
    fn time_reads_like_a_player() {
        assert_eq!(time_text(7), "0:07");
        assert_eq!(time_text(750), "12:30");
        assert_eq!(time_text(3723), "1:02:03");
    }

    #[test]
    fn the_pill_stays_out_of_the_region_when_it_can() {
        let work = (0, 0, 1920, 1032);
        assert_eq!(pill_at((100, 100, 500, 400), work, 200, 40, 10), (200, 410));
        assert_eq!(pill_at((100, 600, 500, 1030), work, 200, 40, 10), (200, 550));
        assert_eq!(pill_at(MON, work, 200, 40, 10), (860, 982)); // the whole screen: inside, above the bar
        assert_eq!(pill_at((0, 100, 160, 400), work, 200, 40, 10), (10, 410)); // at the edge
    }
}
