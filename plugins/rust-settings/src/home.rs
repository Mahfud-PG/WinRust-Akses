//! rust-settings: the home grid of pages, the page icons (little cubes that break and glue back) and the animations.
//! Values move towards their targets once per painted frame; `paint` asks for the next one while something still moves.

use super::*;
use crate::glyphs::{GLYPHS, Seg};
use std::{collections::HashMap, time::Instant};
use windows_sys::Win32::Graphics::GdiPlus::*;

const BREAK: f32 = 0.65; // seconds the cube of a tile takes to break apart as its page opens
const GLUE: f32 = 0.55; // and to come together again on the way back
const STAGGER: f32 = 0.035;

#[derive(Default)]
pub(super) struct Fx {
    frame: Option<Instant>,
    /// When the view on screen appeared (None until its first paint, so a slow start does not eat the animation).
    shown: Option<Instant>,
    /// The page whose cube is breaking (true: it opens) or being glued back (false: home again).
    morph: Option<(Instant, usize, bool)>,
    morph_start: bool,
    tiles: Vec<f32>,    // hover / focus, 0..1 (grown dynamically to match the number of pages)
    press: f32,         // the tile under a held button
    pub pressed: Option<usize>,
    row: (Option<usize>, f32),
    back: f32,
    pub back_hover: bool,
    switches: HashMap<usize, f32>,
    scroll: f32,
    wheel: f32, // the part of a wheel step smaller than a pixel
    moving: bool,
    dt: f32,
    still: bool, // Windows' "animation effects" are off
}

thread_local! { pub(super) static FX: RefCell<Fx> = RefCell::new(Fx::default()) }

pub(super) fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Overshoots a little before settling.
pub(super) fn ease_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.2 * t * t * t + 1.2 * t * t
}

/// `v` closer to `target`, by the same amount per second at any frame rate; snaps when close.
pub(super) fn approach(v: f32, target: f32, dt: f32, speed: f32) -> f32 {
    let n = v + (target - v) * (1.0 - (-speed * dt).exp());
    if (target - n).abs() < 0.004 { target } else { n }
}

fn animations() -> bool {
    let mut on: i32 = 1;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as _, 0) };
    on != 0
}

impl Fx {
    pub(super) fn begin(&mut self) {
        let now = Instant::now();
        // after a pause the first step is one ordinary frame, not the whole pause
        self.dt = self.frame.map_or(0.008, |f| (now - f).as_secs_f32().min(0.033));
        self.frame = Some(now);
        self.moving = false;
        self.still = !animations();
        self.shown.get_or_insert(now);
        if std::mem::take(&mut self.morph_start) {
            if let Some(m) = self.morph.as_mut() {
                m.0 = now;
            }
        }
    }
    pub(super) fn moving(&self) -> bool {
        self.moving
    }
    fn step(&mut self, v: f32, target: f32, speed: f32) -> f32 {
        let n = if self.still { target } else { approach(v, target, self.dt, speed) };
        self.moving |= n != target;
        n
    }
    /// A new view appears; with `morph` the cube of a tile breaks apart or comes together.
    pub(super) fn enter(&mut self, morph: Option<(usize, bool)>) {
        self.shown = None;
        self.morph = morph.map(|(i, opening)| (Instant::now(), i, opening));
        self.morph_start = true;
        self.row = (None, 0.0);
        self.switches.clear();
        (self.scroll, self.back_hover, self.pressed) = (0.0, false, None);
    }
    /// How far the `k`-th thing of the view has come in, 0..1 (linear).
    pub(super) fn appear(&mut self, k: usize, length: f32) -> f32 {
        if self.still {
            return 1.0;
        }
        let delay = if self.morph.is_some_and(|m| m.2) { BREAK * 0.35 } else { 0.0 } + STAGGER * k.min(12) as f32;
        let t = self.shown.map_or(0.0, |s| (s.elapsed().as_secs_f32() - delay) / length);
        self.moving |= t < 1.0;
        t.clamp(0.0, 1.0)
    }
    pub(super) fn tile(&mut self, i: usize, over: bool) -> (f32, f32) {
        if self.tiles.len() <= i {
            self.tiles.resize(i + 1, 0.0);
        }
        self.tiles[i] = self.step(self.tiles[i], over as u8 as f32, 16.0);
        let held = self.pressed == Some(i);
        if held {
            self.press = self.step(self.press, 1.0, 30.0);
        }
        (self.tiles[i], if held { self.press } else { 0.0 })
    }
    pub(super) fn release(&mut self) {
        (self.pressed, self.press) = (None, 0.0);
    }
    pub(super) fn row_hover(&mut self, i: Option<usize>) -> f32 {
        if self.row.0 != i {
            self.row = (i, 0.0);
        }
        self.row.1 = self.step(self.row.1, i.is_some() as u8 as f32, 18.0);
        self.row.1
    }
    pub(super) fn back(&mut self) -> f32 {
        self.back = self.step(self.back, self.back_hover as u8 as f32, 16.0);
        self.back
    }
    /// Where the knob of the switch in row `i` is, 0 (off) .. 1 (on).
    pub(super) fn knob(&mut self, i: usize, on: bool) -> f32 {
        let target = on as u8 as f32;
        let v = *self.switches.get(&i).unwrap_or(&target);
        let v = self.step(v, target, 18.0);
        self.switches.insert(i, v);
        v
    }
    pub(super) fn scroll(&mut self, target: i32) -> i32 {
        self.scroll = self.step(self.scroll, target as f32, 14.0);
        self.scroll.round() as i32
    }
    /// How far (logical px) a wheel step of `delta` scrolls; touchpads send many tiny ones, so fractions add up.
    pub(super) fn wheel(&mut self, delta: i16) -> i32 {
        self.wheel -= delta as f32 * 100.0 / 120.0;
        let by = self.wheel.trunc();
        self.wheel -= by;
        by as i32
    }
    /// Nothing but the scroll position can be changing on the page: it has finished coming in.
    pub(super) fn settled(&self) -> bool {
        self.morph.is_none() && self.shown.is_some_and(|s| s.elapsed().as_secs_f32() > 1.4)
    }
    /// The running break or glue: (page, 0..1, opening).
    pub(super) fn morph(&mut self) -> Option<(usize, f32, bool)> {
        let (t0, page, opening) = self.morph?;
        let t = if self.still { 1.0 } else if self.morph_start { 0.0 } else { t0.elapsed().as_secs_f32() / if opening { BREAK } else { GLUE } };
        if t >= 1.0 {
            self.morph = None;
            return None;
        }
        self.moving = true;
        Some((page, t, opening))
    }
}

/// How far the pieces are apart (0 whole .. 1 gone) at time `t` of the break: a crack first, then they fly.
pub(super) fn burst(t: f32) -> f32 {
    if t < 0.22 { 0.05 * t / 0.22 } else { 0.05 + 0.95 * ease_out((t - 0.22) / 0.78) }
}

/// The tiles of the home grid (device px, not scrolled): four, three or two in a line.
pub(super) fn tiles(n: usize, cw: i32, dpi: i32) -> Vec<RECT> {
    let p = |v: i32| v * dpi / 96;
    let cols = columns(cw, dpi) as i32;
    let w = ((cw - p(48)) / cols).min(p(232));
    let left = (cw - w * cols) / 2;
    (0..n as i32)
        .map(|i| {
            let (x, y) = (left + (i % cols) * w, p(98) + (i / cols) * p(136));
            RECT { left: x + p(7), top: y + p(7), right: x + w - p(7), bottom: y + p(129) }
        })
        .collect()
}

pub(super) fn columns(cw: i32, dpi: i32) -> usize {
    let w = cw * 96 / dpi.max(1);
    if w >= 800 { 4 } else if w >= 560 { 3 } else { 2 }
}

/// The most the home grid can be scrolled (logical px).
pub(super) fn home_max_scroll(n: usize, cw: i32, ch: i32, dpi: i32) -> i32 {
    let end = tiles(n, cw, dpi).last().map_or(0, |r| r.bottom * 96 / dpi.max(1));
    (end + 24 - ch * 96 / dpi.max(1)).max(0)
}

pub(super) fn tile_at(n: usize, cw: i32, dpi: i32, scroll: i32, x: i32, y: i32) -> Option<usize> {
    let y = y + scroll * dpi / 96;
    tiles(n, cw, dpi).iter().position(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
}

/// The back button of a page (device px).
pub(super) fn back_rect(cw: i32, dpi: i32) -> RECT {
    let p = |v: i32| v * dpi / 96;
    let l = col(cw, dpi).0;
    RECT { left: l, top: p(24), right: l + p(40), bottom: p(64) }
}

fn argb(color: u32, a: f32) -> u32 {
    ((a.clamp(0.0, 1.0) * 255.0) as u32) << 24 | (color & 255) << 16 | (color & 0xFF00) | (color >> 16 & 255)
}

unsafe fn rounded(x: f32, y: f32, w: f32, h: f32, d: f32) -> *mut GpPath {
    unsafe {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        let d = d.min(w).min(h).max(0.1);
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        path
    }
}

unsafe fn fill(g: *mut GpGraphics, path: *mut GpPath, color: u32) {
    unsafe {
        let mut br = null_mut();
        GdipCreateSolidFill(color, &mut br);
        GdipFillPath(g, br as *mut GpBrush, path);
        GdipDeleteBrush(br as *mut GpBrush);
    }
}

/// A top-to-bottom gradient over `y0..y1`.
unsafe fn shade(g: *mut GpGraphics, path: *mut GpPath, y0: f32, y1: f32, top: u32, bottom: u32) {
    unsafe {
        let mut br = null_mut();
        let (a, b) = (PointF { X: 0.0, Y: y0 }, PointF { X: 0.0, Y: y1 });
        if GdipCreateLineBrush(&a, &b, top, bottom, WrapModeTileFlipXY, &mut br) == Ok {
            GdipFillPath(g, br as *mut GpBrush, path);
            GdipDeleteBrush(br as *mut GpBrush);
        }
    }
}

unsafe fn glyph_path(segs: &[Seg], x: f32, y: f32, k: f32) -> *mut GpPath {
    unsafe {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        let at = |px: f32, py: f32| (x + px * k, y + py * k);
        let mut pen = (0.0, 0.0);
        for s in segs {
            match *s {
                Seg::M(px, py) => {
                    GdipStartPathFigure(path);
                    pen = at(px, py);
                }
                Seg::L(px, py) => {
                    let to = at(px, py);
                    GdipAddPathLine(path, pen.0, pen.1, to.0, to.1);
                    pen = to;
                }
                Seg::C(ax, ay, bx, by, px, py) => {
                    let (a, b, to) = (at(ax, ay), at(bx, by), at(px, py));
                    GdipAddPathBezier(path, pen.0, pen.1, a.0, a.1, b.0, b.1, to.0, to.1);
                    pen = to;
                }
                Seg::Z => {
                    GdipClosePathFigure(path);
                }
            }
        }
        path
    }
}

/// The glyph of page `i` in one colour, `k` px per grid unit; strokes in `lines`.
unsafe fn glyph(g: *mut GpGraphics, i: usize, x: f32, y: f32, k: f32, ink: u32, lines: u32) {
    unsafe {
        let Some(gl) = GLYPHS.get(i) else { return };
        let width = if gl.body.is_empty() { 2.3 } else { 1.8 } * k;
        for (segs, color, filled) in [(gl.body, ink, true), (gl.detail, lines, false)] {
            if segs.is_empty() {
                continue;
            }
            let path = glyph_path(segs, x, y, k);
            if filled {
                fill(g, path, color);
            }
            let mut pen = null_mut();
            GdipCreatePen1(color, width, UnitPixel, &mut pen);
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapRound);
            GdipSetPenLineJoin(pen, LineJoinRound);
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
            GdipDeletePath(path);
        }
    }
}

/// A raised cube face: two darker slabs under it give the thickness; `press` pushes the face down into them.
unsafe fn cube(g: *mut GpGraphics, i: usize, x: f32, y: f32, s: f32, alpha: f32, press: f32) {
    unsafe {
        let tile = ICONS.get(i).map_or(0x808080, |t| t.1);
        let u = s / 48.0;
        let slab = |x0: f32, y0: f32, color: u32| {
            let p = rounded(x + x0 * u, y + y0 * u, 40.0 * u, 38.0 * u, 20.0 * u);
            fill(g, p, argb(color, alpha));
            p
        };
        GdipDeletePath(slab(5.0, 9.0, mix(tile, 0, 0.45)));
        GdipDeletePath(slab(3.0 + press, 5.0 + 2.0 * press, mix(tile, 0, 0.25)));
        let (fx, fy) = (2.0 + 2.5 * press, 1.0 + 5.0 * press);
        let face = slab(fx, fy, tile);
        shade(g, face, y, y + s, argb(0xFFFFFF, 0.14 * alpha), argb(0, 0.08 * alpha));
        let mut pen = null_mut();
        GdipCreatePen1(argb(mix(tile, 0xFF_FFFF, 0.45), alpha), u.max(1.0), UnitPixel, &mut pen);
        GdipDrawPath(g, pen, face);
        GdipDeletePen(pen);
        GdipDeletePath(face);
        let k = u * 1.1;
        let white = argb(0xFF_FFFF, alpha);
        let cut = GLYPHS.get(i).is_some_and(|gl| gl.cut);
        glyph(g, i, x + (fx + 20.0) * u - 12.0 * k, y + (fy + 19.0) * u - 12.0 * k, k, white, if cut { argb(tile, alpha) } else { white });
    }
}

unsafe fn canvas(dc: HDC) -> Option<*mut GpGraphics> {
    unsafe {
        let mut g = null_mut();
        if GdipCreateFromHDC(dc, &mut g) != Ok {
            return None;
        }
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        Some(g)
    }
}

/// The icon of page `i`, `s` px wide around (cx, cy): a small cube; square styles get the bare glyph in `mono`.
pub(super) unsafe fn icon(dc: HDC, i: usize, cx: f32, cy: f32, s: f32, alpha: f32, press: f32, mono: Option<u32>) {
    unsafe {
        let Some(g) = canvas(dc) else { return };
        if let Some(ink) = mono {
            let k = s * 0.62 / 24.0;
            let c = argb(ink, alpha);
            glyph(g, i, cx - 12.0 * k, cy - 12.0 * k, k, c, c);
        } else {
            cube(g, i, cx - s / 2.0, cy - s / 2.0, s, alpha, press);
        }
        GdipDeleteGraphics(g);
    }
}

/// The cube of page `i` in nine uneven pieces, `apart` 0 (whole) .. 1 (flown off and faded).
pub(super) unsafe fn shatter(dc: HDC, i: usize, cx: f32, cy: f32, s: f32, apart: f32) {
    unsafe {
        let Some(g) = canvas(dc) else { return };
        let (x, y) = (cx - s / 2.0, cy - s / 2.0);
        // the same crooked 3x3 grid every time, so the pieces glue back exactly
        let corner = |a: usize, b: usize| {
            let wobble = |k: usize| if k == 0 || k == 3 { 0.0 } else { ((a * 37 + b * 61 + i * 13) % 11) as f32 / 11.0 * 0.18 - 0.09 };
            PointF { X: x + s * (a as f32 / 3.0 + wobble(a)), Y: y + s * (b as f32 / 3.0 + wobble(b)) }
        };
        for n in 0..9 {
            let (a, b) = (n % 3, n / 3);
            let q = [corner(a, b), corner(a + 1, b), corner(a + 1, b + 1), corner(a, b + 1)];
            let (mx, my) = (q.iter().map(|p| p.X).sum::<f32>() / 4.0, q.iter().map(|p| p.Y).sum::<f32>() / 4.0);
            let random = ((n * 53 + i * 29) % 17) as f32 / 17.0;
            let (dx, dy) = (a as f32 - 1.0 + (random - 0.5) * 0.8, b as f32 - 1.0 + (0.5 - random) * 0.8);
            let far = s * 2.1 * apart * (0.7 + random * 0.7);
            let (tx, ty) = (mx + dx * far, my + dy * far + s * 1.6 * apart * apart); // and they fall
            GdipResetWorldTransform(g);
            GdipTranslateWorldTransform(g, tx, ty, MatrixOrderPrepend);
            GdipRotateWorldTransform(g, (random - 0.5) * 420.0 * apart, MatrixOrderPrepend);
            let shrink = 1.0 - 0.35 * apart;
            GdipScaleWorldTransform(g, shrink, shrink, MatrixOrderPrepend);
            GdipTranslateWorldTransform(g, -mx, -my, MatrixOrderPrepend);
            let mut clip = null_mut();
            GdipCreatePath(FillModeAlternate, &mut clip);
            GdipAddPathPolygon(clip, q.as_ptr(), 4);
            GdipSetClipPath(g, clip, CombineModeReplace);
            cube(g, i, x, y, s, 1.0 - apart * apart * apart, 0.0);
            GdipDeletePath(clip);
        }
        GdipDeleteGraphics(g);
    }
}

/// Lays `color` over `r` with opacity `a`: fading what is under it, GDI text included.
pub(super) unsafe fn veil(dc: HDC, r: RECT, color: u32, a: f32, d: i32) {
    unsafe {
        let mut g = null_mut();
        if a <= 0.0 || GdipCreateFromHDC(dc, &mut g) != Ok {
            return;
        }
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf); // no seams at the edges of a square veil
        let p = rounded(r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32, d as f32);
        fill(g, p, argb(color, a));
        GdipDeletePath(p);
        GdipDeleteGraphics(g);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_tiles_are_hit_where_they_are_drawn() {
        for (cw, dpi, cols) in [(940, 96, 4), (700, 96, 3), (1410, 144, 4), (400, 96, 2)] {
            let t = tiles(11, cw, dpi);
            assert_eq!(columns(cw, dpi), cols);
            for (i, r) in t.iter().enumerate() {
                assert!(r.left >= 0 && r.right <= cw);
                assert_eq!(tile_at(11, cw, dpi, 0, (r.left + r.right) / 2, (r.top + r.bottom) / 2), Some(i));
                assert!(t[i + 1..].iter().all(|o| o.left >= r.right || o.top >= r.bottom || o.right <= r.left));
            }
        }
        assert_eq!(home_max_scroll(11, 940, 620, 96), 0);
        assert!(home_max_scroll(11, 400, 620, 96) > 0);
    }

    #[test]
    fn fx_tile_handles_more_than_eleven_pages_without_panicking() {
        let mut fx = Fx::default();
        fx.still = true;
        assert_eq!(fx.tile(11, true), (1.0, 0.0));
        assert_eq!(fx.tile(15, false), (0.0, 0.0));
        assert_eq!(fx.tiles.len(), 16);
    }

    #[test]
    fn values_reach_their_target() {
        let mut v = 0.0;
        for _ in 0..200 {
            v = approach(v, 1.0, 0.008, 16.0);
        }
        assert_eq!(v, 1.0);
        assert!(burst(0.0) == 0.0 && (burst(1.0) - 1.0).abs() < 1e-6 && burst(0.2) < 0.06);
        assert!(ease_out(0.0) == 0.0 && ease_out(2.0) == 1.0 && (ease_back(1.0) - 1.0).abs() < 1e-6 && ease_back(0.0).abs() < 1e-6);
    }
}
