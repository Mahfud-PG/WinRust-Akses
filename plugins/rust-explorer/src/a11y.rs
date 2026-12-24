//! Accessibility (UIA) for the hand-drawn parts of rust-explorer: the tab bar and toolbar (`RxChrome`) and the navigation
//! pane (`RxNav`). The file list is a native `SysListView32`, which UI Automation and MSAA already expose on their own;
//! nothing here touches it.
//!
//! Both child windows paint every control themselves, so they have no child HWNDs to describe them. The tree built in
//! `ui.rs` lists the controls of the current state, AccessKit publishes it for the window, and requests from a screen
//! reader are posted back to the UI thread as `WM_A11Y`.
use std::cell::RefCell;

use accesskit::{Action, ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use accesskit_windows::{Adapter, LPARAM, WPARAM};
use windows::Win32::Foundation::HWND as WinHwnd;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted by the action handler: wParam = node, lParam = ACT_*.
pub(crate) const WM_A11Y: u32 = WM_APP + 47;
pub(crate) const ACT_CLICK: usize = 0;
pub(crate) const ACT_FOCUS: usize = 1;

#[derive(Clone, Copy)]
enum Part {
    Chrome,
    Nav,
}

struct Proxy {
    hwnd: isize,
    part: Part,
}

impl ActionHandler for Proxy {
    fn do_action(&mut self, request: ActionRequest) {
        let act = match request.action {
            Action::Click | Action::Expand | Action::Collapse => ACT_CLICK,
            Action::Focus => ACT_FOCUS,
            _ => return,
        };
        let _ = self.part;
        unsafe { PostMessageW(self.hwnd as _, WM_A11Y, request.target_node.0 as usize, act as isize) };
    }
}

struct Activation {
    part: Part,
}

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        Some(match self.part {
            Part::Chrome => crate::ui::chrome_a11y_tree(),
            Part::Nav => crate::ui::nav_a11y_tree(),
        })
    }
}

thread_local! {
    static CHROME: RefCell<Option<Adapter>> = const { RefCell::new(None) };
    static NAV: RefCell<Option<Adapter>> = const { RefCell::new(None) };
}

/// Creates the adapter of the chrome window. Call it after the window exists.
pub(crate) fn init_chrome(hwnd: isize) {
    let adapter = Adapter::new(WinHwnd(hwnd as _), false, Proxy { hwnd, part: Part::Chrome });
    CHROME.with(|a| *a.borrow_mut() = Some(adapter));
}

/// Creates the adapter of the navigation pane.
pub(crate) fn init_nav(hwnd: isize) {
    let adapter = Adapter::new(WinHwnd(hwnd as _), false, Proxy { hwnd, part: Part::Nav });
    NAV.with(|a| *a.borrow_mut() = Some(adapter));
}

pub(crate) fn chrome_get_object(wp: usize, lp: isize) -> Option<isize> {
    let mut act = Activation { part: Part::Chrome };
    CHROME.with(|a| {
        let mut a = a.try_borrow_mut().ok()?;
        let adapter = a.as_mut()?;
        adapter.handle_wm_getobject(WPARAM(wp), LPARAM(lp), &mut act).map(|r| {
            let v: accesskit_windows::LRESULT = r.into();
            v.0
        })
    })
}

pub(crate) fn nav_get_object(wp: usize, lp: isize) -> Option<isize> {
    let mut act = Activation { part: Part::Nav };
    NAV.with(|a| {
        let mut a = a.try_borrow_mut().ok()?;
        let adapter = a.as_mut()?;
        adapter.handle_wm_getobject(WPARAM(wp), LPARAM(lp), &mut act).map(|r| {
            let v: accesskit_windows::LRESULT = r.into();
            v.0
        })
    })
}

/// Sends the current tree after a change; does nothing while no screen reader listens.
pub(crate) fn chrome_update() {
    CHROME.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(adapter) = a.as_mut() {
                if let Some(events) = adapter.update_if_active(crate::ui::chrome_a11y_tree) {
                    events.raise();
                }
            }
        }
    });
}

pub(crate) fn nav_update() {
    NAV.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(adapter) = a.as_mut() {
                if let Some(events) = adapter.update_if_active(crate::ui::nav_a11y_tree) {
                    events.raise();
                }
            }
        }
    });
}

pub(crate) fn chrome_focus(focused: bool) {
    CHROME.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(adapter) = a.as_mut() {
                if let Some(events) = adapter.update_window_focus_state(focused) {
                    events.raise();
                }
            }
        }
    });
}

pub(crate) fn nav_focus(focused: bool) {
    NAV.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(adapter) = a.as_mut() {
                if let Some(events) = adapter.update_window_focus_state(focused) {
                    events.raise();
                }
            }
        }
    });
}
