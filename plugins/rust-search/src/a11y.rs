//! rust-search launcher (Alt+Space / Win+S and Run): UI Automation for the hand-drawn search card.
//!
//! The card is one borderless layered window that paints everything itself and has no child controls, so a screen reader
//! sees an empty window. The tree below describes what is on screen — the search field, the result rows, the right-click
//! menu and the delete-forever panel — from the same state the painter reads; AccessKit publishes it to UI Automation.
//! Requests from a screen reader arrive on another thread and are posted back to the UI thread as `WM_A11Y`.
//!
//! Focus mirrors the card's own selection: the search field while typing, the selected result while arrowing through the
//! rows, the hot item of an open menu and the hot button of the panel. The keyboard handling stays the card's own
//! (Up/Down/Enter/Esc/Tab in the window procedure); this module only mirrors it for the screen reader.
#![allow(unsafe_op_in_unsafe_fn)]

use super::*;
use std::cell::{Cell, RefCell};

use accesskit::{Action, ActionData, ActionHandler, ActionRequest, ActivationHandler, Live, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use accesskit_windows::{Adapter, LPARAM, WPARAM};
use windows::Win32::Foundation::HWND as WinHwnd;

/// Posted by the action handler: low 32 bits of wParam = node, high 32 bits = ACT_*, lParam = Box<String> for SetValue.
pub(crate) const WM_A11Y: u32 = WM_APP + 47;
const ACT_CLICK: usize = 0;
const ACT_FOCUS: usize = 1;
const ACT_SETVALUE: usize = 2;

const INPUT: u32 = 1;
const LIST: u32 = 2;
const STATUS: u32 = 3;
const ROW: u32 = 1000;
const MENU: u32 = 1_000_000;
const PURGE_BTN: u32 = 2_000_000;
const STATIC: u64 = 3_000_000;

thread_local! {
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
    static MAIN: Cell<isize> = const { Cell::new(0) };
    // the keyboard focus inside the card: 0 or INPUT = the search field, ROW + index = a result row.
    // Menu and panel focus follow their own hot item, which the window procedure already moves.
    static FOCUS: Cell<u32> = const { Cell::new(0) };
}

/// Requests from a screen reader come on its own thread: only post to the window, never read the state here.
struct Proxy {
    hwnd: isize,
}

impl ActionHandler for Proxy {
    fn do_action(&mut self, request: ActionRequest) {
        let act = match request.action {
            Action::Click | Action::Expand | Action::Collapse => ACT_CLICK,
            Action::Focus => ACT_FOCUS,
            Action::SetValue => ACT_SETVALUE,
            _ => return,
        };
        let lp = if act == ACT_SETVALUE {
            let Some(ActionData::Value(v)) = request.data else { return };
            Box::into_raw(Box::new(v.into_string())) as isize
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

/// Creates the adapter. Call it after the window exists (it may still be hidden: the card is shown on its hotkey).
pub(crate) fn init(hwnd: HWND) {
    MAIN.set(hwnd as isize);
    let adapter = Adapter::new(WinHwnd(hwnd as _), true, Proxy { hwnd: hwnd as isize });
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

/// The screen reader's focus goes back to the search field (the card opened, the text changed, new results arrived).
pub(crate) fn focus_input() {
    FOCUS.set(INPUT);
}

/// The keyboard moved onto result row `i`.
pub(crate) fn focus_row(i: usize) {
    FOCUS.set(ROW + i as u32);
}

fn bounds(r: RECT) -> accesskit::Rect {
    accesskit::Rect { x0: r.left as f64, y0: r.top as f64, x1: r.right as f64, y1: r.bottom as f64 }
}

/// Nodes of the card; static lines of text get ids of their own above the control ids.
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
        let id = NodeId(STATUS as u64);
        let mut n = Node::new(Role::Status);
        n.set_label(text);
        n.set_bounds(bounds(r));
        n.set_live(if assertive { Live::Assertive } else { Live::Polite });
        self.nodes.push((id, n));
        kids.push(id);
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

/// The menu entry label, including the pinned/unpinned variants (the same text the painter draws).
fn menu_label(item: usize, pinned_start: bool, pinned_search: bool) -> String {
    let label = menu_labels()[item];
    if item == 4 && pinned_start {
        winrust_common::t!("Убрать из Пуска", "Remove from Start", ja: "スタートから削除", pt: "Remover do Iniciar", zh: "从开始菜单移除", es: "Quitar de Inicio", de: "Aus Start entfernen", fr: "Retirer de Démarrer", tr: "Başlat'tan kaldır", tw: "從開始功能表移除").to_string()
    } else if item == 5 && pinned_search {
        winrust_common::t!("Открепить в поиске", "Unpin from search", ja: "検索のピン留めを外す", pt: "Desafixar da busca", zh: "取消搜索置顶", es: "Dejar de fijar en la búsqueda", de: "In der Suche lösen", fr: "Désépingler de la recherche", tr: "Aramadaki sabitlemeyi kaldır", tw: "取消搜尋置頂", ko: "검색 고정 해제").to_string()
    } else {
        label.to_string()
    }
}

/// The footer's key hint in words (the painted line uses arrow glyphs, which a screen reader reads awkwardly).
fn hint_text(run: bool, renaming: bool) -> String {
    if run {
        winrust_common::t!("Стрелки — выбрать, Enter — выполнить, Tab — дополнить, Esc — закрыть", "Up/Down select, Enter runs, Tab completes, Esc closes", ja: "上下キーで選択、Enter で実行、Tab で補完、Esc で閉じる", pt: "Setas selecionam, Enter executa, Tab completa, Esc fecha", zh: "上下键选择，Enter 运行，Tab 补全，Esc 关闭", es: "Arriba/abajo selecciona, Enter ejecuta, Tab completa, Esc cierra", de: "Pfeiltasten wählen, Eingabe führt aus, Tab vervollständigt, Esc schließt", fr: "Flèches pour sélectionner, Entrée pour exécuter, Tab pour compléter, Échap pour fermer", tr: "Yukarı/aşağı seçer, Enter çalıştırır, Tab tamamlar, Esc kapatır", tw: "上下鍵選擇，Enter 執行，Tab 補全，Esc 關閉", ko: "위/아래 선택, Enter 실행, Tab 완성, Esc 닫기").to_string()
    } else if renaming {
        winrust_common::t!("Введите новое имя, Enter — переименовать, Esc — отмена", "Type the new name, Enter renames, Esc cancels", ja: "新しい名前を入力、Enter で名前の変更、Esc でキャンセル", pt: "Digite o novo nome, Enter renomeia, Esc cancela", zh: "输入新名称，Enter 重命名，Esc 取消", es: "Escribe el nombre nuevo, Enter cambia el nombre, Esc cancela", de: "Neuen Namen eingeben, Eingabe benennt um, Esc bricht ab", fr: "Saisissez le nouveau nom, Entrée renomme, Échap annule", tr: "Yeni adı yazın, Enter yeniden adlandırır, Esc iptal eder", tw: "輸入新名稱，Enter 重新命名，Esc 取消", ko: "새 이름 입력, Enter 이름 바꾸기, Esc 취소").to_string()
    } else {
        winrust_common::t!("Стрелки — выбрать, Enter — открыть, Ctrl+Enter — папка, Esc — закрыть", "Up/Down select, Enter opens, Ctrl+Enter shows the folder, Esc closes", ja: "上下キーで選択、Enter で開く、Ctrl+Enter でフォルダー、Esc で閉じる", pt: "Setas selecionam, Enter abre, Ctrl+Enter mostra a pasta, Esc fecha", zh: "上下键选择，Enter 打开，Ctrl+Enter 打开文件夹，Esc 关闭", es: "Arriba/abajo selecciona, Enter abre, Ctrl+Enter muestra la carpeta, Esc cierra", de: "Pfeiltasten wählen, Eingabe öffnet, Strg+Eingabe zeigt den Ordner, Esc schließt", fr: "Flèches pour sélectionner, Entrée pour ouvrir, Ctrl+Entrée pour le dossier, Échap pour fermer", tr: "Yukarı/aşağı seçer, Enter açar, Ctrl+Enter klasörü gösterir, Esc kapatır", tw: "上下鍵選擇，Enter 開啟，Ctrl+Enter 顯示資料夾，Esc 關閉", ko: "위/아래 선택, Enter 열기, Ctrl+Enter 폴더 열기, Esc 닫기").to_string()
    }
}

/// The tree of the card as it is now. Called when a screen reader connects and after every settled paint.
unsafe fn tree() -> TreeUpdate {
    let hwnd = MAIN.get() as HWND;
    let (mut cw, mut ch) = (0i32, 0i32);
    if !hwnd.is_null() {
        let mut rc: RECT = zeroed();
        GetClientRect(hwnd, &mut rc);
        cw = rc.right;
        ch = rc.bottom;
    }

    let mut b = Builder::new();
    let mut root_kids: Vec<NodeId> = Vec::new();
    let mut root_label = String::new();
    let mut focus_id = INPUT;

    st(|s| {
        let p = |v: i32| (v as f32 * s.scale).round() as i32;
        let w = cw;
        root_label = if s.run {
            winrust_common::t!("Выполнить", "Run", ja: "ファイル名を指定して実行", pt: "Executar", zh: "运行", es: "Ejecutar", de: "Ausführen", fr: "Exécuter", tr: "Çalıştır", tw: "執行", ko: "실행").to_string()
        } else {
            winrust_common::t!("Поиск", "Search", ja: "検索", pt: "Pesquisar", zh: "搜索", es: "Buscar", de: "Suchen", fr: "Rechercher", tr: "Ara", tw: "搜尋", ko: "검색").to_string()
        };

        // the search field: the card's only input
        let mid = p(INPUT_H) / 2;
        let input_rect = RECT { left: p(58), top: mid - p(18), right: w - p(24), bottom: mid + p(18) };
        let mut input = Node::new(Role::TextInput);
        input.set_label(if s.rename.is_some() {
            winrust_common::t!("Новое имя", "New name", ja: "新しい名前", pt: "Novo nome", zh: "新名称", es: "Nombre nuevo", de: "Neuer Name", fr: "Nouveau nom", tr: "Yeni ad", tw: "新名稱", ko: "새 이름").to_string()
        } else {
            root_label.clone()
        });
        input.set_value(String::from_utf16_lossy(&s.text));
        input.set_bounds(bounds(input_rect));
        input.add_action(Action::Focus);
        input.add_action(Action::Click);
        input.add_action(Action::SetValue);
        b.add(NodeId(INPUT as u64), input);
        root_kids.push(NodeId(INPUT as u64));

        // the delete-forever panel replaces the results while it is up
        if let Some(pv) = purge_view(s) {
            let top = p(INPUT_H + PAD);
            let left = p(58);
            let bottom = top + p(PANEL_H);
            let mut kids = Vec::new();
            b.text(Role::Heading, &pv.title.0, RECT { left, top: top + p(12), right: w - p(22), bottom: top + p(40) }, &mut kids);
            b.text(Role::Label, &pv.path, RECT { left, top: top + p(40), right: w - p(22), bottom: top + p(60) }, &mut kids);
            let mut y = top + p(74);
            let mut spoken = vec![pv.title.0.clone(), pv.path.clone()];
            for (line, _, small) in &pv.lines {
                let hgt = p(if *small { 18 } else { 22 });
                b.text(Role::Label, line, RECT { left: left + if *small { p(12) } else { 0 }, top: y, right: w - p(22), bottom: y + hgt }, &mut kids);
                spoken.push(line.clone());
                y += hgt;
            }
            if !pv.note.is_empty() {
                b.text(Role::Label, &pv.note, RECT { left: p(22), top: bottom - p(86), right: w - p(22), bottom: bottom - p(28) }, &mut kids);
                spoken.push(pv.note.clone());
            }
            let mut hot_btn = None;
            for (i, (rect, label, _danger, hot)) in pv.buttons.iter().enumerate() {
                let mut btn = Node::new(Role::Button);
                btn.set_label(*label);
                btn.set_bounds(bounds(RECT { left: rect.0, top: rect.1, right: rect.2, bottom: rect.3 }));
                btn.add_action(Action::Click);
                btn.add_action(Action::Focus);
                let id = PURGE_BTN + i as u32;
                b.add(NodeId(id as u64), btn);
                kids.push(NodeId(id as u64));
                if *hot {
                    hot_btn = Some(id);
                }
            }
            // the whole panel is a live region: the prompt (or the result) is read when it appears
            b.live(&spoken.join(" "), RECT { left: p(PAD), top, right: w - p(PAD), bottom: bottom - p(20) }, true, &mut kids);
            root_kids.extend(kids);
            focus_id = hot_btn.unwrap_or(0);
            root_label = pv.title.0.clone();
            return;
        }

        let rows_top = p(INPUT_H + PAD);
        let row_h = ROW_H as f32 * s.scale;
        let nrows = s.results.len().saturating_sub(s.top).min(MAX_ROWS);
        let total = s.results.len();
        let foot_y = rows_top + (nrows as f32 * row_h) as i32;

        // the right-click menu: its own list while it is open
        if let Some(m) = &s.menu {
            let (l, t, r, bot) = menu_rect(s, m);
            let pinned_start = !s.run && start_pinned(&m.path);
            let pinned_search = !s.run && winrust_common::search::is_pinned(&s.pins, &m.path);
            let mut kids = Vec::new();
            for (i, &item) in m.items.iter().enumerate().take(m.len) {
                let y0 = t + p(MENU_PAD) + i as i32 * p(MENU_ITEM_H);
                let mut it = Node::new(Role::MenuItem);
                it.set_label(menu_label(item, pinned_start, pinned_search));
                it.set_bounds(bounds(RECT { left: l + p(MENU_PAD), top: y0, right: r - p(MENU_PAD), bottom: y0 + p(MENU_ITEM_H) }));
                it.add_action(Action::Click);
                it.add_action(Action::Focus);
                let id = MENU + i as u32;
                b.add(NodeId(id as u64), it);
                kids.push(NodeId(id as u64));
            }
            let mut menu = Node::new(Role::Menu);
            menu.set_label(winrust_common::t!("Меню", "Menu", ja: "メニュー", pt: "Menu", zh: "菜单", es: "Menú", de: "Menü", fr: "Menu", tr: "Menü", tw: "選單", ko: "메뉴"));
            menu.set_bounds(bounds(RECT { left: l, top: t, right: r, bottom: bot }));
            menu.set_size_of_set(m.len);
            menu.set_children(kids);
            b.add(NodeId(LIST as u64), menu);
            root_kids.push(NodeId(LIST as u64));
            focus_id = MENU + m.hot.min(m.len.saturating_sub(1)) as u32;
            let hint = hint_text(s.run, false);
            b.text(Role::Label, &hint, RECT { left: p(PAD + 16), top: foot_y + p(4), right: w - p(PAD + 14), bottom: foot_y + p(FOOT_H) }, &mut root_kids);
            return;
        }

        // result rows: the visible window of the list, with their place in the whole set
        if nrows > 0 {
            let mut kids = Vec::new();
            for k in 0..nrows {
                let i = s.top + k;
                let path = &s.results[i];
                let (name, mut sub) = if s.run { run_labels(path, s.run_src.get(i).copied()) } else { labels(path) };
                if !s.run && winrust_common::search::is_pinned(&s.pins, path) {
                    sub = format!("{}  \u{00B7}  {sub}", winrust_common::t!("Закреплено", "Pinned", ja: "ピン留め済み", pt: "Fixado", zh: "已置顶", es: "Fijado", de: "Angeheftet", fr: "Épinglé", tr: "Sabitlendi", tw: "已置頂", ko: "고정됨"));
                }
                let y0 = rows_top + (k as f32 * row_h) as i32;
                let mut it = Node::new(Role::ListItem);
                it.set_label(name);
                it.set_description(sub);
                it.set_bounds(bounds(RECT { left: p(PAD), top: y0, right: w - p(PAD), bottom: y0 + row_h as i32 }));
                it.set_selected(i == s.sel);
                it.set_position_in_set(i);
                it.set_level(0);
                it.add_action(Action::Click);
                it.add_action(Action::Focus);
                let id = ROW + i as u32;
                b.add(NodeId(id as u64), it);
                kids.push(NodeId(id as u64));
            }
            let mut list = Node::new(Role::List);
            list.set_label(winrust_common::t!("Результаты", "Results", ja: "検索結果", pt: "Resultados", zh: "结果", es: "Resultados", de: "Ergebnisse", fr: "Résultats", tr: "Sonuçlar", tw: "結果", ko: "결과"));
            list.set_bounds(bounds(RECT { left: p(PAD), top: rows_top, right: w - p(PAD), bottom: foot_y }));
            list.set_size_of_set(total);
            list.set_children(kids);
            b.add(NodeId(LIST as u64), list);
            root_kids.push(NodeId(LIST as u64));
        }

        // the count (and "no results") as a polite live region: NVDA says it when the list changes
        let status = if total == 0 {
            if s.text.is_empty() {
                None
            } else {
                Some(winrust_common::t!("Нет результатов", "No results", ja: "結果なし", pt: "Nada encontrado", zh: "无结果", es: "Sin resultados", de: "Keine Ergebnisse", fr: "Aucun résultat", tr: "Sonuç yok", tw: "無結果", ko: "검색 결과가 없습니다").to_string())
            }
        } else if s.recent {
            Some(items_text(total))
        } else {
            Some(results_text(total))
        };
        if let Some(status) = status {
            let foot = RECT { left: p(PAD), top: foot_y, right: w - p(PAD), bottom: foot_y + p(FOOT_H) };
            b.live(&status, foot, false, &mut root_kids);
        }

        let hint = hint_text(s.run, s.rename.is_some());
        b.text(Role::Label, &hint, RECT { left: p(PAD + 16), top: foot_y + p(4), right: w - p(PAD + 14), bottom: foot_y + p(FOOT_H) }, &mut root_kids);

        // focus: the row the keyboard is on (it is always inside the visible window), otherwise the search field
        let wanted = FOCUS.get();
        focus_id = match wanted.checked_sub(ROW).map(|v| v as usize) {
            Some(i) if i >= s.top && i < s.top + nrows => wanted,
            _ => INPUT,
        };
    });

    if root_label.is_empty() {
        root_label = winrust_common::t!("Поиск", "Search").to_string();
    }
    let focus = NodeId(focus_id as u64);
    b.finish(&root_label, focus, cw, ch, root_kids)
}

/// Messages posted by the action handler (`WM_A11Y`), on the UI thread.
pub(crate) unsafe fn on_a11y(hwnd: HWND, wp: usize, lp: isize) -> LRESULT {
    let id = (wp & 0xffff_ffff) as u32;
    let act = wp >> 32;
    match id {
        INPUT => {
            if act == ACT_SETVALUE && lp != 0 {
                let value = *Box::from_raw(lp as *mut String);
                st(|s| {
                    s.text = value.encode_utf16().take(200).collect();
                    s.all = false;
                    s.pending_input = None;
                });
                text_changed(hwnd);
            }
            focus_input();
            SetFocus(hwnd);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        _ if (ROW..MENU).contains(&id) => {
            // a row's Click is UIA's selection (SelectionItemPattern.Select), never a launch: opening stays on the
            // keyboard's Enter, so a screen reader cannot start a file by accident
            let i = (id - ROW) as usize;
            let ok = st(|s| {
                if s.results.get(i).is_some() && s.rename.is_none() {
                    s.sel = i;
                    if i >= s.top + MAX_ROWS {
                        s.top = i + 1 - MAX_ROWS;
                    }
                    if i < s.top {
                        s.top = i;
                    }
                    true
                } else {
                    false
                }
            });
            if ok {
                focus_row(i);
                SetFocus(hwnd);
                start_anim(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (MENU..PURGE_BTN).contains(&id) => {
            let i = (id - MENU) as usize;
            if act == ACT_CLICK {
                run_menu(hwnd, i);
            } else {
                st(|s| {
                    if let Some(m) = s.menu.as_mut() {
                        if i < m.len {
                            m.hot = i;
                        }
                    }
                });
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ if (PURGE_BTN..PURGE_BTN + 100).contains(&id) => {
            let i = (id - PURGE_BTN) as usize;
            if act == ACT_CLICK {
                purge_press(hwnd, i);
            } else {
                st(|s| {
                    if let Some(Purge::Confirm { hot, .. } | Purge::Done { hot, .. }) = s.purge.as_mut() {
                        *hot = i;
                    }
                });
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        _ => {
            // the root or the hint: put the keyboard focus back on the card
            SetFocus(hwnd);
            InvalidateRect(hwnd, null(), 0);
            0
        }
    }
}
