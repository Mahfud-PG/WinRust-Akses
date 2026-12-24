//! topbar flyouts: Start pinned-page layout, drag-and-drop sorting, open Pinned Group overlay, and inline rename.
//! (split out of fly.rs and start.rs to keep module boundaries clean).

use super::*;

pub(super) const START_HEADER_H: i32 = 34;
pub(super) const PIN_H: i32 = 86;
pub(super) const LIST_H: i32 = 40;
const RECENT_H: i32 = 64;
pub(super) const LETTER_H: i32 = 24;
pub(super) const SECTION_GAP: i32 = 20;
pub(super) const WHEEL_STEP: i32 = 80;
pub(super) const GROUP_COLS: usize = 4;
pub(super) const GROUP_CARD_W: i32 = 400;
pub(super) const GROUP_TITLE_H: i32 = 48;
pub(super) const GROUP_ANIM_MS: f32 = 140.0;
pub(super) const TILE_GLIDE_MS: f32 = 220.0;
pub(super) const CARET_TIMER_ID: usize = 7;

#[derive(Clone, Copy)]
pub(super) struct OpenPinGroup {
    pub(super) idx: usize,
    pub(super) from: RECT,
    pub(super) t0: std::time::Instant,
    pub(super) scroll_row: usize,
    pub(super) sel: usize,
}

#[derive(Clone)]
pub(super) struct GroupRename {
    pub(super) buf: String,
    pub(super) cursor: usize,
    pub(super) anchor: usize,
    pub(super) dragging: bool,
}

impl GroupRename {
    pub(super) fn sel_range(&self) -> (usize, usize) {
        let len = self.buf.chars().count();
        let (a, c) = (self.anchor.min(len), self.cursor.min(len));
        (a.min(c), a.max(c))
    }

    pub(super) fn has_sel(&self) -> bool {
        let (lo, hi) = self.sel_range();
        lo < hi
    }

    pub(super) fn delete_sel(&mut self) -> bool {
        let (lo, hi) = self.sel_range();
        if lo >= hi {
            return false;
        }
        let (lb, hb) = (char_byte_idx(&self.buf, lo), char_byte_idx(&self.buf, hi));
        self.buf.drain(lb..hb);
        self.cursor = lo;
        self.anchor = lo;
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PinDragSrc {
    Top(usize),
    Member { group: usize, member: usize },
}

#[derive(Clone, Copy)]
pub(super) struct PinDrag {
    pub(super) src: PinDragSrc,
    pub(super) down: (i32, i32),
    pub(super) cur: (i32, i32),
    pub(super) active: bool,
    pub(super) dirty: bool,
}

thread_local! {
    pub(super) static SCROLL_Y: Cell<i32> = const { Cell::new(0) };
    pub(super) static OPEN_PIN_GROUP: Cell<Option<OpenPinGroup>> = const { Cell::new(None) };
    pub(super) static GROUP_RENAME: RefCell<Option<GroupRename>> = const { RefCell::new(None) };
    pub(super) static PIN_DRAG: Cell<Option<PinDrag>> = const { Cell::new(None) };
    pub(super) static TILE_GLIDE: RefCell<HashMap<String, (f32, f32, std::time::Instant)>> = RefCell::new(HashMap::new());
    pub(super) static CARET_ON: Cell<bool> = const { Cell::new(true) };
}

pub(super) fn lock_pins() -> std::sync::MutexGuard<'static, crate::start_pins::PinLayout> {
    PIN_LAYOUT.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn lock_apps() -> std::sync::MutexGuard<'static, Vec<AppEntry>> {
    APPS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn lock_open_group() -> std::sync::MutexGuard<'static, String> {
    OPEN_GROUP.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

pub(super) fn default_group_name() -> &'static str {
    t!(
        "Новая группа",
        "New group",
        ja: "新しいグループ",
        pt: "Novo grupo",
        zh: "新建分组",
        cs: "Nová skupina",
        es: "Nuevo grupo",
        de: "Neue Gruppe",
        fr: "Nouveau groupe",
        tr: "Yeni grup",
        tw: "新群組",
        ko: "새 그룹"
    )
}

#[derive(Clone)]
pub(super) enum StartNode {
    SectionHeader { text: &'static str, top: i32, bottom: i32 },
    LetterHeader { label: String, top: i32, bottom: i32 },
    PinTile { idx: usize, left: i32, top: i32, right: i32, bottom: i32 },
    AppRow { idx: usize, left: i32, top: i32, right: i32, bottom: i32, tile: bool },
}

pub(super) struct StartLayout {
    pub(super) nodes: Vec<StartNode>,
    pub(super) filtered: Vec<usize>,
    pub(super) content_h: i32,
    pub(super) pin_count: usize,
    pub(super) recent_count: usize,
    pub(super) horizontal_recent: bool,
    pub(super) app_count: usize,
    pub(super) all_grid: bool,
}

pub(super) fn start_vp_bottom() -> i32 {
    start_h() - foot()
}

pub(super) fn start_vp_h() -> i32 {
    (start_vp_bottom() - list_y()).max(1)
}

pub(super) fn max_scroll_y(content_h: i32) -> i32 {
    (content_h - start_vp_h()).max(0)
}

pub(super) fn all_grid() -> bool {
    crate::opt(crate::Opt::StartGrid) != 0 && QUERY.with_borrow(|q| q.is_empty())
}

fn visible_pin_count(query_empty: bool) -> usize {
    let pin_count = if query_empty { lock_pins().items.len() } else { 0 };
    crate::start_pins::visible_pin_count(crate::opt(crate::Opt::NoStartPins), query_empty, pin_count)
}

/// Apps listed under an expanded Start folder shift right by half an app icon, so the folder reads as their parent.
fn folder_indent() -> i32 {
    (crate::app_icon::logical(i18n::style::bar_size(), i18n::style::icon_size(), crate::opt(crate::Opt::AppIconPx)) / 2).max(1)
}

pub(super) fn letter_bucket(name: &str) -> String {
    match name.trim_start().chars().next() {
        Some(c) if c.is_alphabetic() => c.to_uppercase().to_string(),
        _ => "#".to_string(),
    }
}

// Keep the six columns aligned with Pinned and the optional All grid, even for one shortcut.
fn recent_column(w: i32, idx: usize) -> (i32, i32) {
    let pad = (w / 4).clamp(0, 12);
    let span = (w - 2 * pad).max(0);
    let edge = |i| pad + span * i as i32 / GRID_COLS as i32;
    (edge(idx), edge(idx + 1))
}

fn recent_horizontal(cur: usize, first: usize, size: usize, right: bool) -> usize {
    if right { (cur + 1).min(first + size - 1) } else { cur.saturating_sub(1).max(first) }
}

/// Unified vertical layout for Start's single scrollable page in logical px relative to `list_y()`.
pub(super) fn start_layout(w: i32) -> StartLayout {
    let query_empty = QUERY.with_borrow(|q| q.is_empty());
    let grid_all = all_grid();
    let pin_count = visible_pin_count(query_empty);
    let f = filtered();
    let recent_count = SEG.get().n;
    let horizontal_recent = crate::start_recent_layout() == crate::StartRecentLayout::Horizontal;
    let app_count = f.len();
    let mut nodes = Vec::with_capacity(pin_count + app_count + 32);
    let mut y = 0;

    if query_empty && pin_count > 0 {
        nodes.push(StartNode::SectionHeader {
            text: t!(
                "Закреплённые",
                "Pinned",
                ja: "ピン留め済み",
                pt: "Fixados",
                zh: "已固定",
                cs: "Připnuto",
                es: "Anclados",
                de: "Angeheftet",
                fr: "Épinglés",
                tr: "Sabitlenenler",
                tw: "已釘選",
                ko: "고정됨"
            ),
            top: y,
            bottom: y + START_HEADER_H,
        });
        y += START_HEADER_H;
        let cw = (w - 24) / GRID_COLS as i32;
        for idx in 0..pin_count {
            let (c, row) = ((idx % GRID_COLS) as i32, (idx / GRID_COLS) as i32);
            nodes.push(StartNode::PinTile {
                idx,
                left: 12 + c * cw,
                top: y + row * PIN_H,
                right: 12 + (c + 1) * cw,
                bottom: y + (row + 1) * PIN_H,
            });
        }
        let pin_rows = pin_count.div_ceil(GRID_COLS) as i32;
        y += pin_rows * PIN_H;
        y += SECTION_GAP;
    }

    if recent_count > 0 {
        nodes.push(StartNode::SectionHeader {
            text: t!("Недавние", "Recent", zh: "最近使用", tw: "最近使用"),
            top: y,
            bottom: y + START_HEADER_H,
        });
        y += START_HEADER_H;
        for idx in 0..recent_count {
            let (left, right, height) = if horizontal_recent {
                let (left, right) = recent_column(w, idx);
                (left, right, RECENT_H)
            } else {
                (12, w - 12, LIST_H)
            };
            nodes.push(StartNode::AppRow { idx, left, top: y, right, bottom: y + height, tile: horizontal_recent });
            if !horizontal_recent {
                y += height;
            }
        }
        if horizontal_recent {
            y += RECENT_H;
        }
        y += SECTION_GAP;
    }

    if query_empty {
        nodes.push(StartNode::SectionHeader {
            text: t!(
                "Все",
                "All",
                ja: "すべて",
                pt: "Todos",
                zh: "全部",
                cs: "Vše",
                es: "Todo",
                de: "Alle",
                fr: "Tout",
                tr: "Tümü",
                tw: "全部",
                ko: "모두"
            ),
            top: y,
            bottom: y + START_HEADER_H,
        });
        y += START_HEADER_H;
    }

    if grid_all {
        let cw = (w - 24) / GRID_COLS as i32;
        for idx in recent_count..app_count {
            let i = idx - recent_count;
            let (c, row) = ((i % GRID_COLS) as i32, (i / GRID_COLS) as i32);
            nodes.push(StartNode::AppRow {
                idx,
                left: 12 + c * cw,
                top: y + row * GRID_H,
                right: 12 + (c + 1) * cw,
                bottom: y + (row + 1) * GRID_H,
                tile: true,
            });
        }
        y += (app_count - recent_count).div_ceil(GRID_COLS) as i32 * GRID_H;
    } else if query_empty {
        let apps = lock_apps();
        let open_folder = lock_open_group().clone();
        let indent = folder_indent();
        let mut last_bucket: Option<String> = None;
        for (idx, &ai) in f.iter().enumerate().skip(recent_count) {
            let mut left = 12;
            if let Some(app) = apps.get(ai) {
                if is_open_folder_child(app, &open_folder) {
                    left += indent;
                } else {
                    let bucket = letter_bucket(&app.name);
                    if last_bucket.as_deref() != Some(bucket.as_str()) {
                        nodes.push(StartNode::LetterHeader { label: bucket.clone(), top: y, bottom: y + LETTER_H });
                        y += LETTER_H;
                        last_bucket = Some(bucket);
                    }
                }
            }
            nodes.push(StartNode::AppRow { idx, left, top: y, right: w - 12, bottom: y + LIST_H, tile: false });
            y += LIST_H;
        }
    } else {
        for idx in 0..app_count {
            nodes.push(StartNode::AppRow { idx, left: 12, top: y, right: w - 12, bottom: y + LIST_H, tile: false });
            y += LIST_H;
        }
    }

    StartLayout { nodes, filtered: f, content_h: y, pin_count, recent_count, horizontal_recent, app_count, all_grid: grid_all }
}

pub(super) fn start_node_rect(left: i32, top: i32, right: i32, bottom: i32, scroll_y: i32) -> RECT {
    let dy = list_y() - scroll_y;
    r(left, top + dy, right, bottom + dy)
}

pub(super) fn clip_to_vp(rc: RECT) -> Option<RECT> {
    let top = rc.top.max(sc(list_y()));
    let bottom = rc.bottom.min(sc(start_vp_bottom()));
    if bottom > top { Some(RECT { top, bottom, ..rc }) } else { None }
}

pub(super) fn pin_tile_rect(w: i32, idx: usize) -> Option<RECT> {
    let sy = SCROLL_Y.get();
    start_layout(w).nodes.into_iter().find_map(|n| match n {
        StartNode::PinTile { idx: i, left, top, right, bottom } if i == idx => Some(start_node_rect(left, top, right, bottom, sy)),
        _ => None,
    })
}

pub(super) fn clamp_start_scroll(w: i32) {
    let layout = start_layout(w);
    let max_y = max_scroll_y(layout.content_h);
    SCROLL_Y.set(SCROLL_Y.get().clamp(0, max_y));
    let total = layout.pin_count + layout.app_count;
    SEL.set(SEL.get().min(total.saturating_sub(1)));
}

pub(super) fn move_start_sel(w: i32, wp: usize) -> bool {
    let layout = start_layout(w);
    let total = layout.pin_count + layout.app_count;
    if total == 0 {
        return false;
    }
    let cur = SEL.get().min(total - 1);
    let in_pin = cur < layout.pin_count;
    let is_lr = wp == VK_LEFT as usize || wp == VK_RIGHT as usize;
    let in_recent = !in_pin && cur - layout.pin_count < layout.recent_count;
    let horizontal_keys = in_pin || if in_recent { layout.horizontal_recent } else { layout.all_grid };
    if is_lr && !horizontal_keys {
        return false;
    }
    let next = if in_recent && is_lr {
        recent_horizontal(cur, layout.pin_count, layout.recent_count, wp == VK_RIGHT as usize)
    } else if layout.recent_count > 0 && !is_lr {
        let rects = layout.nodes.iter().filter_map(|n| match *n {
            StartNode::PinTile { idx, left, top, right, .. } => Some((idx, left + right, top)),
            StartNode::AppRow { idx, left, top, right, .. } => Some((layout.pin_count + idx, left + right, top)),
            _ => None,
        });
        let (_, x, y) = rects.clone().find(|r| r.0 == cur).unwrap_or((cur, 0, 0));
        let down = wp == VK_DOWN as usize;
        rects.filter(|r| if down { r.2 > y } else { r.2 < y })
            .min_by_key(|r| (r.2.abs_diff(y), r.1.abs_diff(x)))
            .map_or(cur, |r| r.0)
    } else if in_pin {
        match wp as u16 {
            VK_LEFT => cur.saturating_sub(1),
            VK_RIGHT => (cur + 1).min(total - 1),
            VK_UP => cur.saturating_sub(GRID_COLS),
            VK_DOWN => {
                if cur + GRID_COLS < layout.pin_count {
                    cur + GRID_COLS
                } else if cur / GRID_COLS < (layout.pin_count - 1) / GRID_COLS {
                    layout.pin_count - 1
                } else if layout.app_count > 0 {
                    if layout.all_grid {
                        layout.pin_count + (cur % GRID_COLS).min(layout.app_count - 1)
                    } else {
                        layout.pin_count
                    }
                } else {
                    cur
                }
            }
            _ => cur,
        }
    } else {
        let ai = cur - layout.pin_count;
        if layout.all_grid {
            match wp as u16 {
                VK_LEFT => cur.saturating_sub(1),
                VK_RIGHT => (cur + 1).min(total - 1),
                VK_DOWN => (cur + GRID_COLS).min(total - 1),
                VK_UP => {
                    if ai >= GRID_COLS {
                        cur - GRID_COLS
                    } else if layout.pin_count > 0 {
                        let last_row_start = ((layout.pin_count - 1) / GRID_COLS) * GRID_COLS;
                        (last_row_start + ai).min(layout.pin_count - 1)
                    } else {
                        0
                    }
                }
                _ => cur,
            }
        } else {
            match wp as u16 {
                VK_DOWN => (cur + 1).min(total - 1),
                VK_UP => cur.saturating_sub(1),
                _ => cur,
            }
        }
    };
    SEL.set(next);
    let bounds = layout.nodes.iter().find_map(|n| match *n {
        StartNode::PinTile { idx, top, bottom, .. } if next < layout.pin_count && idx == next => Some((top, bottom)),
        StartNode::AppRow { idx, top, bottom, .. } if next >= layout.pin_count && idx == next - layout.pin_count => Some((top, bottom)),
        _ => None,
    });
    if let Some((top, bottom)) = bounds {
        let vp_h = start_vp_h();
        let mut sy = SCROLL_Y.get();
        if next == 0 {
            sy = 0;
        } else if top < sy {
            sy = top;
        } else if bottom > sy + vp_h {
            sy = bottom - vp_h;
        }
        SCROLL_Y.set(sy.clamp(0, max_scroll_y(layout.content_h)));
    }
    true
}

pub(super) unsafe fn activate_start_sel(w: i32) -> bool {
    let query_empty = QUERY.with_borrow(|q| q.is_empty());
    let pin_count = visible_pin_count(query_empty);
    let sel = SEL.get();
    if sel < pin_count {
        activate_pin_item(w, sel)
    } else {
        launch(sel - pin_count)
    }
}

pub(super) fn app_name_for_path(apps: &[AppEntry], path: &str) -> String {
    if let Some(a) = apps.iter().find(|a| a.path_str.eq_ignore_ascii_case(path)) {
        return a.name.clone();
    }
    let stem = std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().to_string();
    stem.chars().take(1).flat_map(char::to_uppercase).chain(stem.chars().skip(1)).collect()
}

pub(super) unsafe fn launch_path(path: &str) {
    let store_name = lock_apps().iter().find(|a| a.path_str.eq_ignore_ascii_case(path) && a.is_store).map(|a| a.name.clone());
    if let Some(name) = store_name {
        bump_name(&name);
    }
    open(&wide(path));
}

pub(super) unsafe fn activate_pin_item(w: i32, idx: usize) -> bool {
    let item = lock_pins().items.get(idx).cloned();
    match item {
        Some(crate::start_pins::StartItem::App(path)) => {
            launch_path(&path);
            true
        }
        Some(crate::start_pins::StartItem::Group { .. }) => {
            let from = pin_tile_rect(w, idx).unwrap_or_else(|| r(w / 2 - 44, list_y(), w / 2 + 44, list_y() + PIN_H));
            OPEN_PIN_GROUP.set(Some(OpenPinGroup { idx, from, t0: std::time::Instant::now(), scroll_row: 0, sel: 0 }));
            cancel_group_rename(FH.get());
            false
        }
        None => false,
    }
}

pub(super) fn pt_in_rect(rc: RECT, x: i32, y: i32) -> bool {
    x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
}

/// Number of visible rows inside an open Pinned Group card, clamped to fit `h` even at 175%-200% DPI.
pub(super) fn group_visible_rows(h: i32, member_count: usize) -> usize {
    let max_fit = ((h - 48 - GROUP_TITLE_H - 16) / GRID_H).clamp(1, 4) as usize;
    member_count.div_ceil(GROUP_COLS).max(1).min(max_fit)
}

pub(super) fn group_max_scroll_row(h: i32, member_count: usize) -> usize {
    let total_rows = member_count.div_ceil(GROUP_COLS).max(1);
    total_rows.saturating_sub(group_visible_rows(h, member_count))
}

/// Centered 4-column card rect for an open Pinned Group (in physical client px), never overflowing `h`.
pub(super) fn group_card_rect(w: i32, h: i32, member_count: usize) -> RECT {
    let rows = group_visible_rows(h, member_count) as i32;
    let card_h = GROUP_TITLE_H + rows * GRID_H + 16;
    let card_w = GROUP_CARD_W.min((w - 24).max(200));
    let left = (w - card_w) / 2;
    let top = ((h - card_h) / 2).max(16);
    r(left, top, left + card_w, (top + card_h).min(h - 16))
}

pub(super) fn group_title_rect(card: RECT) -> RECT {
    RECT { left: card.left + sc(16), top: card.top + sc(10), right: card.right - sc(16), bottom: card.top + sc(42) }
}

/// Visible rect of member `j` inside the open Pinned Group card, taking vertical row scroll into account.
pub(super) fn group_member_rect(card: RECT, j: usize, scroll_row: usize, visible_rows: usize) -> Option<RECT> {
    let (col, row) = (j % GROUP_COLS, j / GROUP_COLS);
    if row < scroll_row || row >= scroll_row + visible_rows {
        return None;
    }
    let vis_row = (row - scroll_row) as i32;
    let cw = (card.right - card.left - sc(32)) / GROUP_COLS as i32;
    let left = card.left + sc(16) + col as i32 * cw;
    let top = card.top + sc(GROUP_TITLE_H) + vis_row * sc(GRID_H);
    Some(RECT { left, top, right: left + cw, bottom: top + sc(GRID_H) })
}

pub(super) fn open_group_snapshot() -> Option<(OpenPinGroup, String, Vec<String>)> {
    let mut og = OPEN_PIN_GROUP.get()?;
    let layout = lock_pins();
    match layout.items.get(og.idx) {
        Some(crate::start_pins::StartItem::Group { name, apps }) => {
            let h = size(Kind::Start).1;
            let max_sr = group_max_scroll_row(h, apps.len());
            let clamped_sr = og.scroll_row.min(max_sr);
            let clamped_sel = og.sel.min(apps.len().saturating_sub(1));
            if clamped_sr != og.scroll_row || clamped_sel != og.sel {
                og.scroll_row = clamped_sr;
                og.sel = clamped_sel;
                OPEN_PIN_GROUP.set(Some(og));
            }
            Some((og, name.clone(), apps.clone()))
        }
        _ => None,
    }
}

pub(super) fn scroll_pin_group(up: bool) -> bool {
    let Some((mut og, _, members)) = open_group_snapshot() else { return false };
    let h = size(Kind::Start).1;
    let max_sr = group_max_scroll_row(h, members.len());
    if max_sr == 0 {
        return false;
    }
    let next = if up { og.scroll_row.saturating_sub(1) } else { (og.scroll_row + 1).min(max_sr) };
    if next == og.scroll_row {
        return false;
    }
    og.scroll_row = next;
    OPEN_PIN_GROUP.set(Some(og));
    clear_tile_glide();
    true
}

pub(super) fn move_pin_group_sel(wp: usize) -> bool {
    let Some((mut og, _, members)) = open_group_snapshot() else { return false };
    let n = members.len();
    if n == 0 {
        return false;
    }
    let cur = og.sel.min(n - 1);
    let next = match wp as u16 {
        VK_LEFT => cur.saturating_sub(1),
        VK_RIGHT => (cur + 1).min(n - 1),
        VK_UP => cur.saturating_sub(GROUP_COLS),
        VK_DOWN => (cur + GROUP_COLS).min(n - 1),
        _ => return false,
    };
    let h = size(Kind::Start).1;
    let vis = group_visible_rows(h, n);
    let row = next / GROUP_COLS;
    if row < og.scroll_row {
        og.scroll_row = row;
    } else if row >= og.scroll_row + vis {
        og.scroll_row = row + 1 - vis;
    }
    og.sel = next;
    OPEN_PIN_GROUP.set(Some(og));
    true
}

pub(super) unsafe fn activate_pin_group_sel() -> bool {
    let Some((og, _, members)) = open_group_snapshot() else { return false };
    if let Some(path) = members.get(og.sel) {
        launch_path(path);
        return true;
    }
    false
}

pub(super) unsafe fn close_pin_group(hw: HWND, commit: bool) {
    if commit {
        commit_group_rename(hw);
    } else {
        cancel_group_rename(hw);
    }
    OPEN_PIN_GROUP.set(None);
}

pub(super) fn char_byte_idx(s: &str, ci: usize) -> usize {
    s.char_indices().nth(ci).map_or(s.len(), |(b, _)| b)
}

pub(super) unsafe fn group_rename_hit_char(hw: HWND, title_rc: RECT, buf: &str, x: i32) -> usize {
    let dc = GetDC(hw);
    if dc.is_null() {
        return buf.chars().count();
    }
    let face = wide(ui_face());
    let f = CreateFontW(-sc(15), 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
    let old = SelectObject(dc, f);
    let inner_l = title_rc.left + sc(10);
    let inner_r = title_rc.right - sc(10);
    let mut full_rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if !buf.is_empty() {
        DrawTextW(dc, wide(buf).as_ptr(), -1, &mut full_rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
    }
    let tx = ((inner_l + inner_r - full_rc.right) / 2).max(inner_l);
    let rel = x - tx;
    let count = buf.chars().count();
    let mut best = count;
    let mut prev_w = 0;
    for i in 0..=count {
        let w = if i == 0 {
            0
        } else {
            let b = char_byte_idx(buf, i);
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            DrawTextW(dc, wide(&buf[..b]).as_ptr(), -1, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            rc.right
        };
        if i > 0 && rel < (prev_w + w) / 2 {
            best = i - 1;
            break;
        }
        prev_w = w;
    }
    SelectObject(dc, old);
    DeleteObject(f);
    ReleaseDC(hw, dc);
    best
}

unsafe fn reset_caret_timer(hw: HWND) {
    CARET_ON.set(true);
    if !hw.is_null() {
        SetTimer(hw, CARET_TIMER_ID, 530, None);
    }
}

unsafe fn stop_caret_timer(hw: HWND) {
    CARET_ON.set(true);
    if !hw.is_null() {
        KillTimer(hw, CARET_TIMER_ID);
    }
}

pub(super) unsafe fn end_group_rename_drag() {
    let was_dragging = GROUP_RENAME.with_borrow_mut(|slot| {
        if let Some(r) = slot.as_mut() {
            let d = r.dragging;
            r.dragging = false;
            d
        } else {
            false
        }
    });
    if was_dragging {
        ReleaseCapture();
    }
}

pub(super) unsafe fn start_group_rename(hw: HWND, title_rc: RECT, x: i32) {
    let existing = GROUP_RENAME.with_borrow(|slot| slot.as_ref().map(|r| r.buf.clone()));
    if let Some(buf) = existing {
        let hit = group_rename_hit_char(hw, title_rc, &buf, x);
        GROUP_RENAME.with_borrow_mut(|slot| {
            if let Some(r) = slot.as_mut() {
                r.cursor = hit;
                r.anchor = hit;
                r.dragging = true;
            }
        });
        reset_caret_timer(hw);
        SetCapture(hw);
        return;
    }
    if let Some((_, name, _)) = open_group_snapshot() {
        let hit = group_rename_hit_char(hw, title_rc, &name, x);
        GROUP_RENAME.set(Some(GroupRename { buf: name, cursor: hit, anchor: hit, dragging: true }));
        reset_caret_timer(hw);
        SetCapture(hw);
    }
}

pub(super) unsafe fn cancel_group_rename(hw: HWND) {
    end_group_rename_drag();
    GROUP_RENAME.set(None);
    stop_caret_timer(hw);
}

pub(super) unsafe fn commit_group_rename(hw: HWND) {
    end_group_rename_drag();
    stop_caret_timer(hw);
    let Some(r) = GROUP_RENAME.take() else { return };
    let Some(og) = OPEN_PIN_GROUP.get() else { return };
    let mut layout = lock_pins();
    if layout.rename_group(og.idx, &r.buf) {
        save_pins(&layout);
    }
}

pub(super) unsafe fn handle_group_rename_move(hw: HWND, wp: WPARAM, x: i32) {
    if !GROUP_RENAME.with_borrow(|slot| slot.as_ref().is_some_and(|r| r.dragging)) {
        return;
    }
    if (wp & 1) == 0 /* MK_LBUTTON */ {
        end_group_rename_drag();
    } else if let Some((_, _, members)) = open_group_snapshot() {
        let (sw, sh) = size(Kind::Start);
        let title_rc = group_title_rect(group_card_rect(sw, sh, members.len()));
        let buf = GROUP_RENAME.with_borrow(|slot| slot.as_ref().map(|r| r.buf.clone()).unwrap_or_default());
        let hit = group_rename_hit_char(hw, title_rc, &buf, x);
        GROUP_RENAME.with_borrow_mut(|slot| {
            if let Some(r) = slot.as_mut() {
                r.cursor = hit;
            }
        });
        InvalidateRect(hw, null(), 0);
    }
}

pub(super) unsafe fn handle_group_rename_key(hw: HWND, wp: usize) -> bool {
    let shift = GetKeyState(VK_SHIFT as i32) < 0;
    let handled = GROUP_RENAME.with_borrow_mut(|slot| {
        let Some(r) = slot.as_mut() else { return false };
        let len = r.buf.chars().count();
        r.cursor = r.cursor.min(len);
        r.anchor = r.anchor.min(len);
        match wp as u16 {
            VK_LEFT => {
                if !shift && r.has_sel() {
                    r.cursor = r.sel_range().0;
                } else {
                    r.cursor = r.cursor.saturating_sub(1);
                }
                if !shift {
                    r.anchor = r.cursor;
                }
                true
            }
            VK_RIGHT => {
                if !shift && r.has_sel() {
                    r.cursor = r.sel_range().1;
                } else {
                    r.cursor = (r.cursor + 1).min(len);
                }
                if !shift {
                    r.anchor = r.cursor;
                }
                true
            }
            VK_HOME => {
                r.cursor = 0;
                if !shift {
                    r.anchor = 0;
                }
                true
            }
            VK_END => {
                r.cursor = len;
                if !shift {
                    r.anchor = len;
                }
                true
            }
            VK_DELETE => {
                if !r.delete_sel() && r.cursor < len {
                    let b = char_byte_idx(&r.buf, r.cursor);
                    r.buf.remove(b);
                }
                true
            }
            _ => false,
        }
    });
    if handled {
        reset_caret_timer(hw);
    }
    handled
}

pub(super) unsafe fn handle_group_rename_char(hw: HWND, c: u32) {
    match c {
        13 => {
            commit_group_rename(hw);
            return;
        }
        1 => GROUP_RENAME.with_borrow_mut(|slot| {
            if let Some(r) = slot.as_mut() {
                r.anchor = 0;
                r.cursor = r.buf.chars().count();
            }
        }), // Ctrl+A
        3 => {
            let txt = GROUP_RENAME.with_borrow(|slot| {
                let r = slot.as_ref()?;
                if r.buf.is_empty() {
                    return None;
                }
                let (lo, hi) = r.sel_range();
                if lo < hi {
                    Some(r.buf[char_byte_idx(&r.buf, lo)..char_byte_idx(&r.buf, hi)].to_string())
                } else {
                    Some(r.buf.clone())
                }
            });
            if let Some(txt) = txt {
                crate::hist::set_text(hw, &txt);
            }
        } // Ctrl+C
        24 => {
            let txt = GROUP_RENAME.with_borrow_mut(|slot| {
                let r = slot.as_mut()?;
                let (lo, hi) = r.sel_range();
                if lo >= hi {
                    return None;
                }
                let (lb, hb) = (char_byte_idx(&r.buf, lo), char_byte_idx(&r.buf, hi));
                let out = r.buf[lb..hb].to_string();
                r.buf.drain(lb..hb);
                r.cursor = lo;
                r.anchor = lo;
                Some(out)
            });
            if let Some(txt) = txt {
                crate::hist::set_text(hw, &txt);
            }
        } // Ctrl+X
        22 => {
            if let Some(clip) = crate::hist::get_text_capped(hw, 40) {
                let clean: String = clip.chars().filter(|&ch| (ch as u32) >= 32 && !matches!(ch, '[' | ']')).collect();
                if !clean.is_empty() {
                    GROUP_RENAME.with_borrow_mut(|slot| {
                        if let Some(r) = slot.as_mut() {
                            r.delete_sel();
                            let len = r.buf.chars().count();
                            r.cursor = r.cursor.min(len);
                            let room = 40usize.saturating_sub(len);
                            let piece: String = clean.chars().take(room).collect();
                            let added = piece.chars().count();
                            let b = char_byte_idx(&r.buf, r.cursor);
                            r.buf.insert_str(b, &piece);
                            r.cursor += added;
                            r.anchor = r.cursor;
                        }
                    });
                }
            }
        } // Ctrl+V
        8 => GROUP_RENAME.with_borrow_mut(|slot| {
            if let Some(r) = slot.as_mut() {
                if !r.delete_sel() && r.cursor > 0 {
                    let b = char_byte_idx(&r.buf, r.cursor - 1);
                    r.buf.remove(b);
                    r.cursor -= 1;
                    r.anchor = r.cursor;
                }
            }
        }),
        127 => GROUP_RENAME.with_borrow_mut(|slot| {
            if let Some(r) = slot.as_mut() {
                if !r.delete_sel() && r.cursor > 0 {
                    let end_b = char_byte_idx(&r.buf, r.cursor);
                    let head = &r.buf[..end_b];
                    let t = head.trim_end().len();
                    let start_b = head[..t].rfind(' ').map_or(0, |i| i + 1);
                    let removed = r.buf[start_b..end_b].chars().count();
                    r.buf.drain(start_b..end_b);
                    r.cursor -= removed;
                    r.anchor = r.cursor;
                }
            }
        }),
        _ => {
            if let Some(ch) = char::from_u32(c).filter(|&ch| c >= 32 && !matches!(ch, '[' | ']')) {
                GROUP_RENAME.with_borrow_mut(|slot| {
                    if let Some(r) = slot.as_mut() {
                        r.delete_sel();
                        let len = r.buf.chars().count();
                        if len < 40 {
                            r.cursor = r.cursor.min(len);
                            let b = char_byte_idx(&r.buf, r.cursor);
                            r.buf.insert(b, ch);
                            r.cursor += 1;
                            r.anchor = r.cursor;
                        }
                    }
                });
            }
        }
    }
    reset_caret_timer(hw);
}

pub(super) fn drag_crossed(down: (i32, i32), cur: (i32, i32)) -> bool {
    let (dx, dy) = (cur.0 - down.0, cur.1 - down.1);
    let lim = sc(6);
    dx * dx + dy * dy >= lim * lim
}

fn top_drop_hit(pin_layout: &crate::start_pins::PinLayout, w: i32, from: usize, pt: (i32, i32)) -> Option<(usize, crate::start_pins::DropAction, RECT)> {
    if pt.1 < sc(list_y()) || pt.1 >= sc(start_vp_bottom()) {
        return None;
    }
    let dragged_is_group = matches!(pin_layout.items.get(from), Some(crate::start_pins::StartItem::Group { .. }));
    let sy = SCROLL_Y.get();
    let cw = (w - 24) / GRID_COLS as i32;
    let pin_top = START_HEADER_H;
    for idx in 0..pin_layout.items.len() {
        let (c, row) = ((idx % GRID_COLS) as i32, (idx / GRID_COLS) as i32);
        let rc = start_node_rect(12 + c * cw, pin_top + row * PIN_H, 12 + (c + 1) * cw, pin_top + (row + 1) * PIN_H, sy);
        if pt_in_rect(rc, pt.0, pt.1) {
            let action = crate::start_pins::classify_drop(dragged_is_group, from, idx, pt.0 - rc.left, rc.right - rc.left);
            return Some((idx, action, rc));
        }
    }
    None
}

pub(super) fn clear_tile_glide() {
    TILE_GLIDE.with_borrow_mut(HashMap::clear);
}

pub(super) fn pin_item_glide_key(item: &crate::start_pins::StartItem) -> String {
    match item {
        crate::start_pins::StartItem::App(p) => format!("a:{}", p.to_lowercase()),
        crate::start_pins::StartItem::Group { name, apps } => {
            format!("g:{}:{}", name, apps.first().map(|s| s.to_lowercase()).unwrap_or_default())
        }
    }
}

pub(super) fn group_member_glide_key(path: &str) -> String {
    format!("m:{}", path.to_lowercase())
}

fn tile_glide_current(key: &str, now: std::time::Instant) -> (f32, f32) {
    TILE_GLIDE.with_borrow(|m| {
        let Some(&(dx, dy, t0)) = m.get(key) else { return (0.0, 0.0) };
        let elapsed = now.saturating_duration_since(t0).as_secs_f32() * 1000.0;
        if elapsed >= TILE_GLIDE_MS {
            return (0.0, 0.0);
        }
        let rem = 1.0 - ease(elapsed / TILE_GLIDE_MS);
        (dx * rem, dy * rem)
    })
}

pub(super) fn tile_glide_offset(key: &str, now: std::time::Instant) -> (i32, i32) {
    let (off, active) = TILE_GLIDE.with_borrow_mut(|m| {
        let Some(&(dx, dy, t0)) = m.get(key) else { return ((0, 0), false) };
        let elapsed = now.saturating_duration_since(t0).as_secs_f32() * 1000.0;
        if elapsed >= TILE_GLIDE_MS {
            m.remove(key);
            return ((0, 0), false);
        }
        let rem = 1.0 - ease(elapsed / TILE_GLIDE_MS);
        (((dx * rem).round() as i32, (dy * rem).round() as i32), true)
    });
    if active {
        BUSY.set(true);
    }
    off
}

/// Shared diff helper that seeds `TILE_GLIDE` offsets from previous visual positions to new slot origins.
fn seed_tile_glide(old_pos: &[(String, f32, f32)], new_slots: impl Iterator<Item = (String, i32, i32)>, now: std::time::Instant) {
    let old_map: HashMap<&str, (f32, f32)> = old_pos.iter().map(|(k, x, y)| (k.as_str(), (*x, *y))).collect();
    TILE_GLIDE.with_borrow_mut(|m| {
        for (key, nx, ny) in new_slots {
            if let Some(&(ox, oy)) = old_map.get(key.as_str()) {
                let (dx, dy) = (ox - nx as f32, oy - ny as f32);
                if dx.abs() > 0.5 || dy.abs() > 0.5 {
                    m.insert(key, (dx, dy, now));
                } else {
                    m.remove(&key);
                }
            }
        }
    });
}

/// Safely cancels any active pin drag, releasing mouse capture and persisting dirty reorders.
pub(super) unsafe fn cancel_pin_drag(release_capture: bool) {
    if let Some(d) = PIN_DRAG.take() {
        if release_capture && d.active {
            ReleaseCapture();
        }
        if d.dirty {
            let layout = lock_pins();
            save_pins(&layout);
        }
    }
    clear_tile_glide();
}

pub(super) fn sync_start_after_pin_change(empty_now: bool) {
    if empty_now {
        unsafe {
            close_pin_group(FH.get(), false);
            cancel_pin_drag(true);
        }
    } else if let Some(og) = OPEN_PIN_GROUP.get() {
        let still_group = matches!(lock_pins().items.get(og.idx), Some(crate::start_pins::StartItem::Group { .. }));
        if !still_group {
            unsafe { close_pin_group(FH.get(), false) };
        }
    }
    clamp_start_scroll(size(Kind::Start).0);
}

pub(super) unsafe fn live_pin_drag(d: &mut PinDrag) {
    let (w, h) = size(Kind::Start);
    match d.src {
        PinDragSrc::Top(from) => {
            let mut layout = lock_pins();
            let Some((_, crate::start_pins::DropAction::Reorder(to), _)) = top_drop_hit(&layout, w, from, d.cur) else {
                return;
            };
            if to == from {
                return;
            }
            let now = std::time::Instant::now();
            let sy = SCROLL_Y.get();
            let cw = (w - 24) / GRID_COLS as i32;
            let slot_xy = |idx: usize| -> (i32, i32) {
                let (c, row) = ((idx % GRID_COLS) as i32, (idx / GRID_COLS) as i32);
                let rc = start_node_rect(12 + c * cw, START_HEADER_H + row * PIN_H, 12 + (c + 1) * cw, START_HEADER_H + (row + 1) * PIN_H, sy);
                (rc.left, rc.top)
            };
            let old_pos: Vec<(String, f32, f32)> = layout.items.iter().enumerate().map(|(i, item)| {
                let key = pin_item_glide_key(item);
                let (bx, by) = slot_xy(i);
                let (gx, gy) = tile_glide_current(&key, now);
                (key, bx as f32 + gx, by as f32 + gy)
            }).collect();
            if !layout.reorder_top(from, to) {
                return;
            }
            d.src = PinDragSrc::Top(to);
            d.dirty = true;
            PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
            seed_tile_glide(
                &old_pos,
                layout.items.iter().enumerate().filter(|&(i, _)| i != to).map(|(i, item)| {
                    let (nx, ny) = slot_xy(i);
                    (pin_item_glide_key(item), nx, ny)
                }),
                now,
            );
        }
        PinDragSrc::Member { group, member } => {
            let scroll_row = OPEN_PIN_GROUP.get().map_or(0, |og| og.scroll_row);
            let mut layout = lock_pins();
            let member_count = match layout.items.get(group) {
                Some(crate::start_pins::StartItem::Group { apps, .. }) => apps.len(),
                _ => return,
            };
            if member_count == 0 {
                return;
            }
            let vis_rows = group_visible_rows(h, member_count);
            let card = group_card_rect(w, h, member_count);
            if !pt_in_rect(card, d.cur.0, d.cur.1) {
                return;
            }
            let mut to = None;
            for j in 0..member_count {
                if let Some(mrc) = group_member_rect(card, j, scroll_row, vis_rows) {
                    if pt_in_rect(mrc, d.cur.0, d.cur.1) {
                        to = Some(crate::start_pins::reorder_index(member, j, d.cur.0 - mrc.left, mrc.right - mrc.left));
                        break;
                    }
                }
            }
            let Some(to) = to else { return };
            if to == member {
                return;
            }
            let now = std::time::Instant::now();
            let old_pos: Vec<(String, f32, f32)> = match layout.items.get(group) {
                Some(crate::start_pins::StartItem::Group { apps, .. }) => apps.iter().enumerate().filter_map(|(j, path)| {
                    let mrc = group_member_rect(card, j, scroll_row, vis_rows)?;
                    let key = group_member_glide_key(path);
                    let (gx, gy) = tile_glide_current(&key, now);
                    Some((key, mrc.left as f32 + gx, mrc.top as f32 + gy))
                }).collect(),
                _ => return,
            };
            if !layout.reorder_in_group(group, member, to) {
                return;
            }
            d.src = PinDragSrc::Member { group, member: to };
            d.dirty = true;
            PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
            if let Some(crate::start_pins::StartItem::Group { apps, .. }) = layout.items.get(group) {
                seed_tile_glide(
                    &old_pos,
                    apps.iter().enumerate().filter(|&(j, _)| j != to).filter_map(|(j, path)| {
                        let mrc = group_member_rect(card, j, scroll_row, vis_rows)?;
                        Some((group_member_glide_key(path), mrc.left, mrc.top))
                    }),
                    now,
                );
            }
        }
    }
}

pub(super) fn pin_drop_preview(w: i32, d: PinDrag) -> Option<(usize, crate::start_pins::DropAction, RECT)> {
    let PinDragSrc::Top(from) = d.src else { return None };
    if !d.active {
        return None;
    }
    let layout = lock_pins();
    top_drop_hit(&layout, w, from, d.cur)
}

pub(super) unsafe fn finish_pin_drag(hw: HWND, d: PinDrag, x: i32, y: i32) {
    if d.active {
        ReleaseCapture();
    }
    let (w, h) = size(Kind::Start);
    if !d.active {
        match d.src {
            PinDragSrc::Top(idx) => {
                if activate_pin_item(w, idx) {
                    close();
                    return;
                }
            }
            PinDragSrc::Member { group, member } => {
                let path = lock_pins().items.get(group).and_then(|it| match it {
                    crate::start_pins::StartItem::Group { apps, .. } => apps.get(member).cloned(),
                    _ => None,
                });
                if let Some(path) = path {
                    launch_path(&path);
                    close();
                    return;
                }
            }
        }
        if FLY.get().is_some() {
            InvalidateRect(hw, null(), 0);
        }
        return;
    }

    let now = std::time::Instant::now();
    match d.src {
        PinDragSrc::Top(from) => {
            let mut layout = lock_pins();
            let sy = SCROLL_Y.get();
            let cw = (w - 24) / GRID_COLS as i32;
            let slot_rect = |idx: usize| -> RECT {
                let (c, row) = ((idx % GRID_COLS) as i32, (idx / GRID_COLS) as i32);
                start_node_rect(12 + c * cw, START_HEADER_H + row * PIN_H, 12 + (c + 1) * cw, START_HEADER_H + (row + 1) * PIN_H, sy)
            };
            let old_pos: Vec<(String, f32, f32)> = layout.items.iter().enumerate().map(|(i, item)| {
                let key = pin_item_glide_key(item);
                let rc = slot_rect(i);
                if i == from {
                    (key, (x - (rc.right - rc.left) / 2) as f32, (y - sc(PIN_H) / 2) as f32)
                } else {
                    let (gx, gy) = tile_glide_current(&key, now);
                    (key, rc.left as f32 + gx, rc.top as f32 + gy)
                }
            }).collect();
            let hit_slot = top_drop_hit(&layout, w, from, (x, y)).map(|(_, action, _)| action);
            let changed = match hit_slot {
                Some(crate::start_pins::DropAction::StackOn(target)) => {
                    layout.drop_on_top(from, target, default_group_name()).is_some() || layout.reorder_top(from, target)
                }
                Some(crate::start_pins::DropAction::Reorder(target)) => layout.reorder_top(from, target),
                None if y >= sc(list_y()) && y < sc(start_vp_bottom()) && !layout.items.is_empty() => {
                    let pin_top = sc(list_y() + START_HEADER_H - sy);
                    let pin_bot = sc(list_y() + START_HEADER_H + layout.items.len().div_ceil(GRID_COLS) as i32 * PIN_H - sy);
                    if y >= pin_top && y < pin_bot {
                        let last = layout.items.len() - 1;
                        layout.reorder_top(from, last)
                    } else {
                        false
                    }
                }
                None => false,
            };
            seed_tile_glide(
                &old_pos,
                layout.items.iter().enumerate().map(|(i, item)| {
                    let rc = slot_rect(i);
                    (pin_item_glide_key(item), rc.left, rc.top)
                }),
                now,
            );
            if changed || d.dirty {
                save_pins(&layout);
            }
        }
        PinDragSrc::Member { group, member } => {
            let scroll_row = OPEN_PIN_GROUP.get().map_or(0, |og| og.scroll_row);
            let member_count = match lock_pins().items.get(group) {
                Some(crate::start_pins::StartItem::Group { apps, .. }) => apps.len(),
                _ => 0,
            };
            if member_count == 0 {
                return;
            }
            let vis_rows = group_visible_rows(h, member_count);
            let card = group_card_rect(w, h, member_count);
            if pt_in_rect(card, x, y) {
                let mut to = None;
                for j in 0..member_count {
                    if let Some(mrc) = group_member_rect(card, j, scroll_row, vis_rows) {
                        if pt_in_rect(mrc, x, y) {
                            to = Some(crate::start_pins::reorder_index(member, j, x - mrc.left, mrc.right - mrc.left));
                            break;
                        }
                    }
                }
                let to = to.unwrap_or(member_count - 1);
                let mut layout = lock_pins();
                let old_pos: Vec<(String, f32, f32)> = match layout.items.get(group) {
                    Some(crate::start_pins::StartItem::Group { apps, .. }) => apps.iter().enumerate().filter_map(|(j, path)| {
                        let mrc = group_member_rect(card, j, scroll_row, vis_rows)?;
                        let key = group_member_glide_key(path);
                        if j == member {
                            Some((key, (x - (mrc.right - mrc.left) / 2) as f32, (y - sc(PIN_H) / 2) as f32))
                        } else {
                            let (gx, gy) = tile_glide_current(&key, now);
                            Some((key, mrc.left as f32 + gx, mrc.top as f32 + gy))
                        }
                    }).collect(),
                    _ => Vec::new(),
                };
                let changed = layout.reorder_in_group(group, member, to);
                if let Some(crate::start_pins::StartItem::Group { apps, .. }) = layout.items.get(group) {
                    seed_tile_glide(
                        &old_pos,
                        apps.iter().enumerate().filter_map(|(j, path)| {
                            let mrc = group_member_rect(card, j, scroll_row, vis_rows)?;
                            Some((group_member_glide_key(path), mrc.left, mrc.top))
                        }),
                        now,
                    );
                }
                if changed || d.dirty {
                    save_pins(&layout);
                }
            } else {
                let dissolved = {
                    let mut layout = lock_pins();
                    if layout.ungroup_item(group, member, None) || d.dirty {
                        save_pins(&layout);
                    }
                    !matches!(layout.items.get(group), Some(crate::start_pins::StartItem::Group { .. }))
                };
                if dissolved {
                    close_pin_group(hw, false);
                }
            }
        }
    }
    if FLY.get().is_some() {
        InvalidateRect(hw, null(), 0);
    }
}

#[cfg(test)]
mod recent_tiles_tests {
    use super::*;

    #[test]
    fn six_columns_fill_one_row_without_overflow_at_normal_and_narrow_widths() {
        for w in [560, 320, 185, 80] {
            let cols = (0..GRID_COLS).map(|i| recent_column(w, i)).collect::<Vec<_>>();
            assert!(cols.iter().all(|&(left, right)| 0 <= left && left < right && right <= w));
            assert!(cols.windows(2).all(|a| a[0].1 == a[1].0));
            assert_eq!(cols[0].0, w - cols[GRID_COLS - 1].1);
        }
        const { assert!(RECENT_H < 2 * LIST_H) };
    }

    #[test]
    fn horizontal_recent_navigation_stays_in_the_row_after_pins() {
        assert_eq!(recent_horizontal(3, 3, 2, false), 3);
        assert_eq!(recent_horizontal(3, 3, 2, true), 4);
        assert_eq!(recent_horizontal(4, 3, 2, true), 4);
        assert_eq!(recent_horizontal(4, 3, 2, false), 3);
        assert_eq!(recent_horizontal(0, 0, 1, true), 0);
    }
}
