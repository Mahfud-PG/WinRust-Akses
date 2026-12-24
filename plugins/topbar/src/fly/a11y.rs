//! topbar flyouts: UI Automation for the Start panel (the `topbar_fly` window).
//!
//! Start paints every row itself (one popup window, no child controls), so a screen reader sees an empty window. The tree
//! below describes what is on screen — the search field, the pinned tiles and app rows of the list, the open pinned group,
//! the power buttons and their confirmation — from the same state the painter reads; AccessKit publishes it to UI
//! Automation. Requests from a screen reader arrive on another thread and are posted back to the UI thread as `WM_A11Y`.
//!
//! The keyboard focus stays the panel's own: the search field while typing, the row the arrow keys moved to (`SEL`), the
//! member of an open pinned group, and the confirmation's two buttons while a power action asks. This module mirrors that
//! focus for the screen reader. Other flyouts (Quick, Wi-Fi, Bluetooth, Calendar, the bar's menu) are named only.
#![allow(unsafe_op_in_unsafe_fn)]

use super::*;
use std::cell::{Cell, RefCell};

use accesskit::{Action, ActionData, ActionHandler, ActionRequest, ActivationHandler, Live, Node, NodeId, Role, Toggled, TreeId, TreeInfo, TreeUpdate};
use accesskit_windows::{Adapter, LPARAM, WPARAM};
use windows::Win32::Foundation::HWND as WinHwnd;

/// Posted by the action handler: low 32 bits of wParam = node, high 32 bits = ACT_*, lParam = Box<String> for SetValue.
pub(crate) const WM_A11Y: u32 = WM_APP + 60;
const ACT_CLICK: usize = 0;
const ACT_FOCUS: usize = 1;
const ACT_SETVALUE: usize = 2;
const ACT_INC: usize = 3;
const ACT_DEC: usize = 4;
const ACT_SETNUM: usize = 5;

const INPUT: u32 = 1;
const KEYBOARD: u32 = 2;
const STORE: u32 = 3;
const LIST: u32 = 4;
const STATUS: u32 = 5;
const LIST_FAV: u32 = 6;
const LIST_LINKS: u32 = 7;
const LIST_GROUP: u32 = 8;
const ITEM: u32 = 1000; // + SEL index (pinned tiles first, then the app rows)
const POWER: u32 = 100_000; // + power id 0..4
const CONFIRM_NO: u32 = 200_000;
const CONFIRM_GO: u32 = 200_001;
const FAV: u32 = 300_000; // + index into APPS (the macOS style's favourites)
const LINK: u32 = 400_000; // + index into START_LINKS
const GROUP: u32 = 500_000; // + member index of the open pinned group
const TILE: u32 = 600_000; // + tile id 0..9 (Quick settings)
const MORE: u32 = 601_000; // + tile id: the tile's corner button
const VPN_QUIT: u32 = 601_100;
const MEDIA: u32 = 602_000; // + 0 previous, 1 play/pause, 2 next
const MUTE: u32 = 603_000;
const MIXER: u32 = 603_001;
const OUTPUTS: u32 = 603_002;
const GEAR: u32 = 603_003;
const BRIGHT_ID: u32 = 604_000;
const VOLUME_ID: u32 = 604_001;
const MENU_ITEM: u32 = 700_000; // + row index of a Kind::Menu flyout
const MENU_CLOSE: u32 = 701_000; // + row index: the row's × button
const MENU_HEAD: u32 = 702_000;
const LIST_MENU: u32 = 9;
const LIST_WIFI: u32 = 10;
const LIST_BT: u32 = 11;
const LIST_CAL: u32 = 12;
const LIST_REM: u32 = 13;
const WIFI_SWITCH: u32 = 610_000;
const WIFI_SCAN: u32 = 610_001;
const WIFI_NET: u32 = 610_100; // + network index
const WIFI_OFF: u32 = 610_200;
const WIFI_SETTINGS: u32 = 610_300;
const WIFI_VPN: u32 = 610_301;
const WIFI_CTX: u32 = 610_400; // + item index of the right-click menu
const WIFI_PASS: u32 = 610_500;
const BT_SWITCH: u32 = 620_000;
const BT_SCAN: u32 = 620_001;
const BT_DEV: u32 = 620_100; // + device index
const BT_OFF: u32 = 620_200; // + device index
const BT_SETTINGS: u32 = 620_300;
const CAL_PREV: u32 = 630_000;
const CAL_NEXT: u32 = 630_001;
const CAL_TODAY: u32 = 630_002;
const CAL_DAY: u32 = 630_100; // + day of month
const CAL_INPUT: u32 = 630_200;
const CAL_ADD: u32 = 630_201;
const CAL_DEL: u32 = 630_300; // + reminder row
const CAL_CLEAR: u32 = 630_400;
const CAL_NOTE: u32 = 630_500; // + notification row (open)
const CAL_NOTEX: u32 = 630_600; // + notification row (dismiss)
const CAL_REM: u32 = 630_700; // + reminder row (the text; the delete button is CAL_DEL + row)
const STATIC: u64 = 3_000_000;

thread_local! {
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
    static MAIN: Cell<isize> = const { Cell::new(0) };
    // the keyboard focus: 0 = default (the search field), INPUT, ITEM + SEL, GROUP + member, POWER + p, or the two
    // confirmation buttons while a power action asks.
    static FOCUS: Cell<u32> = const { Cell::new(0) };
    static CONFIRM_GO_FOCUSED: Cell<bool> = const { Cell::new(false) };
}

/// Requests from a screen reader come on its own thread: only post to the window, never read the state here.
struct Proxy {
    hwnd: isize,
}

impl ActionHandler for Proxy {
    fn do_action(&mut self, request: ActionRequest) {
        let mut act = match request.action {
            Action::Click | Action::Expand | Action::Collapse => ACT_CLICK,
            Action::Focus => ACT_FOCUS,
            Action::Increment => ACT_INC,
            Action::Decrement => ACT_DEC,
            Action::SetValue => ACT_SETVALUE,
            _ => return,
        };
        let lp = if act == ACT_SETVALUE {
            match request.data {
                Some(ActionData::Value(v)) => Box::into_raw(Box::new(v.into_string())) as isize,
                Some(ActionData::NumericValue(n)) => {
                    act = ACT_SETNUM;
                    n.to_bits() as isize
                }
                _ => return,
            }
        } else {
            0
        };
        let wp = request.target_node.0 as usize | (act << 32);
        let posted = unsafe { PostMessageW(self.hwnd as _, WM_A11Y, wp, lp) };
        if posted == 0 && lp != 0 {
            unsafe { drop(Box::from_raw(lp as *mut String)) };
        }
    }
}

struct Activation;

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        Some(unsafe { tree() })
    }
}

/// Creates the adapter for a new flyout window. Call it after the window exists, before it is shown.
pub(crate) fn init(hwnd: HWND) {
    MAIN.set(hwnd as isize);
    let adapter = Adapter::new(WinHwnd(hwnd as _), true, Proxy { hwnd: hwnd as isize });
    ADAPTER.with(|a| *a.borrow_mut() = Some(adapter));
    FOCUS.set(0);
    CONFIRM_GO_FOCUSED.set(false);
}

/// The flyout closed: the adapter of its window goes with it.
pub(crate) fn detach() {
    ADAPTER.with(|a| *a.borrow_mut() = None);
    MAIN.set(0);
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

pub(crate) fn focus_input() {
    FOCUS.set(INPUT);
}

pub(crate) fn focus_sel(i: usize) {
    FOCUS.set(ITEM + i as u32);
}

pub(crate) fn focus_group(j: usize) {
    FOCUS.set(GROUP + j as u32);
}

pub(crate) fn focus_power(p: u8) {
    FOCUS.set(POWER + p as u32);
}

/// A power button was pressed: the confirmation's buttons take the focus, Cancel first.
pub(crate) fn focus_confirm() {
    CONFIRM_GO_FOCUSED.set(false);
}

pub(crate) fn confirm_go() -> bool {
    CONFIRM_GO_FOCUSED.get()
}

/// Left/Right/Tab while the power question is up: move between Cancel and the action.
pub(crate) fn confirm_toggle() -> bool {
    CONFIRM_GO_FOCUSED.set(!CONFIRM_GO_FOCUSED.get());
    CONFIRM_GO_FOCUSED.get()
}

/// Puts the keyboard focus back on the panel, but only while it is the foreground window: SetFocus on a window that is
/// not active would report a focus loss to AccessKit (the --preview window stays open without focus).
unsafe fn keep_focus(hwnd: HWND) {
    if GetForegroundWindow() == hwnd {
        SetFocus(hwnd);
    }
}

fn bounds(r: RECT) -> accesskit::Rect {
    accesskit::Rect { x0: r.left as f64, y0: r.top as f64, x1: r.right as f64, y1: r.bottom as f64 }
}

/// Nodes of the panel; static lines of text get ids of their own above the control ids.
struct Builder {
    nodes: Vec<(NodeId, Node)>,
    next: u64,
}

impl Builder {
    fn new() -> Self {
        Self { nodes: Vec::new(), next: STATIC }
    }

    fn add(&mut self, id: NodeId, node: Node) {
        self.nodes.push((id, node));
    }

    fn text(&mut self, role: Role, text: &str, r: RECT, kids: &mut Vec<NodeId>) -> NodeId {
        let id = NodeId(self.next);
        self.next += 1;
        let mut n = Node::new(role);
        n.set_label(text);
        if role == Role::Label {
            n.set_value(text);
        }
        n.set_bounds(bounds(r));
        self.nodes.push((id, n));
        kids.push(id);
        id
    }

    /// A live region: NVDA reads it when its text changes, without moving the keyboard focus.
    fn live(&mut self, text: &str, r: RECT, assertive: bool, kids: &mut Vec<NodeId>) {
        let mut n = Node::new(Role::Status);
        n.set_label(text);
        n.set_bounds(bounds(r));
        n.set_live(if assertive { Live::Assertive } else { Live::Polite });
        self.nodes.push((NodeId(STATUS as u64), n));
        kids.push(NodeId(STATUS as u64));
    }

    fn button(&mut self, id: u32, label: &str, desc: Option<&str>, r: RECT, kids: &mut Vec<NodeId>) {
        let mut n = Node::new(Role::Button);
        n.set_label(label);
        if let Some(d) = desc {
            n.set_description(d);
        }
        n.set_bounds(bounds(r));
        n.add_action(Action::Click);
        n.add_action(Action::Focus);
        self.nodes.push((NodeId(id as u64), n));
        kids.push(NodeId(id as u64));
    }

    fn finish(mut self, label: &str, focus: NodeId, cw: i32, ch: i32, kids: Vec<NodeId>) -> TreeUpdate {
        let mut root = Node::new(Role::Window);
        root.set_label(label);
        root.set_bounds(accesskit::Rect { x0: 0.0, y0: 0.0, x1: cw as f64, y1: ch as f64 });
        root.set_children(kids);
        self.nodes.push((NodeId(0), root));
        let mut info = TreeInfo::new(NodeId(0));
        info.toolkit_name = Some("WinRust".into());
        info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
        TreeUpdate { nodes: self.nodes, tree: Some(info), tree_id: TreeId::ROOT, focus }
    }
}

fn kind_name(k: Kind) -> String {
    match k {
        Kind::Start => t!("Пуск", "Start", ja: "スタート", pt: "Iniciar", zh: "开始", es: "Inicio", de: "Start", fr: "Démarrer", tr: "Başlat", tw: "開始", ko: "시작").to_string(),
        Kind::Quick => t!("Быстрые настройки", "Quick settings", ja: "クイック設定", pt: "Configurações rápidas", zh: "快速设置", es: "Configuración rápida", de: "Schnelleinstellungen", fr: "Paramètres rapides", tr: "Hızlı ayarlar", tw: "快速設定").to_string(),
        Kind::Wifi => "Wi‑Fi".to_string(),
        Kind::Bt => "Bluetooth".to_string(),
        Kind::Cal => t!("Календарь", "Calendar", ja: "カレンダー", pt: "Calendário", zh: "日历", es: "Calendario", de: "Kalender", fr: "Calendrier", tr: "Takvim", tw: "行事曆").to_string(),
        Kind::Menu => t!("Меню", "Menu", ja: "メニュー", pt: "Menu", zh: "菜单", es: "Menú", de: "Menü", fr: "Menu", tr: "Menü", tw: "選單", ko: "메뉴").to_string(),
    }
}

/// The tree of the flyout as it is now. Called when a screen reader connects and after every paint.
unsafe fn tree() -> TreeUpdate {
    let hwnd = MAIN.get() as HWND;
    let (mut cw, mut ch) = (0i32, 0i32);
    if !hwnd.is_null() {
        let mut rc: RECT = zeroed();
        GetClientRect(hwnd, &mut rc);
        (cw, ch) = (rc.right, rc.bottom);
    }

    let mut b = Builder::new();
    let mut kids: Vec<NodeId> = Vec::new();
    let mut focus_id = INPUT;
    let Some(k) = FLY.get() else {
        return b.finish("WinRust", NodeId(0), cw, ch, kids);
    };
    let mut label = kind_name(k);
    if k == Kind::Quick {
        let (w, h) = size(Kind::Quick);
        let focus = build_quick(&mut b, w, h, &mut kids);
        return b.finish(&label, NodeId(focus as u64), cw, ch, kids);
    }
    if k == Kind::Menu {
        let (w, h) = size(Kind::Menu);
        let (focus, l) = build_menu(&mut b, w, h, &mut kids);
        return b.finish(&l, NodeId(focus as u64), cw, ch, kids);
    }
    if k == Kind::Wifi {
        let (w, h) = size(Kind::Wifi);
        let focus = build_wifi(&mut b, w, h, &mut kids);
        return b.finish(&label, NodeId(focus as u64), cw, ch, kids);
    }
    if k == Kind::Bt {
        let (w, h) = size(Kind::Bt);
        let focus = build_bt(&mut b, w, h, &mut kids);
        return b.finish(&label, NodeId(focus as u64), cw, ch, kids);
    }
    if k == Kind::Cal {
        let (w, h) = size(Kind::Cal);
        let focus = build_cal(&mut b, w, h, &mut kids);
        return b.finish(&label, NodeId(focus as u64), cw, ch, kids);
    }
    if k != Kind::Start {
        return b.finish(&label, NodeId(0), cw, ch, kids);
    }

    let (w, h) = size(Kind::Start);
    let query = QUERY.with_borrow(|q| q.clone());
    let query_empty = query.is_empty();
    let confirm = CONFIRM.get();

    // the search field
    let mut input = Node::new(Role::TextInput);
    input.set_label(t!("Поиск", "Search", ja: "検索", pt: "Pesquisar", zh: "搜索", es: "Buscar", de: "Suchen", fr: "Rechercher", tr: "Ara", tw: "搜尋", ko: "검색").to_string());
    input.set_value(query.clone());
    input.set_bounds(bounds(r(64, 20, w - 64, 56)));
    input.add_action(Action::Focus);
    input.add_action(Action::Click);
    input.add_action(Action::SetValue);
    b.add(NodeId(INPUT as u64), input);
    kids.push(NodeId(INPUT as u64));

    // the touch keyboard button inside the field
    let kb_label = t!("Сенсорная клавиатура", "Touch keyboard", ja: "タッチ キーボード", pt: "Teclado virtual", zh: "触摸键盘", es: "Teclado táctil", de: "Touchtastatur", fr: "Clavier tactile", tr: "Dokunmatik klavye", tw: "觸控式鍵盤", ko: "터치 키보드");
    b.button(KEYBOARD, kb_label, None, r(w - 58, 24, w - 26, 52), &mut kids);

    // the optional mod store banner
    if store_on() {
        let name = t!("Магазин модов", "Mod store", ja: "MOD ストア", pt: "Loja de mods", zh: "模组商店", es: "Tienda de mods", de: "Mod-Store", fr: "Boutique de mods", tr: "Mod mağazası", tw: "模組商店");
        let sub = t!("Фишки от сообщества, проверенные модератором", "Features from the community, checked by a moderator", ja: "コミュニティ製の機能、モデレーター確認済み", pt: "Recursos da comunidade, verificados por um moderador", zh: "社区制作的功能，经审核员审核", es: "Funciones de la comunidad, revisadas por un moderador", de: "Funktionen aus der Community, von einem Moderator geprüft", fr: "Fonctionnalités proposées par la communauté et vérifiées par un modérateur", tr: "Topluluk özellikleri, moderatör kontrolünden geçmiş", tw: "社群製作的功能，經審核員審查");
        b.button(STORE, name, Some(sub), r(20, 66, w - 20, 118), &mut kids);
    }

    // the open pinned group: its card replaces the list (Windows style only)
    if !crate::mac() && query_empty {
        if let Some((og, name, members)) = open_group_snapshot() {
            label = name.clone();
            let card = group_card_rect(w, h, members.len());
            b.text(Role::Heading, &name, group_title_rect(card), &mut kids);
            let vis = group_visible_rows(h, members.len());
            let apps = lock_apps();
            let mut list_kids = Vec::new();
            for (j, path) in members.iter().enumerate() {
                let Some(rc) = group_member_rect(card, j, og.scroll_row, vis) else { continue };
                let mut it = Node::new(Role::ListItem);
                it.set_label(app_name_for_path(&apps, path));
                it.set_bounds(bounds(rc));
                it.set_selected(j == og.sel);
                it.set_position_in_set(j);
                it.set_level(0);
                it.add_action(Action::Click);
                it.add_action(Action::Focus);
                let id = GROUP + j as u32;
                b.add(NodeId(id as u64), it);
                list_kids.push(NodeId(id as u64));
            }
            let mut list = Node::new(Role::List);
            list.set_label(t!("Приложения", "Apps", ja: "アプリ", pt: "Apps", zh: "应用", es: "Aplicaciones", de: "Apps", fr: "Applications", tr: "Uygulamalar", tw: "應用程式", ko: "앱").to_string());
            list.set_bounds(bounds(card));
            list.set_size_of_set(members.len());
            list.set_children(list_kids);
            b.add(NodeId(LIST_GROUP as u64), list);
            kids.push(NodeId(LIST_GROUP as u64));
            let wanted = FOCUS.get();
            focus_id = match wanted.checked_sub(GROUP) {
                Some(j) if (j as usize) < members.len() => wanted,
                _ => GROUP + og.sel as u32,
            };
            return b.finish(&label, NodeId(focus_id as u64), cw, ch, kids);
        }
    }

    if crate::mac() {
        build_mac_list(&mut b, w, h, &query, &mut kids);
    } else {
        build_list(&mut b, w, &mut kids);
    }

    // power buttons, or the confirmation's two buttons in their place
    let power = power_rects(w, h);
    if asks_power() {
        let p = confirm.clamp(0, 4) as u8;
        let question = crate::power_question(p).to_string();
        b.live(&question, r(24, h - 52, w - 274, h - 12), true, &mut kids);
        for (rc, a) in &power {
            match a {
                Act::PowerGo(_) => b.button(CONFIRM_GO, crate::power_verb(p), None, *rc, &mut kids),
                Act::PowerNo => b.button(CONFIRM_NO, crate::power_cancel(), None, *rc, &mut kids),
                _ => {}
            }
        }
        focus_id = if confirm_go() { CONFIRM_GO } else { CONFIRM_NO };
    } else {
        for (rc, a) in &power {
            if let Act::Power(p) = a {
                b.button(POWER + *p as u32, power_face(*p).1, None, *rc, &mut kids);
            }
        }
        // the status line: the panel's note, or the number of matches while a search is typed
        let note = NOTE.with_borrow(|n| n.clone());
        if !note.is_empty() {
            b.live(&note, r(24, h - 52, w - 16, h - 12), false, &mut kids);
        } else if !query_empty {
            let total = filtered().len();
            let msg = if total == 0 {
                t!("Ничего не найдено", "No results", ja: "結果なし", pt: "Nada encontrado", zh: "无结果", es: "Sin resultados", de: "Keine Ergebnisse", fr: "Aucun résultat", tr: "Sonuç yok", tw: "無結果", ko: "검색 결과가 없습니다").to_string()
            } else {
                winrust_common::tf!("Найдено: {}", "{} results", ja: "検索結果: {}", pt: "Resultados: {}", zh: "结果：{}", es: "Resultados: {}", de: "Ergebnisse: {}", fr: "Résultats : {}", tr: "Sonuçlar: {}", tw: "結果：{}", ko: "결과: {}", total)
            };
            b.live(&msg, r(24, h - 52, w - 16, h - 12), false, &mut kids);
        }
    }

    // the keyboard focus, as long as it still points at something in the tree
    let wanted = FOCUS.get();
    if confirm >= 0 {
        // the confirmation owns the focus (set above)
    } else if (ITEM..POWER).contains(&wanted) {
        let layout_total = if crate::mac() { filtered().len() } else { let l = start_layout(w); l.pin_count + l.app_count };
        if ((wanted - ITEM) as usize) < layout_total {
            focus_id = wanted;
        }
    } else if (POWER..POWER + 16).contains(&wanted) {
        focus_id = wanted;
    }

    b.finish(&label, NodeId(focus_id as u64), cw, ch, kids)
}

/// The Windows style's list: Pinned tiles, Recent, then All with letter headers (one scrollable page).
fn build_list(b: &mut Builder, w: i32, kids: &mut Vec<NodeId>) {
    let layout = start_layout(w);
    let sy = SCROLL_Y.get();
    let sel = SEL.get();
    let total = layout.pin_count + layout.app_count;

    let (pin_labels, app_labels) = {
        let pins = lock_pins();
        let apps = lock_apps();
        let pin_labels: Vec<(String, String)> = pins
            .items
            .iter()
            .map(|it| match it {
                crate::start_pins::StartItem::App(path) => (app_name_for_path(&apps, path), String::new()),
                crate::start_pins::StartItem::Group { name, apps: members } => {
                    (name.clone(), format!("{}, {}", t!("Группа", "Group", ja: "グループ", pt: "Grupo", zh: "组", es: "Grupo", de: "Gruppe", fr: "Groupe", tr: "Grup", tw: "群組"), members.len()))
                }
            })
            .collect();
        let app_labels: Vec<(String, String)> = layout
            .filtered
            .iter()
            .map(|&ai| apps.get(ai).map(|a| (a.name.clone(), a.group.clone().unwrap_or_default())).unwrap_or_default())
            .collect();
        (pin_labels, app_labels)
    };

    let mut list_kids = Vec::new();
    for node in &layout.nodes {
        match *node {
            StartNode::SectionHeader { text, top, bottom } => {
                b.text(Role::Heading, text, start_node_rect(12, top, w - 12, bottom, sy), &mut list_kids);
            }
            StartNode::LetterHeader { ref label, top, bottom } => {
                b.text(Role::Heading, label, start_node_rect(12, top, w - 12, bottom, sy), &mut list_kids);
            }
            StartNode::PinTile { idx, left, top, right, bottom } => {
                let Some((name, desc)) = pin_labels.get(idx) else { continue };
                let rc = start_node_rect(left, top, right, bottom, sy);
                let mut it = Node::new(Role::ListItem);
                it.set_label(name.clone());
                if !desc.is_empty() {
                    it.set_description(desc.clone());
                }
                it.set_bounds(bounds(rc));
                it.set_selected(sel == idx);
                it.set_position_in_set(idx);
                it.set_level(0);
                it.add_action(Action::Click);
                it.add_action(Action::Focus);
                let id = ITEM + idx as u32;
                b.add(NodeId(id as u64), it);
                list_kids.push(NodeId(id as u64));
            }
            StartNode::AppRow { idx, left, top, right, bottom, .. } => {
                let Some((name, desc)) = app_labels.get(idx) else { continue };
                let rc = start_node_rect(left, top, right, bottom, sy);
                let mut it = Node::new(Role::ListItem);
                it.set_label(name.clone());
                if !desc.is_empty() {
                    it.set_description(desc.clone());
                }
                it.set_bounds(bounds(rc));
                it.set_selected(sel == layout.pin_count + idx);
                it.set_position_in_set(layout.pin_count + idx);
                it.set_level(0);
                it.add_action(Action::Click);
                it.add_action(Action::Focus);
                let id = ITEM + (layout.pin_count + idx) as u32;
                b.add(NodeId(id as u64), it);
                list_kids.push(NodeId(id as u64));
            }
        }
    }
    if !list_kids.is_empty() {
        let mut list = Node::new(Role::List);
        list.set_label(t!("Приложения", "Apps", ja: "アプリ", pt: "Apps", zh: "应用", es: "Aplicaciones", de: "Apps", fr: "Applications", tr: "Uygulamalar", tw: "應用程式", ko: "앱").to_string());
        list.set_bounds(bounds(r(12, list_y(), w - 12, start_vp_bottom())));
        list.set_size_of_set(total);
        list.set_children(list_kids);
        b.add(NodeId(LIST as u64), list);
        kids.push(NodeId(LIST as u64));
    }
}

/// The macOS style's Start: favourites (quick access tiles), the app rows and the column of links.
fn link_name(t: &'static (&str, &str, &str, &str, &str, &str, &str)) -> &'static str {
    match i18n::lang!() {
        winrust_common::Lang::Ru => t.1,
        winrust_common::Lang::Ja => t.3,
        winrust_common::Lang::Pt => t.4,
        winrust_common::Lang::Zh | winrust_common::Lang::ZhTw => t.5,
        _ => t.2,
    }
}

fn build_mac_list(b: &mut Builder, w: i32, h: i32, query: &str, kids: &mut Vec<NodeId>) {
    // read the list and the favourites before locking APPS: both take the same lock
    let rows = filtered();
    let favs = if query.is_empty() && fav_on() { favorites() } else { Vec::new() };
    let apps = lock_apps();
    let sel = SEL.get();

    if !favs.is_empty() {
        let tw = (w - 32) / FAV_N as i32;
        let mut fk = Vec::new();
        for (j, &ai) in favs.iter().enumerate() {
            let Some(app) = apps.get(ai) else { continue };
            let (c, top) = ((j % FAV_N) as i32, fav_y() + FAV_ROW * (j / FAV_N) as i32);
            let rc = r(16 + tw * c, top + 2, 16 + tw * (c + 1), top + FAV_H - 8);
            let mut it = Node::new(Role::Button);
            it.set_label(app.name.clone());
            it.set_bounds(bounds(rc));
            it.add_action(Action::Click);
            it.add_action(Action::Focus);
            let id = FAV + ai as u32;
            b.add(NodeId(id as u64), it);
            fk.push(NodeId(id as u64));
        }
        if !fk.is_empty() {
            let mut list = Node::new(Role::List);
            list.set_label(t!("Избранное", "Favorites", ja: "お気に入り", pt: "Favoritos", zh: "收藏夹", es: "Favoritos", de: "Favoriten", fr: "Favoris", tr: "Sık kullanılanlar", tw: "我的最愛").to_string());
            list.set_bounds(bounds(r(12, fav_y(), w - 12, fav_y() + fav_h())));
            list.set_size_of_set(fk.len());
            list.set_children(fk);
            b.add(NodeId(LIST_FAV as u64), list);
            kids.push(NodeId(LIST_FAV as u64));
        }
    }

    // the visible window of the list (the macOS style scrolls by rows, not pixels)
    let s = SCROLL.get();
    let nrows = start_rows();
    let visible: Vec<usize> = (s..(s + nrows).min(rows.len())).collect();
    if !visible.is_empty() {
        let mut lk = Vec::new();
        for i in visible {
            let Some(app) = rows.get(i).and_then(|&ai| apps.get(ai)) else { continue };
            let rc = app_rect(w, i);
            let mut it = Node::new(Role::ListItem);
            it.set_label(app.name.clone());
            if let Some(g) = &app.group {
                it.set_description(g.clone());
            }
            it.set_bounds(bounds(rc));
            it.set_selected(sel == i);
            it.set_position_in_set(i);
            it.set_level(0);
            it.add_action(Action::Click);
            it.add_action(Action::Focus);
            let id = ITEM + i as u32;
            b.add(NodeId(id as u64), it);
            lk.push(NodeId(id as u64));
        }
        if !lk.is_empty() {
            let mut list = Node::new(Role::List);
            list.set_label(t!("Приложения", "Apps", ja: "アプリ", pt: "Apps", zh: "应用", es: "Aplicaciones", de: "Apps", fr: "Applications", tr: "Uygulamalar", tw: "應用程式", ko: "앱").to_string());
            list.set_bounds(bounds(r(12, list_y(), w - 12, start_vp_bottom())));
            list.set_size_of_set(rows.len());
            list.set_children(lk);
            b.add(NodeId(LIST as u64), list);
            kids.push(NodeId(LIST as u64));
        }
    }

    if links_on() {
        let top = fav_y() + fav_h() + LINK_PAD;
        let mut kk = Vec::new();
        for (j, &i) in links().iter().enumerate() {
            let Some(entry) = i18n::style::START_LINKS.get(i) else { continue };
            let rc = r(w - SIDE_W, top + LINK_H * j as i32, w - 12, top + LINK_H * (j as i32 + 1));
            let mut it = Node::new(Role::Button);
            it.set_label(link_name(entry));
            it.set_bounds(bounds(rc));
            it.add_action(Action::Click);
            it.add_action(Action::Focus);
            let id = LINK + i as u32;
            b.add(NodeId(id as u64), it);
            kk.push(NodeId(id as u64));
        }
        if !kk.is_empty() {
            let mut list = Node::new(Role::List);
            list.set_label(t!("Ссылки", "Links", ja: "リンク", pt: "Links", zh: "链接", es: "Vínculos", de: "Links", fr: "Liens", tr: "Bağlantılar", tw: "連結").to_string());
            list.set_bounds(bounds(r(w - SIDE_W, top, w - 12, h - foot())));
            list.set_size_of_set(kk.len());
            list.set_children(kk);
            b.add(NodeId(LIST_LINKS as u64), list);
            kids.push(NodeId(LIST_LINKS as u64));
        }
    }
}

/// Picks the row `i` (SEL index) as a click would, scrolls it into view and moves the screen reader's focus there.
unsafe fn select_sel(hwnd: HWND, i: usize) {
    let (w, _) = size(Kind::Start);
    if crate::mac() {
        let n = filtered().len();
        if i >= n {
            return;
        }
        SEL.set(i);
        CHOSEN.set(true);
        let row = i - i % start_step();
        SCROLL.set(SCROLL.get().min(row).max((row + start_step()).saturating_sub(start_rows())));
    } else {
        let layout = start_layout(w);
        let total = layout.pin_count + layout.app_count;
        if i >= total {
            return;
        }
        SEL.set(i);
        CHOSEN.set(true);
        let bounds = layout.nodes.iter().find_map(|n| match *n {
            StartNode::PinTile { idx, top, bottom, .. } if i < layout.pin_count && idx == i => Some((top, bottom)),
            StartNode::AppRow { idx, top, bottom, .. } if i >= layout.pin_count && idx == i - layout.pin_count => Some((top, bottom)),
            _ => None,
        });
        if let Some((top, bottom)) = bounds {
            let vp_h = start_vp_h();
            let mut sy = SCROLL_Y.get();
            if i == 0 {
                sy = 0;
            } else if top < sy {
                sy = top;
            } else if bottom > sy + vp_h {
                sy = bottom - vp_h;
            }
            SCROLL_Y.set(sy.clamp(0, max_scroll_y(layout.content_h)));
        }
    }
    focus_sel(i);
    keep_focus(hwnd);
    InvalidateRect(hwnd, null(), 0);
}

/// One focusable control of the Wi-Fi, Bluetooth or Calendar flyouts.
struct PanelItem {
    id: u32,
    act: Option<Act>,
    rect: RECT,
}

fn wifi_items(w: i32, h: i32) -> Vec<PanelItem> {
    let rs = rects(Kind::Wifi);
    let find = |a: Act| rs.iter().find(|(_, x)| *x == a).map(|(r, _)| *r);
    let mut v = Vec::new();
    if let Some(rc) = find(Act::WifiSwitch) {
        v.push(PanelItem { id: WIFI_SWITCH, act: Some(Act::WifiSwitch), rect: rc });
    }
    if let Some(rc) = find(Act::WifiScan) {
        v.push(PanelItem { id: WIFI_SCAN, act: Some(Act::WifiScan), rect: rc });
    }
    let (rows, _, _) = wifi_rows();
    for (i, &(top, bottom)) in rows.iter().enumerate() {
        v.push(PanelItem { id: WIFI_NET + i as u32, act: Some(Act::Net(i)), rect: r(12, top, w - 12, bottom) });
    }
    if let Some(rc) = find(Act::NetOff) {
        v.push(PanelItem { id: WIFI_OFF, act: Some(Act::NetOff), rect: rc });
    }
    if let Some(rc) = find(Act::Settings("ms-settings:network-wifi")) {
        v.push(PanelItem { id: WIFI_SETTINGS, act: Some(Act::Settings("ms-settings:network-wifi")), rect: rc });
    }
    if let Some(rc) = find(Act::Settings("ms-settings:network-vpn")) {
        v.push(PanelItem { id: WIFI_VPN, act: Some(Act::Settings("ms-settings:network-vpn")), rect: rc });
    }
    for (j, (rc, a)) in ctx_rects().into_iter().enumerate() {
        v.push(PanelItem { id: WIFI_CTX + j as u32, act: Some(a), rect: rc });
    }
    let _ = h;
    v
}

fn bt_items(w: i32, h: i32) -> Vec<PanelItem> {
    let rs = rects(Kind::Bt);
    let find = |a: Act| rs.iter().find(|(_, x)| *x == a).map(|(r, _)| *r);
    let mut v = Vec::new();
    if let Some(rc) = find(Act::BtSwitch) {
        v.push(PanelItem { id: BT_SWITCH, act: Some(Act::BtSwitch), rect: rc });
    }
    if let Some(rc) = find(Act::BtScan) {
        v.push(PanelItem { id: BT_SCAN, act: Some(Act::BtScan), rect: rc });
    }
    let (rows, _, _) = bt_rows();
    for (i, &(top, bottom)) in rows.iter().enumerate() {
        v.push(PanelItem { id: BT_DEV + i as u32, act: Some(Act::BtDev(i)), rect: r(12, top, w - 12, bottom) });
        if let Some(rc) = find(Act::BtOff(i)) {
            v.push(PanelItem { id: BT_OFF + i as u32, act: Some(Act::BtOff(i)), rect: rc });
        }
    }
    if let Some(rc) = find(Act::Settings("ms-settings:bluetooth")) {
        v.push(PanelItem { id: BT_SETTINGS, act: Some(Act::Settings("ms-settings:bluetooth")), rect: rc });
    }
    let _ = h;
    v
}

fn cal_items(w: i32, h: i32) -> Vec<PanelItem> {
    let _ = h;
    let rs = rects(Kind::Cal);
    let find = |a: Act| rs.iter().find(|(_, x)| *x == a).map(|(r, _)| *r);
    let mut v = vec![PanelItem { id: CAL_INPUT, act: None, rect: rem_input(w) }];
    if let Some(rc) = find(Act::CalToday) {
        v.push(PanelItem { id: CAL_TODAY, act: Some(Act::CalToday), rect: rc });
    }
    if let Some(rc) = find(Act::CalPrev) {
        v.push(PanelItem { id: CAL_PREV, act: Some(Act::CalPrev), rect: rc });
    }
    if let Some(rc) = find(Act::CalNext) {
        v.push(PanelItem { id: CAL_NEXT, act: Some(Act::CalNext), rect: rc });
    }
    let (y, m) = CAL.get();
    let (first, dim) = cal_grid(y, m);
    for d in 1..=dim {
        let (col, row) = ((first + d - 1) % 7, (first + d - 1) / 7);
        v.push(PanelItem { id: CAL_DAY + d as u32, act: Some(Act::CalDay(d)), rect: rm(18 + 42 * col, 84 + 40 * row, 60 + 42 * col, 120 + 40 * row) });
    }
    if !CAL_MINI.get() {
        if let Some(rc) = find(Act::RemAdd) {
            v.push(PanelItem { id: CAL_ADD, act: Some(Act::RemAdd), rect: rc });
        }
        for (i, _) in crate::rem::on_day(pick_day()).iter().take(REM_ROWS).enumerate() {
            v.push(PanelItem { id: CAL_DEL + i as u32, act: Some(Act::RemDel(i)), rect: rem_del(w, i as i32) });
        }
        if let Some(rc) = find(Act::NoteClear) {
            v.push(PanelItem { id: CAL_CLEAR, act: Some(Act::NoteClear), rect: rc });
        }
        let list = crate::notif::LIST.lock().unwrap().clone();
        if let Some(notes) = list.as_deref() {
            for (i, n) in notes.iter().take(crate::notif::ROWS).enumerate() {
                let top = NOTE_Y + 40 + 56 * i as i32;
                v.push(PanelItem { id: CAL_NOTE + i as u32, act: Some(Act::NoteOpen(n.id)), rect: r(14, top, w - 14, top + 50) });
                v.push(PanelItem { id: CAL_NOTEX + i as u32, act: Some(Act::Note(n.id)), rect: note_x(w, i as i32) });
            }
        }
    }
    v
}

fn panel_focus(items: &[PanelItem], fallback: u32) -> u32 {
    let wanted = FOCUS.get();
    let focus = items.iter().find(|it| it.id == wanted).map_or_else(|| items.first().map_or(fallback, |it| it.id), |it| it.id);
    FOCUS.set(focus);
    focus
}

fn build_wifi(b: &mut Builder, w: i32, h: i32, kids: &mut Vec<NodeId>) -> u32 {
    let on = NETS.with_borrow(|n| !n.is_empty()) || WIFI.get() >= 0;
    let note = NOTE.with_borrow(|n| n.clone());
    let sub = if !note.is_empty() {
        note
    } else if !NET_READY.get() {
        String::new()
    } else if NO_ACCESS.get() {
        t!("Turn on Windows location to see networks", "Turn on Windows location to see networks", ja: "一覧には Windows の位置情報が必要です", pt: "Ative a localização para ver as redes", zh: "请开启 Windows 定位以查看网络", es: "Activa la ubicación de Windows para ver las redes", de: "Standort in Windows aktivieren, um Netzwerke zu sehen", fr: "Activez la localisation Windows pour voir les réseaux", tr: "Ağları görmek için Windows konum hizmetini aç", tw: "請開啟 Windows 定位以檢視網路").to_string()
    } else {
        match net() {
            Link::Wifi(_) => String::new(),
            Link::NoInternet(_) => t!("Connected, no internet", "Connected, no internet", ja: "接続済み、インターネットなし", pt: "Conectado, sem internet", zh: "已连接，无 Internet", es: "Conectado, sin internet", de: "Verbunden, kein Internet", fr: "Connecté, sans accès à Internet", tr: "Bağlı, internet yok", tw: "已連線，沒有網際網路").to_string(),
            Link::Cable => t!("Online over a cable", "Online over a cable", ja: "有線でオンライン", pt: "Online por cabo", zh: "有线联网", es: "En línea por cable", de: "Online über Kabel", fr: "Connecté par câble", tr: "Kablolu bağlantı çevrimiçi", tw: "有線網路連線").to_string(),
            Link::Offline if on => t!("Not connected", "Not connected", ja: "未接続", pt: "Não conectado", zh: "未连接", es: "No conectado", de: "Nicht verbunden", fr: "Non connecté", tr: "Bağlı değil", tw: "未連線").to_string(),
            Link::Offline => t!("Turned off", "Turned off", ja: "オフ", pt: "Desligado", zh: "已关闭", es: "Apagado", de: "Ausgeschaltet", fr: "Désactivé", tr: "Kapatıldı", tw: "已關閉").to_string(),
        }
    };
    b.text(Role::Heading, "Wi‑Fi", r(18, 13, w - 100, 33), kids);
    if !sub.is_empty() {
        b.text(Role::Label, &sub, r(18, 33, w - 100, 51), kids);
    }

    // the password prompt replaces the list
    if let Some((i, p)) = PASS.with_borrow(|p| p.clone()) {
        let name = NETS.with_borrow(|n| n.get(i).map(|n| n.ssid.clone()).unwrap_or_default());
        let prompt = winrust_common::tf!("Пароль для «{name}»", "Password for “{name}”", ja: "「{name}」のパスワード", pt: "Senha de “{name}”", zh: "“{name}”的密码", es: "Contraseña para «{name}»", de: "Kennwort für „{name}“", fr: "Mot de passe de « {name} »", tr: "\"{name}\" parolası", tw: "「{name}」的密碼");
        b.text(Role::Heading, &prompt, r(18, 62, w - 18, 84), kids);
        let mut n = Node::new(Role::PasswordInput);
        n.set_label(prompt);
        n.set_value("•".repeat(p.chars().count()));
        n.set_bounds(bounds(r(18, 92, w - 18, 126)));
        n.add_action(Action::Focus);
        n.add_action(Action::Click);
        n.add_action(Action::SetValue);
        b.add(NodeId(WIFI_PASS as u64), n);
        kids.push(NodeId(WIFI_PASS as u64));
        b.text(Role::Label, t!("Enter — connect · Esc — cancel", "Enter — connect · Esc — cancel", ja: "Enter — 接続 · Esc — キャンセル", pt: "Enter — conectar · Esc — cancelar", zh: "Enter — 连接 · Esc — 取消", es: "Enter — conectar · Esc — cancelar", de: "Eingabe — verbinden · Esc — abbrechen", fr: "Entrée — connecter · Échap — annuler", tr: "Enter - bağlan · Esc - iptal", tw: "Enter — 連線 · Esc — 取消"), r(18, 136, w - 18, 156), kids);
        FOCUS.set(WIFI_PASS);
        return WIFI_PASS;
    }

    let items = wifi_items(w, h);
    let sw_rect = items.iter().find(|it| it.id == WIFI_SWITCH).map_or_else(|| r(w - 58, 18, w - 16, 42), |it| it.rect);
    let mut sw = Node::new(Role::Button);
    sw.set_label("Wi‑Fi");
    sw.set_toggled(if on { Toggled::True } else { Toggled::False });
    sw.set_bounds(bounds(sw_rect));
    sw.add_action(Action::Click);
    sw.add_action(Action::Focus);
    b.add(NodeId(WIFI_SWITCH as u64), sw);
    kids.push(NodeId(WIFI_SWITCH as u64));
    if let Some(rc) = items.iter().find(|it| it.id == WIFI_SCAN).map(|it| it.rect) {
        b.button(WIFI_SCAN, t!("Scan for networks", "Scan for networks", ja: "ネットワークを再検索", pt: "Procurar redes", zh: "扫描网络", es: "Buscar redes", de: "Nach Netzwerken suchen", fr: "Rechercher des réseaux", tr: "Ağları tara", tw: "掃描網路"), None, rc, kids);
    }

    // the networks
    let (rows, _, _) = wifi_rows();
    let mut list_kids = Vec::new();
    NETS.with_borrow(|nets| {
        for (i, n) in nets.iter().enumerate() {
            let Some(&(top, bottom)) = rows.get(i) else { continue };
            let mut it = Node::new(Role::ListItem);
            it.set_label(n.ssid.clone());
            let desc = if n.connected {
                if matches!(net(), Link::NoInternet(_)) {
                    t!("Connected, no internet", "Connected, no internet", ja: "接続済み、インターネットなし", pt: "Conectado, sem internet", zh: "已连接，无 Internet", es: "Conectado, sin internet", de: "Verbunden, kein Internet", fr: "Connecté, sans accès à Internet", tr: "Bağlı, internet yok", tw: "已連線，沒有網際網路").to_string()
                } else {
                    winrust_common::tf!("Подключено · {}%", "Connected · {}%", ja: "接続済み · {}%", pt: "Conectado · {}%", zh: "已连接 · {}%", es: "Conectado · {}%", de: "Verbunden · {}%", fr: "Connecté · {} %", tr: "Bağlı · {}%", tw: "已連線 · {}%", n.q)
                }
            } else if !n.secure {
                t!("Open network", "Open network", ja: "オープン ネットワーク", pt: "Rede aberta", zh: "开放网络", es: "Red abierta", de: "Offenes Netzwerk", fr: "Réseau ouvert", tr: "Açık ağ", tw: "開放式網路").to_string()
            } else if n.profile.is_some() {
                t!("Saved", "Saved", ja: "保存済み", pt: "Salva", zh: "已保存", es: "Guardada", de: "Gespeichert", fr: "Enregistré", tr: "Kaydedildi", tw: "已儲存").to_string()
            } else {
                String::new()
            };
            if !desc.is_empty() {
                it.set_description(desc);
            }
            it.set_bounds(bounds(r(12, top, w - 12, bottom)));
            it.add_action(Action::Click);
            it.add_action(Action::Focus);
            let id = WIFI_NET + i as u32;
            b.add(NodeId(id as u64), it);
            list_kids.push(NodeId(id as u64));
        }
    });
    if list_kids.is_empty() {
        let msg = if !NET_READY.get() {
            t!("Looking for networks…", "Looking for networks…", ja: "ネットワークを検索中…", pt: "Procurando redes…", zh: "正在查找网络…", es: "Buscando redes…", de: "Suche nach Netzwerken…", fr: "Recherche de réseaux…", tr: "Ağlar aranıyor…", tw: "正在尋找網路…").to_string()
        } else if on {
            t!("No networks nearby", "No networks nearby", ja: "近くにネットワークがありません", pt: "Nenhuma rede por perto", zh: "附近没有网络", es: "No hay redes cerca", de: "Keine Netzwerke in der Nähe", fr: "Aucun réseau à proximité", tr: "Yakında ağ yok", tw: "附近沒有網路").to_string()
        } else {
            t!("Turn Wi‑Fi on to see networks", "Turn Wi‑Fi on to see networks", ja: "ネットワークを表示するには Wi‑Fi をオンにしてください", pt: "Ative o Wi‑Fi para ver as redes", zh: "开启 Wi‑Fi 以查看网络", es: "Activa el Wi‑Fi para ver las redes", de: "Wi‑Fi einschalten, um Netzwerke zu sehen", fr: "Activez le Wi‑Fi pour voir les réseaux", tr: "Ağları görmek için Wi-Fi'yi aç", tw: "開啟 Wi‑Fi 以檢視網路").to_string()
        };
        b.text(Role::Label, &msg, r(18, 70, w - 18, 110), kids);
    } else {
        let mut list = Node::new(Role::List);
        list.set_label(t!("Networks", "Networks", ja: "ネットワーク", pt: "Redes", zh: "网络", es: "Redes", de: "Netzwerke", fr: "Réseaux", tr: "Ağlar", tw: "網路").to_string());
        list.set_bounds(bounds(r(12, 60, w - 12, h - 52)));
        list.set_size_of_set(list_kids.len());
        list.set_children(list_kids);
        b.add(NodeId(LIST_WIFI as u64), list);
        kids.push(NodeId(LIST_WIFI as u64));
    }
    if let Some(rc) = items.iter().find(|it| it.id == WIFI_OFF).map(|it| it.rect) {
        b.button(WIFI_OFF, t!("Disconnect", "Disconnect", ja: "切断", pt: "Desconectar", zh: "断开连接", es: "Desconectar", de: "Trennen", fr: "Déconnecter", tr: "Bağlantıyı kes", tw: "中斷連線"), None, rc, kids);
    }
    if let Some(rc) = items.iter().find(|it| it.id == WIFI_SETTINGS).map(|it| it.rect) {
        b.button(WIFI_SETTINGS, t!("Network settings", "Network settings", ja: "ネットワーク設定", pt: "Configurações de rede", zh: "网络设置", es: "Configuración de red", de: "Netzwerkeinstellungen", fr: "Paramètres réseau", tr: "Ağ ayarları", tw: "網路設定"), None, rc, kids);
    }
    if let Some(rc) = items.iter().find(|it| it.id == WIFI_VPN).map(|it| it.rect) {
        b.button(WIFI_VPN, "VPN", None, rc, kids);
    }

    // the right-click menu inside the panel
    if let Some((ssid, _, _, _)) = CTX.with_borrow(|c| c.clone()) {
        let labels = ctx_items(&ssid);
        let mut mk = Vec::new();
        for (j, ((rc, _), (label, _what))) in ctx_rects().into_iter().zip(labels.iter()).enumerate() {
            let mut it = Node::new(Role::MenuItem);
            it.set_label(*label);
            it.set_bounds(bounds(rc));
            it.add_action(Action::Click);
            it.add_action(Action::Focus);
            let id = WIFI_CTX + j as u32;
            b.add(NodeId(id as u64), it);
            mk.push(NodeId(id as u64));
        }
        if !mk.is_empty() {
            let mut menu = Node::new(Role::Menu);
            menu.set_label(t!("Меню", "Menu", ja: "メニュー", pt: "Menu", zh: "菜单", es: "Menú", de: "Menü", fr: "Menu", tr: "Menü", tw: "選單", ko: "메뉴").to_string());
            menu.set_bounds(bounds(r(12, 60, w - 12, h - 52)));
            menu.set_size_of_set(mk.len());
            menu.set_children(mk);
            b.add(NodeId(LIST_MENU as u64), menu);
            kids.push(NodeId(LIST_MENU as u64));
        }
    }

    panel_focus(&items, WIFI_SWITCH)
}

fn build_bt(b: &mut Builder, w: i32, h: i32, kids: &mut Vec<NodeId>) -> u32 {
    let on = BT_ON.get() == Some(true);
    let ready = BT_READY.get();
    let note = NOTE.with_borrow(|n| n.clone());
    let sub = if !note.is_empty() {
        note
    } else if !ready {
        String::new()
    } else if !on {
        t!("Turned off", "Turned off", ja: "オフ", pt: "Desligado", zh: "已关闭", es: "Apagado", de: "Ausgeschaltet", fr: "Désactivé", tr: "Kapatıldı", tw: "已關閉").to_string()
    } else {
        String::new()
    };
    b.text(Role::Heading, "Bluetooth", r(18, 13, w - 100, 33), kids);
    if !sub.is_empty() {
        b.text(Role::Label, &sub, r(18, 33, w - 100, 51), kids);
    }

    let items = bt_items(w, h);
    let sw_rect = items.iter().find(|it| it.id == BT_SWITCH).map_or_else(|| r(w - 58, 18, w - 16, 42), |it| it.rect);
    let mut sw = Node::new(Role::Button);
    sw.set_label("Bluetooth");
    sw.set_toggled(if on { Toggled::True } else { Toggled::False });
    sw.set_bounds(bounds(sw_rect));
    sw.add_action(Action::Click);
    sw.add_action(Action::Focus);
    b.add(NodeId(BT_SWITCH as u64), sw);
    kids.push(NodeId(BT_SWITCH as u64));
    if let Some(rc) = items.iter().find(|it| it.id == BT_SCAN).map(|it| it.rect) {
        b.button(BT_SCAN, t!("Scan for devices", "Scan for devices", ja: "デバイスを再検索", pt: "Procurar dispositivos", zh: "扫描设备", es: "Buscar dispositivos", de: "Nach Geräten suchen", fr: "Rechercher des appareils", tr: "Cihazları tara", tw: "掃描裝置"), None, rc, kids);
    }

    let (rows, _, _) = bt_rows();
    let mut list_kids = Vec::new();
    let mut offs: Vec<(usize, RECT, String)> = Vec::new();
    BT_DEVS.with_borrow(|devs| {
        for (i, d) in devs.iter().enumerate() {
            let Some(&(top, bottom)) = rows.get(i) else { continue };
            let mut it = Node::new(Role::ListItem);
            it.set_label(d.name.clone());
            it.set_description(if d.connected {
                t!("Connected", "Connected", ja: "接続済み", pt: "Conectado", zh: "已连接", es: "Conectado", de: "Verbunden", fr: "Connecté", tr: "Bağlı", tw: "已連線").to_string()
            } else {
                t!("Paired", "Paired", ja: "ペアリング済み", pt: "Pareado", zh: "已配对", es: "Emparejado", de: "Gekoppelt", fr: "Associé", tr: "Eşleştirildi", tw: "已配對").to_string()
            });
            it.set_bounds(bounds(r(12, top, w - 12, bottom)));
            it.add_action(Action::Click);
            it.add_action(Action::Focus);
            let id = BT_DEV + i as u32;
            b.add(NodeId(id as u64), it);
            list_kids.push(NodeId(id as u64));
            if d.connected {
                if let Some(rc) = items.iter().find(|it| it.id == BT_OFF + i as u32).map(|it| it.rect) {
                    offs.push((i, rc, d.name.clone()));
                }
            }
        }
    });
    if list_kids.is_empty() {
        let msg = if !ready {
            t!("Looking for devices…", "Looking for devices…", ja: "デバイスを検索中…", pt: "Procurando dispositivos…", zh: "正在查找设备…", es: "Buscando dispositivos…", de: "Suche nach Geräten…", fr: "Recherche d’appareils…", tr: "Cihazlar aranıyor…", tw: "正在尋找裝置…").to_string()
        } else if on {
            t!("No paired devices", "No paired devices", ja: "ペアリング済みデバイスはありません", pt: "Nenhum dispositivo pareado", zh: "没有已配对的设备", es: "No hay dispositivos emparejados", de: "Keine gekoppelten Geräte", fr: "Aucun appareil associé", tr: "Eşleştirilmiş cihaz yok", tw: "沒有已配對的裝置").to_string()
        } else {
            t!("Turn Bluetooth on to see devices", "Turn Bluetooth on to see devices", ja: "デバイスを表示するには Bluetooth をオンにしてください", pt: "Ative o Bluetooth para ver os dispositivos", zh: "开启 Bluetooth 以查看设备", es: "Activa el Bluetooth para ver los dispositivos", de: "Bluetooth einschalten, um Geräte zu sehen", fr: "Activez le Bluetooth pour voir les appareils", tr: "Cihazları görmek için Bluetooth'u aç", tw: "開啟藍牙以檢視裝置").to_string()
        };
        b.text(Role::Label, &msg, r(18, 70, w - 18, 110), kids);
    } else {
        let mut list = Node::new(Role::List);
        list.set_label(t!("Devices", "Devices", ja: "デバイス", pt: "Dispositivos", zh: "设备", es: "Dispositivos", de: "Geräte", fr: "Appareils", tr: "Cihazlar", tw: "裝置").to_string());
        list.set_bounds(bounds(r(12, 60, w - 12, h - 52)));
        list.set_size_of_set(list_kids.len());
        list.set_children(list_kids);
        b.add(NodeId(LIST_BT as u64), list);
        kids.push(NodeId(LIST_BT as u64));
    }
    for (i, rc, name) in offs {
        b.button(BT_OFF + i as u32, &format!("{} {}", t!("Disconnect", "Disconnect", ja: "切断", pt: "Desconectar", zh: "断开连接", es: "Desconectar", de: "Trennen", fr: "Déconnecter", tr: "Bağlantıyı kes", tw: "中斷連線"), name), None, rc, kids);
    }
    if let Some(rc) = items.iter().find(|it| it.id == BT_SETTINGS).map(|it| it.rect) {
        b.button(BT_SETTINGS, t!("Bluetooth settings", "Bluetooth settings", ja: "Bluetooth 設定", pt: "Configurações de Bluetooth", zh: "蓝牙设置", es: "Configuración de Bluetooth", de: "Bluetooth-Einstellungen", fr: "Paramètres Bluetooth", tr: "Bluetooth ayarları", tw: "藍牙設定"), None, rc, kids);
    }
    panel_focus(&items, BT_SWITCH)
}

fn build_cal(b: &mut Builder, w: i32, h: i32, kids: &mut Vec<NodeId>) -> u32 {
    let (y, m) = CAL.get();
    let (first, dim) = cal_grid(y, m);
    let today = crate::rem::now();
    let picked = pick_day();
    let title = month_title(y, m);
    b.text(Role::Heading, &title, rm(16, 10, CAL_W - 100, 42), kids);
    b.button(CAL_TODAY, t!("Today", "Today", ja: "今日", pt: "Hoje", zh: "今天", es: "Hoy", de: "Heute", fr: "Aujourd’hui", tr: "Bugün", tw: "今天"), None, rm(16, 10, CAL_W - 100, 42), kids);
    b.button(CAL_PREV, t!("Previous month", "Previous month", ja: "前の月", pt: "Mês anterior", zh: "上个月", es: "Mes anterior", de: "Voriger Monat", fr: "Mois précédent", tr: "Önceki ay", tw: "上個月"), None, rm(CAL_W - 84, 10, CAL_W - 52, 42), kids);
    b.button(CAL_NEXT, t!("Next month", "Next month", ja: "次の月", pt: "Próximo mês", zh: "下个月", es: "Mes siguiente", de: "Nächster Monat", fr: "Mois suivant", tr: "Sonraki ay", tw: "下個月"), None, rm(CAL_W - 48, 10, CAL_W - 16, 42), kids);

    let mut days = Vec::new();
    for d in 1..=dim {
        let (col, row) = ((first + d - 1) % 7, (first + d - 1) / 7);
        let mut it = Node::new(Role::ListItem);
        it.set_label(format!("{d}"));
        let mut desc = month_name(m).to_string();
        if (y, m, d) == (today.0, today.1, today.2) {
            desc.push_str(&format!(" · {}", t!("today", "today", ja: "今日", pt: "hoje", zh: "今天", es: "hoy", de: "heute", fr: "aujourd’hui", tr: "bugün", tw: "今天")));
        }
        if (y, m, d) == picked {
            desc.push_str(&format!(" · {}", t!("selected", "selected", ja: "選択中", pt: "selecionado", zh: "已选", es: "seleccionado", de: "ausgewählt", fr: "sélectionné", tr: "seçili", tw: "已選取")));
        }
        let nrem = crate::rem::on_day((y, m, d)).len();
        if nrem > 0 {
            desc.push_str(&format!(" · {}", winrust_common::tf!("{} напоминаний", "{} reminders", ja: "リマインダー {}", pt: "{} lembretes", zh: "{} 个提醒", es: "{} recordatorios", de: "{} Erinnerungen", fr: "{} rappels", tr: "{} hatırlatıcı", tw: "{} 個提醒", nrem)));
        }
        it.set_description(desc);
        it.set_bounds(bounds(rm(18 + 42 * col, 84 + 40 * row, 60 + 42 * col, 120 + 40 * row)));
        it.set_selected((y, m, d) == picked);
        it.set_position_in_set((d - 1) as usize);
        it.set_level(0);
        it.add_action(Action::Click);
        it.add_action(Action::Focus);
        let id = CAL_DAY + d as u32;
        b.add(NodeId(id as u64), it);
        days.push(NodeId(id as u64));
    }
    let mut grid = Node::new(Role::List);
    grid.set_label(title);
    grid.set_bounds(bounds(rm(18, 84, CAL_W - 18, 84 + 40 * 6)));
    grid.set_size_of_set(dim as usize);
    grid.set_children(days);
    b.add(NodeId(LIST_CAL as u64), grid);
    kids.push(NodeId(LIST_CAL as u64));

    if !CAL_MINI.get() {
        let rems = crate::rem::on_day(picked);
        let head = format!("{} · {} {}", t!("Reminders", "Reminders", ja: "リマインダー", pt: "Lembretes", zh: "提醒", es: "Recordatorios", de: "Erinnerungen", fr: "Rappels", tr: "Hatırlatıcılar", tw: "提醒"), picked.2, month_title(picked.0, picked.1));
        b.text(Role::Heading, &head, r(20, CAL_H + 6, w - 20, CAL_H + 34), kids);
        let mut inp = Node::new(Role::TextInput);
        inp.set_label(t!("New reminder", "New reminder", ja: "新しいリマインダー", pt: "Novo lembrete", zh: "新提醒", es: "Nuevo recordatorio", de: "Neue Erinnerung", fr: "Nouveau rappel", tr: "Yeni hatırlatıcı", tw: "新提醒"));
        inp.set_description(t!("e.g. 15:30 call mum, then Enter", "e.g. 15:30 call mum, then Enter", ja: "例: 15:30 電話 — Enter", pt: "ex.: 15:30 ligar — Enter", zh: "例如 15:30 打电话，回车", es: "p. ej. 15:30 llamar, luego Enter", de: "z. B. 15:30 anrufen, dann Eingabe", fr: "p. ex. 15:30 appeler, puis Entrée", tr: "örn. 15:30 ara, sonra Enter", tw: "例如：15:30 打電話，按 Enter"));
        inp.set_value(REM_TEXT.with_borrow(|t| t.clone()));
        inp.set_bounds(bounds(rem_input(w)));
        inp.add_action(Action::Focus);
        inp.add_action(Action::Click);
        inp.add_action(Action::SetValue);
        b.add(NodeId(CAL_INPUT as u64), inp);
        kids.push(NodeId(CAL_INPUT as u64));
        b.button(CAL_ADD, t!("Add", "Add", ja: "追加", pt: "Adicionar", zh: "添加", es: "Añadir", de: "Hinzufügen", fr: "Ajouter", tr: "Ekle", tw: "新增"), None, rem_add(w), kids);
        if REM_PAST.get() {
            b.text(Role::Label, t!("That time has already passed: pick a later one", "That time has already passed: pick a later one", ja: "その時刻は過ぎています: 後の時刻を指定してください", pt: "Esse horário já passou: escolha um mais tarde", zh: "该时间已过：请选择之后的时间", es: "Esa hora ya pasó: elige una más tarde", de: "Diese Zeit ist bereits vorbei: wähle eine spätere", fr: "Cette heure est déjà passée : choisissez-en une plus tard", tr: "Bu saat geçmiş: daha sonraki bir saat seçin", tw: "該時間已過：請選擇較晚的時間"), r(20, CAL_H + 74, w - 20, CAL_H + 100), kids);
        }
        let mut rk = Vec::new();
        for (i, rm_item) in rems.iter().take(REM_ROWS).enumerate() {
            let top = CAL_H + 74 + 30 * i as i32;
            let text = format!("{:02}:{:02} {}", rm_item.at.3, rm_item.at.4, rm_item.text);
            let mut it = Node::new(Role::ListItem);
            it.set_label(text.clone());
            it.set_bounds(bounds(r(20, top, w - 48, top + 26)));
            let id = CAL_REM + i as u32;
            b.add(NodeId(id as u64), it);
            rk.push(NodeId(id as u64));
            let mut del = Node::new(Role::Button);
            del.set_label(format!("{} {}", t!("Delete", "Delete", ja: "削除", pt: "Excluir", zh: "删除", es: "Eliminar", de: "Löschen", fr: "Supprimer", tr: "Sil", tw: "刪除"), text));
            del.set_bounds(bounds(rem_del(w, i as i32)));
            del.add_action(Action::Click);
            del.add_action(Action::Focus);
            let did = CAL_DEL + i as u32;
            b.add(NodeId(did as u64), del);
            rk.push(NodeId(did as u64));
        }
        if !rk.is_empty() {
            let mut list = Node::new(Role::List);
            list.set_label(head);
            list.set_bounds(bounds(r(16, CAL_H + 74, w - 16, CAL_H + 74 + 30 * REM_ROWS as i32)));
            list.set_size_of_set(rems.len().min(REM_ROWS));
            list.set_children(rk);
            b.add(NodeId(LIST_REM as u64), list);
            kids.push(NodeId(LIST_REM as u64));
        }

        // notifications
        b.text(Role::Heading, t!("Notifications", "Notifications", ja: "通知", pt: "Notificações", zh: "通知", es: "Notificaciones", de: "Benachrichtigungen", fr: "Notifications", tr: "Bildirimler", tw: "通知"), r(20, NOTE_Y + 6, w - 120, NOTE_Y + 34), kids);
        let notes = crate::notif::LIST.lock().unwrap().clone();
        match notes.as_deref() {
            Some([_, ..]) => {
                b.button(CAL_CLEAR, t!("Clear all", "Clear all", ja: "すべて消去", pt: "Limpar tudo", zh: "全部清除", es: "Borrar todo", de: "Alle löschen", fr: "Tout effacer", tr: "Hepsini temizle", tw: "全部清除"), None, r(w - 110, NOTE_Y + 6, w - 16, NOTE_Y + 34), kids);
                for (i, n) in notes.iter().flatten().take(crate::notif::ROWS).enumerate() {
                    let top = NOTE_Y + 40 + 56 * i as i32;
                    let mut btn = Node::new(Role::Button);
                    btn.set_label(format!("{}: {}", n.app, n.text));
                    btn.set_bounds(bounds(r(14, top, w - 14, top + 50)));
                    btn.add_action(Action::Click);
                    btn.add_action(Action::Focus);
                    let id = CAL_NOTE + i as u32;
                    b.add(NodeId(id as u64), btn);
                    kids.push(NodeId(id as u64));
                    let mut dis = Node::new(Role::Button);
                    dis.set_label(format!("{} {}", t!("Dismiss", "Dismiss", ja: "閉じる", pt: "Dispensar", zh: "关闭", es: "Descartar", de: "Schließen", fr: "Ignorer", tr: "Kapat", tw: "關閉"), n.app));
                    dis.set_bounds(bounds(note_x(w, i as i32)));
                    dis.add_action(Action::Click);
                    dis.add_action(Action::Focus);
                    let did = CAL_NOTEX + i as u32;
                    b.add(NodeId(did as u64), dis);
                    kids.push(NodeId(did as u64));
                }
            }
            other => {
                let msg = if other.is_some() {
                    t!("No new notifications", "No new notifications", ja: "新しい通知はありません", pt: "Nenhuma notificação nova", zh: "没有新通知", es: "No hay notificaciones nuevas", de: "Keine neuen Benachrichtigungen", fr: "Aucune nouvelle notification", tr: "Yeni bildirim yok", tw: "沒有新通知").to_string()
                } else {
                    t!("Windows does not share notifications", "Windows does not share notifications", ja: "Windows が通知を共有していません", pt: "O Windows não compartilha as notificações", zh: "Windows 未提供通知", es: "Windows no comparte las notificaciones", de: "Windows gibt keine Benachrichtigungen weiter", fr: "Windows ne partage pas les notifications", tr: "Windows bildirimleri paylaşmıyor", tw: "Windows 未提供通知").to_string()
                };
                b.text(Role::Label, &msg, r(16, NOTE_Y + 72, w - 16, NOTE_Y + 100), kids);
            }
        }
    }

    let _ = h;
    let items = cal_items(w, h);
    panel_focus(&items, CAL_INPUT)
}

/// Keys of the Wi-Fi, Bluetooth and Calendar flyouts: Tab/arrows walk the controls, the calendar's day grid moves by
/// day and week, and a focused slider is not a thing here (the sliders live in Quick settings).
pub(crate) unsafe fn panel_key(hwnd: HWND, k: Kind, vk: u16, shift: bool) -> bool {
    let (w, h) = size(k);
    let items = match k {
        Kind::Wifi => {
            if PASS.with_borrow(|p| p.is_some()) {
                return false;
            }
            wifi_items(w, h)
        }
        Kind::Bt => bt_items(w, h),
        Kind::Cal => cal_items(w, h),
        _ => return false,
    };
    if items.is_empty() {
        return false;
    }
    let cur = items.iter().position(|it| it.id == FOCUS.get()).unwrap_or(0);
    let id = items[cur].id;
    if k == Kind::Cal && (CAL_DAY..CAL_DAY + 100).contains(&id) {
        let (y, m) = CAL.get();
        let (_, dim) = cal_grid(y, m);
        let d = (id - CAL_DAY) as i32;
        let nd = match vk {
            VK_LEFT => d - 1,
            VK_RIGHT => d + 1,
            VK_UP => d - 7,
            VK_DOWN => d + 7,
            VK_HOME => 1,
            VK_END => dim,
            _ => return false,
        };
        if nd >= 1 && nd <= dim {
            SELDAY.set((y, m, nd));
            FOCUS.set(CAL_DAY + nd as u32);
            InvalidateRect(hwnd, null(), 0);
            return true;
        }
        return matches!(vk, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END);
    }
    let next = match vk {
        VK_TAB => {
            if shift {
                (cur + items.len() - 1) % items.len()
            } else {
                (cur + 1) % items.len()
            }
        }
        VK_LEFT | VK_UP => (cur + items.len() - 1) % items.len(),
        VK_RIGHT | VK_DOWN => (cur + 1) % items.len(),
        _ => return false,
    };
    let it = &items[next];
    FOCUS.set(it.id);
    OVER.set(it.act);
    InvalidateRect(hwnd, null(), 0);
    true
}

/// Enter or Space in the Wi-Fi, Bluetooth and Calendar flyouts presses the focused control (the reminder input keeps
/// Enter for its own commit).
pub(crate) unsafe fn panel_char(hwnd: HWND, k: Kind, c: u32) -> bool {
    if c != 13 && c != 32 {
        return false;
    }
    let (w, h) = size(k);
    let items = match k {
        Kind::Wifi => wifi_items(w, h),
        Kind::Bt => bt_items(w, h),
        Kind::Cal => cal_items(w, h),
        _ => return false,
    };
    let Some(it) = items.iter().find(|it| it.id == FOCUS.get()) else { return false };
    let Some(a) = it.act else { return false };
    run_act(a, it.rect, 0);
    InvalidateRect(hwnd, null(), 0);
    true
}

/// A Kind::Menu flyout (Start's right-click menu, the bar's menus, Win+X, the output picker): header, rows and their ×.
fn build_menu(b: &mut Builder, w: i32, h: i32, kids: &mut Vec<NodeId>) -> (u32, String) {
    let mut label = t!("Меню", "Menu", ja: "メニュー", pt: "Menu", zh: "菜单", es: "Menú", de: "Menü", fr: "Menu", tr: "Menü", tw: "選單", ko: "메뉴").to_string();
    let head = MHEAD.with_borrow(|h| h.as_ref().map(|(_, _, title, sub)| (title.clone(), sub.clone())));
    if let Some((title, sub)) = head {
        if !title.is_empty() {
            label = title.clone();
        }
        let rc = menu_head_rect(w);
        if MHEAD_ACT.with_borrow(|a| a.is_some()) {
            let mut n = Node::new(Role::Button);
            n.set_label(title);
            if !sub.is_empty() {
                n.set_description(sub);
            }
            n.set_bounds(bounds(rc));
            n.add_action(Action::Click);
            n.add_action(Action::Focus);
            b.add(NodeId(MENU_HEAD as u64), n);
            kids.push(NodeId(MENU_HEAD as u64));
        } else {
            b.text(Role::Heading, &title, rc, kids);
            if !sub.is_empty() {
                b.text(Role::Label, &sub, RECT { left: rc.left, top: rc.bottom, right: rc.right, bottom: rc.bottom + sc(18) }, kids);
            }
        }
    }

    let (rows, _) = menu_rows();
    let mut list_kids: Vec<NodeId> = Vec::new();
    let mut selectable: Vec<usize> = Vec::new();
    MITEMS.with_borrow(|m| {
        for (i, it) in m.iter().enumerate() {
            let Some(&(top, bottom)) = rows.get(i) else { continue };
            let rc = r(6, top, w - 6, bottom);
            if it.head {
                b.text(Role::Heading, &it.label, rc, &mut list_kids);
                continue;
            }
            let mut n = Node::new(Role::MenuItem);
            n.set_label(it.label.clone());
            let mut desc = String::new();
            if !it.hint.is_empty() {
                desc.push_str(&it.hint);
            }
            if it.on {
                if !desc.is_empty() {
                    desc.push_str(" · ");
                }
                desc.push_str(t!("текущий выбор", "current", ja: "現在の選択", pt: "atual", zh: "当前", es: "actual", de: "aktuell", fr: "actuel", tr: "geçerli", tw: "目前"));
            }
            if !desc.is_empty() {
                n.set_description(desc);
            }
            n.set_bounds(bounds(rc));
            n.add_action(Action::Click);
            n.add_action(Action::Focus);
            let id = MENU_ITEM + i as u32;
            b.add(NodeId(id as u64), n);
            list_kids.push(NodeId(id as u64));
            selectable.push(i);
            if it.close {
                let mut c = Node::new(Role::Button);
                c.set_label(format!("{} {}", t!("Закрыть", "Close", ja: "閉じる", pt: "Fechar", zh: "关闭", es: "Cerrar", de: "Schließen", fr: "Fermer", tr: "Kapat", tw: "關閉"), it.label));
                c.set_bounds(bounds(close_box(w, top, bottom)));
                c.add_action(Action::Click);
                c.add_action(Action::Focus);
                let cid = MENU_CLOSE + i as u32;
                b.add(NodeId(cid as u64), c);
                list_kids.push(NodeId(cid as u64));
            }
        }
    });
    if !list_kids.is_empty() {
        let mut list = Node::new(Role::Menu);
        list.set_label(label.clone());
        list.set_bounds(bounds(r(6, 6, w - 6, h - 6)));
        list.set_size_of_set(selectable.len());
        list.set_children(list_kids);
        b.add(NodeId(LIST_MENU as u64), list);
        kids.push(NodeId(LIST_MENU as u64));
    }
    let wanted = FOCUS.get();
    let focus = if selectable.iter().any(|&i| MENU_ITEM + i as u32 == wanted) {
        wanted
    } else {
        selectable.first().map_or(MENU_HEAD, |&i| MENU_ITEM + i as u32)
    };
    FOCUS.set(focus);
    (focus, label)
}

/// Rows of a menu that can be picked, in order.
fn menu_selectable() -> Vec<usize> {
    let (rows, _) = menu_rows();
    let mut sel = Vec::new();
    MITEMS.with_borrow(|m| {
        for (i, it) in m.iter().enumerate() {
            if !it.head && rows.get(i).is_some() {
                sel.push(i);
            }
        }
    });
    sel
}

/// Up/Down/Home/End in a menu move the highlight.
pub(crate) unsafe fn menu_key(hwnd: HWND, vk: u16) -> bool {
    let sel = menu_selectable();
    if sel.is_empty() {
        return false;
    }
    let cur = sel.iter().position(|&i| MENU_ITEM + i as u32 == FOCUS.get()).unwrap_or(0);
    let next = match vk {
        VK_UP => (cur + sel.len() - 1) % sel.len(),
        VK_DOWN => (cur + 1) % sel.len(),
        VK_HOME => 0,
        VK_END => sel.len() - 1,
        _ => return false,
    };
    let i = sel[next];
    FOCUS.set(MENU_ITEM + i as u32);
    OVER.set(Some(Act::Menu(i as u8)));
    InvalidateRect(hwnd, null(), 0);
    true
}

/// Enter in a menu picks the highlighted row (letters stay the menu's own type-to-pick).
pub(crate) unsafe fn menu_char(hwnd: HWND, c: u32) -> bool {
    if c != 13 {
        return false;
    }
    let wanted = FOCUS.get();
    if (MENU_ITEM..MENU_CLOSE).contains(&wanted) {
        let i = (wanted - MENU_ITEM) as usize;
        let ok = MITEMS.with_borrow(|m| m.get(i).is_some_and(|it| !it.head));
        if ok {
            pick_menu(i);
            return true;
        }
    }
    let _ = hwnd;
    false
}

/// One focusable control of the Quick settings panel: its node, its action (for the highlight and Enter) and its rect.
struct QuickItem {
    id: u32,
    act: Option<Act>,
    rect: RECT,
}

fn quick_items(_w: i32, _h: i32) -> Vec<QuickItem> {
    let rs = rects(Kind::Quick);
    let find = |a: Act| rs.iter().find(|(_, x)| *x == a).map(|(r, _)| *r);
    let mut v = Vec::new();
    for i in visible_tiles() {
        if let Some(rc) = tile_rect(i) {
            v.push(QuickItem { id: TILE + i as u32, act: Some(Act::Tile(i)), rect: rc });
        }
        if let Some((rc, a)) = more_rect(i) {
            v.push(QuickItem { id: MORE + i as u32, act: Some(a), rect: rc });
        }
        if let Some((rc, a)) = vpn_quit_rect(i) {
            v.push(QuickItem { id: VPN_QUIT, act: Some(a), rect: rc });
        }
    }
    for j in 0..3u8 {
        if let Some(rc) = find(Act::Media(j)) {
            v.push(QuickItem { id: MEDIA + j as u32, act: Some(Act::Media(j)), rect: rc });
        }
    }
    if let Some(rc) = find(Act::BrightSlide) {
        v.push(QuickItem { id: BRIGHT_ID, act: Some(Act::BrightSlide), rect: rc });
    }
    if let Some(rc) = find(Act::Mute) {
        v.push(QuickItem { id: MUTE, act: Some(Act::Mute), rect: rc });
    }
    if let Some(rc) = find(Act::VolSlide) {
        v.push(QuickItem { id: VOLUME_ID, act: Some(Act::VolSlide), rect: rc });
    }
    if let Some(rc) = find(Act::Mixer) {
        v.push(QuickItem { id: MIXER, act: Some(Act::Mixer), rect: rc });
    }
    if let Some(rc) = find(Act::Outputs) {
        v.push(QuickItem { id: OUTPUTS, act: Some(Act::Outputs), rect: rc });
    }
    if let Some(rc) = find(Act::Settings("ms-settings:")) {
        v.push(QuickItem { id: GEAR, act: Some(Act::Settings("ms-settings:")), rect: rc });
    }
    v
}

/// The Quick settings panel: the tiles, their corner buttons, the media card, the sliders and the footer buttons.
fn build_quick(b: &mut Builder, w: i32, h: i32, kids: &mut Vec<NodeId>) -> u32 {
    let (_q, states, tiles) = unsafe { super::draw::tile_faces() };
    let items = quick_items(w, h);

    for i in visible_tiles() {
        let Some(rc) = tile_rect(i) else { continue };
        let (_, name, sub) = &tiles[i as usize];
        let mut n = Node::new(Role::Button);
        n.set_label(name.clone());
        if !sub.is_empty() {
            n.set_description(sub.clone());
        }
        if matches!(i, 1 | 2 | 4 | 6 | 7 | 9) {
            n.set_toggled(if states[i as usize] { Toggled::True } else { Toggled::False });
        }
        n.set_bounds(bounds(rc));
        n.add_action(Action::Click);
        n.add_action(Action::Focus);
        let id = TILE + i as u32;
        b.add(NodeId(id as u64), n);
        kids.push(NodeId(id as u64));
        if let Some((mrc, ma)) = more_rect(i) {
            let mlabel = match ma {
                Act::WifiMore => t!("Сети Wi‑Fi", "Wi‑Fi networks", ja: "Wi‑Fi ネットワーク", pt: "Redes Wi‑Fi", zh: "Wi‑Fi 网络", es: "Redes Wi‑Fi", de: "Wi‑Fi-Netzwerke", fr: "Réseaux Wi‑Fi", tr: "Wi‑Fi ağları", tw: "Wi‑Fi 網路"),
                Act::BtMore => t!("Устройства Bluetooth", "Bluetooth devices", ja: "Bluetooth デバイス", pt: "Dispositivos Bluetooth", zh: "蓝牙设备", es: "Dispositivos Bluetooth", de: "Bluetooth-Geräte", fr: "Appareils Bluetooth", tr: "Bluetooth cihazları", tw: "藍牙裝置"),
                Act::NightMenu => t!("Сила ночного света", "Night light strength", ja: "夜間モードの強さ", pt: "Intensidade da luz noturna", zh: "夜间模式强度", es: "Intensidad de la luz nocturna", de: "Stärke des Nachtlichts", fr: "Intensité de l’éclairage nocturne", tr: "Gece ışığı gücü", tw: "夜間光線強度"),
                Act::VpnApp => t!("Приложение VPN", "VPN app", ja: "VPN アプリ", pt: "Aplicativo VPN", zh: "VPN 应用", es: "Aplicación de VPN", de: "VPN-App", fr: "Application VPN", tr: "VPN uygulaması", tw: "VPN 應用程式"),
                Act::Settings(_) => t!("Параметры точки доступа", "Hotspot settings", ja: "ホットスポットの設定", pt: "Configurações do hotspot", zh: "热点设置", es: "Configuración de la zona Wi-Fi", de: "Hotspot-Einstellungen", fr: "Paramètres du point d’accès", tr: "Erişim noktası ayarları", tw: "熱點設定"),
                _ => "More",
            };
            let mut m = Node::new(Role::Button);
            m.set_label(mlabel);
            m.set_bounds(bounds(mrc));
            m.add_action(Action::Click);
            m.add_action(Action::Focus);
            let mid = MORE + i as u32;
            b.add(NodeId(mid as u64), m);
            kids.push(NodeId(mid as u64));
        }
        if let Some((qrc, _)) = vpn_quit_rect(i) {
            let mut m = Node::new(Role::Button);
            m.set_label(t!("Закрыть VPN", "Close VPN", ja: "VPN を閉じる", pt: "Fechar VPN", zh: "关闭 VPN", es: "Cerrar VPN", de: "VPN schließen", fr: "Fermer le VPN", tr: "VPN'i kapat", tw: "關閉 VPN"));
            m.set_bounds(bounds(qrc));
            m.add_action(Action::Click);
            m.add_action(Action::Focus);
            b.add(NodeId(VPN_QUIT as u64), m);
            kids.push(NodeId(VPN_QUIT as u64));
        }
    }

    // the media card: what plays now and its three buttons
    let mc = media_card(w);
    let media = crate::quick::MEDIA.lock().unwrap().clone();
    let (mtitle, mdesc) = match &media {
        Some(m) => (
            if m.title.is_empty() { t!("Без названия", "Untitled", ja: "タイトルなし", pt: "Sem título", zh: "无标题", es: "Sin título", de: "Ohne Titel", fr: "Sans titre", tr: "Başlıksız", tw: "未命名").to_string() } else { m.title.clone() },
            m.artist.clone(),
        ),
        None => (t!("Ничего не воспроизводится", "Nothing playing", ja: "再生中のメディアはありません", pt: "Nada em reprodução", zh: "没有正在播放的内容", es: "Nada en reproducción", de: "Keine Wiedergabe", fr: "Aucune lecture en cours", tr: "Bir şey çalmıyor", tw: "目前沒有播放任何內容").to_string(), String::new()),
    };
    let mut tn = Node::new(Role::Label);
    tn.set_label(mtitle.clone());
    tn.set_value(mtitle);
    if !mdesc.is_empty() {
        tn.set_description(mdesc);
    }
    tn.set_bounds(bounds(RECT { left: mc.left + sc(16), top: mc.top + sc(9), right: mc.right - sc(16 + 40 * 3 + 4), bottom: mc.top + sc(47) }));
    let tid = NodeId(b.next);
    b.next += 1;
    b.add(tid, tn);
    kids.push(tid);

    let playing = media.as_ref().is_some_and(|m| m.playing);
    let labels: [(u8, &str); 3] = [
        (0, t!("Предыдущий трек", "Previous track", ja: "前の曲", pt: "Faixa anterior", zh: "上一曲", es: "Pista anterior", de: "Vorheriger Titel", fr: "Piste précédente", tr: "Önceki parça", tw: "上一首")),
        (1, if playing { t!("Пауза", "Pause", ja: "一時停止", pt: "Pausar", zh: "暂停", es: "Pausar", de: "Pause", fr: "Pause", tr: "Duraklat", tw: "暫停") } else { t!("Воспроизвести", "Play", ja: "再生", pt: "Reproduzir", zh: "播放", es: "Reproducir", de: "Wiedergabe", fr: "Lecture", tr: "Oynat", tw: "播放") }),
        (2, t!("Следующий трек", "Next track", ja: "次の曲", pt: "Próxima faixa", zh: "下一曲", es: "Pista siguiente", de: "Nächster Titel", fr: "Piste suivante", tr: "Sonraki parça", tw: "下一首")),
    ];
    for (j, ml) in labels {
        if let Some(rc) = items.iter().find(|it| it.id == MEDIA + j as u32).map(|it| it.rect) {
            let mut n = Node::new(Role::Button);
            n.set_label(ml);
            if media.is_none() {
                n.set_disabled();
            }
            n.set_bounds(bounds(rc));
            n.add_action(Action::Click);
            n.add_action(Action::Focus);
            let id = MEDIA + j as u32;
            b.add(NodeId(id as u64), n);
            kids.push(NodeId(id as u64));
        }
    }

    // brightness, mute, volume
    let (vol, muted) = crate::VOL.get();
    if let Some(rc) = items.iter().find(|it| it.id == BRIGHT_ID).map(|it| it.rect) {
        let mut n = Node::new(Role::Slider);
        n.set_label(t!("Яркость", "Brightness", ja: "明るさ", pt: "Brilho", zh: "亮度", es: "Brillo", de: "Helligkeit", fr: "Luminosité", tr: "Parlaklık", tw: "亮度"));
        n.set_numeric_value(BRIGHT.get().clamp(0, 100) as f64);
        n.set_min_numeric_value(0.0);
        n.set_max_numeric_value(100.0);
        n.set_numeric_value_step(5.0);
        n.set_bounds(bounds(rc));
        n.add_action(Action::Increment);
        n.add_action(Action::Decrement);
        n.add_action(Action::SetValue);
        n.add_action(Action::Focus);
        b.add(NodeId(BRIGHT_ID as u64), n);
        kids.push(NodeId(BRIGHT_ID as u64));
    }
    if let Some(rc) = items.iter().find(|it| it.id == MUTE).map(|it| it.rect) {
        let mut n = Node::new(Role::Button);
        n.set_label(t!("Выключить звук", "Mute", ja: "ミュート", pt: "Mudo", zh: "静音", es: "Silenciar", de: "Stummschalten", fr: "Muet", tr: "Sessize al", tw: "靜音"));
        n.set_toggled(if muted { Toggled::True } else { Toggled::False });
        n.set_bounds(bounds(rc));
        n.add_action(Action::Click);
        n.add_action(Action::Focus);
        b.add(NodeId(MUTE as u64), n);
        kids.push(NodeId(MUTE as u64));
    }
    if let Some(rc) = items.iter().find(|it| it.id == VOLUME_ID).map(|it| it.rect) {
        let mut n = Node::new(Role::Slider);
        n.set_label(t!("Громкость", "Volume", ja: "音量", pt: "Volume", zh: "音量", es: "Volumen", de: "Lautstärke", fr: "Volume", tr: "Ses", tw: "音量"));
        n.set_numeric_value(if muted { 0 } else { vol.max(0).clamp(0, 100) } as f64);
        n.set_min_numeric_value(0.0);
        n.set_max_numeric_value(100.0);
        n.set_numeric_value_step(5.0);
        n.set_bounds(bounds(rc));
        n.add_action(Action::Increment);
        n.add_action(Action::Decrement);
        n.add_action(Action::SetValue);
        n.add_action(Action::Focus);
        b.add(NodeId(VOLUME_ID as u64), n);
        kids.push(NodeId(VOLUME_ID as u64));
    }

    // the mixer, the output picker and the settings gear
    if let Some(rc) = items.iter().find(|it| it.id == MIXER).map(|it| it.rect) {
        b.button(MIXER, t!("Микшер громкости", "Volume mixer", ja: "音量ミキサー", pt: "Mixer de volume", zh: "音量混合器", es: "Mezclador de volumen", de: "Lautstärkemixer", fr: "Mélangeur de volume", tr: "Ses karıştırıcısı", tw: "音量混音器"), None, rc, kids);
    }
    if let Some(rc) = items.iter().find(|it| it.id == OUTPUTS).map(|it| it.rect) {
        let out = crate::OUTPUT_NAME.with_borrow(|n| n.clone());
        let label = if out.is_empty() { output_title().to_string() } else { format!("{}: {}", output_title(), out) };
        b.button(OUTPUTS, &label, None, rc, kids);
    }
    if let Some(rc) = items.iter().find(|it| it.id == GEAR).map(|it| it.rect) {
        b.button(GEAR, t!("Все параметры", "All settings", ja: "すべての設定", pt: "Todas as configurações", zh: "所有设置", es: "Toda la configuración", de: "Alle Einstellungen", fr: "Tous les paramètres", tr: "Tüm ayarlar", tw: "所有設定"), None, rc, kids);
    }

    // the battery pill
    let (pct, ac) = crate::BAT.get();
    if pct >= 0 {
        let text = if ac {
            winrust_common::tf!("Батарея {}%, заряжается", "Battery {}%, charging", ja: "バッテリー {}%、充電中", pt: "Bateria {}%, carregando", zh: "电池 {}%，正在充电", es: "Batería {}%, cargando", de: "Akku {}%, wird geladen", fr: "Batterie {} %, en charge", tr: "Pil {}%, şarj oluyor", tw: "電池 {}%，充電中", pct)
        } else {
            winrust_common::tf!("Батарея {}%", "Battery {}%", ja: "バッテリー {}%", pt: "Bateria {}%", zh: "电池 {}%", es: "Batería {}%", de: "Akku {}%", fr: "Batterie {} %", tr: "Pil {}%", tw: "電池 {}%", pct)
        };
        b.text(Role::Label, &text, r(16, h - 48, 102, h - 12), kids);
    }

    // the panel's note (no internet to share, no Bluetooth state, …)
    let note = NOTE.with_borrow(|n| n.clone());
    if !note.is_empty() {
        b.live(&note, r(24, h - 52, w - 16, h - 12), false, kids);
    }

    // the keyboard focus: the remembered control, else the first one; remembered so the next key starts there
    let wanted = FOCUS.get();
    let focus = items.iter().find(|it| it.id == wanted).map_or_else(|| items.first().map_or(0, |it| it.id), |it| it.id);
    FOCUS.set(focus);
    focus
}

/// The slider's value after an adjustment (5 points a step), clamped to 0..100.
fn quick_slider_value(id: u32, delta: i32) -> Option<i32> {
    match id {
        BRIGHT_ID => Some((BRIGHT.get() + delta).clamp(0, 100)),
        VOLUME_ID => {
            let (vol, _) = crate::VOL.get();
            Some((vol.max(0) + delta).clamp(0, 100))
        }
        _ => None,
    }
}

unsafe fn quick_set_slider(id: u32, value: i32) -> bool {
    let v = value.clamp(0, 100);
    match id {
        BRIGHT_ID => {
            BRIGHT.set(v);
            set_brightness(v);
            true
        }
        VOLUME_ID => {
            crate::status::set_volume(v);
            true
        }
        _ => false,
    }
}

/// Keys of the Quick settings panel: Tab/arrows walk the controls, Left/Right/Home/End move a focused slider.
pub(crate) unsafe fn quick_key(hwnd: HWND, vk: u16, shift: bool) -> bool {
    let (w, h) = size(Kind::Quick);
    let items = quick_items(w, h);
    if items.is_empty() {
        return false;
    }
    let cur = items.iter().position(|it| it.id == FOCUS.get()).unwrap_or(0);
    let id = items[cur].id;
    let slider = id == BRIGHT_ID || id == VOLUME_ID;
    let next = match vk {
        VK_TAB => {
            if shift {
                (cur + items.len() - 1) % items.len()
            } else {
                (cur + 1) % items.len()
            }
        }
        VK_LEFT | VK_RIGHT if slider => {
            let delta = if vk == VK_LEFT { -5 } else { 5 };
            if let Some(v) = quick_slider_value(id, delta) {
                quick_set_slider(id, v);
            }
            InvalidateRect(hwnd, null(), 0);
            return true;
        }
        VK_HOME | VK_END if slider => {
            quick_set_slider(id, if vk == VK_HOME { 0 } else { 100 });
            InvalidateRect(hwnd, null(), 0);
            return true;
        }
        VK_LEFT | VK_UP => (cur + items.len() - 1) % items.len(),
        VK_RIGHT | VK_DOWN => (cur + 1) % items.len(),
        _ => return false,
    };
    let it = &items[next];
    FOCUS.set(it.id);
    OVER.set(it.act); // the highlight follows the keyboard
    InvalidateRect(hwnd, null(), 0);
    true
}

/// Enter or Space in the Quick settings panel presses the focused control.
pub(crate) unsafe fn quick_char(hwnd: HWND, c: u32) -> bool {
    if c != 13 && c != 32 {
        return false;
    }
    let (w, h) = size(Kind::Quick);
    let items = quick_items(w, h);
    let Some(it) = items.iter().find(|it| it.id == FOCUS.get()).or_else(|| items.first()) else { return false };
    let Some(a) = it.act else { return false };
    if matches!(a, Act::BrightSlide | Act::VolSlide) {
        return false; // sliders are moved with Left/Right
    }
    run_act(a, it.rect, 0);
    InvalidateRect(hwnd, null(), 0);
    true
}

/// Messages posted by the action handler (`WM_A11Y`), on the UI thread.
pub(crate) unsafe fn on_a11y(hwnd: HWND, wp: usize, lp: isize) -> LRESULT {
    let id = (wp & 0xffff_ffff) as u32;
    let act = wp >> 32;
    let (w, _) = size(Kind::Start);
    match id {
        INPUT => {
            if act == ACT_SETVALUE && lp != 0 {
                let value = *Box::from_raw(lp as *mut String);
                QUERY.set(value);
                CHOSEN.set(false);
                query_changed(hwnd);
                focus_input();
            }
            keep_focus(hwnd);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        KEYBOARD => {
            if act == ACT_CLICK {
                run_act(Act::Keyboard, r(w - 58, 24, w - 26, 52), 0);
            }
            0
        }
        STORE => {
            if act == ACT_CLICK {
                run_act(Act::Store, r(20, 66, w - 20, 118), 0);
            }
            0
        }
        _ if (ITEM..POWER).contains(&id) => {
            // a row's Click is UIA's selection (SelectionItemPattern.Select), never a launch: opening stays on Enter
            select_sel(hwnd, (id - ITEM) as usize);
            0
        }
        _ if (GROUP..GROUP + 1000).contains(&id) => {
            let j = (id - GROUP) as usize;
            if let Some((mut og, _, members)) = open_group_snapshot() {
                if j < members.len() {
                    og.sel = j;
                    let h = size(Kind::Start).1;
                    let vis = group_visible_rows(h, members.len());
                    let row = j / GROUP_COLS;
                    if row < og.scroll_row {
                        og.scroll_row = row;
                    } else if row >= og.scroll_row + vis {
                        og.scroll_row = row + 1 - vis;
                    }
                    OPEN_PIN_GROUP.set(Some(og));
                    focus_group(j);
                    keep_focus(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        _ if (POWER..POWER + 16).contains(&id) => {
            let p = (id - POWER) as u8;
            if act == ACT_CLICK {
                run_act(Act::Power(p), zeroed(), 0);
                focus_confirm();
                InvalidateRect(hwnd, null(), 0);
            } else {
                focus_power(p);
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        CONFIRM_NO => {
            if act == ACT_CLICK {
                run_act(Act::PowerNo, zeroed(), 0);
                focus_input();
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        CONFIRM_GO => {
            if act == ACT_CLICK {
                let p = CONFIRM.get().clamp(0, 4) as u8;
                run_act(Act::PowerGo(p), zeroed(), 0);
            }
            0
        }
        _ if (FAV..FAV + 100_000).contains(&id) => {
            if act == ACT_CLICK {
                run_act(Act::Fav((id - FAV) as usize), zeroed(), 0);
            }
            0
        }
        _ if (LINK..LINK + 1000).contains(&id) => {
            if act == ACT_CLICK {
                run_act(Act::Link((id - LINK) as u8), zeroed(), 0);
            }
            0
        }
        _ if (TILE..MORE).contains(&id) => {
            let i = (id - TILE) as u8;
            if act == ACT_CLICK {
                if let Some(rc) = tile_rect(i) {
                    run_act(Act::Tile(i), rc, 0);
                }
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::Tile(i)));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (MORE..MORE + 100).contains(&id) => {
            let i = (id - MORE) as u8;
            if let Some((rc, a)) = more_rect(i) {
                if act == ACT_CLICK {
                    run_act(a, rc, 0);
                } else {
                    FOCUS.set(id);
                    OVER.set(Some(a));
                    keep_focus(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        VPN_QUIT => {
            if act == ACT_CLICK {
                run_act(Act::VpnQuit, zeroed(), 0);
            } else {
                FOCUS.set(id);
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (MEDIA..MEDIA + 3).contains(&id) => {
            let j = (id - MEDIA) as u8;
            if act == ACT_CLICK {
                run_act(Act::Media(j), zeroed(), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::Media(j)));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        MUTE | MIXER | OUTPUTS | GEAR => {
            let (a, highlight) = match id {
                MUTE => (Act::Mute, Some(Act::Mute)),
                MIXER => (Act::Mixer, Some(Act::Mixer)),
                OUTPUTS => (Act::Outputs, Some(Act::Outputs)),
                _ => (Act::Settings("ms-settings:"), Some(Act::Settings("ms-settings:"))),
            };
            if act == ACT_CLICK {
                run_act(a, zeroed(), 0);
            } else {
                FOCUS.set(id);
                OVER.set(highlight);
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        BRIGHT_ID | VOLUME_ID => {
            let sid = id;
            match act {
                ACT_INC => {
                    if let Some(v) = quick_slider_value(sid, 5) {
                        quick_set_slider(sid, v);
                    }
                    FOCUS.set(sid);
                    InvalidateRect(hwnd, null(), 0);
                }
                ACT_DEC => {
                    if let Some(v) = quick_slider_value(sid, -5) {
                        quick_set_slider(sid, v);
                    }
                    FOCUS.set(sid);
                    InvalidateRect(hwnd, null(), 0);
                }
                ACT_SETNUM => {
                    let v = f64::from_bits(lp as u64);
                    if v.is_finite() {
                        quick_set_slider(sid, v.round() as i32);
                    }
                    FOCUS.set(sid);
                    InvalidateRect(hwnd, null(), 0);
                }
                _ => {
                    FOCUS.set(sid);
                    keep_focus(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        _ if (MENU_ITEM..MENU_CLOSE).contains(&id) => {
            let i = (id - MENU_ITEM) as usize;
            if act == ACT_CLICK {
                let ok = MITEMS.with_borrow(|m| m.get(i).is_some_and(|it| !it.head));
                if ok {
                    pick_menu(i);
                }
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::Menu(i as u8)));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (MENU_CLOSE..MENU_CLOSE + 1000).contains(&id) => {
            let i = (id - MENU_CLOSE) as usize;
            if act == ACT_CLICK {
                run_act(Act::MenuClose(i as u8), zeroed(), 0);
            } else {
                FOCUS.set(id);
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        MENU_HEAD => {
            if act == ACT_CLICK {
                run_act(Act::MenuHead, zeroed(), 0);
            } else {
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WIFI_SWITCH => {
            if act == ACT_CLICK {
                run_act(Act::WifiSwitch, r(w - 58, 18, w - 16, 42), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::WifiSwitch));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WIFI_SCAN => {
            if act == ACT_CLICK {
                run_act(Act::WifiScan, r(w - 96, 14, w - 64, 46), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::WifiScan));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (WIFI_NET..WIFI_OFF).contains(&id) => {
            let i = (id - WIFI_NET) as usize;
            if act == ACT_CLICK {
                if let Some(&(top, bottom)) = wifi_rows().0.get(i) {
                    run_act(Act::Net(i), r(12, top, w - 12, bottom), 0);
                }
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::Net(i)));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WIFI_OFF => {
            if act == ACT_CLICK {
                run_act(Act::NetOff, zeroed(), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::NetOff));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WIFI_SETTINGS | WIFI_VPN => {
            let url = if id == WIFI_SETTINGS { "ms-settings:network-wifi" } else { "ms-settings:network-vpn" };
            if act == ACT_CLICK {
                run_act(Act::Settings(url), zeroed(), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::Settings(url)));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (WIFI_CTX..WIFI_CTX + 100).contains(&id) => {
            let j = (id - WIFI_CTX) as u8;
            if act == ACT_CLICK {
                run_act(Act::Ctx(j), zeroed(), 0);
            } else {
                FOCUS.set(id);
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WIFI_PASS => {
            if act == ACT_SETVALUE && lp != 0 {
                let value = *Box::from_raw(lp as *mut String);
                PASS.with_borrow_mut(|p| {
                    if let Some(p) = p.as_mut() {
                        p.1 = value;
                    }
                });
                InvalidateRect(hwnd, null(), 0);
            }
            FOCUS.set(WIFI_PASS);
            keep_focus(hwnd);
            0
        }
        BT_SWITCH => {
            if act == ACT_CLICK {
                run_act(Act::BtSwitch, r(w - 58, 18, w - 16, 42), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::BtSwitch));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        BT_SCAN => {
            if act == ACT_CLICK {
                run_act(Act::BtScan, r(w - 96, 14, w - 64, 46), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::BtScan));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (BT_DEV..BT_OFF).contains(&id) => {
            let i = (id - BT_DEV) as usize;
            if act == ACT_CLICK {
                run_act(Act::BtDev(i), zeroed(), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::BtDev(i)));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (BT_OFF..BT_SETTINGS).contains(&id) => {
            let i = (id - BT_OFF) as usize;
            if act == ACT_CLICK {
                run_act(Act::BtOff(i), zeroed(), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::BtOff(i)));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        BT_SETTINGS => {
            if act == ACT_CLICK {
                run_act(Act::Settings("ms-settings:bluetooth"), zeroed(), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::Settings("ms-settings:bluetooth")));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        CAL_TODAY | CAL_PREV | CAL_NEXT => {
            let a = match id {
                CAL_TODAY => Act::CalToday,
                CAL_PREV => Act::CalPrev,
                _ => Act::CalNext,
            };
            if act == ACT_CLICK {
                run_act(a, zeroed(), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(a));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (CAL_DAY..CAL_DAY + 100).contains(&id) => {
            let d = (id - CAL_DAY) as i32;
            if act == ACT_CLICK {
                run_act(Act::CalDay(d), zeroed(), 0);
            } else {
                FOCUS.set(id);
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        CAL_INPUT => {
            if act == ACT_SETVALUE && lp != 0 {
                let value = *Box::from_raw(lp as *mut String);
                REM_TEXT.set(value);
                InvalidateRect(hwnd, null(), 0);
            }
            FOCUS.set(CAL_INPUT);
            keep_focus(hwnd);
            0
        }
        CAL_ADD => {
            if act == ACT_CLICK {
                run_act(Act::RemAdd, rem_add(w), 0);
            } else {
                FOCUS.set(id);
                OVER.set(Some(Act::RemAdd));
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (CAL_DEL..CAL_DEL + 10).contains(&id) => {
            let i = (id - CAL_DEL) as usize;
            if act == ACT_CLICK {
                run_act(Act::RemDel(i), zeroed(), 0);
            } else {
                FOCUS.set(id);
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        CAL_CLEAR => {
            if act == ACT_CLICK {
                run_act(Act::NoteClear, zeroed(), 0);
            } else {
                FOCUS.set(id);
                keep_focus(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (CAL_NOTE..CAL_NOTEX).contains(&id) => {
            let i = (id - CAL_NOTE) as usize;
            let note_id = crate::notif::LIST.lock().unwrap().as_ref().and_then(|l| l.get(i)).map(|n| n.id);
            if let Some(nid) = note_id {
                if act == ACT_CLICK {
                    run_act(Act::NoteOpen(nid), zeroed(), 0);
                } else {
                    FOCUS.set(id);
                    keep_focus(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        _ if (CAL_NOTEX..CAL_NOTEX + 10).contains(&id) => {
            let i = (id - CAL_NOTEX) as usize;
            let note_id = crate::notif::LIST.lock().unwrap().as_ref().and_then(|l| l.get(i)).map(|n| n.id);
            if let Some(nid) = note_id {
                if act == ACT_CLICK {
                    run_act(Act::Note(nid), zeroed(), 0);
                } else {
                    FOCUS.set(id);
                    keep_focus(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        _ => {
            keep_focus(hwnd);
            InvalidateRect(hwnd, null(), 0);
            0
        }
    }
}
