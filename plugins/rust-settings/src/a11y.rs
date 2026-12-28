//! rust-settings: UI Automation for the Settings window, and the keyboard focus inside its rows.
//!
//! The window paints every row itself, so a screen reader sees a window with no children. The tree below describes the view
//! on screen — the home grid, the rows of a page, an open drop-down list, the prompt bar — from the same state the painter
//! reads; AccessKit publishes it to UI Automation. Requests from a screen reader arrive on another thread and are posted
//! back to the UI thread as `WM_A11Y`. The keyboard focus uses the same row numbers: Tab enters the rows on a page, arrows
//! walk them, Enter or Space presses the focused one, Esc leaves them.
#![allow(unsafe_op_in_unsafe_fn)]

use super::*;
use std::cell::{Cell, RefCell};

use accesskit::{Action, ActionHandler, ActionRequest, ActivationHandler, Node, NodeId, Role, Toggled, TreeId, TreeInfo, TreeUpdate};
use accesskit_windows::{Adapter, LPARAM, WPARAM};
use windows::Win32::Foundation::HWND as WinHwnd;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted by the action handler: wParam = node, lParam = ACT_*.
pub(crate) const WM_A11Y: u32 = WM_APP + 6;
pub(crate) const ACT_CLICK: usize = 0;
pub(crate) const ACT_FOCUS: usize = 1;
pub(crate) const ACT_INC: usize = 2;
pub(crate) const ACT_DEC: usize = 3;

const BACK: u32 = 50;
const SEARCH: u32 = 51;
const EDIT: u32 = 52;
const TILE: u32 = 100;
const CARD: u32 = 900;
const CARD_N: u32 = 16;
const ROW: u32 = 1000;
const PICK: u32 = 5000;

thread_local! {
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
    static FOCUS: Cell<Option<u32>> = const { Cell::new(None) };
    static TYPED: RefCell<(String, Option<std::time::Instant>)> = const { RefCell::new((String::new(), None)) };
}

/// Requests from a screen reader come on its own thread: only post to the window, never read the state here.
struct Proxy;

impl ActionHandler for Proxy {
    fn do_action(&mut self, request: ActionRequest) {
        let act = match request.action {
            Action::Click | Action::Expand | Action::Collapse => ACT_CLICK,
            Action::Focus => ACT_FOCUS,
            Action::Increment => ACT_INC,
            Action::Decrement => ACT_DEC,
            _ => return,
        };
        let hwnd = MAIN.load(std::sync::atomic::Ordering::Relaxed) as HWND;
        unsafe { PostMessageW(hwnd, WM_A11Y, request.target_node.0 as usize, act as isize) };
    }
}

struct Activation;

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        Some(unsafe { tree() })
    }
}

/// Creates the adapter. Call it after the window exists.
pub(crate) fn init(hwnd: HWND) {
    let adapter = Adapter::new(WinHwnd(hwnd as _), true, Proxy);
    ADAPTER.with(|a| *a.borrow_mut() = Some(adapter));
}

pub(crate) fn get_object(wp: usize, lp: isize) -> Option<isize> {
    let mut act = Activation;
    ADAPTER.with(|a| {
        let mut a = a.try_borrow_mut().ok()?;
        let adapter = a.as_mut()?;
        adapter.handle_wm_getobject(WPARAM(wp), LPARAM(lp), &mut act).map(|r| {
            let v: accesskit_windows::LRESULT = r.into();
            v.0
        })
    })
}

/// Sends the current tree; nothing happens while no screen reader listens.
pub(crate) fn update() {
    ADAPTER.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(adapter) = a.as_mut() {
                if let Some(events) = adapter.update_if_active(|| unsafe { tree() }) {
                    events.raise();
                }
            }
        }
    });
}

pub(crate) fn window_focus(focused: bool) {
    ADAPTER.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(adapter) = a.as_mut() {
                if let Some(events) = adapter.update_window_focus_state(focused) {
                    events.raise();
                }
            }
        }
    });
}

/// Forgets the row the keyboard was on (the page, the view or the grid changed).
pub(crate) fn clear() {
    FOCUS.set(None);
    TYPED.with(|t| *t.borrow_mut() = (String::new(), None));
}

/// One control or a line of text, as the tree builder sees it.
struct Item {
    id: u32,
    role: Role,
    label: String,
    desc: Option<String>,
    value: Option<String>,
    rect: RECT,
    selected: Option<bool>,
    toggled: Option<bool>,
    expanded: Option<bool>,
    numeric: Option<f64>,
    pos: Option<usize>,
    set_size: Option<usize>,
    level: Option<usize>,
    disabled: bool,
    clickable: bool,
    focusable: bool,
    slider: bool,
}

impl Item {
    fn new(id: u32, role: Role, label: impl Into<String>, rect: RECT) -> Self {
        Self {
            id, role, label: label.into(), desc: None, value: None, rect, selected: None, toggled: None, expanded: None, numeric: None,
            pos: None, set_size: None, level: None, disabled: false, clickable: false, focusable: false, slider: false,
        }
    }
}

/// Nodes of one window tree; static lines of text get ids of their own above the control ids.
struct Nodes {
    list: Vec<(NodeId, Node)>,
    kids: Vec<NodeId>,
    next: u64,
}

impl Nodes {
    fn new() -> Self {
        Self { list: Vec::new(), kids: Vec::new(), next: 1_000_000 }
    }

    fn bounds(r: RECT) -> accesskit::Rect {
        accesskit::Rect { x0: r.left as f64, y0: r.top as f64, x1: r.right as f64, y1: r.bottom as f64 }
    }

    fn node_of(it: &Item) -> (NodeId, Node) {
        let mut n = Node::new(it.role);
        n.set_label(it.label.as_str());
        if let Some(d) = &it.desc { n.set_description(d.as_str()); }
        if let Some(v) = &it.value { n.set_value(v.as_str()); }
        if let Some(v) = it.numeric {
            n.set_numeric_value(v);
            n.set_min_numeric_value(0.0);
            n.set_max_numeric_value(100.0);
        }
        n.set_bounds(Self::bounds(it.rect));
        if let Some(s) = it.selected { n.set_selected(s); }
        if let Some(t) = it.toggled { n.set_toggled(if t { Toggled::True } else { Toggled::False }); }
        if let Some(e) = it.expanded { n.set_expanded(e); }
        if let Some(v) = it.pos { n.set_position_in_set(v); }
        if let Some(v) = it.set_size { n.set_size_of_set(v); }
        if let Some(v) = it.level { n.set_level(v); }
        if it.disabled { n.set_disabled(); }
        if it.clickable { n.add_action(Action::Click); }
        if it.clickable || it.focusable || it.slider { n.add_action(Action::Focus); }
        if it.slider {
            n.add_action(Action::Increment);
            n.add_action(Action::Decrement);
        }
        (NodeId(it.id as u64), n)
    }

    fn item(&mut self, it: &Item) {
        let (id, n) = Self::node_of(it);
        self.list.push((id, n));
        self.kids.push(id);
    }
    fn item_to(&mut self, it: &Item, kids: &mut Vec<NodeId>) {
        let (id, n) = Self::node_of(it);
        self.list.push((id, n));
        kids.push(id);
    }

    /// A container (list, group) whose children were built with `item_to` / added by hand.
    fn container(&mut self, role: Role, label: &str, r: RECT, children: Vec<NodeId>, set_size: Option<usize>) -> NodeId {
        let id = NodeId(self.next);
        self.next += 1;
        let mut n = Node::new(role);
        n.set_label(label);
        n.set_bounds(Self::bounds(r));
        // UIA reads the size of a set from the container (AccessKit's size_of_set_from_container): "6 of 13"
        if let Some(v) = set_size { n.set_size_of_set(v); }
        n.set_children(children);
        self.list.push((id, n));
        self.kids.push(id);
        id
    }

    /// A line of text the screen reader reads; not reachable by Tab.
    fn text(&mut self, role: Role, text: &str, r: RECT) {
        let id = NodeId(self.next);
        self.next += 1;
        let mut n = Node::new(role);
        n.set_label(text);
        if role == Role::Label { n.set_value(text); }
        n.set_bounds(Self::bounds(r));
        self.list.push((id, n));
        self.kids.push(id);
    }

    fn finish(self, label: &str, focus: NodeId, cw: i32, ch: i32, set_size: Option<usize>) -> TreeUpdate {
        let mut root = Node::new(Role::Window);
        root.set_label(label);
        root.set_bounds(accesskit::Rect { x0: 0.0, y0: 0.0, x1: cw as f64, y1: ch as f64 });
        if let Some(v) = set_size { root.set_size_of_set(v); }
        root.set_children(self.kids);
        let mut list = self.list;
        list.push((NodeId(0), root));
        let mut info = TreeInfo::new(NodeId(0));
        info.toolkit_name = Some("WinRust".into());
        info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
        TreeUpdate { nodes: list, tree: Some(info), tree_id: TreeId::ROOT, focus }
    }
}

/// The label of a row as text (for lists that name the row they belong to).
fn row_label(row: &Row) -> String {
    match row {
        Row::Header(s) => s.clone(),
        Row::Info(l, _) | Row::State(l, _, _) | Row::Cycle(l, _, _) | Row::Slider(l, _) | Row::Item(l, _, _) => l.clone(),
        Row::Toggle { label, .. } | Row::Switch(label, _, _) => label.clone(),
        Row::Wifi(n, _) => n.ssid.clone(),
        Row::Menu(e) => e.name.clone(),
        Row::Optional(_, t, _) => t.clone(),
        Row::Adapter(a, _) => a.name.clone(),
        Row::Arrange(_) | Row::Styles(_) | Row::Swatches(_) | Row::Preview(_) => String::new(),
    }
}

/// What the prompt bar asks for, in words a screen reader can read out.
fn prompt_ask(pr: &Prompt) -> String {
    match pr {
        Prompt::Ssid => t!("Имя скрытой сети", "Hidden network name").to_string(),
        Prompt::Proxy(false) => t!("Прокси: адрес:порт (пусто: убрать)", "Proxy: host:port (empty: remove)").to_string(),
        Prompt::Proxy(true) => t!("Адрес скрипта PAC (пусто: убрать)", "PAC script address (empty: remove)").to_string(),
        Prompt::EapUser(n) => tf!("Имя пользователя для «{}»", "User name for \"{}\"", n.ssid),
        Prompt::EapPass(n, _) | Prompt::Key(n, false) => tf!("Пароль «{}»", "Password for \"{}\"", n.ssid),
        Prompt::Key(n, true) => tf!("Пароль «{}» (пусто: открытая)", "Password for \"{}\" (empty: open)", n.ssid),
        Prompt::HotName => t!("Имя сети точки доступа", "Hotspot network name").to_string(),
        Prompt::HotPass => t!("Новый пароль точки доступа", "New hotspot password").to_string(),
    }
}

/// The tree of the window as it is now. Called when a screen reader connects and after every settled paint.
unsafe fn tree() -> TreeUpdate {
    let mut t = Nodes::new();
    let mut focusable: Vec<u32> = Vec::new();
    let mut default_focus = 0u32;
    let hwnd = MAIN.load(std::sync::atomic::Ordering::Relaxed) as HWND;
    let mut cw = 0;
    let mut ch = 0;
    if !hwnd.is_null() {
        let mut rc: RECT = std::mem::zeroed();
        unsafe { GetClientRect(hwnd, &mut rc) };
        (cw, ch) = (rc.right, rc.bottom);
    }
    let mut root_label = String::new();
    let mut search_focused = false;
    let mut root_size: Option<usize> = None;

    APP.with_borrow(|a| {
        let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;

        // an open drop-down list covers the page: only its items are there to choose
        if let Some(pk) = &a.pick {
            if let Some((pr, n, _)) = pick_geom(a, cw, ch) {
                let head = a.pages.get(a.page).and_then(|pg| pg.rows.get(pk.row)).map(row_label).unwrap_or_default();
                let head = if head.is_empty() { t!("Выберите значение", "Choose a value").to_string() } else { head };
                root_label = head.clone();
                t.text(Role::Heading, &head, RECT { left: pr.left, top: pr.top - p(34), right: pr.right, bottom: pr.top });
                let pad = a.dpi * 6 / 96;
                let rh = a.dpi * PICK_ROW / 96;
                for j in 0..n {
                    let idx = pk.top + j;
                    if idx >= pk.items.len() { break; }
                    let top = pr.top + pad + rh * j as i32;
                    let mut it = Item::new(PICK + idx as u32, Role::ListItem, pk.items[idx].clone(), RECT { left: pr.left, top, right: pr.right, bottom: top + rh });
                    it.selected = Some(pk.cur == Some(idx));
                    it.pos = Some(idx);
                    it.level = Some(0);
                    it.clickable = true;
                    t.item(&it);
                    focusable.push(it.id);
                }
                root_size = Some(pk.items.len());
                default_focus = PICK + pk.hover.unwrap_or(pk.top) as u32;
            }
            return;
        }

        if a.home {
            let name = t!("Параметры", "Settings").to_string();
            root_label = name.clone();
            t.text(Role::Heading, &name, RECT { left: 0, top: 0, right: cw, bottom: p(80) });
            let scroll = p(a.scroll.min(home::home_max_scroll(a.pages.len(), cw, ch, a.dpi.max(1))));
            let tiles = home::tiles(a.pages.len(), cw, a.dpi);
            let total = a.pages.len();
            let mut list_ids = Vec::new();
            for (i, pg) in a.pages.iter().enumerate() {
                let mut r = tiles[i];
                r.top -= scroll;
                r.bottom -= scroll;
                // the same semantics as Windows Settings' category list: a ListItem with a position in the set
                let mut it = Item::new(TILE + i as u32, Role::ListItem, pg.title.clone(), r);
                it.selected = Some(false);
                it.pos = Some(i); // AccessKit uses 0-based positions and levels; UIA gets one more
                it.level = Some(0);
                it.clickable = true;
                t.item_to(&it, &mut list_ids);
                focusable.push(it.id);
            }
            if total > 0 {
                t.container(Role::List, t!("Категории", "Categories"), RECT { left: 0, top: p(86), right: cw, bottom: ch }, list_ids, Some(total));
                default_focus = TILE + a.focus.unwrap_or(a.page).min(total - 1) as u32;
            }
        } else {
            root_label = a.pages.get(a.page).map_or_else(|| t!("Параметры", "Settings").to_string(), |pg| pg.title.clone());
            let mut back = Item::new(BACK, Role::Button, t!("Назад", "Back"), home::back_rect(cw, a.dpi));
            back.clickable = true;
            t.item(&back);
            focusable.push(BACK);
            default_focus = BACK; // a page opens on its Back button; Tab then walks the rows
            t.text(Role::Heading, &root_label, RECT { left: p(64), top: p(18), right: cw, bottom: p(70) });

            // the search box of the Apps page is a real edit control in the title bar
            if !hwnd.is_null() {
                let search = GetDlgItem(hwnd, APP_SEARCH);
                if !search.is_null() {
                    let (_, er) = search_rect(cw, a.dpi);
                    let mut it = Item::new(SEARCH, Role::TextInput, t!("Поиск", "Search"), er);
                    it.value = Some(edit_text(search as isize));
                    it.focusable = true;
                    t.item(&it);
                    focusable.push(SEARCH);
                    search_focused = GetFocus() == search;
                }
            }

            if a.page == SECURITY_PAGE && security::is_home() {
                let scroll = a.scroll.min(security::home_max_scroll(cw, ch, a.dpi.max(1)));
                let cards = security::cards();
                for (idx, c) in cards.iter().enumerate() {
                    let mut it = Item::new(CARD + idx as u32, Role::Button, c.title.clone(), security::card_rect(idx, cw, a.dpi, scroll));
                    it.desc = Some(c.sub.clone());
                    it.pos = Some(idx);
                    it.level = Some(0);
                    it.clickable = true;
                    t.item(&it);
                    focusable.push(it.id);
                }
                root_size = Some(cards.len());
                default_focus = CARD;
            } else if let Some(pg) = a.pages.get(a.page) {
                let n = pg.rows.len();
                let scroll = p(a.scroll.min(max_scroll(n, ch * 96 / a.dpi.max(1))));
                let (cl, cr) = col(cw, a.dpi);
                // every row that acts reports its place in the page ("6 of 80"), as Windows Settings does;
                // section headings stay readable but are not counted as items
                let nav = nav_rows(&pg.rows);
                let placed: Vec<usize> = nav
                    .iter()
                    .copied()
                    .filter(|&i| !matches!(pg.rows[i], Row::Header(_)))
                    .collect();
                root_size = Some(placed.len());
                for (i, row) in pg.rows.iter().enumerate() {
                    let y = p(ROWS_TOP + ROW_H * i as i32) - scroll;
                    let r = RECT { left: cl, top: y, right: cr, bottom: y + p(ROW_H) };
                    let id = ROW + i as u32;
                    let place = placed.iter().position(|&x| x == i);
                    macro_rules! stamp {
                        ($it:expr) => {{
                            if let Some(pos) = place {
                                $it.pos = Some(pos);
                                $it.level = Some(0);
                            }
                        }};
                    }
                    match row {
                        Row::Header(s) => {
                            let mut it = Item::new(id, Role::Heading, s.clone(), r);
                            it.focusable = true;
                            stamp!(it);
                            t.item(&it);
                            focusable.push(id);
                        }
                        Row::Info(l, v) | Row::State(l, v, _) => {
                            let text = format!("{l}: {v}");
                            let mut it = Item::new(id, Role::Label, text.clone(), r);
                            it.value = Some(text);
                            it.focusable = true;
                            stamp!(it);
                            t.item(&it);
                            focusable.push(id);
                        }
                        Row::Toggle { label, key, name, on_when, default } => {
                            let on = is_on(sys::dword(HKEY_CURRENT_USER, key, name), *on_when, *default);
                            let mut it = Item::new(id, Role::CheckBox, label.clone(), r);
                            it.toggled = Some(on);
                            stamp!(it);
                            it.clickable = true;
                            t.item(&it);
                            focusable.push(id);
                        }
                        Row::Switch(label, value, _) => {
                            let v = value();
                            let mut it = Item::new(id, Role::Switch, label.clone(), r);
                            it.toggled = v;
                            it.clickable = v.is_some();
                            stamp!(it);
                            it.disabled = v.is_none();
                            t.item(&it);
                            if v.is_some() { focusable.push(id); }
                        }
                        Row::Cycle(label, value, op) => {
                            let mut it = Item::new(id, Role::Button, label.clone(), r);
                            it.desc = Some(value());
                            it.clickable = !matches!(op, Op::Nop);
                            stamp!(it);
                            t.item(&it);
                            if it.clickable { focusable.push(id); }
                        }
                        Row::Slider(label, src) => {
                            let v = audio::volume(*src);
                            let mut it = Item::new(id, Role::Slider, label.clone(), r);
                            it.desc = Some(v.map_or("—".to_string(), |v| format!("{}%", (v * 100.0).round() as u32)));
                            it.numeric = v.map(|v| v as f64 * 100.0);
                            it.slider = v.is_some();
                            stamp!(it);
                            t.item(&it);
                            if v.is_some() { focusable.push(id); }
                        }
                        Row::Item(label, value, _) => {
                            let armed = a.armed.as_deref() == Some(label.as_str());
                            let mut it = Item::new(id, Role::Button, label.clone(), r);
                            it.desc = Some(if armed { t!("Нажмите ещё раз", "Click again").to_string() } else { value.clone() });
                            stamp!(it);
                            it.clickable = true;
                            t.item(&it);
                            focusable.push(id);
                        }
                        Row::Wifi(nw, note) => {
                            let busy = a.connecting.as_ref().is_some_and(|c| c.0 == nw.ssid);
                            let mut it = Item::new(id, Role::Button, nw.ssid.clone(), r);
                            it.desc = Some(if busy { t!("Подключение…", "Connecting…").to_string() } else { note.clone() });
                            stamp!(it);
                            it.clickable = true;
                            t.item(&it);
                            focusable.push(id);
                        }
                        Row::Menu(e) => {
                            let mut it = Item::new(id, Role::CheckBox, e.name.clone(), r);
                            it.toggled = Some(e.on);
                            stamp!(it);
                            it.clickable = true;
                            t.item(&it);
                            focusable.push(id);
                        }
                        Row::Optional(_, title, on) => {
                            let mut it = Item::new(id, Role::CheckBox, title.clone(), r);
                            it.toggled = Some(*on);
                            stamp!(it);
                            it.clickable = true;
                            t.item(&it);
                            focusable.push(id);
                        }
                        Row::Adapter(ad, open) => {
                            let mut it = Item::new(id, Role::Button, ad.name.clone(), r);
                            it.desc = Some(format!("{} — {}", ad.summary(), ad.status()));
                            it.expanded = Some(*open);
                            stamp!(it);
                            it.clickable = true;
                            t.item(&it);
                            focusable.push(id);
                        }
                        // these four are pictures handled with the pointer (arranging displays, themes, colours, wallpapers)
                        Row::Arrange(_) | Row::Styles(_) | Row::Swatches(_) | Row::Preview(_) => {}
                    }
                }
            }

            if a.pending > 0 {
                let msg = t!("Оставить этот режим? Enter — оставить, Esc — вернуть", "Keep this display mode? Enter keeps it, Esc reverts");
                let (b, _) = bar(cw, ch, a.dpi);
                t.text(Role::Label, msg, b);
            } else if a.prompt.is_none() {
                if let Some(m) = &a.msg {
                    let (b, _) = bar(cw, ch, a.dpi);
                    t.text(Role::Label, m, b);
                }
            }
        }

        // the prompt bar sits at the bottom of the content column, over the page
        if let Some(pr) = &a.prompt {
            let (b, e) = bar(cw, ch, a.dpi);
            let ask = prompt_ask(pr);
            t.text(Role::Label, &ask, RECT { left: b.left + p(18), right: e.left - p(14), ..b });
            let mut it = Item::new(EDIT, Role::TextInput, ask, e);
            it.value = Some(if a.edit != 0 { edit_text(a.edit) } else { String::new() });
            it.focusable = true;
            t.item(&it);
            focusable.push(EDIT);
            default_focus = EDIT;
        }
    });

    let preferred = FOCUS.get().filter(|k| focusable.contains(k));
    let chosen = if search_focused { Some(SEARCH) } else { preferred }.unwrap_or(default_focus);
    let focus = if chosen != 0 && focusable.contains(&chosen) { NodeId(chosen as u64) } else { NodeId(0) };
    if root_label.is_empty() {
        root_label = t!("Параметры", "Settings").to_string();
    }
    t.finish(&root_label, focus, cw, ch, root_size)
}

/// The audio slider row `i`: its source and present value.
fn slider_at(i: usize) -> Option<(audio::Src, f32)> {
    APP.with_borrow(|a| {
        let Row::Slider(_, src) = a.pages.get(a.page)?.rows.get(i)? else { return None };
        Some((*src, audio::volume(*src)?))
    })
}

/// Sets the keyboard focus on row `i` and scrolls it into view.
unsafe fn focus_row(hwnd: HWND, i: usize) {
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    APP.with_borrow_mut(|a| {
        FOCUS.set(Some(ROW + i as u32));
        let n = a.pages.get(a.page).map_or(0, |pg| pg.rows.len());
        let ch_l = rc.bottom * 96 / a.dpi.max(1);
        let top = ROWS_TOP + ROW_H * i as i32;
        if top < a.scroll + 8 {
            a.scroll = (top - 8).max(0);
        } else if top + ROW_H > a.scroll + ch_l - 32 {
            a.scroll = (top + ROW_H - ch_l + 32).max(0);
        }
        a.scroll = a.scroll.clamp(0, max_scroll(n, ch_l));
    });
}

/// The rows the keyboard walks through (every row except the pointer-only pictures and disabled switches).
fn nav_rows(rows: &[Row]) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter(|(_, row)| match row {
            Row::Arrange(_) | Row::Styles(_) | Row::Swatches(_) | Row::Preview(_) => false,
            Row::Switch(_, value, _) => value().is_some(),
            Row::Cycle(_, _, op) => !matches!(op, Op::Nop),
            Row::Slider(_, src) => audio::volume(*src).is_some(),
            _ => true,
        })
        .map(|(i, _)| i)
        .collect()
}

/// The rows of the page that act on a click, in order.
fn action_rows() -> Vec<usize> {
    APP.with_borrow(|a| a.pages.get(a.page).map_or_else(Vec::new, |pg| nav_rows(&pg.rows)))
}

/// Presses row `i` as a click would (never called for the pictures that need the pointer).
pub(crate) unsafe fn activate_row(hwnd: HWND, i: usize) {
    let picked = APP.with_borrow(|a| {
        let row = a.pages.get(a.page)?.rows.get(i)?;
        let act = match row {
            Row::Cycle(_, _, op) => {
                if matches!(op, Op::Nop) {
                    None
                } else if listed(*op) {
                    Some(Act::Pick(*op, i))
                } else {
                    Some(Act::Do(*op))
                }
            }
            Row::Toggle { key, name, on_when, default, .. } => {
                let on = is_on(sys::dword(HKEY_CURRENT_USER, key, name), *on_when, *default);
                Some(Act::Flip(key, name, if on { 1 - on_when } else { *on_when }))
            }
            Row::Switch(_, _, op) => Some(Act::Do(*op)),
            Row::Item(_, _, cmd) => Some(Act::Cmd(cmd.clone())),
            Row::Wifi(n, _) => Some(Act::Wifi(n.clone())),
            Row::Menu(e) => Some(Act::Menu(e.clsid.clone(), !e.on)),
            Row::Optional(id, ..) => Some(Act::Cmd(Cmd::PickUpdate(id.clone()))),
            Row::Adapter(ad, _) => Some(Act::Adapter(ad.name.clone())),
            _ => None,
        };
        Some((act, row_label(row)))
    });
    let Some((act, label)) = picked else { return };
    let Some(act) = act else { return };
    match act {
        Act::Do(Op::Radio) => {
            wifi::set_radio(!RADIO.get().is_some_and(|r| r.0));
            SetTimer(hwnd, 2, 1500, None);
        }
        Act::Do(Op::Hidden) => open_prompt(hwnd, Prompt::Ssid),
        Act::Do(op) => display_or_mute(hwnd, op),
        Act::Pick(op, row) => open_pick(hwnd, op, row),
        Act::Cmd(cmd) => run_cmd(hwnd, &label, cmd),
        Act::Flip(k, n, v) => {
            if sys::set_hkcu_dword(k, n, v) {
                if k == PERSONALIZE {
                    sys::announce_theme();
                } else if k == ext::INET {
                    ext::proxy_changed();
                }
            }
        }
        Act::Menu(clsid, on) => {
            menu::set(&clsid, on);
            refresh_page(hwnd);
        }
        Act::Wifi(n) => wifi_click(hwnd, n),
        Act::Adapter(name) => {
            EXPANDED.with_borrow_mut(|e| *e = if e.as_deref() == Some(name.as_str()) { None } else { Some(name) });
            refresh_page(hwnd);
        }
        _ => {}
    }
    InvalidateRect(hwnd, null(), 0);
}

/// The character a list key stands for in type-ahead: letters and digits only (space keeps activating a row).
fn type_char(vk: u16) -> Option<char> {
    match vk {
        0x30..=0x39 => char::from_u32(vk as u32),
        0x41..=0x5A => char::from_u32(vk as u32).map(|c| c.to_ascii_lowercase()),
        _ => None,
    }
}

/// Row index (from `rows`: (index, label)) picked by type-ahead text `buf`. A label starting with the text wins over one
/// that only contains it; with one letter typed over a row that already matches, the next match is taken (pressing `i`
/// again walks the i-entries).
fn type_target(rows: &[(usize, String)], cur: Option<usize>, buf: &str) -> Option<usize> {
    let q = buf.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let starts: Vec<&(usize, String)> = rows.iter().filter(|(_, l)| l.to_lowercase().starts_with(&q)).collect();
    if !starts.is_empty() {
        if q.chars().count() == 1 {
            if let Some(c) = cur {
                if let Some(pos) = starts.iter().position(|(i, _)| *i == c) {
                    return Some(starts[(pos + 1) % starts.len()].0);
                }
            }
        }
        return Some(starts[0].0);
    }
    rows.iter().find(|(_, l)| l.to_lowercase().contains(&q)).map(|(i, _)| *i)
}

/// Keys the page rows own. False: the key belongs to the existing handling (page switch, pick list, prompt, home grid).
pub(crate) unsafe fn on_key(hwnd: HWND, vk: u16) -> bool {
    if APP.with_borrow(|a| a.pick.is_some() || a.prompt.is_some() || a.pending > 0 || a.home) {
        return false;
    }
    let rows = action_rows();
    if rows.is_empty() {
        return false;
    }
    let cur = FOCUS.get().and_then(|k| k.checked_sub(ROW)).map(|i| i as usize).filter(|i| rows.contains(i));
    let shift = GetKeyState(VK_SHIFT as i32) < 0;
    // Type-ahead: letters/digits typed with a row focused jump to the first row whose label starts with them (the same
    // way a list in Explorer finds an entry by its first letters); Esc clears, Backspace shortens, 1.2 s resets.
    if let Some(c0) = cur {
        let mods = GetKeyState(VK_CONTROL as i32) < 0 || GetKeyState(VK_MENU as i32) < 0;
        if !mods {
            let ch = type_char(vk);
            let handled = TYPED.with(|t| {
                let mut t = t.borrow_mut();
                if t.1.is_some_and(|w| w.elapsed() > std::time::Duration::from_millis(1200)) {
                    t.0.clear();
                }
                if let Some(ch) = ch {
                    t.0.push(ch.to_ascii_lowercase());
                    t.1 = Some(std::time::Instant::now());
                    return true;
                }
                if !t.0.is_empty() {
                    if vk == VK_BACK {
                        t.0.pop();
                        t.1 = Some(std::time::Instant::now());
                        return true;
                    }
                    if vk == VK_ESCAPE {
                        t.0.clear();
                        t.1 = None;
                        return true;
                    }
                }
                false
            });
            if handled {
                let buf = TYPED.with(|t| t.borrow().0.clone());
                let labels: Vec<(usize, String)> = APP.with_borrow(|a| {
                    a.pages.get(a.page).map_or_else(Vec::new, |pg| rows.iter().map(|&i| (i, pg.rows.get(i).map(row_label).unwrap_or_default())).collect())
                });
                if let Some(target) = type_target(&labels, Some(c0), &buf) {
                    focus_row(hwnd, target);
                    SetFocus(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
                return true;
            }
        }
    }
    match vk {
        VK_TAB => {
            let next = match cur.and_then(|i| rows.iter().position(|r| *r == i)) {
                Some(p) => rows[(p as isize + if shift { -1 } else { 1 }).rem_euclid(rows.len() as isize) as usize],
                None if shift => rows[rows.len() - 1],
                None => rows[0],
            };
            focus_row(hwnd, next);
            SetFocus(hwnd); // leaving the search box (its Keys are forwarded here) puts the keyboard back on the window
            InvalidateRect(hwnd, null(), 0);
            true
        }
        VK_UP | VK_DOWN | VK_HOME | VK_END if cur.is_some() => {
            let at = cur.and_then(|i| rows.iter().position(|r| *r == i)).unwrap_or(0);
            let next = match vk {
                VK_UP => rows[at.saturating_sub(1)],
                VK_DOWN => rows[(at + 1).min(rows.len() - 1)],
                VK_HOME => rows[0],
                _ => rows[rows.len() - 1],
            };
            focus_row(hwnd, next);
            SetFocus(hwnd);
            InvalidateRect(hwnd, null(), 0);
            true
        }
        VK_RETURN | VK_SPACE if cur.is_some() => {
            let i = cur.unwrap_or(0);
            FOCUS.set(Some(ROW + i as u32));
            activate_row(hwnd, i);
            true
        }
        VK_LEFT | VK_RIGHT if cur.is_some() => {
            let Some((src, v)) = slider_at(cur.unwrap_or(0)) else { return false };
            let nv = (v + if vk == VK_RIGHT { 0.05 } else { -0.05 }).clamp(0.0, 1.0);
            audio::set_volume(src, nv);
            InvalidateRect(hwnd, null(), 0);
            true
        }
        VK_ESCAPE | VK_BACK if cur.is_some() => {
            clear();
            InvalidateRect(hwnd, null(), 0);
            false // the existing handler goes back to the grid
        }
        VK_PRIOR | VK_NEXT if cur.is_some() => {
            let to = APP.with_borrow(|a| if vk == VK_PRIOR { a.page.saturating_sub(1) } else { (a.page + 1).min(a.pages.len().saturating_sub(1)) });
            clear();
            goto(hwnd, to);
            InvalidateRect(hwnd, null(), 0);
            true
        }
        _ => false,
    }
}

/// Messages posted by the action handler (`WM_A11Y`), on the UI thread.
pub(crate) unsafe fn on_a11y(hwnd: HWND, wp: usize, lp: isize) -> LRESULT {
    let id = wp as u32;
    let act = lp as usize;
    if (PICK..PICK + 1000).contains(&id) {
        let idx = (id - PICK) as usize;
        if act == ACT_CLICK {
            let picked = APP.with_borrow_mut(|a| a.pick.take().map(|pk| (pk.op, idx)));
            if let Some((op, idx)) = picked {
                choose(hwnd, op, idx);
            }
        } else if act == ACT_FOCUS {
            APP.with_borrow_mut(|a| {
                if let Some(pk) = a.pick.as_mut() {
                    pk.hover = Some(idx.min(pk.items.len().saturating_sub(1)));
                    let h = pk.hover.unwrap_or(0);
                    pk.top = pk.top.min(h).max((h + 1).saturating_sub(PICK_MAX));
                }
            });
        }
        InvalidateRect(hwnd, null(), 0);
        return 0;
    }
    if (ROW..ROW + 1000).contains(&id) {
        let i = (id - ROW) as usize;
        match act {
            ACT_CLICK => {
                FOCUS.set(Some(id));
                activate_row(hwnd, i);
            }
            ACT_INC | ACT_DEC => {
                if let Some((src, v)) = slider_at(i) {
                    let nv = (v + if act == ACT_INC { 0.05 } else { -0.05 }).clamp(0.0, 1.0);
                    audio::set_volume(src, nv);
                }
                InvalidateRect(hwnd, null(), 0);
            }
            _ => {
                focus_row(hwnd, i);
                SetFocus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
        }
        return 0;
    }
    if (TILE..TILE + 100).contains(&id) {
        let i = (id - TILE) as usize;
        if act == ACT_CLICK {
            open_tile(hwnd, i);
        } else {
            APP.with_borrow_mut(|a| a.focus = Some(i));
            SetFocus(hwnd);
            InvalidateRect(hwnd, null(), 0);
        }
        return 0;
    }
    if (CARD..CARD + CARD_N).contains(&id) {
        let idx = (id - CARD) as usize;
        if act == ACT_CLICK {
            if security::click_card(hwnd, idx) {
                APP.with_borrow_mut(|a| {
                    (a.scroll, a.hover, a.armed) = (0, None, None);
                });
                refresh_page(hwnd);
            }
            InvalidateRect(hwnd, null(), 0);
        }
        return 0;
    }
    match id {
        BACK => {
            if act == ACT_CLICK {
                go_home(hwnd);
            } else {
                FOCUS.set(Some(BACK));
                SetFocus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
        }
        SEARCH => {
            let s = GetDlgItem(hwnd, APP_SEARCH);
            if !s.is_null() {
                SetFocus(s);
            }
        }
        EDIT => {
            let ed = APP.with_borrow(|a| a.edit);
            if ed != 0 {
                SetFocus(ed as HWND);
            }
        }
        _ => {}
    }
    0
}

/// Where the keyboard focus ring goes (only for the rows, the cards, the back button and the fields).
unsafe fn focus_rect(cw: i32, ch: i32) -> Option<RECT> {
    APP.with_borrow(|a| {
        let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;
        if a.pending > 0 || a.prompt.is_some() || a.pick.is_some() || a.home {
            return None; // the bar, the list and the grid draw their own highlight
        }
        let key = FOCUS.get()?;
        if (ROW..ROW + 1000).contains(&key) {
            let i = (key - ROW) as usize;
            let n = a.pages.get(a.page).map_or(0, |pg| pg.rows.len());
            if i >= n {
                return None;
            }
            let scroll = p(a.scroll.min(max_scroll(n, ch * 96 / a.dpi.max(1))));
            let y = p(ROWS_TOP + ROW_H * i as i32) - scroll;
            let (cl, cr) = col(cw, a.dpi);
            return Some(RECT { left: cl + p(6), top: y + p(2), right: cr - p(6), bottom: y + p(ROW_H) - p(2) });
        }
        if key == BACK {
            return Some(home::back_rect(cw, a.dpi));
        }
        if key == SEARCH {
            return Some(search_rect(cw, a.dpi).1);
        }
        if key == EDIT {
            return Some(bar(cw, ch, a.dpi).1);
        }
        if (CARD..CARD + CARD_N).contains(&key) && a.page == SECURITY_PAGE && security::is_home() {
            let idx = (key - CARD) as usize;
            if idx < 8 {
                return Some(security::card_rect(idx, cw, a.dpi, a.scroll));
            }
        }
        None
    })
}

/// A 2 px accent outline 3 px outside the focused control, on the memory DC the window paints into.
pub(crate) unsafe fn paint_focus(mem: HDC, cw: i32, ch: i32) {
    let Some(r) = focus_rect(cw, ch) else { return };
    let dpi = APP.with_borrow(|a| a.dpi);
    let th = (2 * dpi / 96).max(2);
    let g = 3 * dpi / 96;
    let t = theme();
    let (l, tp, rr, b) = (r.left - g, r.top - g, r.right + g, r.bottom + g);
    shape(mem, RECT { left: l, top: tp, right: rr, bottom: tp + th }, t.accent, 0);
    shape(mem, RECT { left: l, top: b - th, right: rr, bottom: b }, t.accent, 0);
    shape(mem, RECT { left: l, top: tp, right: l + th, bottom: b }, t.accent, 0);
    shape(mem, RECT { left: rr - th, top: tp, right: rr, bottom: b }, t.accent, 0);
}

#[cfg(test)]
mod tests {
    use super::{type_char, type_target};

    #[test]
    fn type_ahead_targets_the_first_row_starting_with_the_letters() {
        let rows = vec![(0, "Intel Driver Support Assistant".to_string()), (1, "Notepad".to_string()), (2, "Itunes".to_string())];
        assert_eq!(type_target(&rows, None, "in"), Some(0));
        assert_eq!(type_target(&rows, None, "n"), Some(1));
        assert_eq!(type_target(&rows, Some(0), "i"), Some(2)); // pressing i again walks the i-rows
        assert_eq!(type_target(&rows, None, "z"), None);
        assert_eq!(type_target(&rows, None, ""), None);
    }

    #[test]
    fn type_ahead_falls_back_to_a_substring_and_reads_letters_and_digits() {
        let rows = vec![(3, "Microsoft OneDrive".to_string())];
        assert_eq!(type_target(&rows, None, "drive"), Some(3));
        assert_eq!(type_char('I' as u16), Some('i'));
        assert_eq!(type_char('7' as u16), Some('7'));
        assert_eq!(type_char(0x20), None); // space
        assert_eq!(type_char(0x25), None); // Left
    }
}
