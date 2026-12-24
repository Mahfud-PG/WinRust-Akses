use winrust_common::shortcuts::{self as sc, Action, Shortcut, Table, Tool, TOOLS};

pub(crate) const SIDE_W: i32 = 250;
pub(crate) const HEAD_H: i32 = 64;
pub(crate) const ROW_H: i32 = 54;
pub(crate) const GROUP_H: i32 = 34;
pub(crate) const FOOT_H: i32 = 42;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hit {
    Search,
    Nav(usize),
    ShowAll,
    ResetScope,
    Row(Action),
    RowReset(Action),
    RecWin,
    RecDisable,
    RecCancel,
}

pub(crate) enum Item {
    Header(Tool),
    Action(Action),
}

pub(crate) struct App {
    pub dpi: i32,
    pub fonts: [isize; 6], // 0 body, 1 title, 2 icons, 3 small, 4 bold small, 5 mono/keycap
    pub fonts_dpi: i32,
    pub mono: bool,
    pub table: Table,
    pub installed: [bool; TOOLS.len()],
    pub nav: Option<Tool>, // None = All installed (or all when show_all)
    pub show_all: bool,
    pub query: String,
    pub search_focused: bool,
    pub search_anim: f32,
    pub search_caret_on: bool,
    pub scroll: i32,
    pub hover: Option<Hit>,
    pub recording: Option<Action>,
    pub rec_mods: u32,
    pub rec_win: bool,
    pub armed_reset: bool,
    pub status: Option<(String, bool)>, // (message, is_error)
}

impl Default for App {
    fn default() -> Self {
        Self {
            dpi: 96,
            fonts: [0; 6],
            fonts_dpi: 0,
            mono: false,
            table: sc::defaults(),
            installed: [false; TOOLS.len()],
            nav: None,
            show_all: false,
            query: String::new(),
            search_focused: false,
            search_anim: 0.0,
            search_caret_on: false,
            scroll: 0,
            hover: None,
            recording: None,
            rec_mods: 0,
            rec_win: false,
            armed_reset: false,
            status: None,
        }
    }
}

pub(crate) fn parse_cli_arg(arg: &str) -> (Option<Tool>, bool) {
    let a = arg.trim();
    if a.eq_ignore_ascii_case("--all") {
        (None, true)
    } else {
        (Tool::from_id(a), false)
    }
}

pub(crate) fn tool_idx(t: Tool) -> usize {
    TOOLS.iter().position(|&x| x == t).unwrap_or(0)
}

pub(crate) fn any_installed(inst: &[bool; TOOLS.len()]) -> bool {
    inst.iter().any(|&x| x)
}

pub(crate) fn sidebar_tools(inst: &[bool; TOOLS.len()], show_all: bool) -> Vec<Tool> {
    TOOLS.iter().copied().filter(|&t| show_all || inst[tool_idx(t)]).collect()
}

pub(crate) fn accepts_search_char(a: &App) -> bool {
    a.search_focused && a.recording.is_none()
}

pub(crate) fn should_translate_key(a: &App, is_sys: bool) -> bool {
    if is_sys { a.recording.is_none() } else { accepts_search_char(a) }
}

pub(crate) fn step_search_anim(current: f32, focused: bool, step: f32) -> (f32, bool) {
    let target = if focused { 1.0 } else { 0.0 };
    let diff = target - current;
    if diff.abs() <= step || diff.abs() <= 1e-4 {
        (target, false)
    } else {
        ((current + diff.signum() * step).clamp(0.0, 1.0), true)
    }
}

pub(crate) fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn matches_text(label: &str, tool_name: &str, tool_id: &str, sc: Shortcut, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    label.to_lowercase().contains(&q)
        || tool_name.to_lowercase().contains(&q)
        || tool_id.to_lowercase().contains(&q)
        || sc.display().to_lowercase().contains(&q)
        || sc.format().to_lowercase().contains(&q)
}

pub(crate) fn matches_query(act: Action, sc: Shortcut, query: &str) -> bool {
    matches_text(act.label(), act.tool().name(), act.tool().id(), sc, query)
}

pub(crate) fn visible_items(a: &App) -> Vec<Item> {
    let mut out = vec![];
    let tools: Vec<Tool> = match a.nav {
        Some(t) => vec![t],
        None => sidebar_tools(&a.installed, a.show_all),
    };
    for t in tools {
        let acts: Vec<Action> = sc::ALL.iter().copied().filter(|&act| act.tool() == t && matches_query(act, a.table[act as usize], &a.query)).collect();
        if acts.is_empty() {
            continue;
        }
        if a.nav.is_none() {
            out.push(Item::Header(t));
        }
        for act in acts {
            out.push(Item::Action(act));
        }
    }
    out
}

pub(crate) fn item_height(it: &Item) -> i32 {
    match it {
        Item::Header(_) => GROUP_H,
        Item::Action(_) => ROW_H,
    }
}

pub(crate) fn content_height(items: &[Item]) -> i32 {
    items.iter().map(item_height).sum()
}

pub(crate) fn max_scroll(items: &[Item], ch_logical: i32) -> i32 {
    let view = (ch_logical - HEAD_H - FOOT_H - 16).max(0);
    (content_height(items) - view).max(0)
}

pub(crate) fn customized_count(t: &Table, tool: Option<Tool>) -> usize {
    sc::ALL.iter().filter(|&&a| tool.is_none_or(|x| a.tool() == x) && t[a as usize] != a.default()).count()
}

/// Picks dark or light text depending on the perceived luminance of `bg` (Win32 COLORREF `0x00BBGGRR`).
pub(crate) fn contrast_on(bg: u32) -> u32 {
    let (r, g, b) = ((bg & 0xFF) as f32, ((bg >> 8) & 0xFF) as f32, ((bg >> 16) & 0xFF) as f32);
    if 0.299 * r + 0.587 * g + 0.114 * b > 140.0 { 0x00101010 } else { 0x00FFFFFF }
}

/// Rejects an assignment if it collides with another active shortcut.
pub(crate) fn check_assignment(act: Action, s: Shortcut, table: &Table, only_installed: bool) -> Result<(), Action> {
    match sc::conflict_for(act, s, table, only_installed) {
        Some(other) => Err(other),
        None => Ok(()),
    }
}

// ---------- layout rects (logical px) ----------

pub(crate) fn search_rect() -> [i32; 4] {
    [14, 16, SIDE_W - 14, 48]
}

pub(crate) fn show_all_rect(ch_log: i32) -> [i32; 4] {
    [14, ch_log - 42, SIDE_W - 14, ch_log - 12]
}

pub(crate) fn nav_rect(idx: usize) -> [i32; 4] {
    let y = 62 + idx as i32 * 40;
    [10, y, SIDE_W - 10, y + 34]
}

pub(crate) fn reset_scope_rect(cw_log: i32) -> [i32; 4] {
    [cw_log - 184, 16, cw_log - 24, 46]
}

pub(crate) fn rec_cancel_rect(right_x: i32, top: i32, bot: i32) -> [i32; 4] {
    let mid = (top + bot) / 2;
    [right_x - 72, mid - 14, right_x - 8, mid + 14]
}

pub(crate) fn rec_disable_rect(right_x: i32, top: i32, bot: i32) -> [i32; 4] {
    let c = rec_cancel_rect(right_x, top, bot);
    [c[0] - 72, c[1], c[0] - 8, c[3]]
}

pub(crate) fn rec_win_rect(right_x: i32, top: i32, bot: i32) -> [i32; 4] {
    let d = rec_disable_rect(right_x, top, bot);
    [d[0] - 58, d[1], d[0] - 8, d[3]]
}

pub(crate) fn row_reset_rect(right_x: i32, top: i32, bot: i32) -> [i32; 4] {
    let mid = (top + bot) / 2;
    [right_x - 34, mid - 14, right_x - 6, mid + 14]
}

pub(crate) fn hit_test(a: &App, cw_log: i32, ch_log: i32, lx: i32, ly: i32) -> Option<Hit> {
    let inside = |r: [i32; 4]| lx >= r[0] && lx <= r[2] && ly >= r[1] && ly <= r[3];
    if inside(search_rect()) {
        return Some(Hit::Search);
    }
    if inside(show_all_rect(ch_log)) {
        return Some(Hit::ShowAll);
    }
    let tools = sidebar_tools(&a.installed, a.show_all);
    for idx in 0..=tools.len() {
        if inside(nav_rect(idx)) {
            return Some(Hit::Nav(idx));
        }
    }
    if inside(reset_scope_rect(cw_log)) {
        return Some(Hit::ResetScope);
    }
    if ly < HEAD_H || ly > ch_log - FOOT_H || lx < SIDE_W + 24 || lx > cw_log - 24 {
        return None;
    }
    let items = visible_items(a);
    let mut y = HEAD_H + 8 - a.scroll;
    let right_x = cw_log - 24;
    for it in &items {
        let h = item_height(it);
        if ly >= y && ly < y + h {
            if let Item::Action(act) = *it {
                if a.recording == Some(act) {
                    if inside(rec_cancel_rect(right_x, y, y + h)) {
                        return Some(Hit::RecCancel);
                    }
                    if inside(rec_disable_rect(right_x, y, y + h)) {
                        return Some(Hit::RecDisable);
                    }
                    if inside(rec_win_rect(right_x, y, y + h)) {
                        return Some(Hit::RecWin);
                    }
                } else if a.table[act as usize] != act.default() && inside(row_reset_rect(right_x, y, y + h)) {
                    return Some(Hit::RowReset(act));
                }
                return Some(Hit::Row(act));
            }
            return None;
        }
        y += h;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_arg_parses_tool_and_all() {
        assert_eq!(parse_cli_arg("rust-explorer"), (Some(Tool::Explorer), false));
        assert_eq!(parse_cli_arg("--all"), (None, true));
        assert_eq!(parse_cli_arg(""), (None, false));
    }

    #[test]
    fn query_filters_by_action_tool_or_key_including_unicode() {
        let sc = Shortcut::parse("Win+Alt+T", true).unwrap();
        assert!(matches_query(Action::BarTile, sc, "win+alt"));
        assert!(matches_query(Action::BarTile, sc, "topbar"));
        assert!(!matches_query(Action::BarTile, sc, "photoview"));
        let search_sc = Shortcut::parse("Alt+Space", true).unwrap();
        assert!(matches_query(Action::SearchOpen, search_sc, "alt+space"));
        assert!(matches_text("Открыть поиск", "Поиск (rust-search)", "rust-search", search_sc, "поиск"));
        assert!(matches_text("Открыть поиск", "Поиск (rust-search)", "rust-search", search_sc, "ПОИСК"));
    }

    #[test]
    fn scroll_bounds_and_hit_testing() {
        let mut a = App::default();
        a.dpi = 96;
        a.table = sc::defaults();
        a.installed = [true; TOOLS.len()];
        a.nav = Some(Tool::WizTree);
        let items = visible_items(&a);
        assert_eq!(items.len(), 3);
        assert_eq!(max_scroll(&items, 640), 0);
        assert!(matches!(hit_test(&a, 960, 640, SIDE_W + 40, HEAD_H + 20), Some(Hit::Row(Action::DiskUp))));
        assert!(matches!(hit_test(&a, 960, 640, 40, 24), Some(Hit::Search)));

        a.recording = Some(Action::DiskUp);
        let right_x = 960 - 24;
        let top = HEAD_H + 8;
        let bot = top + ROW_H;
        let wr = rec_win_rect(right_x, top, bot);
        assert!(matches!(hit_test(&a, 960, 640, (wr[0] + wr[2]) / 2, (wr[1] + wr[3]) / 2), Some(Hit::RecWin)));
    }

    #[test]
    fn contrast_picks_light_or_dark_text_by_luminance() {
        // Dark blue (COLORREF: R=0, G=60, B=180) -> white text
        assert_eq!(contrast_on(0x00B4_3C00), 0x00FFFFFF);
        // Bright yellow (COLORREF: R=255, G=220, B=40) -> dark text
        assert_eq!(contrast_on(0x0028_DCFF), 0x00101010);
        assert_eq!(contrast_on(0x0000_0000), 0x00FFFFFF);
        assert_eq!(contrast_on(0x00FF_FFFF), 0x00101010);
    }

    #[test]
    fn check_assignment_rejects_conflicts() {
        let t = sc::defaults();
        assert_eq!(check_assignment(Action::TaskmgrToggle, Action::BarTile.default(), &t, false), Err(Action::BarTile));
        assert_eq!(check_assignment(Action::TaskmgrToggle, Shortcut::parse("Ctrl+Shift+Esc", true).unwrap(), &t, false), Ok(()));
    }

    #[test]
    fn search_char_requires_focus_and_not_recording() {
        let mut a = App::default();
        assert!(!accepts_search_char(&a));
        assert!(!should_translate_key(&a, false));
        assert!(should_translate_key(&a, true));
        a.search_focused = true;
        assert!(accepts_search_char(&a));
        assert!(should_translate_key(&a, false));
        assert!(should_translate_key(&a, true));
        a.recording = Some(Action::DiskUp);
        assert!(!accepts_search_char(&a));
        assert!(!should_translate_key(&a, false));
        assert!(!should_translate_key(&a, true));
    }

    #[test]
    fn search_anim_converges_and_stops() {
        let mut v = 0.0;
        let mut steps = 0;
        loop {
            let (next, keep) = step_search_anim(v, true, 0.25);
            v = next;
            steps += 1;
            if !keep {
                break;
            }
        }
        assert_eq!(v, 1.0);
        assert_eq!(steps, 4);
        assert_eq!(step_search_anim(1.0, true, 0.25), (1.0, false));

        let mut v = 1.0;
        loop {
            let (next, keep) = step_search_anim(v, false, 0.25);
            v = next;
            if !keep {
                break;
            }
        }
        assert_eq!(v, 0.0);
        assert_eq!(step_search_anim(0.0, false, 0.25), (0.0, false));

        assert_eq!(smoothstep(-0.5), 0.0);
        assert_eq!(smoothstep(0.0), 0.0);
        assert_eq!(smoothstep(0.5), 0.5);
        assert_eq!(smoothstep(1.0), 1.0);
        assert_eq!(smoothstep(1.5), 1.0);
    }
}
