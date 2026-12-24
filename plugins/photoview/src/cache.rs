//! The picture scaled down to the size it is shown at, kept only while it is still the same picture at that size.
//! A new picture of the same size (a folder of 1024x1024 shots) must not be drawn from the previous one's pixels (#510).

/// Cache key for a WIC-scaled copy: either the whole picture (`src_x = src_y = 0`, `src_w/src_h` = full size)
/// or just the visible viewport slice when the full scaled output would be too large.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScaleKey {
    pub shot: u32,
    pub src_x: i32,
    pub src_y: i32,
    pub src_w: i32,
    pub src_h: i32,
    pub dst_w: i32,
    pub dst_h: i32,
}

impl ScaleKey {
    pub const fn full(shot: u32, sw: i32, sh: i32, dw: i32, dh: i32) -> Self {
        Self { shot, src_x: 0, src_y: 0, src_w: sw, src_h: sh, dst_w: dw, dst_h: dh }
    }
}

#[derive(Default)]
pub struct Scaled {
    key: Option<ScaleKey>,
    px: Vec<u8>,
}

impl Scaled {
    /// The pixels for `key`, if that is exactly what was made last.
    pub fn get(&self, key: ScaleKey) -> Option<&[u8]> {
        (self.key == Some(key)).then_some(self.px.as_slice())
    }

    pub fn set(&mut self, key: ScaleKey, px: Vec<u8>) {
        (self.key, self.px) = (Some(key), px);
    }

    pub fn clear(&mut self) {
        (self.key, self.px) = (None, Vec::new());
    }
}

#[cfg(test)]
mod tests {
    use super::{ScaleKey, Scaled};

    #[test]
    fn the_next_picture_is_not_drawn_from_the_cache_at_the_same_size() {
        let mut s = Scaled::default();
        s.set(ScaleKey::full(1, 2048, 2048, 1024, 1024), vec![1, 2, 3, 4]);
        assert_eq!(s.get(ScaleKey::full(1, 2048, 2048, 1024, 1024)), Some(&[1, 2, 3, 4][..]));
        // the next picture of the folder has the same size: it must be scaled, not shown as the old pixels (#510)
        assert_eq!(s.get(ScaleKey::full(2, 2048, 2048, 1024, 1024)), None);
    }

    #[test]
    fn a_zoom_or_resize_scales_again() {
        let mut s = Scaled::default();
        s.set(ScaleKey::full(7, 1600, 1200, 800, 600), vec![9; 4]);
        assert_eq!(s.get(ScaleKey::full(7, 1600, 1200, 800, 600)).map(<[u8]>::len), Some(4));
        assert_eq!(s.get(ScaleKey::full(7, 1600, 1200, 640, 480)), None);
    }

    #[test]
    fn different_viewport_crop_misses_the_cache() {
        let mut s = Scaled::default();
        let k1 = ScaleKey { shot: 5, src_x: 100, src_y: 0, src_w: 1000, src_h: 500, dst_w: 800, dst_h: 400 };
        let k2 = ScaleKey { src_x: 200, ..k1 };
        s.set(k1, vec![7; 4]);
        assert_eq!(s.get(k1), Some(&[7; 4][..]));
        assert_eq!(s.get(k2), None);
    }

    #[test]
    fn clearing_forgets_the_picture() {
        let mut s = Scaled::default();
        s.set(ScaleKey::full(3, 20, 20, 10, 10), vec![5; 100]);
        s.clear();
        assert_eq!(s.get(ScaleKey::full(3, 20, 20, 10, 10)), None);
    }
}
