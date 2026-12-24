//! The quick-panel sliders' arithmetic, on its own so the rules can be tested without Windows.

/// The brightness a pointer at `x` picks on a track from `left` spanning `len`, and the level to write when it
/// differs from `last` (the one shown): a drag takes effect as it moves, not only when the button comes up (#558).
pub(crate) fn brightness_at(last: i32, x: i32, left: i32, len: i32) -> (i32, Option<i32>) {
    let f = ((x - left) as f32 / len.max(1) as f32).clamp(0.0, 1.0);
    let v = ((f * 100.0) as i32).max(1); // never 0: a black screen could not be dragged back
    (v, (v != last).then_some(v))
}

/// The volume a pointer at `x` picks on a track from `left` spanning `len`, and the level to write only when it
/// differs from `last` so fast drags avoid redundant audio endpoint COM calls (#1128).
pub(crate) fn volume_at(last: i32, x: i32, left: i32, len: i32) -> (i32, Option<i32>) {
    let f = ((x - left) as f32 / len.max(1) as f32).clamp(0.0, 1.0);
    let v = (f * 100.0).round() as i32;
    (v, (v != last).then_some(v))
}

#[cfg(test)]
mod tests {
    use super::{brightness_at, volume_at};

    #[test]
    fn a_brightness_drag_takes_effect_as_it_moves() {
        assert_eq!(brightness_at(-1, 50, 0, 100), (50, Some(50))); // first press: the level under the pointer
        assert_eq!(brightness_at(50, 75, 0, 100), (75, Some(75))); // moved: written at once (#558)
        assert_eq!(brightness_at(75, 75, 0, 100), (75, None)); // same level: nothing to write
        assert_eq!(brightness_at(75, -20, 0, 100), (1, Some(1))); // left of the track: never 0
        assert_eq!(brightness_at(75, 500, 0, 100), (100, Some(100)));
        assert_eq!(brightness_at(-1, 0, 0, 0), (1, Some(1))); // a 0 px track must not divide by zero
    }

    #[test]
    fn a_volume_drag_skips_unchanged_levels() {
        assert_eq!(volume_at(-1, 50, 0, 100), (50, Some(50)));
        assert_eq!(volume_at(50, 50, 0, 100), (50, None));
        assert_eq!(volume_at(50, 75, 0, 200), (38, Some(38))); // rounded to nearest percent
        assert_eq!(volume_at(38, -20, 0, 100), (0, Some(0)));
        assert_eq!(volume_at(0, 500, 0, 100), (100, Some(100)));
        assert_eq!(volume_at(-1, 0, 0, 0), (0, Some(0)));
    }
}
