//! Accessibility for the installer: a UI Automation tree for the hand-drawn window.
//!
//! The wizard has no child controls; it paints everything itself, so a screen reader sees an empty window. The tree in
//! `ui.rs` describes the controls of the current page and AccessKit publishes it to UI Automation. Requests from a screen
//! reader arrive on another thread: they are posted to the window as `WM_A11Y` and carried out by the UI thread.
use std::cell::RefCell;

use accesskit::{Action, ActionHandler, ActionRequest, ActivationHandler, NodeId, TreeUpdate};
use accesskit_windows::{Adapter, LPARAM, WPARAM};
use windows::Win32::Foundation::HWND as WinHwnd;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

/// The root of every tree; a control made from the UI is `node(id)`.
pub(crate) const ROOT: NodeId = NodeId(0);
/// Posted by the action handler: wParam = node, lParam = ACT_*.
pub(crate) const WM_A11Y: u32 = 0x8000 + 3; // WM_APP + 3
pub(crate) const ACT_CLICK: usize = 0;
pub(crate) const ACT_FOCUS: usize = 1;

pub(crate) fn node(id: usize) -> NodeId {
    NodeId(id as u64 + 1)
}

/// The id a control node was made from (only for nodes from `node`).
pub(crate) fn control_id(n: NodeId) -> Option<usize> {
    n.0.checked_sub(1).map(|v| v as usize)
}

/// Which window the requests belong to; a screen reader's call arrives on its own thread.
struct Proxy {
    hwnd: isize,
}

impl ActionHandler for Proxy {
    fn do_action(&mut self, request: ActionRequest) {
        let act = match request.action {
            Action::Click | Action::Expand | Action::Collapse => ACT_CLICK,
            Action::Focus => ACT_FOCUS,
            _ => return,
        };
        unsafe { PostMessageW(self.hwnd as _, WM_A11Y, request.target_node.0 as usize, act as isize) };
    }
}

/// The window whose tree is asked for when UI Automation connects.
struct Activation;

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        Some(crate::ui::a11y_tree())
    }
}

thread_local! {
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
    static LANG_ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
}

/// Creates the adapter of the main window. Call it after the window exists and outside `WM_GETOBJECT`.
pub(crate) fn init(hwnd: isize) {
    let adapter = Adapter::new(WinHwnd(hwnd as _), true, Proxy { hwnd });
    ADAPTER.with(|a| *a.borrow_mut() = Some(adapter));
}

/// Creates the adapter of the open language list.
pub(crate) fn lang_init(hwnd: isize) {
    let adapter = Adapter::new(WinHwnd(hwnd as _), true, Proxy { hwnd });
    LANG_ADAPTER.with(|a| *a.borrow_mut() = Some(adapter));
}

/// A screen reader asks for the provider (`WM_GETOBJECT`). `None` = let Windows handle the message.
pub(crate) fn get_object(wp: usize, lp: isize) -> Option<isize> {
    let mut act = Activation;
    ADAPTER.with(|a| {
        let mut a = a.try_borrow_mut().ok()?;
        let adapter = a.as_mut()?;
        adapter.handle_wm_getobject(WPARAM(wp), LPARAM(lp), &mut act).map(|r| { let v: accesskit_windows::LRESULT = r.into(); v.0 })
    })
}

/// The same for the language list.
pub(crate) fn lang_get_object(wp: usize, lp: isize) -> Option<isize> {
    LANG_ADAPTER.with(|a| {
        let mut a = a.try_borrow_mut().ok()?;
        let adapter = a.as_mut()?;
        let mut act = Activation;
        adapter.handle_wm_getobject(WPARAM(wp), LPARAM(lp), &mut act).map(|r| { let v: accesskit_windows::LRESULT = r.into(); v.0 })
    })
}

/// Sends the current tree after a change; does nothing while no screen reader listens.
pub(crate) fn update() {
    ADAPTER.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(adapter) = a.as_mut() {
                if let Some(events) = adapter.update_if_active(crate::ui::a11y_tree) {
                    events.raise();
                }
            }
        }
    });
}

/// The same for the language list.
pub(crate) fn lang_update() {
    LANG_ADAPTER.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(adapter) = a.as_mut() {
                if let Some(events) = adapter.update_if_active(crate::ui::lang_a11y_tree) {
                    events.raise();
                }
            }
        }
    });
}

/// The window gained or lost the keyboard focus.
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

/// Drops the language list's adapter when its window is gone.
pub(crate) fn lang_close() {
    LANG_ADAPTER.with(|a| *a.borrow_mut() = None);
}
