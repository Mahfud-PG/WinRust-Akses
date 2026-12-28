//! Keyboard focus on the bar (Tab from the desktop): Start, Search, Task view, the app buttons, the notification area,
//! the system pill and the clock are walked like Windows' taskbar, and back to the desktop. UI Automation (AccessKit)
//! describes the bar so a screen reader names every step.
//!
//! The desktop (rust-explorer) hands focus over with `WM_KB_FROM_DESKTOP`; the bar takes the real keyboard focus (its
//! window style is switched to activatable for the time it is walked) and gives it back with `WM_KB_TO_DESKTOP`.
#![allow(unsafe_op_in_unsafe_fn)]

use super::*;
use std::cell::RefCell;

use accesskit::{Action, ActionHandler, ActionRequest, ActivationHandler, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering};
use accesskit_windows::{Adapter, LPARAM as AKLP, WPARAM as AKWP};
use windows::Win32::Foundation::HWND as WinHwnd;

/// rust-explorer -> bar: wParam 1 = enter/next, -1 = previous (Shift+Tab).
/// WM_APP + 61..63; id 61 used to collide with `hist::READ` (clipboard reader -> bar), which made every copy jump focus to
/// Start — keep these ids out of every other bar message (see the test below).
pub(crate) const WM_KB_FROM_DESKTOP: u32 = WM_APP + 61;
/// bar -> rust-explorer: focus goes back to the desktop.
pub(crate) const WM_KB_TO_DESKTOP: u32 = WM_APP + 62;
pub(crate) const WM_KB_ACT: u32 = WM_APP + 63; // a UIA Invoke from the adapter: wParam = node index

thread_local! {
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
}
static MAIN: AtomicIsize = AtomicIsize::new(0);
static FOCUS: AtomicI32 = AtomicI32::new(i32::MIN); // i32::MIN = no keyboard focus on the bar
static PREV_FG: AtomicIsize = AtomicIsize::new(0); // the window Win+B was pressed in (0 = the desktop walk)

struct Proxy {
    hwnd: isize,
}

impl ActionHandler for Proxy {
    fn do_action(&mut self, request: ActionRequest) {
        if matches!(request.action, Action::Click | Action::Focus) {
            unsafe { PostMessageW(self.hwnd as _, WM_KB_ACT, request.target_node.0 as usize, 0) };
        }
    }
}

struct Activation;

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        Some(unsafe { tree() })
    }
}

/// The focusable controls of the bar in walking order: hit id and accessible name.
pub(crate) fn items() -> Vec<(i32, String)> {
    let mut v: Vec<(i32, String)> = Vec::new();
    v.push((0, t!("Пуск", "Start", ja: "スタート", pt: "Iniciar", zh: "开始", es: "Inicio", de: "Start", fr: "Démarrer", tr: "Başlat", tw: "開始").to_string()));
    if opt(Opt::NoGear) == 0 {
        v.push((GEAR, t!("Параметры WinRust", "WinRust settings", ja: "WinRust の設定", pt: "Configurações do WinRust", zh: "WinRust 设置", es: "Configuración de WinRust", de: "WinRust-Einstellungen", fr: "Paramètres WinRust", tr: "WinRust ayarları", tw: "WinRust 設定").to_string()));
    }
    if opt(Opt::NoSearch) == 0 {
        v.push((SEARCH, t!("Поиск", "Search", ja: "検索", pt: "Pesquisar", zh: "搜索", es: "Buscar", de: "Suchen", fr: "Rechercher", tr: "Ara", tw: "搜尋").to_string()));
    }
    if opt(Opt::NoTaskView) == 0 {
        v.push((TASKVIEW, t!("Представление задач", "Task view", ja: "タスク ビュー", pt: "Exibição de Tarefas", zh: "任务视图", es: "Vista de tareas", de: "Taskansicht", fr: "Vue Tâches", tr: "Görev görünümü", tw: "工作檢視").to_string()));
    }
    BTNS.with_borrow(|btns| {
        for (i, b) in btns.iter().enumerate().skip(1) {
            if b.wins.is_empty() && b.pin.is_none() {
                continue;
            }
            let name = if b.title.trim().is_empty() { t!("Приложение", "App", ja: "アプリ", pt: "Aplicativo", zh: "应用", es: "Aplicación", de: "App", fr: "Application", tr: "Uygulama", tw: "應用程式").to_string() } else { b.title.clone() };
            v.push((i as i32, name));
        }
    });
    let order = tray::bar_idx();
    TAPPS.with_borrow(|t| {
        for (slot, &ix) in order.iter().enumerate() {
            if let Some(ti) = t.get(ix) {
                let name = if ti.tip.trim().is_empty() { ti.key.clone() } else { ti.tip.clone() };
                v.push((TAPP + 1 + slot as i32, name));
            }
        }
    });
    v.push((WIFI_I, t!("Сеть, звук и батарея", "Network, sound and battery", ja: "ネットワーク、サウンド、バッテリー", pt: "Rede, som e bateria", zh: "网络、声音和电池", es: "Red, sonido y batería", de: "Netzwerk, Ton und Akku", fr: "Réseau, son et batterie", tr: "Ağ, ses ve pil", tw: "網路、音效與電池").to_string()));
    let (time, _date) = unsafe { clock::clock_texts() };
    v.push((CLOCK, time));
    v
}

/// Creates the adapter for the bar window. Call after the window exists.
pub(crate) fn init(hwnd: HWND) {
    MAIN.store(hwnd as isize, Ordering::Relaxed);
    let adapter = Adapter::new(WinHwnd(hwnd as _), true, Proxy { hwnd: hwnd as isize });
    ADAPTER.with(|a| *a.borrow_mut() = Some(adapter));
}

pub(crate) fn get_object(wp: usize, lp: isize) -> Option<isize> {
    let mut act = Activation;
    ADAPTER.with(|a| {
        let mut a = a.try_borrow_mut().ok()?;
        let adapter = a.as_mut()?;
        adapter.handle_wm_getobject(AKWP(wp), AKLP(lp), &mut act).map(|r| {
            let v: accesskit_windows::LRESULT = r.into();
            v.0
        })
    })
}

pub(crate) fn focused() -> Option<i32> {
    match FOCUS.load(Ordering::Relaxed) {
        i32::MIN => None,
        v => Some(v),
    }
}

unsafe fn tree() -> TreeUpdate {
    let hwnd = MAIN.load(Ordering::Relaxed) as HWND;
    let (mut cw, mut ch) = (0i32, 0i32);
    if !hwnd.is_null() {
        let mut rc: RECT = zeroed();
        GetClientRect(hwnd, &mut rc);
        (cw, ch) = (rc.right, rc.bottom);
    }
    let list = items();
    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut kids: Vec<NodeId> = Vec::new();
    for (i, (id, name)) in list.iter().enumerate() {
        let nid = NodeId(1000 + i as u64);
        let mut n = Node::new(Role::Button);
        n.set_label(name.clone());
        n.set_description(t!("Панель задач WinRust", "WinRust bar", ja: "WinRust バー", pt: "Barra do WinRust", zh: "WinRust 任务栏", es: "Barra de WinRust", de: "WinRust-Leiste", fr: "Barre WinRust", tr: "WinRust çubuğu", tw: "WinRust 工作列"));
        n.add_action(Action::Click);
        n.add_action(Action::Focus);
        let _ = id;
        nodes.push((nid, n));
        kids.push(nid);
    }
    let mut root = Node::new(Role::Window);
    root.set_label(t!("Панель задач", "Taskbar", ja: "タスクバー", pt: "Barra de tarefas", zh: "任务栏", es: "Barra de tareas", de: "Taskleiste", fr: "Barre des tâches", tr: "Görev çubuğu", tw: "工作列"));
    root.set_bounds(accesskit::Rect { x0: 0.0, y0: 0.0, x1: cw as f64, y1: ch as f64 });
    root.set_children(kids);
    nodes.push((NodeId(0), root));
    let focus = focused().and_then(|id| list.iter().position(|x| x.0 == id)).map_or(NodeId(0), |i| NodeId(1000 + i as u64));
    let mut info = TreeInfo::new(NodeId(0));
    info.toolkit_name = Some("WinRust".into());
    info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
    TreeUpdate { nodes, tree: Some(info), tree_id: TreeId::ROOT, focus }
}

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

unsafe fn set_focus(hwnd: HWND, id: Option<i32>) {
    FOCUS.store(id.unwrap_or(i32::MIN), Ordering::Relaxed);
    HOT.set(id.unwrap_or(NONE));
    update();
    InvalidateRect(hwnd, std::ptr::null(), 0);
}

/// Switches the bar's window style so it can take the real keyboard focus (WS_EX_NOACTIVATE would refuse it).
unsafe fn activatable(hwnd: HWND, on: bool) {
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    let flag = WS_EX_NOACTIVATE as isize;
    let next = if on { ex & !flag } else { ex | flag };
    if next != ex {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
    }
}

/// rust-explorer asked the bar to take keyboard focus (Tab from the desktop): start at the first control (or the last
/// one going backwards).
pub(crate) unsafe fn from_desktop(hwnd: HWND, dir: i32) {
    let list = items();
    if list.is_empty() {
        return;
    }
    let i = match dir {
        // Win+B: the notification area, as in Windows (the first tray icon, else the network/sound/battery pill)
        2 => {
            let fg = GetForegroundWindow();
            PREV_FG.store(if !fg.is_null() && fg != hwnd { fg as isize } else { 0 }, Ordering::Relaxed);
            list.iter().position(|x| (TAPP + 1..TAPP + 100).contains(&x.0)).or_else(|| list.iter().position(|x| x.0 == WIFI_I)).unwrap_or(0)
        }
        d if d < 0 => {
            PREV_FG.store(0, Ordering::Relaxed);
            list.len() - 1
        }
        _ => {
            PREV_FG.store(0, Ordering::Relaxed);
            0
        }
    };
    activatable(hwnd, true);
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
    set_focus(hwnd, Some(list[i].0));
}

/// Tab / Shift+Tab / arrows / Enter / Space / Esc while the bar holds the keyboard focus. Returns true when consumed.
pub(crate) unsafe fn on_key(hwnd: HWND, vk: u16, shift: bool) -> bool {
    let Some(cur) = focused() else { return false };
    let list = items();
    if list.is_empty() {
        return false;
    }
    let idx = list.iter().position(|x| x.0 == cur).unwrap_or(0);
    match vk {
        0x09 if shift => { // Shift+Tab: backwards
            match step(list.len(), idx, false) {
                Some(i) => set_focus(hwnd, Some(list[i].0)),
                None => leave(hwnd),
            }
            true
        }
        0x09 | 0x27 | 0x28 => { // Tab / Right / Down
            match step(list.len(), idx, true) {
                Some(i) => set_focus(hwnd, Some(list[i].0)),
                None => leave(hwnd),
            }
            true
        }
        0x25 | 0x26 => { // Left / Up
            match step(list.len(), idx, false) {
                Some(i) => set_focus(hwnd, Some(list[i].0)),
                None => leave(hwnd),
            }
            true
        }
        0x0D | 0x20 => { // Enter / Space
            click(cur, true, false);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            true
        }
        0x1B => { // Esc
            leave(hwnd);
            true
        }
        _ => false,
    }
}

/// Focus went somewhere else (the user clicked another window): stop the walk without pulling focus back.
pub(crate) unsafe fn drop_focus(hwnd: HWND) {
    activatable(hwnd, false);
    set_focus(hwnd, None);
}

/// Hands the keyboard focus back to the desktop window and stops the walk.
pub(crate) unsafe fn leave(hwnd: HWND) {
    activatable(hwnd, false);
    set_focus(hwnd, None);
    // Win+B from an app: Esc goes back to that window instead of the desktop
    let prev = PREV_FG.swap(0, Ordering::Relaxed);
    if prev != 0 {
        let p = prev as HWND;
        if IsWindow(p) != 0 && IsWindowVisible(p) != 0 {
            let mut pid = 0u32;
            GetWindowThreadProcessId(p, &mut pid);
            AllowSetForegroundWindow(pid);
            SetForegroundWindow(p);
            return;
        }
    }
    let desktop = FindWindowW(wide("Progman").as_ptr(), wide("rs-desktop").as_ptr());
    if !desktop.is_null() {
        let mut pid = 0u32;
        GetWindowThreadProcessId(desktop, &mut pid);
        AllowSetForegroundWindow(pid);
        PostMessageW(desktop, WM_KB_TO_DESKTOP, 0, 0);
    }
}

/// A UIA Invoke on the bar's tree: node 1000 + index activates that control.
pub(crate) unsafe fn on_a11y_click(hwnd: HWND, node: usize) {
    let idx = node.wrapping_sub(1000);
    let list = items();
    if let Some((id, _)) = list.get(idx) {
        click(*id, true, false);
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}


/// Next index while walking `len` controls: `None` = walked off the end (focus goes back to the desktop).
fn step(len: usize, idx: usize, forward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if forward {
        (idx + 1 < len).then_some(idx + 1)
    } else {
        idx.checked_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn bar_message_ids_do_not_collide() {
        use super::{WM_KB_ACT, WM_KB_FROM_DESKTOP, WM_KB_TO_DESKTOP};
        // A clipboard read posted to the bar must never be taken for the desktop focus hand-off (focus would go to Start).
        assert_ne!(crate::hist::READ, WM_KB_FROM_DESKTOP);
        assert_ne!(crate::hist::READ, WM_KB_TO_DESKTOP);
        assert_ne!(crate::hist::READ, WM_KB_ACT);
    }

    #[test]
    fn walking_the_bar_wraps_off_the_end_only() {
        assert_eq!(step(4, 0, true), Some(1));
        assert_eq!(step(4, 2, true), Some(3));
        assert_eq!(step(4, 3, true), None); // past the last control: back to the desktop
        assert_eq!(step(4, 3, false), Some(2));
        assert_eq!(step(4, 0, false), None); // before the first: back to the desktop
        assert_eq!(step(0, 0, true), None);
    }
}
