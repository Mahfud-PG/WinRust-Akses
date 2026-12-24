//! topbar: pure layout, hit-testing, animation, and geometry for the Win+Shift+S snip overlay (host-tested, no Win32 calls).

/// Capture mode selected on the top pill bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Region,
    Window,
    Full,
}

/// Inline annotation tool on the floating selection action bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tool {
    Pen,
    Rect,
    Arrow,
    Blur,
}

/// Action on the top capture pill bar (Photo | Video, Region | Window | Full, Close).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TopAction {
    Video(bool), // what the selection becomes: false a picture, true a recording
    Mode(Mode),
    Close,
}

/// Action on the floating selection toolbar (Icons + Labels).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SelAction {
    Tool(Tool),
    Undo,
    Pin,
    Edit,
    Save,
    Text,
    Copy,
    Clear,
    Sound, // Video: record what the computer plays too
    Record,
}

/// Resize handle around the active crop selection (4 corners + 4 edges).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

/// Active mouse drag state on the overlay.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DragKind {
    New(i32, i32),
    Move { start: (i32, i32), orig: Rect },
    Resize { handle: Handle, orig: Rect },
}

/// Axis-aligned pixel rectangle (right/bottom exclusive), in overlay-local coordinates.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Sub-pixel floating-point rectangle for smooth anti-aliased GDI+ animations.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub(crate) fn w(self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub(crate) fn h(self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }
}

impl Rect {
    pub(crate) fn from_corners(a: (i32, i32), b: (i32, i32)) -> Self {
        Self { left: a.0.min(b.0), top: a.1.min(b.1), right: a.0.max(b.0), bottom: a.1.max(b.1) }
    }

    pub(crate) fn w(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub(crate) fn h(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub(crate) fn contains(self, pt: (i32, i32)) -> bool {
        pt.0 >= self.left && pt.0 < self.right && pt.1 >= self.top && pt.1 < self.bottom
    }

    pub(crate) fn intersects(self, other: Rect) -> bool {
        self.left < other.right && self.right > other.left && self.top < other.bottom && self.bottom > other.top
    }

    pub(crate) fn offset(self, dx: i32, dy: i32) -> Self {
        Self { left: self.left + dx, top: self.top + dy, right: self.right + dx, bottom: self.bottom + dy }
    }

    pub(crate) fn clamp_to(self, bounds: Rect) -> Self {
        let left = self.left.clamp(bounds.left, bounds.right);
        let top = self.top.clamp(bounds.top, bounds.bottom);
        let right = self.right.clamp(left, bounds.right);
        let bottom = self.bottom.clamp(top, bounds.bottom);
        Self { left, top, right, bottom }
    }
}

/// One inline annotation stroke recorded in overlay-local coordinates.
#[derive(Clone, Debug)]
pub(crate) enum Stroke {
    Pen(Vec<(i32, i32)>),
    Rect((i32, i32), (i32, i32)),
    Arrow((i32, i32), (i32, i32)),
    Blur((i32, i32), (i32, i32)),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TopBarLayout {
    pub bar: Rect,
    pub items: [(TopAction, Rect); 6],
    pub seps: [i32; 2],
}

impl TopBarLayout {
    pub(crate) fn offset_y(self, dy: i32) -> Self {
        if dy == 0 {
            return self;
        }
        let mut items = self.items;
        for (_, r) in &mut items {
            *r = r.offset(0, dy);
        }
        Self { bar: self.bar.offset(0, dy), items, seps: self.seps }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SelBarLayout {
    pub bar: Rect,
    pub items: Vec<(SelAction, Rect)>,
    pub seps: [i32; 2],
    pub above: bool,
}

impl SelBarLayout {
    pub(crate) fn offset_y(mut self, dy: i32) -> Self {
        if dy == 0 {
            return self;
        }
        self.bar = self.bar.offset(0, dy);
        for (_, r) in &mut self.items {
            *r = r.offset(0, dy);
        }
        self
    }
}

fn px(v: i32, scale: f32) -> i32 {
    ((v as f32) * scale.max(1.0)).round() as i32
}

/// Ease-out cubic progress in `0.0..=1.0`.
pub(crate) fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// Ease-out cubic slide offset from `dist` down to `0` over `duration_ms`.
pub(crate) fn anim_offset(elapsed_ms: f32, duration_ms: f32, dist: i32) -> i32 {
    let e = ease_out_cubic(elapsed_ms / duration_ms.max(1.0));
    ((dist as f32) * (1.0 - e)).round() as i32
}

/// Interpolates between two rectangles using cubic ease-out (`t` in `0.0..=1.0`) in sub-pixel coordinates.
pub(crate) fn lerp_rect(a: Rect, b: Rect, t: f32) -> RectF {
    let e = ease_out_cubic(t);
    let mix = |x: i32, y: i32| x as f32 + (y - x) as f32 * e;
    RectF { left: mix(a.left, b.left), top: mix(a.top, b.top), right: mix(a.right, b.right), bottom: mix(a.bottom, b.bottom) }
}

/// Windows 11-style bottom accent indicator bar between `from` and `to` in sub-pixel coordinates.
/// `t` (0..=1) drives horizontal glide with mid-flight stretch (or appear/disappear);
/// `width_scale` (e.g. 0.55 while pressed, 1.0 resting) scales the bar width.
pub(crate) fn indicator_rect(from: Option<Rect>, to: Option<Rect>, t: f32, width_scale: f32, scale: f32) -> Option<RectF> {
    let t = t.clamp(0.0, 1.0);
    let e = ease_out_cubic(t);
    let base_w = 18.0 * scale * width_scale.clamp(0.0, 1.5);
    let ih = (3.0 * scale).max(2.0);
    let inset = (2.0 * scale).max(2.0);

    let (cx, bottom, w) = match (from, to) {
        (Some(a), Some(b)) => {
            let acx = (a.left + a.right) as f32 * 0.5;
            let bcx = (b.left + b.right) as f32 * 0.5;
            let cx = acx + (bcx - acx) * e;
            let bottom = a.bottom as f32 + (b.bottom - a.bottom) as f32 * e;
            let stretch = if a != b { (std::f32::consts::PI * t).sin() * 10.0 * scale } else { 0.0 };
            (cx, bottom, base_w + stretch)
        }
        (None, Some(b)) => ((b.left + b.right) as f32 * 0.5, b.bottom as f32, base_w * e),
        (Some(a), None) => ((a.left + a.right) as f32 * 0.5, a.bottom as f32, base_w * (1.0 - e)),
        (None, None) => return None,
    };

    if w < 1.5 {
        return None;
    }
    let left = cx - w * 0.5;
    let bot = bottom - inset;
    Some(RectF { left, top: bot - ih, right: left + w, bottom: bot })
}

/// Top capture pill bar centered near the top edge of `primary`: Photo | Video, Region | Window | Full, Close.
pub(crate) fn top_bar_layout(primary: Rect, scale: f32) -> TopBarLayout {
    let pad = px(6, scale);
    let gap = px(4, scale);
    let sep = px(13, scale);
    let btn_h = px(32, scale);
    let specs = [
        (TopAction::Video(false), px(86, scale), false),
        (TopAction::Video(true), px(86, scale), true),
        (TopAction::Mode(Mode::Region), px(86, scale), false),
        (TopAction::Mode(Mode::Window), px(90, scale), false),
        (TopAction::Mode(Mode::Full), px(68, scale), true),
        (TopAction::Close, px(32, scale), false),
    ];
    let total_w = pad * 2 + specs.iter().map(|s| s.1).sum::<i32>() + gap * 3 + sep * 2;
    let total_h = pad * 2 + btn_h;
    let left = primary.left + (primary.w() - total_w) / 2;
    let top = primary.top + px(14, scale);
    let bar = Rect { left, top, right: left + total_w, bottom: top + total_h };

    let mut x = left + pad;
    let y = top + pad;
    let mut items = [(TopAction::Close, Rect::default()); 6];
    let mut seps = [0; 2];
    let mut sep_i = 0;
    for (item, (act, w, has_sep)) in items.iter_mut().zip(specs) {
        let r = Rect { left: x, top: y, right: x + w, bottom: y + btn_h };
        *item = (act, r);
        if has_sep {
            seps[sep_i] = r.right + sep / 2;
            sep_i += 1;
        }
        x = r.right + if has_sep { sep } else { gap };
    }
    TopBarLayout { bar, items, seps }
}

/// Floating selection action bar positioned below `sel` (flips above if near the bottom edge).
/// Only includes `Undo` when `has_undo` is true (at least one annotation stroke exists).
/// With `video` it offers only what a recording needs: sound on or off, and Record.
pub(crate) fn sel_bar_layout(sel: Rect, bounds: Rect, top_bar: Rect, video: bool, has_undo: bool, scale: f32) -> SelBarLayout {
    let pad = px(6, scale);
    let gap = px(4, scale);
    let sep = px(13, scale);
    let btn_h = px(32, scale);
    let mut specs: Vec<(SelAction, i32, bool)> = Vec::with_capacity(10);
    if video {
        specs.push((SelAction::Sound, px(122, scale), true));
        specs.push((SelAction::Record, px(112, scale), true));
    } else {
        specs.push((SelAction::Tool(Tool::Pen), px(64, scale), false));
        specs.push((SelAction::Tool(Tool::Rect), px(64, scale), false));
        specs.push((SelAction::Tool(Tool::Arrow), px(80, scale), false));
        specs.push((SelAction::Tool(Tool::Blur), px(68, scale), !has_undo));
        if has_undo {
            specs.push((SelAction::Undo, px(32, scale), true));
        }
        specs.push((SelAction::Pin, px(62, scale), false));
        specs.push((SelAction::Edit, px(64, scale), false));
        specs.push((SelAction::Save, px(70, scale), false));
        specs.push((SelAction::Text, px(64, scale), false));
        specs.push((SelAction::Copy, px(76, scale), true));
    }
    specs.push((SelAction::Clear, px(32, scale), false));

    let mut inner_w = 0;
    for (i, &(_, w, has_sep)) in specs.iter().enumerate() {
        inner_w += w;
        if i + 1 < specs.len() {
            inner_w += if has_sep { sep } else { gap };
        }
    }
    let total_w = pad * 2 + inner_w;
    let total_h = pad * 2 + btn_h;
    let margin = px(10, scale);

    let max_left = (bounds.right - total_w - margin).max(bounds.left + margin);
    let left = (sel.right - total_w).clamp(bounds.left + margin, max_left);
    let below = sel.bottom + margin;
    let above_y = sel.top - total_h - margin;
    let (top, above) = if below + total_h <= bounds.bottom - margin {
        (below, false)
    } else if above_y >= top_bar.bottom + margin {
        (above_y, true)
    } else {
        (
            (sel.bottom - total_h - margin).clamp(top_bar.bottom + margin, (bounds.bottom - total_h - margin).max(top_bar.bottom + margin)),
            false,
        )
    };
    let bar = Rect { left, top, right: left + total_w, bottom: top + total_h };

    let mut x = left + pad;
    let y = top + pad;
    let mut items = Vec::with_capacity(specs.len());
    let mut seps = [0; 2];
    let mut sep_i = 0;
    for (act, w, has_sep) in specs {
        let r = Rect { left: x, top: y, right: x + w, bottom: y + btn_h };
        items.push((act, r));
        if has_sep && sep_i < seps.len() {
            seps[sep_i] = r.right + sep / 2;
            sep_i += 1;
        }
        x = r.right + if has_sep { sep } else { gap };
    }
    SelBarLayout { bar, items, seps, above }
}

/// Position and dynamic width of the `W × H` size tag.
/// Prefers outside the selection (above, then below, then right/left), falling back inside only for full-screen captures.
pub(crate) fn dim_chip_rect(sel: Rect, bounds: Rect, top_bar: Rect, scale: f32) -> Rect {
    let digits = sel.w().to_string().len() + sel.h().to_string().len();
    let w = px(((digits as i32 + 3) * 8 + 20).max(86), scale);
    let h = px(24, scale);
    let margin = px(8, scale);
    let max_left = (bounds.right - w - margin).max(bounds.left + margin);
    let max_top = (bounds.bottom - h - margin).max(bounds.top + margin);
    let left = sel.left.clamp(bounds.left + margin, max_left);
    let tb_pad = Rect { left: top_bar.left - margin, top: top_bar.top - margin, right: top_bar.right + margin, bottom: top_bar.bottom + margin };

    // 1. Outside above
    let above = Rect { left, top: sel.top - h - margin, right: left + w, bottom: sel.top - margin };
    if above.top >= bounds.top + margin && !above.intersects(tb_pad) {
        return above;
    }
    // 2. Outside below
    let below = Rect { left, top: sel.bottom + margin, right: left + w, bottom: sel.bottom + margin + h };
    if below.bottom <= bounds.bottom - margin && !below.intersects(tb_pad) {
        return below;
    }
    // 3. Outside right or left (for tall windows spanning top to bottom)
    let side_top = (sel.top + margin).clamp(bounds.top + margin, max_top);
    let right_out = Rect { left: sel.right + margin, top: side_top, right: sel.right + margin + w, bottom: side_top + h };
    if right_out.right <= bounds.right - margin && !right_out.intersects(tb_pad) {
        return right_out;
    }
    let left_out = Rect { left: sel.left - w - margin, top: side_top, right: sel.left - margin, bottom: side_top + h };
    if left_out.left >= bounds.left + margin && !left_out.intersects(tb_pad) {
        return left_out;
    }
    // 4. Inside top-left corner (full-screen or edge-to-edge capture)
    let in_left = (sel.left + margin).clamp(bounds.left + margin, max_left);
    let mut in_top = (sel.top + margin).clamp(bounds.top + margin, max_top);
    let inside = Rect { left: in_left, top: in_top, right: in_left + w, bottom: in_top + h };
    if inside.intersects(tb_pad) {
        in_top = (top_bar.bottom + margin).min(max_top);
    }
    Rect { left: in_left, top: in_top, right: in_left + w, bottom: in_top + h }
}

pub(crate) fn hit_top_bar(layout: &TopBarLayout, pt: (i32, i32)) -> Option<TopAction> {
    layout.items.iter().find(|(_, r)| r.contains(pt)).map(|(a, _)| *a)
}

pub(crate) fn hit_sel_bar(layout: &SelBarLayout, pt: (i32, i32)) -> Option<SelAction> {
    layout.items.iter().find(|(_, r)| r.contains(pt)).map(|(a, _)| *a)
}

pub(crate) fn top_rect(layout: &TopBarLayout, act: TopAction) -> Option<Rect> {
    layout.items.iter().find(|(a, _)| *a == act).map(|(_, r)| *r)
}

pub(crate) fn sel_tool_rect(layout: &SelBarLayout, tool: Tool) -> Option<Rect> {
    layout.items.iter().find(|(a, _)| *a == SelAction::Tool(tool)).map(|(_, r)| *r)
}

/// Hit-tests the 4 corners and 4 edges of `sel` within `radius` pixels.
pub(crate) fn hit_handle(sel: Rect, pt: (i32, i32), radius: i32) -> Option<Handle> {
    let near = |a: i32, b: i32| (a - b).abs() <= radius;
    let in_x = pt.0 >= sel.left - radius && pt.0 <= sel.right + radius;
    let in_y = pt.1 >= sel.top - radius && pt.1 <= sel.bottom + radius;
    if !in_x || !in_y {
        return None;
    }
    match (near(pt.0, sel.left), near(pt.0, sel.right), near(pt.1, sel.top), near(pt.1, sel.bottom)) {
        (true, _, true, _) => Some(Handle::NW),
        (_, true, true, _) => Some(Handle::NE),
        (true, _, _, true) => Some(Handle::SW),
        (_, true, _, true) => Some(Handle::SE),
        (_, _, true, _) => Some(Handle::N),
        (_, _, _, true) => Some(Handle::S),
        (true, _, _, _) => Some(Handle::W),
        (_, true, _, _) => Some(Handle::E),
        _ => None,
    }
}

/// Updates `orig` by dragging `handle` to `pt`, clamped inside `bounds`.
pub(crate) fn apply_resize(orig: Rect, handle: Handle, pt: (i32, i32), bounds: Rect) -> Rect {
    let (mut l, mut t, mut r, mut b) = (orig.left, orig.top, orig.right, orig.bottom);
    match handle {
        Handle::NW => { l = pt.0; t = pt.1; }
        Handle::N => { t = pt.1; }
        Handle::NE => { r = pt.0; t = pt.1; }
        Handle::E => { r = pt.0; }
        Handle::SE => { r = pt.0; b = pt.1; }
        Handle::S => { b = pt.1; }
        Handle::SW => { l = pt.0; b = pt.1; }
        Handle::W => { l = pt.0; }
    }
    Rect::from_corners((l, t), (r, b)).clamp_to(bounds)
}

/// Moves `orig` by `(pt - start)`, keeping its width and height intact inside `bounds`.
pub(crate) fn apply_move(orig: Rect, start: (i32, i32), pt: (i32, i32), bounds: Rect) -> Rect {
    let (w, h) = (orig.w(), orig.h());
    let max_l = (bounds.right - w).max(bounds.left);
    let max_t = (bounds.bottom - h).max(bounds.top);
    let left = (orig.left + pt.0 - start.0).clamp(bounds.left, max_l);
    let top = (orig.top + pt.1 - start.1).clamp(bounds.top, max_t);
    Rect { left, top, right: left + w, bottom: top + h }
}

/// Keeps a pinned preview window's outer rect locked to the source bitmap's aspect ratio (accounting for 4px border).
/// `edge` uses Win32 `WMSZ_*` values (1: left, 2: right, 3: top, 4: top-left, 5: top-right, 6: bottom, 7: bottom-left, 8: bottom-right).
pub(crate) fn pin_aspect_rect(edge: u32, r: Rect, src_w: i32, src_h: i32) -> Rect {
    let (sw, sh) = (src_w.max(1) as f64, src_h.max(1) as f64);
    let min_dim = 64;
    let cw = (r.w() - 4).max(min_dim);
    let ch = (r.h() - 4).max(min_dim);
    let (new_w, new_h) = match edge {
        3 | 6 => (((ch as f64) * sw / sh).round() as i32 + 4, ch + 4),
        _ => (cw + 4, ((cw as f64) * sh / sw).round() as i32 + 4),
    };
    let (new_w, new_h) = (new_w.max(min_dim + 4), new_h.max(min_dim + 4));
    match edge {
        1 | 4 | 7 => {
            let left = r.right - new_w;
            let top = if edge == 4 { r.bottom - new_h } else { r.top };
            Rect { left, top, right: r.right, bottom: top + new_h }
        }
        3 | 5 => {
            let top = r.bottom - new_h;
            Rect { left: r.left, top, right: r.left + new_w, bottom: r.bottom }
        }
        _ => Rect { left: r.left, top: r.top, right: r.left + new_w, bottom: r.top + new_h },
    }
}

/// First (topmost Z-order) window rectangle containing `pt`.
pub(crate) fn window_at(windows: &[Rect], pt: (i32, i32)) -> Option<Rect> {
    windows.iter().copied().find(|r| r.contains(pt))
}

/// Two wing tip coordinates for an arrowhead pointing from `a` to `b`.
pub(crate) fn arrow_wings(a: (i32, i32), b: (i32, i32), head_len: f32) -> [(f32, f32); 2] {
    let angle = ((b.1 - a.1) as f32).atan2((b.0 - a.0) as f32);
    let spread = std::f32::consts::FRAC_PI_6;
    let (bx, by) = (b.0 as f32, b.1 as f32);
    [
        (bx - head_len * (angle - spread).cos(), by - head_len * (angle - spread).sin()),
        (bx - head_len * (angle + spread).cos(), by - head_len * (angle + spread).sin()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_bar_centers_on_primary_and_hits_every_mode() {
        let primary = Rect { left: 1920, top: 0, right: 3840, bottom: 1080 };
        let tb = top_bar_layout(primary, 1.0);
        let center_x = (tb.bar.left + tb.bar.right) / 2;
        assert!((center_x - 2880).abs() <= 1);
        for (act, r) in tb.items {
            assert_eq!(hit_top_bar(&tb, ((r.left + r.right) / 2, (r.top + r.bottom) / 2)), Some(act));
        }
        assert_eq!(hit_top_bar(&tb, (0, 0)), None);
        // nothing overlaps, and each line stands between two buttons
        assert!(tb.items.windows(2).all(|p| p[0].1.right < p[1].1.left));
        assert_eq!(tb.items[5].1.right + 6, tb.bar.right);
        for (sep, i) in tb.seps.into_iter().zip([1, 4]) {
            assert!(sep > tb.items[i].1.right && sep < tb.items[i + 1].1.left);
        }
    }

    #[test]
    fn video_offers_sound_and_record_only() {
        let bounds = Rect { left: 0, top: 0, right: 1280, bottom: 720 };
        let tb = top_bar_layout(bounds, 1.0);
        let sel = Rect { left: 200, top: 200, right: 600, bottom: 400 };
        // marks drawn before the switch to Video bring no Undo with them
        for has_undo in [false, true] {
            let sb = sel_bar_layout(sel, bounds, tb.bar, true, has_undo, 1.0);
            let acts: Vec<_> = sb.items.iter().map(|(a, _)| *a).collect();
            assert_eq!(acts, [SelAction::Sound, SelAction::Record, SelAction::Clear]);
            assert_eq!((sb.bar.right, sb.items[2].1.right + 6), (sel.right, sel.right));
            assert!(sb.seps[0] > sb.items[0].1.right && sb.seps[0] < sb.items[1].1.left);
        }
    }

    #[test]
    fn sel_bar_flips_above_and_shows_undo_conditionally() {
        let bounds = Rect { left: 0, top: 0, right: 1280, bottom: 720 };
        let tb = top_bar_layout(bounds, 1.0);

        let mid = Rect { left: 200, top: 200, right: 600, bottom: 400 };
        let sb_no_undo = sel_bar_layout(mid, bounds, tb.bar, false, false, 1.0);
        let sb_with_undo = sel_bar_layout(mid, bounds, tb.bar, false, true, 1.0);
        assert_eq!(sb_no_undo.items.len(), 10);
        assert!(!sb_no_undo.items.iter().any(|(a, _)| *a == SelAction::Undo));
        assert_eq!(sb_with_undo.items.len(), 11);
        assert!(sb_with_undo.items.iter().any(|(a, _)| *a == SelAction::Undo));
        assert!(sb_no_undo.bar.top > mid.bottom && !sb_no_undo.above);
        // Text sits in the actions group, between Save and Copy
        let pos = |a: SelAction| sb_no_undo.items.iter().position(|(x, _)| *x == a).unwrap();
        assert!(pos(SelAction::Save) < pos(SelAction::Text) && pos(SelAction::Text) < pos(SelAction::Copy));

        let low = Rect { left: 10, top: 500, right: 200, bottom: 710 };
        let sb_low = sel_bar_layout(low, bounds, tb.bar, false, true, 1.0);
        assert!(sb_low.bar.bottom <= low.top && sb_low.above);
        assert!(sb_low.bar.left >= bounds.left);

        for &(act, r) in &sb_low.items {
            assert_eq!(hit_sel_bar(&sb_low, ((r.left + r.right) / 2, (r.top + r.bottom) / 2)), Some(act));
        }
    }

    #[test]
    fn handles_resize_move_and_anim_offset() {
        let bounds = Rect { left: 0, top: 0, right: 1000, bottom: 800 };
        let sel = Rect { left: 100, top: 100, right: 300, bottom: 250 };
        assert_eq!(hit_handle(sel, (100, 100), 8), Some(Handle::NW));
        assert_eq!(hit_handle(sel, (200, 100), 8), Some(Handle::N));
        assert_eq!(hit_handle(sel, (300, 250), 8), Some(Handle::SE));
        assert_eq!(hit_handle(sel, (200, 175), 8), None);

        let resized = apply_resize(sel, Handle::SE, (420, 350), bounds);
        assert_eq!(resized, Rect { left: 100, top: 100, right: 420, bottom: 350 });

        let moved = apply_move(sel, (150, 150), (1500, 1500), bounds);
        assert_eq!((moved.w(), moved.h()), (200, 150));
        assert_eq!((moved.right, moved.bottom), (1000, 800));

        assert_eq!(anim_offset(0.0, 160.0, -20), -20);
        assert_eq!(anim_offset(160.0, 160.0, -20), 0);
        assert!(anim_offset(80.0, 160.0, -20) > -10 && anim_offset(80.0, 160.0, -20) < 0);
    }

    #[test]
    fn pin_aspect_ratio_and_dim_chip_outside_vs_fullscreen() {
        let r = pin_aspect_rect(8, Rect { left: 10, top: 20, right: 414, bottom: 300 }, 400, 200);
        assert_eq!((r.w(), r.h()), (404, 204));

        let bounds = Rect { left: 0, top: 0, right: 1920, bottom: 1080 };
        let tb = top_bar_layout(bounds, 1.0);

        let win = Rect { left: 100, top: 200, right: 900, bottom: 700 };
        let c_win = dim_chip_rect(win, bounds, tb.bar, 1.0);
        assert!(c_win.bottom <= win.top); // outside above

        let top_win = Rect { left: 100, top: 0, right: 900, bottom: 700 };
        let c_top = dim_chip_rect(top_win, bounds, tb.bar, 1.0);
        assert!(c_top.top >= top_win.bottom); // outside below

        let full = bounds;
        let c_full = dim_chip_rect(full, bounds, tb.bar, 1.0);
        assert!(c_full.left >= full.left && c_full.top >= full.top && c_full.bottom <= full.bottom); // inside
        assert!(c_full.w() > dim_chip_rect(Rect { left: 100, top: 200, right: 180, bottom: 260 }, bounds, tb.bar, 1.0).w());
    }

    #[test]
    fn rect_normalization_and_window_hit_order() {
        let r = Rect::from_corners((300, 200), (100, 50));
        assert_eq!(r, Rect { left: 100, top: 50, right: 300, bottom: 200 });
        assert_eq!((r.w(), r.h()), (200, 150));

        let front = Rect { left: 100, top: 100, right: 300, bottom: 300 };
        let back = Rect { left: 50, top: 50, right: 400, bottom: 400 };
        assert_eq!(window_at(&[front, back], (150, 150)), Some(front));
        assert_eq!(window_at(&[front, back], (70, 70)), Some(back));
        assert_eq!(window_at(&[front, back], (10, 10)), None);
    }

    #[test]
    fn arrow_wings_point_backwards_from_tip() {
        let [w1, w2] = arrow_wings((0, 0), (100, 0), 12.0);
        assert!(w1.0 < 100.0 && w2.0 < 100.0);
        assert!((w1.1 + w2.1).abs() < 0.01);
    }

    #[test]
    fn segmented_indicator_glides_stretches_and_compresses_on_press() {
        let a = Rect { left: 100, top: 10, right: 180, bottom: 42 };
        let b = Rect { left: 184, top: 10, right: 264, bottom: 42 };
        assert!((lerp_rect(a, b, 0.0).left - a.left as f32).abs() < 0.01);
        assert!((lerp_rect(a, b, 1.0).left - b.left as f32).abs() < 0.01);
        let mid = lerp_rect(a, b, 0.5);
        assert!(mid.left > a.left as f32 && mid.left < b.left as f32);

        let rest = indicator_rect(Some(b), Some(b), 1.0, 1.0, 1.0).unwrap();
        let pressed = indicator_rect(Some(b), Some(b), 1.0, 0.55, 1.0).unwrap();
        let flying = indicator_rect(Some(a), Some(b), 0.5, 1.0, 1.0).unwrap();
        assert!(pressed.w() < rest.w());
        assert!(flying.w() > rest.w());
        assert!(indicator_rect(Some(a), None, 1.0, 1.0, 1.0).is_none());
        assert!(indicator_rect(None, Some(b), 1.0, 1.0, 1.0).is_some());
    }
}
