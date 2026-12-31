//! topbar: UI Automation for the Win+V clipboard history panel (the `WinRustClipboard` window).
//!
//! The panel is hand-painted, so a screen reader saw an empty window: the copied texts and images could not be read or
//! picked with NVDA. This publishes the entries as a List of ListItems (label = text preview or image size, description =
//! pinned), the Clear all / Close buttons, and mirrors the panel's selection and focus for UIA.
#![allow(unsafe_op_in_unsafe_fn)]

use super::*;
use std::cell::RefCell;

use accesskit::{Action, ActionHandler, ActionRequest, ActivationHandler, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use accesskit_windows::{Adapter, LPARAM, WPARAM};
use windows::Win32::Foundation::HWND as WinHwnd;

/// Posted by the action handler: wParam = node id. `WM_APP + 66`: 60 = fly a11y, 61..63 = bar keyboard walk, 64 = clipboard
/// read (hist::READ), 65 = Alt+Tab grid a11y. Never reuse one of those in this process.
pub(crate) const WM_A11Y: u32 = WM_APP + 66;
const LIST: u32 = 1;
const CLEAR: u32 = 2;
const CLOSE: u32 = 3;
const EMPTY: u32 = 4;
const ITEM: u32 = 1000; // + index into the history

thread_local! {
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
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

/// Creates the adapter for a newly opened panel. Call it after the window exists, before it is shown.
pub(crate) unsafe fn init(hw: HWND) {
    let adapter = Adapter::new(WinHwnd(hw as _), false, Proxy { hwnd: hw as isize });
    ADAPTER.with(|a| *a.borrow_mut() = Some(adapter));
}

/// The panel was destroyed: its adapter goes with it.
pub(crate) unsafe fn detach() {
    ADAPTER.with(|a| *a.borrow_mut() = None);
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

/// Sends the current tree and the focus move to the screen reader.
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

/// A screen reader pressed a node: select a card (never paste it), clear or close.
pub(crate) unsafe fn on_action(hw: HWND, wp: usize) {
    match wp as u32 {
        CLEAR => {
            if PANEL.with_borrow(|p| p.is_some()) {
                HIST.with_borrow_mut(clear);
                resize_and_repaint(hw);
            }
        }
        CLOSE => close_panel(),
        id if id >= ITEM => {
            let idx = (id - ITEM) as usize;
            let len = HIST.with_borrow(Vec::len);
            if idx < len {
                let changed = PANEL.with_borrow_mut(|p| {
                    let Some(st) = p.as_mut() else { return false };
                    let same = st.sel == idx;
                    st.sel = idx;
                    !same
                });
                if changed {
                    ensure_visible(idx);
                    InvalidateRect(hw, null(), 0);
                    update();
                }
            }
        }
        _ => {}
    }
}

fn bounds(r: RECT) -> accesskit::Rect {
    accesskit::Rect { x0: r.left as f64, y0: r.top as f64, x1: r.right as f64, y1: r.bottom as f64 }
}

fn history_name() -> String {
    winrust_common::t!(
        "История буфера обмена",
        "Clipboard history",
        ja: "クリップボードの履歴",
        pt: "Histórico da área de transferência",
        zh: "剪贴板历史记录",
        es: "Historial del portapapeles",
        de: "Zwischenablageverlauf",
        fr: "Historique du presse-papiers",
        tr: "Pano geçmişi",
        tw: "剪貼簿歷程記錄",
        ko: "클립보드 기록"
    )
    .to_string()
}

fn items_name() -> String {
    winrust_common::t!("Элементы", "Items", ja: "項目", pt: "Itens", zh: "项目", es: "Elementos", de: "Elemente", fr: "Éléments", tr: "Öğeler", tw: "項目", ko: "항목").to_string()
}

fn pinned_name() -> String {
    winrust_common::t!("Закреплено", "Pinned", ja: "固定済み", pt: "Fixado", zh: "已固定", es: "Anclado", de: "Angeheftet", fr: "Épinglé", tr: "Sabitlendi", tw: "已釘選", ko: "고정됨").to_string()
}

fn image_name(w: i32, h: i32) -> String {
    winrust_common::tf!("Изображение {} × {}", "Image {} × {}", ja: "画像 {} × {}", pt: "Imagem {} × {}", zh: "图片 {} × {}", es: "Imagen {} × {}", de: "Bild {} × {}", fr: "Image {} × {}", tr: "Görsel {} × {}", tw: "影像 {} × {}", ko: "이미지 {} × {}", w, h)
}

fn clear_name() -> String {
    winrust_common::t!("Очистить всё", "Clear all", ja: "すべてクリア", pt: "Limpar tudo", zh: "全部清除", es: "Borrar todo", de: "Alle löschen", fr: "Tout effacer", tr: "Tümünü temizle", tw: "全部清除", ko: "모두 지우기").to_string()
}

fn close_name() -> String {
    winrust_common::t!("Закрыть", "Close", ja: "閉じる", pt: "Fechar", zh: "关闭", es: "Cerrar", de: "Schließen", fr: "Fermer", tr: "Kapat", tw: "關閉", ko: "닫기").to_string()
}

fn empty_name() -> String {
    winrust_common::t!("Буфер обмена пуст", "Nothing copied yet", ja: "クリップボードは空です", pt: "Nada copiado ainda", zh: "尚无复制内容", es: "Nada copiado todavía", de: "Noch nichts kopiert", fr: "Rien de copié pour l'instant", tr: "Henüz kopyalanan bir şey yok", tw: "尚未複製任何內容", ko: "아직 복사한 항목이 없습니다").to_string()
}

/// A card's label: the first line of a text (short), or the size of an image.
fn entry_label(e: &Entry) -> String {
    match &e.content {
        Content::Text(s) => {
            let preview = preview_text(s);
            let first = preview.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
            let short: String = first.chars().take(80).collect();
            if short.is_empty() { "…".to_string() } else { short }
        }
        Content::Image { w, h, .. } => image_name(*w, *h),
    }
}

unsafe fn tree() -> TreeUpdate {
    let (cw, ch) = PANEL.with_borrow(|p| {
        let hw = p.as_ref().map_or(null_mut(), |s| s.hwnd);
        let mut rc: RECT = zeroed();
        if !hw.is_null() {
            GetClientRect(hw, &mut rc);
        }
        (rc.right, rc.bottom)
    });
    let entries = HIST.with_borrow(|v| v.clone());
    let (sel, scroll) = PANEL.with_borrow(|p| p.as_ref().map_or((0, 0), |s| (s.sel, s.scroll)));
    let sel = if entries.is_empty() { 0 } else { sel.min(entries.len() - 1) };
    let has_unpinned = entries.iter().any(|e| !e.pinned);
    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut kids: Vec<NodeId> = Vec::new();

    let mut close = Node::new(Role::Button);
    close.set_label(close_name());
    close.set_bounds(bounds(close_btn_rect()));
    close.add_action(Action::Click);
    close.add_action(Action::Focus);
    nodes.push((NodeId(CLOSE as u64), close));
    kids.push(NodeId(CLOSE as u64));

    if has_unpinned {
        let mut clear_btn = Node::new(Role::Button);
        clear_btn.set_label(clear_name());
        clear_btn.set_bounds(bounds(clear_btn_rect()));
        clear_btn.add_action(Action::Click);
        clear_btn.add_action(Action::Focus);
        nodes.push((NodeId(CLEAR as u64), clear_btn));
        kids.push(NodeId(CLEAR as u64));
    }

    if entries.is_empty() {
        let mut empty = Node::new(Role::Label);
        let text = empty_name();
        empty.set_label(text.clone());
        empty.set_value(text);
        empty.set_bounds(bounds(RECT { left: 0, top: crate::sc(HEAD_H), right: cw, bottom: ch }));
        nodes.push((NodeId(EMPTY as u64), empty));
        kids.push(NodeId(EMPTY as u64));
    } else {
        let mut row_ids: Vec<NodeId> = Vec::new();
        let spans = card_spans(&entries);
        for (i, e) in entries.iter().enumerate() {
            let mut it = Node::new(Role::ListItem);
            it.set_label(entry_label(e));
            let mut desc = String::new();
            if e.pinned {
                desc.push_str(&pinned_name());
            }
            if let Content::Text(s) = &e.content {
                let preview = preview_text(s);
                let extra: String = preview.chars().skip(80).collect();
                if !extra.trim().is_empty() {
                    if !desc.is_empty() { desc.push_str(", "); }
                    desc.push_str(extra.trim());
                }
            }
            if !desc.is_empty() {
                it.set_description(desc);
            }
            if let Some(&(top, bottom)) = spans.get(i) {
                let (card, _, _) = card_rects(top, bottom, scroll);
                it.set_bounds(bounds(card));
            }
            it.set_selected(i == sel);
            it.set_position_in_set(i);
            it.set_level(0);
            it.add_action(Action::Click);
            it.add_action(Action::Focus);
            let id = NodeId((ITEM + i as u32) as u64);
            nodes.push((id, it));
            row_ids.push(id);
        }
        let mut list = Node::new(Role::List);
        list.set_label(items_name());
        list.set_bounds(bounds(RECT { left: 0, top: crate::sc(HEAD_H), right: cw, bottom: ch }));
        list.set_size_of_set(entries.len());
        list.set_children(row_ids);
        nodes.push((NodeId(LIST as u64), list));
        kids.push(NodeId(LIST as u64));
    }

    let mut root = Node::new(Role::Window);
    root.set_label(history_name());
    root.set_bounds(accesskit::Rect { x0: 0.0, y0: 0.0, x1: cw as f64, y1: ch as f64 });
    root.set_children(kids);
    nodes.push((NodeId(0), root));
    let focus = if entries.is_empty() {
        NodeId(CLOSE as u64)
    } else {
        NodeId((ITEM + sel as u32) as u64)
    };
    let mut info = TreeInfo::new(NodeId(0));
    info.toolkit_name = Some("WinRust".into());
    info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
    TreeUpdate { nodes, tree: Some(info), tree_id: TreeId::ROOT, focus }
}
