//! topbar: files dropped on the bar as an OLE drop target.
//!
//! The bar took WM_DROPFILES only: a legacy path that carries no hint of what the pointer is over while the drag
//! is still in the air, so nothing lit up, and a drop did the same everywhere — it pinned *every* file onto the
//! bar. What a taskbar owes (Explorer's does it): a file dropped on an app's button opens with that app, a
//! program or a shortcut pins, the Start button adds to Start. Registering an `IDropTarget` (rust-explorer's
//! pattern) gets the real thing: Arke's and Explorer's drags query the bar on the way, the hovered button lights
//! up like on a hover, and a drop lands where it was aimed at. `DragAcceptFiles` and `WM_DROPFILES` stay for
//! sources without OLE (pins.rs::on_drop keeps their behavior: everything pins, as before).

use super::*;
use windows::{
    Win32::{
        Foundation::{POINT, POINTL, HWND},
        Graphics::Gdi::ScreenToClient,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL},
            Ole::{CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop},
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::{CLSID_DragDropHelper, DragQueryFileW, HDROP, IDropTargetHelper},
    },
    core::{Ref, implement},
};

thread_local! {
    static DRAG_HAS_FILES: Cell<bool> = const { Cell::new(false) }; // what the drag offers, asked once on the way in
    static DRAG_HIT: Cell<i32> = const { Cell::new(NONE) }; // the element the drag is over: this target's DragOver keeps it fresh
    static CANCEL_FRESH: Cell<bool> = const { Cell::new(true) }; // false once the cancel was sent, until the button comes back up
    // Top-level foreground windows, oldest first. The button order can differ, particularly after minimizing,
    // and a drag onto a group whose first window is already in front must bring another one of the group.
    static RECENT: RefCell<Vec<windows_sys::Win32::Foundation::HWND>> = const { RefCell::new(Vec::new()) };
}

/// The bar notes each window as it takes the foreground (and forgets it when it goes away), so a drag's bring
/// can pick the window the user had in hand last — the choice the 1 s poll made, kept for the drop target.
pub(crate) fn note_window(w: windows_sys::Win32::Foundation::HWND, active: bool) {
    RECENT.with_borrow_mut(|v| {
        v.retain(|&x| x != w);
        if active {
            v.push(w);
            if v.len() > 64 {
                v.remove(0);
            }
        }
    });
}

/// What a drag at rest on a group brings forward: the last window of the group the user had in front, else the
/// button's order — never the window that is already in front, which would bring nothing up.
fn recent_pick<T: Copy + PartialEq>(wins: &[T], front: T, recent: &[T]) -> Option<T> {
    recent.iter().rev().copied().find(|&w| w != front && wins.contains(&w))
        .or_else(|| wins.iter().copied().find(|&w| w != front))
}

/// How long a drag rests on one app button before its app comes forward: one drag tick, just enough to keep the hit
/// test from flickering between neighbouring buttons. Even the 150 ms this used to wait read as the bar taking
/// forever (#265), so the app now comes up the moment the drag settles on its button — and moving the file on to
/// the next button brings that app up just as instantly, its window covering the screen as it arrives.
const BRING_REST_MS: u32 = 30;

/// The tick of timer 46 while a drag is over the bar: the jobs that must keep running while the pointer holds
/// still, because DragOver only answers while it moves.
const DRAG_TICK_MS: u32 = 30;

/// The drag resting on an app button brings that app forward (#265). Armed here, off the drop target's own
/// DragOver, which answers at once: the 1 s poll behind drag_hover() answered 1-2 s late, which read as the bar
/// taking forever to open the app while a file was in the air. Timer 45 fires `bring_rest` on the bar.
unsafe fn rest_bring(bar: HWND, h: i32) {
    if DRAG_HIT.replace(h) != h {
        if h >= 1 {
            SetTimer(bar.0, 45, BRING_REST_MS, None); // SetTimer resets a pending rest: the count starts at the newest button
        } else {
            KillTimer(bar.0, 45); // empty space, Start, the tray: no window of theirs to bring up
        }
    }
}

/// The paths a drag offers, when it offers files at all (a text drag, a shell item without a path: none).
/// The data object is asked here only once per drag (DragEnter): the drop sources render CF_HDROP lazily, and
/// DragOver comes many times a second.
unsafe fn hdrop_paths(o: Option<&IDataObject>) -> Vec<String> {
    let Some(o) = o else { return vec![] };
    let fmt = FORMATETC { cfFormat: CF_HDROP.0, ptd: null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    if o.QueryGetData(&fmt).is_err() { return vec![]; } // no files: the drop cursor says so already during the drag
    let mut med: STGMEDIUM = zeroed();
    if o.GetData(&fmt).is_err() { return vec![]; }
    let hd = HDROP(med.u.hGlobal.0);
    let mut out = Vec::new();
    for i in 0..DragQueryFileW(hd, u32::MAX, None) {
        let mut buf = vec![0u16; DragQueryFileW(hd, i, None) as usize + 1];
        let n = DragQueryFileW(hd, i, Some(&mut buf)) as usize;
        out.push(String::from_utf16_lossy(&buf[..n]));
    }
    ReleaseStgMedium(&mut med); // the medium is OLE's: never DragFinish it
    out
}

/// The bar element under the pointer during a drag: the same hit test a click uses, in the bar's client pixels.
/// A second bar runs its own layout (its tray, no Start), so it answers through its own hit test at its own
/// monitor's scale — what OLE hands over is in screen pixels of whatever awareness the dragging side had.
unsafe fn hit_at(bar: HWND, pt: &POINTL) -> i32 {
    if second::is_bar(bar.0) {
        return second::button_at_cursor(bar.0);
    }
    let mut p = POINT { x: pt.x, y: pt.y };
    let _ = ScreenToClient(bar, &mut p); // BOOL: 0 when the window is gone; the next drag asks again
    hit(bar.0, p.x, p.y)
}

/// Lights the element under the pointer like a hover does. `h` = NONE leaves the bar dark.
unsafe fn light(bar: HWND, h: i32) {
    let was = HOT.replace(h);
    if was != h {
        InvalidateRect(bar.0, null(), 0);
    }
}

/// The effect at `h` while the drag carries files: a file opens with the app under the button, a program or a
/// shortcut pins itself, the Start button adds to Start. The empty space in between takes none of that (Windows
/// 10's taskbar answers with the crossed cursor there, and so does this).
fn effect_of(has: bool, h: i32) -> DROPEFFECT {
    if has && h != NONE {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

#[implement(IDropTarget)]
struct BarDropT { bar: isize, helper: Option<IDropTargetHelper> }

impl BarDropT {
    /// Both the light and the effect answer the same hit test, so what glows is what a drop would work on.
    unsafe fn offer(&self, has: bool, pt: &POINTL, e: *mut DROPEFFECT) {
        let bar = HWND(self.bar as *mut _);
        let h = hit_at(bar, pt);
        light(bar, h);
        rest_bring(bar, h);
        unsafe { *e = effect_of(has, h) };
    }

    /// Files dropped on an app's button open with that app (the shortcut's own arguments stay in front); a
    /// program or a shortcut dropped on the bar pins; Start takes what its own search takes.
    unsafe fn land(&self, o: Option<&IDataObject>, pt: &POINTL, e: *mut DROPEFFECT) {
        let bar = HWND(self.bar as *mut _);
        let h = hit_at(bar, pt);
        let files = hdrop_paths(o);
        unsafe { *e = effect_of(!files.is_empty(), h) };
        if files.is_empty() {
            return;
        }
        let quoted: Vec<String> = files.iter().map(|f| format!(r#""{f}""#)).collect();
        match h {
            NONE => {} // empty space: nothing of a file's is to happen there
            0 => {
                for f in &files {
                    fly::start_pin(f);
                }
                if !fly::is_open(fly::Kind::Start) {
                    fly::toggle(fly::Kind::Start);
                }
            }
            _ => {
                let (wins, pin) = BTNS.with_borrow(|b| b.get(h as usize).map(|b| (b.wins.clone(), b.pin))).unwrap_or_default();
                // the pin's shortcut is the app to open with (its target and its own arguments), else the running
                // app's exe
                let (target, args) = pin
                    .and_then(|i| PINS.with_borrow(|p| p.get(i).map(|p| (p.target.clone(), p.args.clone()))))
                    .filter(|(t, _)| !t.is_empty() && std::path::Path::new(t).is_file())
                    .unwrap_or_else(|| wins.first().map(|&w| (exe_of(w), String::new())).unwrap_or_default());
                if target.is_empty() {
                    return;
                }
                let joined = quoted.join(" ");
                let params = if args.is_empty() { joined } else { format!("{args} {joined}") };
                open_as(&wide(&target), &wide(&params));
            }
        }
        press(if h == NONE { 0 } else { h });
        InvalidateRect(bar.0, null(), 0);
    }
}

impl IDropTarget_Impl for BarDropT_Impl {
    fn DragEnter(&self, o: Ref<'_, IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> windows::core::Result<()> {
        let bar = HWND(self.bar as *mut _);
        unsafe { KillTimer(bar.0, 45) }; // a new drag: whatever rest the last one left pending says nothing about it
        DRAG_HIT.set(NONE);
        CANCEL_FRESH.set(true); // a new drag: its first press of the cancel button is a real one
        let has = unsafe { !hdrop_paths(o.ok().ok()).is_empty() };
        DRAG_HAS_FILES.set(has);
        unsafe {
            SetTimer(bar.0, 46, DRAG_TICK_MS, None); // the tick: the drag picture stays above the bar, the cancel is polled
            raise_drag_picture(); // the picture may already be under the bar from the slide that welcomed it
            self.offer(has, pt, e);
            if let (Some(h), Ok(obj)) = (&self.helper, o.ok()) {
                let p = POINT { x: pt.x, y: pt.y };
                let _ = h.DragEnter(bar, obj, &p, *e);
            }
        }
        Ok(())
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> windows::core::Result<()> {
        unsafe {
            self.offer(DRAG_HAS_FILES.get(), pt, e);
            if let Some(h) = &self.helper {
                let p = POINT { x: pt.x, y: pt.y };
                let _ = h.DragOver(&p, *e);
            }
        }
        Ok(())
    }
    fn DragLeave(&self) -> windows::core::Result<()> {
        DRAG_HAS_FILES.set(false);
        let bar = HWND(self.bar as *mut _);
        DRAG_HIT.set(NONE);
        unsafe {
            KillTimer(bar.0, 45); // the drag left the bar: no window comes up on its behalf
            KillTimer(bar.0, 46); // and the tick's picture and cancel work are done with it
        }
        unsafe { light(bar, NONE) };
        if let Some(h) = &self.helper {
            unsafe { let _ = h.DragLeave(); }
        }
        Ok(())
    }
    fn Drop(&self, o: Ref<'_, IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> windows::core::Result<()> {
        DRAG_HAS_FILES.set(false);
        DRAG_HIT.set(NONE);
        let bar = HWND(self.bar as *mut _);
        unsafe {
            KillTimer(bar.0, 45); // the drop itself decides what happens; the release ends the rest
            KillTimer(bar.0, 46);
        }
        if let (Some(h), Ok(obj)) = (&self.helper, o.ok()) {
            let p = POINT { x: pt.x, y: pt.y };
            unsafe { let _ = h.Drop(obj, &p, *e); }
        }
        unsafe { self.land(o.ok().ok(), pt, e) };
        unsafe { light(bar, NONE) }; // the pointer's own hover comes back with its next move
        Ok(())
    }
}

/// ShellExecuteW on `exe` with `params`, the way a shortcut's target with a dropped file is started.
unsafe fn open_as(exe: &[u16], params: &[u16]) {
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    unsafe {
        ShellExecuteW(None, windows::core::PCWSTR::null(), windows::core::PCWSTR(exe.as_ptr()), windows::core::PCWSTR(params.as_ptr()), windows::core::PCWSTR::null(), SW_SHOWNORMAL);
    }
}

thread_local! {
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}

/// Puts the drop target on the bar. OLE drag-and-drop needs the thread's COM to carry the OLE layer:
/// `RegisterDragDrop` answers E_OUTOFMEMORY when only `CoInitializeEx` ran (the bar's own start), so
/// `OleInitialize` is called here first — S_FALSE (COM was already an STA) is fine, and a failure leaves
/// the WM_DROPFILES path, which is kept alive below either way.
pub(crate) unsafe fn install(bar: *mut std::ffi::c_void) {
    let _ = OleInitialize(None);
    let helper: Option<IDropTargetHelper> = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok();
    let t: IDropTarget = BarDropT { bar: bar as isize, helper }.into();
    if RegisterDragDrop(HWND(bar), &t).is_ok() {
        INSTALLED.set(true);
    }
    // The fallback stays on no matter how the registration went: drops that carry no OLE (an elevated bar
    // refuses OLE drags from normal-rights apps) still arrive as WM_DROPFILES, and an elevated bar hears
    // them at all only once the messages are allowed through the integrity filter — as dnd::register did.
    windows_sys::Win32::UI::Shell::DragAcceptFiles(bar, 1);
    for msg in [windows_sys::Win32::UI::WindowsAndMessaging::WM_DROPFILES, 0x49 /* WM_COPYGLOBALDATA */] {
        windows_sys::Win32::UI::WindowsAndMessaging::ChangeWindowMessageFilterEx(bar as _, msg, windows_sys::Win32::UI::WindowsAndMessaging::MSGFLT_ALLOW, null_mut());
    }
}

pub(crate) unsafe fn uninstall(bar: *mut std::ffi::c_void) {
    if INSTALLED.take() {
        let _ = RevokeDragDrop(HWND(bar));
    }
}

thread_local! {
    // The drag hover of a bar that is no drop target (an elevated bar refuses OLE drags from normal-rights
    // apps): the bar and button the held mouse is over and since when; 0 = already brought forward (once per rest)
    static HOVER: Cell<(isize, i32, u64)> = const { Cell::new((0, NONE, 0)) };
    static OWN_PRESS: Cell<bool> = const { Cell::new(false) }; // a held click of our own on a bar is no drag
}

/// A held click of our own on a bar (a button drag, a pill press) is no file drag: the poll ignores it.
pub(crate) fn bar_press(down: bool) {
    OWN_PRESS.set(down);
    if down {
        HOVER.set((0, NONE, 0));
    }
}

/// A drag at rest on the button `h` of the bar `bar` (watched by the poll only: a drop target is asked by OLE
/// itself): its app comes forward, once per rest.
unsafe fn dwell(bar: isize, h: i32) {
    let now = GetTickCount64();
    let (was_bar, was, since) = HOVER.get();
    if was_bar != bar || h != was {
        HOVER.set((bar, h, now));
    } else if since != 0 && now.saturating_sub(since) >= BRING_REST_MS as u64 {
        HOVER.set((bar, h, 0));
        if h >= 1 {
            // The foreground window may be the source of a drag onto its own group. Skip it once, never cycle
            // while the drag stays put: the last window of the group the user had in front comes up, else the
            // button order.
            let front = GetForegroundWindow();
            let w = BTNS.with_borrow(|b| b.get(h as usize).and_then(|b| RECENT.with_borrow(|v| recent_pick(&b.wins, front, v))));
            if let Some(w) = w.filter(|&w| IsWindow(w) != 0 && GetForegroundWindow() != w) {
                bring_fast(w); // no restore confirmation on this thread: the tick that runs this must not stall
            }
        }
    }
}

/// Drag hover for a bar that is no OLE drop target (an elevated bar refuses OLE drags from normal-rights apps):
/// called on the language timer's tick, it watches the held mouse itself, so the bring still works at any
/// integrity level. A bar with a live drop target does not need this (OLE asks DragOver on every move).
pub(crate) unsafe fn poll() {
    if INSTALLED.get() {
        return;
    }
    let mut under: Option<(windows_sys::Win32::Foundation::HWND, bool)> = None;
    if GetAsyncKeyState(VK_LBUTTON as i32) >= 0 {
        OWN_PRESS.set(false); // the release can happen outside our windows
    } else if !OWN_PRESS.get() && BUTTON_DRAG.with_borrow(|d| d.is_none()) {
        // real pixels, whatever the monitor's scale: the second bar is a per-monitor window
        let ctx = windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(-4_isize as _);
        let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        let w = WindowFromPoint(p);
        windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(ctx);
        if w == BAR.load(Relaxed) as windows_sys::Win32::Foundation::HWND {
            under = Some((w, false));
        } else if second::is_bar(w) {
            under = Some((w, true));
        }
    }
    match under {
        Some((w, is_second)) => {
            let h = if is_second {
                second::button_at_cursor(w)
            } else {
                let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
                GetCursorPos(&mut p);
                let _ = windows_sys::Win32::Graphics::Gdi::ScreenToClient(w, &mut p);
                hit(w, p.x, p.y)
            };
            dwell(w as isize, h);
        }
        None => HOVER.set((0, NONE, 0)),
    }
}

/// Timer 45 on the bar (armed by `rest_bring`): the drag has rested on one app button, so its first window comes
/// forward. `DRAG_HIT` is fresh here: DragOver answers until the drag leaves, and DragLeave kills this timer.
pub(crate) unsafe fn bring_rest(bar: *mut std::ffi::c_void) {
    KillTimer(bar, 45);
    let h = DRAG_HIT.get();
    if h < 1 {
        return;
    }
    // The foreground window may be the source of a drag onto its own group. Skip it once, never cycle while
    // the drag stays put: the last window of the group the user had in front comes up, else the button order.
    let front = GetForegroundWindow();
    let w = BTNS.with_borrow(|b| b.get(h as usize).and_then(|b| RECENT.with_borrow(|v| recent_pick(&b.wins, front, v))));
    if let Some(w) = w.filter(|&w| IsWindow(w) != 0 && GetForegroundWindow() != w) {
        bring_fast(w); // no restore confirmation on this thread: the tick that runs this must not stall
    }
}

/// Timer 46 on the bar (armed in DragEnter, killed on DragLeave and Drop): while a drag is over the bar, the
/// shell's picture of it stays above the bar and the cancel button is polled. Runs while the pointer holds
/// still, which DragOver never sees.
pub(crate) unsafe fn drag_tick() {
    raise_drag_picture();
    cancel_check();
}

/// A drag is drawn by the shell on its own window (`SysDragImage`/`SysDragImage32`), and the bar answers every
/// slide and fullscreen transition by re-asserting topmost — among topmost windows the newest raise wins, so
/// the picture sinks under the bar and only the arrow survives. The tick puts the picture back on top; no drag
/// in the air means FindWindow misses the window and nothing happens.
unsafe fn raise_drag_picture() {
    for cls in ["SysDragImage32", "SysDragImage"] {
        let w = FindWindowW(wide(cls).as_ptr(), null());
        if !w.is_null() {
            SetWindowPos(w, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            break;
        }
    }
}

/// The cancel button over the bar (`Opt::DragCancel`: the right one by default, the middle one or never as
/// chosen in Bar settings → Windows). The drag loop holds the mouse, so a press never reaches the bar as a
/// message: it is polled here on the tick, and a press ends the drag the way Esc does — the key is sent for it.
unsafe fn cancel_check() {
    let set = opt(Opt::DragCancel);
    if set == 2 {
        return; // the cancel is off
    }
    let vk = if set == 1 { VK_MBUTTON } else { VK_RBUTTON };
    if GetAsyncKeyState(vk as i32) >= 0 {
        CANCEL_FRESH.set(true); // the button is up: its next press is a real one
        return;
    }
    if !CANCEL_FRESH.replace(false) {
        return; // this press already sent its Esc
    }
    keybd_event(VK_ESCAPE as u8, 0, 0, 0);
    keybd_event(VK_ESCAPE as u8, 0, KEYEVENTF_KEYUP, 0);
}
