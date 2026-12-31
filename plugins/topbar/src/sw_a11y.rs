//! topbar: UI Automation for the Alt+Tab switcher (the `topbar_alttab` window).
//!
//! The grid is painted by hand in a `WS_EX_NOACTIVATE` popup, so a screen reader saw nothing while Alt was held: the user
//! had to let go of Alt and find out where they landed. This module publishes the cards as a List of ListItems and, on
//! every Tab / arrow / wheel step, sets an assertive live region to the selected window's title, app and position. A live
//! region is spoken as plain text while Alt is still down. (Focus events on the cards were tried first, but NVDA also
//! announced the grid's own window name — "Switch windows window" — when the grid opened; a live region avoids that.)
#![allow(unsafe_op_in_unsafe_fn)]

use super::*;
use std::cell::{Cell, RefCell};

use accesskit::{Action, ActionRequest, ActionHandler, ActivationHandler, Live, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use accesskit_windows::{Adapter, LPARAM, WPARAM};
use windows::Win32::Foundation::HWND as WinHwnd;

/// Posted by the action handler: wParam = node id. `WM_APP + 65`: 60 = fly a11y, 61..63 = bar keyboard walk, 64 = clipboard
/// read (hist::READ), 66 = clipboard history a11y. Never reuse one of those in this process.
pub(crate) const WM_A11Y: u32 = WM_APP + 65;
const LIST: u32 = 1;
const STATUS: u32 = 2;
const ITEM: u32 = 1000; // + index into SW's window list

thread_local! {
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
    static MAIN: Cell<isize> = const { Cell::new(0) };
    static VISIBLE: Cell<bool> = const { Cell::new(false) }; // grid shown: the live region carries the selected card
}

struct Proxy {
    hwnd: isize,
}

impl ActionHandler for Proxy {
    fn do_action(&mut self, request: ActionRequest) {
        if matches!(request.action, Action::Click | Action::Focus) {
            unsafe {
                PostMessageW(self.hwnd as _, WM_A11Y, request.target_node.0 as usize, 0);
            }
        }
    }
}

struct Activation;

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        Some(unsafe { tree() })
    }
}

/// Creates the adapter for the switcher window. Call it once, after the window exists.
pub(crate) fn init(hwnd: HWND) {
    MAIN.set(hwnd as isize);
    // The grid is never the foreground window (WS_EX_NOACTIVATE): report no host focus, so AccessKit raises no
    // window-named focus events; the live region does the announcing.
    let adapter = Adapter::new(WinHwnd(hwnd as _), false, Proxy { hwnd: hwnd as isize });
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

/// Sends the current tree to the screen reader. Nothing happens while none listens.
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

/// The grid is shown while Alt is down and closed when it is released. The live region is live only while shown, and is
/// cleared on close, so the next opening announces the card again even when the same window is still selected.
pub(crate) fn set_visible(visible: bool) {
    VISIBLE.set(visible);
}

/// A screen reader picked a card: select it here, never switch (Enter and Alt-release stay the only ways to commit).
pub(crate) unsafe fn on_action(hwnd: HWND, wp: usize) {
    let Some(index) = (wp as u32).checked_sub(ITEM).map(|i| i as usize) else { return };
    let changed = SW.with_borrow_mut(|(v, sel)| {
        if index < v.len() && *sel != index {
            *sel = index;
            true
        } else {
            false
        }
    });
    if changed {
        InvalidateRect(hwnd, null(), 0);
        update();
    }
}

fn bounds(r: RECT) -> accesskit::Rect {
    accesskit::Rect { x0: r.left as f64, y0: r.top as f64, x1: r.right as f64, y1: r.bottom as f64 }
}

fn switch_windows_name() -> String {
    t!(
        "Переключение окон",
        "Switch windows",
        ja: "ウィンドウの切り替え",
        pt: "Alternar janelas",
        zh: "切换窗口",
        es: "Cambiar ventanas",
        de: "Fenster wechseln",
        fr: "Changer de fenêtre",
        tr: "Pencereler arasında geçiş",
        tw: "切換視窗",
        ko: "창 전환"
    )
    .to_string()
}

fn open_windows_name() -> String {
    t!("Открытые окна", "Open windows", ja: "開いているウィンドウ", pt: "Janelas abertas", zh: "打开的窗口", es: "Ventanas abiertas", de: "Geöffnete Fenster", fr: "Fenêtres ouvertes", tr: "Açık pencereler", tw: "開啟的視窗", ko: "열린 창").to_string()
}

fn untitled_name() -> String {
    t!("Без названия", "Untitled", ja: "無題", pt: "Sem título", zh: "无标题", es: "Sin título", de: "Ohne Titel", fr: "Sans titre", tr: "Başlıksız", tw: "未命名", ko: "제목 없음").to_string()
}

fn of_name() -> &'static str {
    t!("из", "of", ja: "／", pt: "de", zh: "/", es: "de", de: "von", fr: "sur", tr: "/", tw: "／", ko: "/")
}

/// What the screen reader says for the selected card: its title and "2 of 4".
fn announcement(label: &str, index: usize, total: usize) -> String {
    let position = format!("{} {} {}", index + 1, of_name(), total);
    format!("{label}, {position}")
}

/// The tree of the grid as it is now: the open windows and, while shown, a live region with the selected card.
unsafe fn tree() -> TreeUpdate {
    let hwnd = MAIN.get() as HWND;
    let (mut cw, mut ch) = (0i32, 0i32);
    if !hwnd.is_null() {
        let mut rc: RECT = zeroed();
        GetClientRect(hwnd, &mut rc);
        (cw, ch) = (rc.right, rc.bottom);
    }
    let (wins, sel) = SW.with_borrow(|(v, i)| (v.clone(), *i));
    let cards = SW_CARDS.with_borrow(|(r, _)| r.clone());
    let sel = if wins.is_empty() { 0 } else { sel.min(wins.len() - 1) };
    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut kids: Vec<NodeId> = Vec::new();
    let mut selected_text: Option<String> = None;
    for (i, &w) in wins.iter().enumerate() {
        let exe = exe_of(w);
        let app = if exe.is_empty() { String::new() } else { crate::mac::app_name(&exe) };
        let title = win_title(w);
        let label = if title.trim().is_empty() {
            if app.trim().is_empty() { untitled_name() } else { app.clone() }
        } else {
            title
        };
        if i == sel {
            selected_text = Some(label.clone());
        }
        let mut it = Node::new(Role::ListItem);
        it.set_label(label);
        if !app.is_empty() {
            it.set_description(app);
        }
        if let Some(rc) = cards.get(i) {
            it.set_bounds(bounds(*rc));
        }
        it.set_selected(i == sel);
        it.set_position_in_set(i);
        it.set_level(0);
        it.add_action(Action::Click);
        it.add_action(Action::Focus);
        let id = NodeId((ITEM + i as u32) as u64);
        nodes.push((id, it));
        kids.push(id);
    }
    if !wins.is_empty() {
        let mut list = Node::new(Role::List);
        list.set_label(open_windows_name());
        list.set_bounds(bounds(RECT { left: 0, top: 0, right: cw, bottom: ch }));
        list.set_size_of_set(wins.len());
        list.set_children(kids.clone());
        let list_id = NodeId(LIST as u64);
        nodes.push((list_id, list));
        kids = vec![list_id];
    }
    // One live region: NVDA reads its text when it changes, without any window-named focus event.
    let text = if VISIBLE.get() {
        selected_text.map(|label| announcement(&label, sel, wins.len()))
    } else {
        None
    };
    let mut status = Node::new(Role::Status);
    if let Some(text) = &text {
        status.set_label(text.clone());
        status.set_value(text.clone());
        status.set_live(Live::Assertive);
    }
    status.set_bounds(bounds(RECT { left: 0, top: 0, right: cw, bottom: ch }));
    let status_id = NodeId(STATUS as u64);
    nodes.push((status_id, status));
    kids.push(status_id);
    let mut root = Node::new(Role::Window);
    root.set_label(switch_windows_name());
    root.set_bounds(accesskit::Rect { x0: 0.0, y0: 0.0, x1: cw as f64, y1: ch as f64 });
    root.set_children(kids);
    nodes.push((NodeId(0), root));
    let focus = if wins.is_empty() { NodeId(STATUS as u64) } else { NodeId((ITEM + sel as u32) as u64) };
    let mut info = TreeInfo::new(NodeId(0));
    info.toolkit_name = Some("WinRust".into());
    info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
    TreeUpdate { nodes, tree: Some(info), tree_id: TreeId::ROOT, focus }
}
