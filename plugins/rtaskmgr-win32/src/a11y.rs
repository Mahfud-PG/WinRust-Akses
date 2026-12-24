//! rtaskmgr-win32: UI Automation for the hand-drawn Task Manager window.
//!
//! The window paints everything itself, so a screen reader sees nothing but the window title. This module publishes a tree
//! for the sidebar pages, the toolbar buttons, the search box and the table rows (Startup first, every table page uses the
//! same rows model), and adds the keyboard focus that walks those parts: Tab cycles sidebar → toolbar → rows → search,
//! arrows move inside the focused part, Enter/Space activates it (a Startup row toggles Enable/Disable).
//! Screen-reader actions arrive on another thread and are posted back to the UI thread as `WM_A11Y`.
#![allow(unsafe_op_in_unsafe_fn)]

use crate::{app::*, draw::*, model::*, ui::*};
use accesskit::{Action, ActionHandler, ActionRequest, ActivationHandler, Live, Node, NodeId, Role, Toggled, TreeId, TreeInfo, TreeUpdate};
use accesskit_windows::{Adapter, LPARAM, WPARAM};
use std::{
    cell::{Cell, RefCell},
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    rc::Rc,
    sync::atomic::{AtomicIsize, Ordering},
};
use winapi::{
    shared::windef::HWND,
    um::winuser::{GetKeyState, SetFocus, VK_CONTROL, VK_DOWN, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP},
};
use windows::Win32::Foundation::HWND as WinHwnd;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted by the action handler: wParam = node id, lParam = ACT_*.
pub(crate) const WM_A11Y: u32 = WM_APP + 7;
const ACT_CLICK: usize = 0;
const ACT_FOCUS: usize = 1;

const NAV_ID: u32 = 100;
const TOOL_ID: u32 = 200;
const SEARCH_ID: u32 = 50;
const ROW_ID: u32 = 1000;
const PERF_ID: u32 = 400;
const HINT_ID: u32 = 5000;
const TOAST_ID: u32 = 600;
const SETTING_ID: u32 = 700;
const THEME_ID: u32 = 720;

static MAIN: AtomicIsize = AtomicIsize::new(0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Zone {
    Nav,
    Tools,
    Rows,
    Perf,
    Insights,
    Settings,
    Search,
}

thread_local! {
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
    static FOCUS: Cell<Option<(Zone, usize)>> = const { Cell::new(None) };
    static LAST_TREE: RefCell<Option<TreeUpdate>> = const { RefCell::new(None) };
    static LAST_SIG: Cell<u64> = const { Cell::new(0) };
    static APP_REF: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

struct Proxy;

impl ActionHandler for Proxy {
    fn do_action(&mut self, request: ActionRequest) {
        let act = match request.action {
            Action::Click | Action::Expand | Action::Collapse => ACT_CLICK,
            Action::Focus => ACT_FOCUS,
            _ => return,
        };
        let hwnd = MAIN.load(Ordering::Relaxed) as *mut core::ffi::c_void;
        if !hwnd.is_null() {
            unsafe { PostMessageW(hwnd, WM_A11Y, request.target_node.0 as usize, act as isize) };
        }
    }
}

struct Activation;

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        if let Some(t) = LAST_TREE.with(|t| t.borrow().clone()) {
            return Some(t);
        }
        APP_REF.with(|a| {
            let app = a.borrow().clone()?;
            Some(build_tree(&app))
        })
    }
}

fn zones(app: &App) -> Vec<Zone> {
    let ui = app.ui.borrow();
    let d = app.data.borrow();
    let mut v = vec![Zone::Nav];
    if ui.has_table() {
        v.push(Zone::Rows);
    }
    if ui.page == Page::Performance && !d.cfg.summary && ui.lay.as_ref().is_some_and(|l| !l.perf_items.is_empty()) {
        v.push(Zone::Perf);
    }
    if ui.page == Page::Insights && !d.hints().is_empty() {
        v.push(Zone::Insights);
    }
    if ui.page == Page::Settings && ui.lay.as_ref().is_some_and(|l| !l.setting_cards.is_empty()) {
        v.push(Zone::Settings);
    }
    // last: from the rows one Tab reaches the buttons (End task / Enable / Start …)
    if ui.lay.as_ref().is_some_and(|l| !l.buttons.is_empty()) {
        v.push(Zone::Tools);
    }
    v
}

fn default_zone(app: &App) -> Zone {
    let ui = app.ui.borrow();
    if ui.has_table() {
        Zone::Rows
    } else if ui.page == Page::Performance && !ui.lay.as_ref().is_some_and(|l| !l.perf_items.is_empty()) {
        Zone::Nav
    } else if ui.page == Page::Performance && !app.data.borrow().cfg.summary {
        Zone::Perf
    } else if ui.page == Page::Insights && !app.data.borrow().hints().is_empty() {
        Zone::Insights
    } else if ui.page == Page::Settings && ui.lay.as_ref().is_some_and(|l| !l.setting_cards.is_empty()) {
        Zone::Settings
    } else {
        Zone::Nav
    }
}

/// Creates the adapter and remembers the app for the initial tree request. Call it once the window exists.
pub(crate) fn init(hwnd: HWND, app: Rc<App>) {
    MAIN.store(hwnd as isize, Ordering::Relaxed);
    let zone = default_zone(&app);
    let nav = {
        let ui = app.ui.borrow();
        NAV.iter().position(|n| n.0 == ui.page).unwrap_or(0)
    };
    FOCUS.set(Some((zone, if zone == Zone::Nav { nav } else { 0 })));
    APP_REF.with(|a| *a.borrow_mut() = Some(app));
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

/// The page changed (mouse or keyboard): the sidebar entry of the new page is the focused node.
pub(crate) fn page_changed(page: Page) {
    let idx = NAV.iter().position(|n| n.0 == page).unwrap_or(0);
    FOCUS.set(Some((Zone::Nav, idx)));
}

/// The native search box took or lost the keyboard focus.
pub(crate) fn search_focus(focused: bool, app: &App) {
    if focused {
        FOCUS.set(Some((Zone::Search, 0)));
    } else if matches!(FOCUS.get(), Some((Zone::Search, _))) {
        leave_search(app);
    }
}

/// Cheap fingerprint of everything the tree shows; pointer-only repaints do not rebuild the tree.
fn signature(app: &App) -> u64 {
    let mut h = DefaultHasher::new();
    if let Ok(ui) = app.ui.try_borrow() {
        ui.page.hash(&mut h);
        ui.sel.hash(&mut h);
        ui.search.hash(&mut h);
        ui.run.hash(&mut h);
        ui.perf_sel.hash(&mut h);
        match &ui.toast {
            Some((m, _)) => m.hash(&mut h),
            None => 0u8.hash(&mut h),
        }
        ui.rows.len().hash(&mut h);
        for r in &ui.rows {
            r.key.hash(&mut h);
            r.header.hash(&mut h);
            for c in &r.cells {
                c.hash(&mut h);
            }
        }
        FOCUS.get().map(|(z, i)| (z as u8, i)).hash(&mut h);
        app.search.text().hash(&mut h);
    }
    if let Ok(d) = app.data.try_borrow() {
        let page = app.ui.try_borrow().ok().map(|u| u.page);
        if page == Some(Page::Insights) {
            for hint in d.hints() {
                hint.hash(&mut h);
            }
        }
        if page == Some(Page::Settings) {
            d.cfg.theme.hash(&mut h);
            d.cfg.to_tray.hash(&mut h);
            d.cfg.gpu_temp_always.hash(&mut h);
            d.etw.is_some().hash(&mut h);
            crate::startup::self_autostart().hash(&mut h);
            d.is_admin.hash(&mut h);
        }
    }
    h.finish()
}

/// Publishes the current tree; called after every paint.
pub(crate) fn update(app: &App) {
    let sig = signature(app);
    if LAST_SIG.get() == sig {
        return;
    }
    LAST_SIG.set(sig);
    let tree = build_tree(app);
    LAST_TREE.with(|t| *t.borrow_mut() = Some(tree.clone()));
    ADAPTER.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(adapter) = a.as_mut() {
                if let Some(events) = adapter.update_if_active(|| tree) {
                    events.raise();
                }
            }
        }
    });
}

// ================= keyboard focus =================

fn cycle(app: &App, hwnd: HWND, forward: bool) -> bool {
    let z = zones(app);
    if z.is_empty() {
        return false;
    }
    let (cur, nav_idx, first_btn, table_first, first_row) = {
        let ui = app.ui.borrow();
        let d = app.data.borrow();
        let cur = FOCUS.get().map(|f| f.0).unwrap_or_else(|| if ui.has_table() { Zone::Rows } else { Zone::Nav });
        let nav_idx = NAV.iter().position(|n| n.0 == ui.page).unwrap_or(0);
        let first_btn = ui.lay.as_ref().and_then(|l| l.buttons.iter().position(|(_, b, _, _)| app.btn_enabled(&ui, &d, *b)));
        let first_row = ui.rows.iter().find(|r| !r.header).map(|r| r.key.clone());
        (cur, nav_idx, first_btn, ui.has_table(), first_row)
    };
    let pos = z.iter().position(|&x| x == cur).unwrap_or(0);
    let next = if forward { (pos + 1) % z.len() } else { (pos + z.len() - 1) % z.len() };
    let nz = z[next];
    match nz {
        Zone::Nav => FOCUS.set(Some((Zone::Nav, nav_idx))),
        Zone::Tools => FOCUS.set(Some((Zone::Tools, first_btn.unwrap_or(0)))),
        Zone::Rows => {
            if table_first {
                let mut ui = app.ui.borrow_mut();
                if ui.sel.is_none() {
                    if let Some(k) = first_row {
                        ui.sel = Some(k);
                    }
                }
            }
            FOCUS.set(Some((Zone::Rows, 0)));
        }
        Zone::Perf => {
            let cur = {
                let d = app.data.borrow();
                perf_items(&d).iter().position(|it| it.kind == app.ui.borrow().perf_sel).unwrap_or(0)
            };
            FOCUS.set(Some((Zone::Perf, cur)));
        }
        Zone::Insights => FOCUS.set(Some((Zone::Insights, 0))),
        Zone::Settings => FOCUS.set(Some((Zone::Settings, 0))),
        Zone::Search => FOCUS.set(Some((Zone::Search, 0))),
    }
    if nz == Zone::Search {
        app.search.set_focus();
    } else {
        unsafe { SetFocus(hwnd) };
    }
    app.invalidate();
    true
}

/// Esc inside the search box: drop its focus and return to the rows (or the sidebar).
pub(crate) fn leave_search(app: &App) {
    let z = default_zone(app);
    let (nav, first) = {
        let ui = app.ui.borrow();
        (NAV.iter().position(|n| n.0 == ui.page).unwrap_or(0), ui.rows.iter().find(|r| !r.header).map(|r| r.key.clone()))
    };
    if z == Zone::Rows {
        let mut ui = app.ui.borrow_mut();
        if ui.sel.is_none() {
            ui.sel = first;
        }
    }
    FOCUS.set(Some((z, if z == Zone::Nav { nav } else { 0 })));
}

fn move_nav(app: &App, up: bool) -> bool {
    let idx = FOCUS.get().map_or(0, |f| f.1).min(NAV.len() - 1);
    let idx = if up { idx.saturating_sub(1) } else { (idx + 1).min(NAV.len() - 1) };
    FOCUS.set(Some((Zone::Nav, idx)));
    app.go_page(NAV[idx].0);
    app.invalidate();
    true
}

fn move_tool(app: &App, left: bool) -> bool {
    let (enabled, cur) = {
        let ui = app.ui.borrow();
        let d = app.data.borrow();
        let enabled: Vec<usize> = match ui.lay.as_ref() {
            Some(l) => l.buttons.iter().enumerate().filter(|(_, (_, b, _, _))| app.btn_enabled(&ui, &d, *b)).map(|(i, _)| i).collect(),
            None => Vec::new(),
        };
        let cur = FOCUS.get().map_or(0, |f| f.1);
        (enabled, cur)
    };
    if enabled.is_empty() {
        return true;
    }
    let idx = match enabled.iter().position(|&i| i == cur) {
        Some(p) => {
            let n = enabled.len();
            enabled[if left { (p + n - 1) % n } else { (p + 1) % n }]
        }
        None => enabled[0],
    };
    FOCUS.set(Some((Zone::Tools, idx)));
    app.invalidate();
    true
}

fn activate_tool(app: &App, hwnd: HWND) -> bool {
    let btn = {
        let ui = app.ui.borrow();
        let d = app.data.borrow();
        let idx = FOCUS.get().map_or(0, |f| f.1);
        let lay = ui.lay.as_ref();
        lay.and_then(|l| l.buttons.get(idx)).filter(|(_, b, _, _)| app.btn_enabled(&ui, &d, *b)).map(|(_, b, _, _)| *b)
    };
    if let Some(b) = btn {
        app.on_button(hwnd, b);
    }
    true
}

/// Enter/Space on a row: Startup toggles enable, Services starts/stops; processes keep Delete (End task).
fn activate_row(app: &App) -> bool {
    let (page, key) = {
        let ui = app.ui.borrow();
        (ui.page, ui.sel.clone())
    };
    let Some(key) = key else { return false };
    match page {
        Page::Startup => {
            let enabled = app.data.borrow().startup.iter().find(|s| s.key() == key).map(|s| s.enabled);
            if let Some(on) = enabled {
                app.do_act(if on { Act::StartDisable } else { Act::StartEnable });
                app.invalidate();
                return true;
            }
        }
        Page::Services => {
            let running = app.data.borrow().svcs.iter().find(|s| s.name == key).map(|s| s.running);
            if let Some(on) = running {
                app.do_act(if on { Act::SvcStop } else { Act::SvcStart });
                app.invalidate();
                return true;
            }
        }
        _ => {}
    }
    false
}

fn move_perf(app: &App, up: bool) -> bool {
    let (kinds, cur) = {
        let d = app.data.borrow();
        let kinds: Vec<PerfKind> = perf_items(&d).iter().map(|it| it.kind).collect();
        let cur = app.ui.borrow().perf_sel;
        (kinds, cur)
    };
    if kinds.is_empty() {
        return true;
    }
    let idx = kinds.iter().position(|&k| k == cur).unwrap_or(0);
    let idx = if up { idx.saturating_sub(1) } else { (idx + 1).min(kinds.len() - 1) };
    {
        let mut ui = app.ui.borrow_mut();
        ui.perf_sel = kinds[idx];
        ui.scroll = 0.0;
    }
    app.data.borrow_mut().want_gpu_temp = matches!(kinds[idx], PerfKind::Gpu(_));
    FOCUS.set(Some((Zone::Perf, idx)));
    app.invalidate();
    true
}

/// Scroll the "What's slow" page so the hint `idx` is inside the body.
fn scroll_hint(app: &App, idx: usize) {
    let mut ui = app.ui.borrow_mut();
    let Some(lay) = ui.lay.clone() else { return };
    let Some(r) = ui.insight_rects.get(idx).copied() else { return };
    let s = ui.scroll as i32;
    let top = r.t + s;
    let bottom = r.b + s;
    let body = lay.body;
    let mut ns = s;
    if top < body.t + 4 {
        ns = top - (body.t + 8);
    } else if bottom > body.b - 4 {
        ns = bottom - (body.b - 8);
    }
    if ns != s {
        ui.scroll = ns.max(0) as f64;
    }
}

fn move_hint(app: &App, vk: u32) -> bool {
    let n = app.data.borrow().hints().len();
    if n == 0 {
        return false;
    }
    let cur = FOCUS.get().map_or(0, |f| f.1).min(n - 1);
    let next = if vk == VK_DOWN as u32 {
        (cur + 1).min(n - 1)
    } else if vk == VK_UP as u32 {
        cur.saturating_sub(1)
    } else if vk == 0x22 /* VK_NEXT */ {
        (cur + 3).min(n - 1)
    } else if vk == 0x21 /* VK_PRIOR */ {
        cur.saturating_sub(3)
    } else if vk == 0x24 /* VK_HOME */ {
        0
    } else if vk == 0x23 /* VK_END */ {
        n - 1
    } else {
        return false;
    };
    FOCUS.set(Some((Zone::Insights, next)));
    scroll_hint(app, next);
    app.invalidate();
    true
}

fn setting_ids(app: &App) -> Vec<SettingId> {
    app.ui.borrow().lay.as_ref().map_or_else(Vec::new, |l| l.setting_cards.iter().map(|c| c.1).collect())
}

fn move_setting(app: &App, up: bool) -> bool {
    let n = setting_ids(app).len();
    if n == 0 {
        return true;
    }
    let cur = FOCUS.get().map_or(0, |f| f.1).min(n - 1);
    let idx = if up { cur.saturating_sub(1) } else { (cur + 1).min(n - 1) };
    FOCUS.set(Some((Zone::Settings, idx)));
    app.invalidate();
    true
}

/// Left/Right on the focused card: the theme card steps Light → Dark → System, other cards do nothing.
fn step_setting(app: &App, back: bool) -> bool {
    let ids = setting_ids(app);
    let idx = FOCUS.get().map_or(0, |f| f.1).min(ids.len().saturating_sub(1));
    if ids.get(idx) == Some(&SettingId::Theme) {
        let cur = app.data.borrow().cfg.theme;
        let next = if back { (cur + 2) % 3 } else { (cur + 1) % 3 };
        app.do_act(Act::SetTheme(next));
        app.invalidate();
    }
    true
}

fn activate_setting(app: &App) -> bool {
    let ids = setting_ids(app);
    if ids.is_empty() {
        return false;
    }
    let idx = FOCUS.get().map_or(0, |f| f.1).min(ids.len() - 1);
    match ids[idx] {
        SettingId::Theme => {
            let cur = app.data.borrow().cfg.theme;
            app.do_act(Act::SetTheme((cur + 1) % 3));
        }
        SettingId::Tray => app.do_act(Act::ToggleTray),
        SettingId::Autostart => app.do_act(Act::ToggleAutostart),
        SettingId::Etw => app.do_act(Act::ToggleEtw),
        SettingId::GpuTemp => app.do_act(Act::ToggleGpuTemp),
    }
    app.invalidate();
    true
}

/// Handles the keys of the accessibility focus; returns true when it consumed the key.
pub(crate) fn on_key(app: &App, hwnd: HWND, vk: u32) -> bool {
    let mods = unsafe { GetKeyState(VK_CONTROL) < 0 || GetKeyState(VK_MENU) < 0 };
    if vk == VK_TAB as u32 && !mods {
        let shift = unsafe { GetKeyState(VK_SHIFT) } < 0;
        return cycle(app, hwnd, !shift);
    }
    let zone = FOCUS.get().map(|f| f.0).unwrap_or_else(|| default_zone(app));
    match zone {
        Zone::Nav => match vk {
            v if v == VK_UP as u32 => move_nav(app, true),
            v if v == VK_DOWN as u32 => move_nav(app, false),
            v if v == VK_RETURN as u32 || v == VK_SPACE as u32 => {
                let idx = FOCUS.get().map_or(0, |f| f.1).min(NAV.len() - 1);
                app.go_page(NAV[idx].0);
                app.invalidate();
                true
            }
            _ => false,
        },
        Zone::Tools => match vk {
            v if v == VK_LEFT as u32 => move_tool(app, true),
            v if v == VK_RIGHT as u32 => move_tool(app, false),
            v if v == VK_RETURN as u32 || v == VK_SPACE as u32 => activate_tool(app, hwnd),
            _ => false,
        },
        Zone::Rows => {
            if vk == VK_RETURN as u32 || vk == VK_SPACE as u32 {
                activate_row(app)
            } else {
                false
            }
        }
        Zone::Perf => match vk {
            v if v == VK_DOWN as u32 || v == VK_RIGHT as u32 => move_perf(app, false),
            v if v == VK_UP as u32 || v == VK_LEFT as u32 => move_perf(app, true),
            _ => false,
        },
        Zone::Insights => move_hint(app, vk),
        Zone::Settings => match vk {
            v if v == VK_UP as u32 => move_setting(app, true),
            v if v == VK_DOWN as u32 => move_setting(app, false),
            v if v == VK_LEFT as u32 => step_setting(app, true),
            v if v == VK_RIGHT as u32 => step_setting(app, false),
            v if v == VK_RETURN as u32 || v == VK_SPACE as u32 => activate_setting(app),
            _ => false,
        },
        Zone::Search => false,
    }
}

// ================= actions from a screen reader =================

pub(crate) fn on_a11y(app: &App, hwnd: HWND, node: u32, act: usize) {
    let focus_action = act == ACT_FOCUS;
    if (NAV_ID..NAV_ID + 100).contains(&node) {
        let i = (node - NAV_ID) as usize;
        if i < NAV.len() {
            FOCUS.set(Some((Zone::Nav, i)));
            if !focus_action {
                app.go_page(NAV[i].0);
            }
            unsafe { SetFocus(hwnd) };
        }
    } else if (TOOL_ID..TOOL_ID + 100).contains(&node) {
        let i = (node - TOOL_ID) as usize;
        let btn = {
            let ui = app.ui.borrow();
            let d = app.data.borrow();
            ui.lay
                .as_ref()
                .and_then(|l| l.buttons.get(i))
                .filter(|(_, b, _, _)| app.btn_enabled(&ui, &d, *b))
                .map(|(_, b, _, _)| *b)
        };
        if let Some(b) = btn {
            FOCUS.set(Some((Zone::Tools, i)));
            if !focus_action {
                app.on_button(hwnd, b);
            }
            unsafe { SetFocus(hwnd) };
        }
    } else if node == SEARCH_ID {
        FOCUS.set(Some((Zone::Search, 0)));
        app.search.set_focus();
    } else if (THEME_ID..THEME_ID + 3).contains(&node) {
        let seg = (node - THEME_ID) as u8;
        FOCUS.set(Some((Zone::Settings, 0)));
        if !focus_action {
            app.do_act(Act::SetTheme(seg));
        }
        unsafe { SetFocus(hwnd) };
    } else if (SETTING_ID..SETTING_ID + 5).contains(&node) {
        let idx = (node - SETTING_ID) as usize;
        let ids = setting_ids(app);
        if idx < ids.len() {
            FOCUS.set(Some((Zone::Settings, idx)));
            if !focus_action {
                match ids[idx] {
                    SettingId::Tray => app.do_act(Act::ToggleTray),
                    SettingId::Autostart => app.do_act(Act::ToggleAutostart),
                    SettingId::Etw => app.do_act(Act::ToggleEtw),
                    SettingId::GpuTemp => app.do_act(Act::ToggleGpuTemp),
                    SettingId::Theme => {}
                }
            }
            unsafe { SetFocus(hwnd) };
        }
    } else if (PERF_ID..PERF_ID + 100).contains(&node) {
        let i = (node - PERF_ID) as usize;
        let kind = {
            let d = app.data.borrow();
            perf_items(&d).get(i).map(|it| it.kind)
        };
        if let Some(k) = kind {
            {
                let mut ui = app.ui.borrow_mut();
                ui.perf_sel = k;
                ui.scroll = 0.0;
            }
            app.data.borrow_mut().want_gpu_temp = matches!(k, PerfKind::Gpu(_));
            FOCUS.set(Some((Zone::Perf, i)));
            unsafe { SetFocus(hwnd) };
        }
    } else if (HINT_ID..HINT_ID + 500).contains(&node) {
        let i = (node - HINT_ID) as usize;
        let n = app.data.borrow().hints().len();
        if i < n {
            FOCUS.set(Some((Zone::Insights, i)));
            scroll_hint(app, i);
            unsafe { SetFocus(hwnd) };
        }
    } else if node >= ROW_ID {
        let i = (node - ROW_ID) as usize;
        let key = {
            let ui = app.ui.borrow();
            ui.rows.get(i).filter(|r| !r.header).map(|r| r.key.clone())
        };
        if let Some(k) = key {
            {
                let mut ui = app.ui.borrow_mut();
                ui.sel = Some(k);
            }
            FOCUS.set(Some((Zone::Rows, 0)));
            unsafe { SetFocus(hwnd) };
        }
    }
    app.invalidate();
}

// ================= tree =================

struct Item {
    id: u32,
    role: Role,
    label: String,
    desc: Option<String>,
    value: Option<String>,
    rect: R,
    selected: Option<bool>,
    pos: Option<usize>,
    set_size: Option<usize>,
    level: Option<usize>,
    disabled: bool,
    clickable: bool,
    live: Option<Live>,
    toggled: Option<bool>,
}

impl Item {
    fn new(id: u32, role: Role, label: impl Into<String>, rect: R) -> Self {
        Self { id, role, label: label.into(), desc: None, value: None, rect, selected: None, pos: None, set_size: None, level: None, disabled: false, clickable: false, live: None, toggled: None }
    }
}

struct Nodes {
    list: Vec<(NodeId, Node)>,
    kids: Vec<NodeId>,
    next: u64,
}

impl Nodes {
    fn new() -> Self {
        Self { list: Vec::new(), kids: Vec::new(), next: 1_000_000 }
    }

    fn bounds(r: R) -> accesskit::Rect {
        accesskit::Rect { x0: r.l as f64, y0: r.t as f64, x1: r.r as f64, y1: r.b as f64 }
    }

    fn node_of(it: &Item) -> (NodeId, Node) {
        let mut n = Node::new(it.role);
        n.set_label(it.label.as_str());
        if let Some(d) = &it.desc {
            n.set_description(d.as_str());
        }
        if let Some(v) = &it.value {
            n.set_value(v.as_str());
        }
        n.set_bounds(Self::bounds(it.rect));
        if let Some(s) = it.selected {
            n.set_selected(s);
        }
        if let Some(v) = it.pos {
            n.set_position_in_set(v);
        }
        if let Some(v) = it.set_size {
            n.set_size_of_set(v);
        }
        if let Some(v) = it.level {
            n.set_level(v);
        }
        if it.disabled {
            n.set_disabled();
        }
        if it.clickable {
            n.add_action(Action::Click);
            n.add_action(Action::Focus);
        }
        if let Some(l) = it.live {
            n.set_live(l);
        }
        if let Some(t) = it.toggled {
            n.set_toggled(if t { Toggled::True } else { Toggled::False });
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

    fn container(&mut self, role: Role, label: &str, r: R, children: Vec<NodeId>, set_size: Option<usize>) -> NodeId {
        let id = NodeId(self.next);
        self.next += 1;
        let mut n = Node::new(role);
        n.set_label(label);
        n.set_bounds(Self::bounds(r));
        if let Some(v) = set_size {
            n.set_size_of_set(v);
        }
        n.set_children(children);
        self.list.push((id, n));
        self.kids.push(id);
        id
    }

    fn text(&mut self, role: Role, text: &str, r: R) {
        let id = NodeId(self.next);
        self.next += 1;
        let mut n = Node::new(role);
        n.set_label(text);
        if role == Role::Label {
            n.set_value(text);
        }
        n.set_bounds(Self::bounds(r));
        self.list.push((id, n));
        self.kids.push(id);
    }

    fn finish(self, label: &str, focus: NodeId, cw: i32, ch: i32) -> TreeUpdate {
        let mut root = Node::new(Role::Window);
        root.set_label(label);
        root.set_bounds(accesskit::Rect { x0: 0.0, y0: 0.0, x1: cw as f64, y1: ch as f64 });
        root.set_children(self.kids);
        let mut list = self.list;
        list.push((NodeId(0), root));
        let mut info = TreeInfo::new(NodeId(0));
        info.toolkit_name = Some("WinRust".into());
        info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
        TreeUpdate { nodes: list, tree: Some(info), tree_id: TreeId::ROOT, focus }
    }
}

fn status_col(page: Page) -> Option<usize> {
    match page {
        Page::Startup => Some(2),
        Page::Services => Some(3),
        _ => None,
    }
}

fn build_tree(app: &App) -> TreeUpdate {
    let ui = app.ui.borrow();
    let (mut cw, mut ch) = (0, 0);
    if let Some(h) = app.win.handle.hwnd() {
        if !h.is_null() {
            let mut rc: winapi::shared::windef::RECT = unsafe { std::mem::zeroed() };
            unsafe { winapi::um::winuser::GetClientRect(h, &mut rc) };
            cw = rc.right;
            ch = rc.bottom;
        }
    }
    let title = t!("Диспетчер задач", "Task Manager").to_string();
    let mut t = Nodes::new();
    let Some(lay) = ui.lay.as_ref() else {
        return t.finish(&title, NodeId(0), cw, ch);
    };
    let d = app.data.borrow();
    let nav_idx = NAV.iter().position(|n| n.0 == ui.page).unwrap_or(0);

    // sidebar pages
    let mut nav_ids = Vec::new();
    for (i, (page, _, label)) in NAV.iter().enumerate() {
        let r = lay.nav_items.get(i).copied().unwrap_or(R::new(0, 0, 0, 0));
        let mut it = Item::new(NAV_ID + i as u32, Role::ListItem, *label, r);
        it.selected = Some(*page == ui.page);
        it.pos = Some(i);
        it.level = Some(0);
        it.clickable = true;
        t.item_to(&it, &mut nav_ids);
    }
    t.container(Role::List, t!("Разделы", "Sections"), lay.nav, nav_ids, Some(NAV.len()));

    // page title (read as text; the sidebar entry above is the selected one)
    t.text(Role::Heading, page_title(ui.page), lay.title);

    // toolbar buttons
    for (i, (r, btn, label, _glyph)) in lay.buttons.iter().enumerate() {
        let name = if label.is_empty() { t!("Ещё", "More options").to_string() } else { (*label).to_string() };
        let enabled = app.btn_enabled(&ui, &d, *btn);
        let mut it = Item::new(TOOL_ID + i as u32, Role::Button, name, *r);
        it.disabled = !enabled;
        it.clickable = enabled;
        t.item(&it);
    }

    // search box (native edit; expose its value explicitly because the window now has a provider)
    let has_search = ui.page_has_search() && !ui.run;
    if has_search {
        let mut it = Item::new(SEARCH_ID, Role::TextInput, t!("Поиск", "Search"), app.search_rect.get());
        it.value = Some(app.search.text());
        it.clickable = true;
        t.item(&it);
    }

    // table rows
    if ui.has_table() {
        let cols = columns(ui.page);
        let rh = (ROW_H * app.scale).round() as i32;
        let rows: Vec<(usize, &Row)> = ui.rows.iter().enumerate().filter(|(_, r)| !r.header).collect();
        let mut ids = Vec::new();
        for (pos, (i, row)) in rows.iter().enumerate() {
            let name = row.cells.first().cloned().unwrap_or_default();
            let mut label = name;
            // Startup and Services put the state (and for Services the display name) in the label so NVDA says it
            // without opening the description
            let mut skip = Vec::new();
            if let Some(c) = status_col(ui.page) {
                if let Some(st) = row.cells.get(c) {
                    if !st.is_empty() {
                        label.push_str(", ");
                        label.push_str(st);
                    }
                }
                skip.push(c);
            }
            if ui.page == Page::Services {
                if let Some(dn) = row.cells.get(2) {
                    if !dn.is_empty() {
                        label.push_str(" — ");
                        label.push_str(dn);
                    }
                }
                skip.push(2);
            }
            let mut parts = Vec::new();
            for (k, c) in cols.iter().enumerate().skip(1) {
                if skip.contains(&k) {
                    continue;
                }
                if let Some(v) = row.cells.get(k) {
                    if !v.is_empty() {
                        parts.push(format!("{}: {}", c.title, v));
                    }
                }
            }
            if !row.tip.is_empty() {
                parts.push(row.tip.clone());
            }
            let y = lay.rows_area.t + (i * rh as usize) as i32 - ui.scroll as i32;
            let mut it = Item::new(ROW_ID + *i as u32, Role::ListItem, label, R::new(lay.rows_area.l, y, lay.rows_area.r, y + rh));
            it.desc = (!parts.is_empty()).then(|| parts.join("; "));
            it.selected = Some(ui.sel.as_deref() == Some(row.key.as_str()));
            it.pos = Some(pos);
            it.level = Some(0);
            it.clickable = true;
            t.item_to(&it, &mut ids);
        }
        if !ids.is_empty() {
            t.container(Role::List, page_title(ui.page), lay.rows_area, ids, Some(rows.len()));
        }
    }

    // Performance: the resource list on the left and the numbers of the selected resource as text
    if ui.page == Page::Performance {
        let items = perf_items(&d);
        if !d.cfg.summary {
            let mut ids = Vec::new();
            for (i, (r, it)) in lay.perf_items.iter().zip(items.iter()).enumerate() {
                let mut label = it.title.clone();
                let l1 = it.line1.trim();
                if !l1.is_empty() {
                    label.push_str(", ");
                    label.push_str(l1);
                }
                let l2 = it.line2.trim();
                if !l2.is_empty() {
                    label.push_str(", ");
                    label.push_str(l2);
                }
                let mut desc = Vec::new();
                if !it.device.is_empty() {
                    desc.push(it.device.clone());
                }
                for (k, v) in it.stats.iter().chain(it.facts.iter()) {
                    if !v.is_empty() {
                        desc.push(format!("{k}: {v}"));
                    }
                }
                let mut node = Item::new(PERF_ID + i as u32, Role::ListItem, label, *r);
                node.desc = (!desc.is_empty()).then(|| desc.join("; "));
                node.selected = Some(ui.perf_sel == it.kind);
                node.pos = Some(i);
                node.level = Some(0);
                node.clickable = true;
                t.item_to(&node, &mut ids);
            }
            if !ids.is_empty() {
                t.container(Role::List, page_title(ui.page), lay.perf_list, ids, Some(items.len()));
            }
        }
        let sel_idx = items.iter().position(|it| it.kind == ui.perf_sel).unwrap_or(0);
        if let Some(it) = items.get(sel_idx) {
            let line_h = (22.0 * app.scale).round() as i32;
            let mut y = lay.perf_main.t + 8;
            let title_txt = if it.device.is_empty() { it.big_title.clone() } else { format!("{} — {}", it.big_title, it.device) };
            t.text(Role::Heading, &title_txt, R::new(lay.perf_main.l, y, lay.perf_main.r, y + line_h * 2));
            y += line_h * 2 + 6;
            for (k, v) in it.stats.iter().chain(it.facts.iter()) {
                if v.is_empty() {
                    continue;
                }
                t.text(Role::Label, &format!("{k}: {v}"), R::new(lay.perf_main.l, y, lay.perf_main.r, y + line_h));
                y += line_h;
            }
        }
    }

    // "What's slow": each hint card is a list item, in the order they are drawn
    if ui.page == Page::Insights {
        let hints = d.hints();
        if hints.is_empty() {
            t.text(Role::Label, t!("Сейчас ничего не тормозит — всё в норме", "Nothing is slowing the system right now - all looks normal"), R::new(lay.body.l + 24, lay.body.t + 16, lay.body.r - 24, lay.body.t + 64));
        }
        let cur = FOCUS.get();
        let mut ids = Vec::new();
        for (i, h) in hints.iter().enumerate() {
            let r = ui.insight_rects.get(i).copied().unwrap_or(lay.body);
            let mut node = Item::new(HINT_ID + i as u32, Role::ListItem, h.clone(), r);
            node.selected = Some(cur == Some((Zone::Insights, i)));
            node.pos = Some(i);
            node.level = Some(0);
            node.clickable = true;
            t.item_to(&node, &mut ids);
        }
        if !ids.is_empty() {
            t.container(Role::List, page_title(ui.page), lay.body, ids, Some(hints.len()));
        }
    }

    // Settings: the theme as three radio buttons, the other cards as check boxes
    if ui.page == Page::Settings {
        let theme = d.cfg.theme;
        for (idx, (r, id)) in lay.setting_cards.iter().enumerate() {
            let (title, desc) = setting_text(*id);
            if *id == SettingId::Theme {
                let ctl_l = r.r - (200.0 * app.scale) as i32;
                let sw = (((200.0 - 16.0) * app.scale) as i32 / 3).max(1);
                let labels = [
                    t!("Светлая", "Light").to_string(),
                    t!("Тёмная", "Dark").to_string(),
                    t!("Системная", "System").to_string(),
                ];
                let mut theme_ids = Vec::new();
                for (si, lab) in labels.iter().enumerate() {
                    let sr = R::new(
                        ctl_l + si as i32 * sw,
                        r.t + (14.0 * app.scale) as i32,
                        ctl_l + (si as i32 + 1) * sw,
                        r.b - (14.0 * app.scale) as i32,
                    );
                    let mut it = Item::new(THEME_ID + si as u32, Role::RadioButton, lab.clone(), sr);
                    it.toggled = Some(theme as usize == si);
                    it.pos = Some(si);
                    it.level = Some(0);
                    it.clickable = true;
                    t.item_to(&it, &mut theme_ids);
                }
                t.container(Role::Group, title, *r, std::mem::take(&mut theme_ids), Some(labels.len()));
                t.text(Role::Label, &desc, R::new(r.l + (16.0 * app.scale) as i32, r.t + (30.0 * app.scale) as i32, r.r - (220.0 * app.scale) as i32, r.b));
                let _ = idx;
                continue;
            }
            let on = setting_on(*id, &d);
            let enabled = !(*id == SettingId::Etw && !d.is_admin);
            let mut it = Item::new(SETTING_ID + idx as u32, Role::CheckBox, title.to_string(), *r);
            it.desc = Some(desc);
            it.toggled = Some(on);
            it.disabled = !enabled;
            it.clickable = enabled;
            t.item(&it);
        }
    }

    // the transient status line (service started/stopped, access denied, …) as a live region so NVDA reads it
    if let Some((msg, _)) = &ui.toast {
        let mut it = Item::new(TOAST_ID, Role::Alert, msg.clone(), R::new(0, ch - 64, cw, ch - 16));
        it.live = Some(Live::Assertive);
        t.item(&it);
    }

    let (zone, zidx) = FOCUS.get().unwrap_or((default_zone(app), nav_idx));
    let focus = match zone {
        Zone::Nav => NodeId((NAV_ID + zidx.min(NAV.len() - 1) as u32) as u64),
        Zone::Tools => lay.buttons.get(zidx).map_or(NodeId(0), |_| NodeId((TOOL_ID + zidx as u32) as u64)),
        Zone::Search => {
            if has_search {
                NodeId(SEARCH_ID as u64)
            } else {
                NodeId(0)
            }
        }
        Zone::Rows => ui
            .sel
            .as_ref()
            .and_then(|k| ui.rows.iter().position(|r| !r.header && &r.key == k))
            .map_or(NodeId(0), |i| NodeId((ROW_ID + i as u32) as u64)),
        Zone::Perf => {
            let items = perf_items(&d);
            if !d.cfg.summary && !items.is_empty() {
                let i = items.iter().position(|it| it.kind == ui.perf_sel).unwrap_or(0);
                NodeId((PERF_ID + i as u32) as u64)
            } else {
                NodeId(0)
            }
        }
        Zone::Insights => {
            let n = d.hints().len();
            if n == 0 {
                NodeId(0)
            } else {
                NodeId((HINT_ID + zidx.min(n - 1) as u32) as u64)
            }
        }
        Zone::Settings => match lay.setting_cards.get(zidx).map(|c| c.1) {
            Some(SettingId::Theme) => NodeId((THEME_ID + d.cfg.theme.min(2) as u32) as u64),
            Some(_) => NodeId((SETTING_ID + zidx as u32) as u64),
            None => NodeId(0),
        },
    };
    t.finish(&title, focus, cw, ch)
}

/// The rectangle the keyboard focus is on, for the focus ring.
pub(crate) fn focus_rect(ui: &Ui, scale: f64) -> Option<R> {
    if ui.run {
        return None;
    }
    let lay = ui.lay.as_ref()?;
    let (zone, zidx) = FOCUS.get().unwrap_or((if ui.has_table() { Zone::Rows } else { Zone::Nav }, 0));
    match zone {
        Zone::Nav => lay.nav_items.get(zidx).map(|r| r.inset((2.0 * scale) as i32)),
        Zone::Tools => lay.buttons.get(zidx).map(|(r, _, _, _)| *r),
        Zone::Search => ui.page_has_search().then_some(lay.search),
        Zone::Rows => {
            let key = ui.sel.as_ref()?;
            let i = ui.rows.iter().position(|r| !r.header && &r.key == key)?;
            let rh = (ROW_H * scale).round() as i32;
            let top = lay.rows_area.t + i as i32 * rh - ui.scroll as i32;
            let bottom = top + rh;
            if bottom <= lay.rows_area.t || top >= lay.rows_area.b {
                return None;
            }
            let r = R::new(lay.rows_area.l + 1, top.max(lay.rows_area.t), lay.rows_area.r - 1, bottom.min(lay.rows_area.b));
            (r.h() > 2).then_some(r)
        }
        Zone::Perf => lay.perf_items.get(zidx).map(|r| r.inset((2.0 * scale) as i32)),
        Zone::Insights => {
            let r = ui.insight_rects.get(zidx).copied()?;
            let body = lay.body;
            if r.b <= body.t || r.t >= body.b {
                return None;
            }
            Some(R::new(r.l, r.t.max(body.t), r.r, r.b.min(body.b)))
        }
        Zone::Settings => lay.setting_cards.get(zidx).map(|(r, _)| r.inset((2.0 * scale) as i32)),
    }
}
