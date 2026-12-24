use super::*;

// Keep original handles owned by the app and tray caches. Only the temporary variants are ours.
struct Variant(HICON);
impl Drop for Variant {
    fn drop(&mut self) {
        if !self.0.is_null() { unsafe { DestroyIcon(self.0); } }
    }
}

thread_local! {
    static ICONS: RefCell<HashMap<(usize, i32, u32, u32), Variant>> = RefCell::new(HashMap::new());
}

// The DIB contains premultiplied BGRA. Ignore faint edges when deciding whether a glyph
// disappears into its background. Never flatten a colourful logo or an opaque tile.
fn adapt(pixels: &mut [u32], bg: u32, text: u32) -> bool {
    let light = (bg & 255) * 299 + ((bg >> 8) & 255) * 587 + ((bg >> 16) & 255) * 114 >= 160_000;
    let faint = |p: u32| {
        let a = p >> 24;
        let (r, g, b) = ((p >> 16) & 255, (p >> 8) & 255, p & 255);
        if light { r.min(g).min(b) * 100 >= a * 81 } else { r.max(g).max(b) * 100 <= a * 24 }
    };
    let mut ink = 0;
    let mut lost = 0;
    for &p in pixels.iter() {
        let a = p >> 24;
        if a >= 32 {
            let (r, g, b) = ((p >> 16) & 255, (p >> 8) & 255, p & 255);
            if (r.max(g).max(b) - r.min(g).min(b)) * 255 > a * 24 {
                return false; // a coloured logo: leave the whole icon as it is
            }
        }
        if a >= 96 {
            ink += 1;
            if faint(p) { lost += 1; }
        }
    }
    if ink == 0 || lost * 100 < ink * 78 || ink * 100 > pixels.len() * 85 { return false; }
    for p in pixels {
        let a = *p >> 24;
        if a != 0 && faint(*p) {
            let channel = |shift: u32| (((text >> shift) & 255) * a + 127) / 255;
            *p = (a << 24) | (channel(0) << 16) | (channel(8) << 8) | channel(16);
        }
    }
    true
}

unsafe fn variant(icon: HICON, size: i32, bg: u32, text: u32) -> Variant {
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() { return Variant(null_mut()); }
    let (bmp, bits) = back_buffer(dc, size, size, true);
    let mut result = null_mut();
    if !bits.is_null() {
        let n = (size * size) as usize;
        bits.write_bytes(0, n);
        let old = SelectObject(dc, bmp);
        // smooth GDI+ scaling: DrawIconEx resamples with GDI's nearest-ish filter and blurs an icon at any size but its own
        let ok = crate::mac::draw_icon_temp(dc, icon, 0.0, 0.0, size as f32);
        GdiFlush();
        SelectObject(dc, old);
        if ok && adapt(std::slice::from_raw_parts_mut(bits, n), bg, text) {
            let zeros = vec![0u16; ((size + 15) / 16 * size) as usize];
            let mask = CreateBitmap(size, size, 1, 1, zeros.as_ptr().cast());
            if !mask.is_null() {
                let info = ICONINFO { fIcon: 1, hbmColor: bmp, hbmMask: mask, ..zeroed() };
                result = CreateIconIndirect(&info);
                DeleteObject(mask);
            }
        }
    }
    if !bmp.is_null() { DeleteObject(bmp); }
    DeleteDC(dc);
    Variant(result)
}

/// Drops every cached contrast variant: tray icons are replaced and their handles reused, so an old bitmap keyed by a
/// stale handle would otherwise be drawn for a new icon.
pub(super) fn clear_cache() {
    ICONS.with_borrow_mut(|c| c.clear());
}

pub(super) unsafe fn draw(dc: HDC, x: i32, y: i32, icon: HICON, size: i32) {
    if icon.is_null() || size <= 0 { return; }
    if opt(Opt::NoIconContrast) != 0 {
        if !crate::mac::draw_icon_temp(dc, icon, x as f32, y as f32, size as f32) {
            DrawIconEx(dc, x, y, icon, size, size, 0, null_mut(), DI_NORMAL);
        }
        return;
    }
    let p = pal();
    let alt = ICONS.with_borrow_mut(|cache| {
        let key = (icon as usize, size, p.bg, p.text);
        if cache.len() >= 512 && !cache.contains_key(&key) { cache.clear(); }
        cache.entry(key).or_insert_with(|| variant(icon, size, p.bg, p.text)).0
    });
    DrawIconEx(dc, x, y, if alt.is_null() { icon } else { alt }, size, size, 0, null_mut(), DI_NORMAL);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glyphs_follow_contrast_and_keep_alpha() {
        let mut white = [0xffffffff, 0x80808080, 0, 0];
        assert!(adapt(&mut white, 0xffffff, 0x302010));
        assert_eq!(white, [0xff102030, 0x80081018, 0, 0]);
        assert!(!adapt(&mut white, 0xffffff, 0x302010));
        let mut dark = [0xff000000, 0x80000000, 0, 0];
        assert!(adapt(&mut dark, 0x161616, 0xffffff));
        assert_eq!(dark[0], 0xffffffff);
    }
    #[test]
    fn logos_and_tiles_are_preserved() {
        for mut logo in [[0xff0088ff, 0xffffffff, 0, 0], [0xffffffff; 4], [0; 4]] {
            let before = logo;
            assert!(!adapt(&mut logo, 0xffffff, 0));
            assert_eq!(before, logo);
        }
    }
    #[test]
    fn a_coloured_mark_keeps_the_whole_icon() {
        // mostly dark glyph with a red mark: the old rule recoloured the dark part
        let mut dark = [0xff000000, 0xff000000, 0xff000000, 0xff000000, 0xffff0000, 0, 0, 0];
        let before = dark;
        assert!(!adapt(&mut dark, 0x161616, 0xffffff));
        assert_eq!(before, dark);
        // white glyph with a red accent on a light background
        let mut light = [0xffffffff, 0xffffffff, 0xffffffff, 0xffffffff, 0xffff0000, 0, 0, 0];
        let before = light;
        assert!(!adapt(&mut light, 0xffffff, 0x000000));
        assert_eq!(before, light);
    }
}
