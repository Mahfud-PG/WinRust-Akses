//! topbar: where the bar and its parts go: sides, floating mode, DPI scaling and widths.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

/// A corner radius in logical px, 0 in the square styles.
pub(super) fn rr(v: i32) -> i32 {
    if style().square() { 0 } else { sc(v) }
}

/// The bar sits at the top of the screen (by position setting or tiling theme).
pub(super) fn at_top() -> bool {
    !vert() && (i18n::style::side() == i18n::style::Side::Top || (style() == Style::Tiling && !dock()))
}

/// The bar stands on the left or right edge of the screen (its "width" is bar_h(), it spans the screen height).
pub(super) fn vert() -> bool {
    matches!(i18n::style::side(), i18n::style::Side::Left | i18n::style::Side::Right)
}

/// Whether the bottom-edge bar uses the floating layout: always for Dock and the macOS style, with the floating dock
/// option on (the bar then floats over windows that keep the whole screen), or otherwise only when autohide and the
/// option are on.
pub(super) fn floats(s: Style, side: i18n::style::Side, autohide: bool, enabled: bool, float_dock: bool) -> bool {
    side == i18n::style::Side::Bottom && (matches!(s, Style::Dock | Style::Mac) || float_dock || (autohide && enabled))
}

pub(super) fn floating_bar() -> bool {
    !matches!(style(), Style::Dock | Style::Mac) && floats(style(), i18n::style::side(), i18n::style::autohide(), i18n::style::floating(), opt(Opt::FloatDock) != 0)
}

/// The floating dock (a pill in the middle of the bottom edge); the macOS style is a dock too.
pub(super) fn dock() -> bool {
    floats(style(), i18n::style::side(), i18n::style::autohide(), i18n::style::floating(), opt(Opt::FloatDock) != 0)
}
/// The macOS style.
pub(super) fn mac() -> bool {
    style() == Style::Mac
}
/// The macOS dock: a glass shelf as wide as its icons, magnifying under the pointer.
pub(super) fn mac_dock() -> bool {
    mac() && dock()
}

/// Screen x of a side bar's current left edge, slid away by the show/hide animation.
pub(super) unsafe fn bar_x() -> i32 {
    let left = barmon::left();
    if i18n::style::side() == i18n::style::Side::Left { left - bar_off() } else { left + barmon::width() - bar_h() + bar_off() }
}

/// Top-left of the bar window now.
pub(super) unsafe fn bar_pos() -> (i32, i32) {
    if vert() { (bar_x(), barmon::top()) } else { (bar_x_w().0, bar_y()) }
}

/// Screen x of a popup of width `w` next to a side bar.
pub(super) unsafe fn side_x(w: i32) -> i32 {
    if i18n::style::side() == i18n::style::Side::Left { barmon::left() + bar_h() + sc(8) } else { barmon::left() + barmon::width() - bar_h() - sc(8) - w }
}

/// Length of the bar's long axis: the screen height for a side bar, the width otherwise.
pub(super) unsafe fn axis_len() -> i32 {
    if vert() { barmon::height() } else { barmon::width() }
}

/// Gap under the floating dock.
pub(super) fn dock_gap() -> i32 {
    if mac_dock() { sc(4) } else if dock() { sc(8) } else { 0 }
}

/// Screen x and width of the bar: the whole screen, the dock, or a centered bar sized to its contents.
pub(super) unsafe fn bar_x_w() -> (i32, i32) {
    let (cx, left) = (barmon::width(), barmon::left());
    if mac_dock() {
        let w = mac::width();
        (left + (cx - w) / 2, w)
    } else if dock() {
        let default_w = (cx * 3 / 5).max(sc(720));
        let w = fit::dock_width(cx, default_w, fit_content_w(), sc(720), sc(240));
        (left + fit::centered_x(cx, w), w)
    } else if let Some(w) = fit_content_w() {
        let w = fit::fitted_width(cx, w, sc(240));
        (left + fit::centered_x(cx, w), w)
    } else {
        (left, cx)
    }
}

/// Natural width needed by the current buttons and the controls to their right.
pub(super) unsafe fn fit_content_w() -> Option<i32> {
    if !fit::keep_natural_widths(opt(Opt::FitContent) != 0, floating_bar()) || vert() {
        return None;
    }
    let size = i18n::style::bar_size() as usize % 4;
    let label_max = sc(160 + [-12, 0, 20, -24][size]);
    let start_left = i18n::style::start_left();
    let gap = sc(4);
    let (compact_n, labeled_n) = if show_labels() {
        let n = primary_n();
        BTNS.with_borrow(|buttons| {
            let labeled: Vec<bool> = buttons.iter().take(n).enumerate().map(|(i, b)| i > 0 && !b.wins.is_empty()).collect();
            let labeled_n = labeled.iter().filter(|&&on| on).count() as i32;
            let idle_pins = labeled.iter().skip(1).filter(|&&on| !on).count() as i32;
            (lead_keys().len() as i32 + i32::from(!start_left) + idle_pins, labeled_n)
        })
    } else {
        ((primary_n() as i32 + lead_keys().len() as i32 - i32::from(start_left)).max(0), 0)
    };
    // An icon-only button is drawn at `icon_px() + 2 * sc(8)` (`layout()`'s pitch), not at the bar-size icon slot:
    // the icon size setting moves that number, and reserving the fixed slot left the row wider than the bar — the
    // last buttons ran under the tray chevron and the widget pills (#540). This applies to compact buttons even when
    // labels are enabled; labeled buttons are accounted for separately by `labeled_n` and `label_max` below.
    let compact_w = fit::compact_width(icon_px(), icon_air());
    let left = sc(GEAR_X.0)
        + if start_left { compact_w + gap } else { 0 }
        + if opt(Opt::NoGear) == 0 { sc(GEAR_X.1 + 6) } else { 0 };
    let right = sc(6) + clock_w() + sc(4) + sc(32) * power_keys().len() as i32
        + sc(4) + sys_w() + widgets::width() + argus::width() + sc(24) * tray_count() as i32 + sc(16);
    Some(fit::content_width(compact_n, labeled_n, gap, compact_w, label_max, left, right))
}

/// Screen y of the bar's current top edge, slid away by the show/hide animation.
pub(super) unsafe fn bar_y() -> i32 {
    if at_top() { barmon::top() - bar_off() } else { bar_top() + bar_off() }
}

/// Screen y of a popup of height `h` next to the bar: above it, or below it when the bar is at the top.
pub(super) unsafe fn pop_y(h: i32) -> i32 {
    if vert() { barmon::top() + barmon::height() - sc(8) - h } else if at_top() { barmon::top() + bar_h() + sc(8) } else { bar_top() - sc(8) - h }
}

/// Height in px a popup next to the bar can take without leaving the screen (8 px kept free at both ends).
pub(super) unsafe fn pop_room() -> i32 {
    let sh = barmon::height();
    if vert() { sh - sc(16) } else if at_top() { sh - bar_h() - sc(16) } else { bar_top() - barmon::top() - sc(16) }
}

pub(super) fn display_scale() -> f32 {
    pick_scale(SCALE.get(), f32::from_bits(SCALE_BITS.load(Relaxed)))
}

/// This thread's scale; a thread that never set one (a worker, 0.0) takes the main bar's. A monitor at 100% is a scale
/// too: taking it for "not set" drew its bar at the primary monitor's scale (#1267).
fn pick_scale(own: f32, shared: f32) -> f32 {
    if own > 0.0 { own } else { shared }
}

pub(super) fn sc(v: i32) -> i32 {
    (v as f32 * display_scale()) as i32
}

/// Taskbar symbols use the chosen size; slots and hit targets stay unchanged.
pub(super) fn icon_sc(v: i32) -> i32 {
    if mac_dock() {
        return ((v as f32 * mac::side().1 * display_scale()).round() as i32).max(1); // the Oxid dock: by its height
    }
    sc((v as f32 * i18n::style::icon_size() as f32 / 100.0).round() as i32).max(1)
}

pub(super) fn bar_h() -> i32 {
    if mac_dock() {
        return mac::bar_height();
    }
    let d = [-6, 0, 8, -12][i18n::style::bar_size() as usize % 4]; // small / normal / large / very small
    if vert() { sc(60 + d) } else { sc(BAR_H + d) }
}

pub(super) fn lang_slot() -> i32 {
    // topbar-no-lang.txt = 1: no label, and no slot for it either (paint() and the hit test then skip it).
    if opt(Opt::NoLang) != 0 {
        return 0;
    }
    // A single CJK layout indicator needs less room than a three-letter tag.
    if !vert() && !has_icon() && LANG_LABEL.with_borrow(|s| s.chars().count() == 1) { 28 } else { SYS_LANG }
}

/// The width of the right group: exactly what paint() draws at those offsets. A wider slot was a hole between the
/// volume icon and the clock (and a click on empty space opened the battery panel).
pub(super) fn sys_w() -> i32 {
    if mac_dock() {
        return unsafe { mac::status().0.w }; // the Oxid dock lays the group out by its symbols' ink
    }
    let devs = if vert() { 0 } else { SYS_DEV * devbat::list().len() as i32 }; // the side bar is too narrow for them
    sc(lang_slot() + SYS_WIFI + SYS_VOL + SYS_END + devs + if BAT.get().0 >= 0 { SYS_BAT } else { 0 })
}

/// Width and height of `s` in the font `f` of `dc`.
pub(super) unsafe fn text_size(dc: HDC, f: HFONT, s: &str) -> (i32, i32) {
    SelectObject(dc, f);
    winrust_common::dwrite::measure_text(dc, s, 0, DT_SINGLELINE | DT_NOPREFIX)
}

/// The clock cell: the wider of the time and the date in the bar's own fonts (the ones it paints them with), with the
/// same air on both sides, so a narrow clock ("9:05") and a wide date sit the same in it.
pub(super) fn clock_w() -> i32 {
    unsafe {
        let [f_txt, f_small, _, f_bold] = bar_fonts();
        let dc = CreateCompatibleDC(null_mut());
        if mac_dock() {
            let w = text_size(dc, f_txt, &mac::clock_line()).0 + 2 * sc(10);
            DeleteDC(dc);
            return w;
        }
        let (tm, dt) = clock_texts();
        let w = clock_cell_w(text_size(dc, f_bold, &tm).0, text_size(dc, f_small, &dt).0);
        DeleteDC(dc);
        w
    }
}

/// The cell of the clock: the wider of its two lines plus the same air on both sides.
pub(super) fn clock_cell_w(tw: i32, dw: i32) -> i32 {
    (tw.max(dw) + 2 * sc(CLOCK_PAD)).max(sc(CLOCK_MIN))
}

/// Screen y of the bar's top edge when it is in place (bottom of its monitor, or its top in the tiling style).
pub(super) unsafe fn bar_top() -> i32 {
    if at_top() { barmon::top() } else { barmon::top() + barmon::height() - bar_h() - dock_gap() }
}

#[cfg(test)]
mod scale_tests {
    #[test]
    fn a_monitor_at_100_percent_keeps_its_own_scale() {
        assert_eq!(super::pick_scale(1.0, 1.5), 1.0);
        assert_eq!(super::pick_scale(2.0, 1.5), 2.0);
        assert_eq!(super::pick_scale(0.0, 1.5), 1.5);
    }
}
