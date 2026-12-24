//! topbar: tray (split out of main.rs; shares its items through `super::*`).
use super::*;

thread_local! {
    pub(super) static SH_MSG: Cell<u32> = const { Cell::new(0) }; // "SHELLHOOK": window events for the shell (we are the shell hook window without explorer)
    static NOTIFY: Cell<HWND> = const { Cell::new(null_mut()) }; // the host's "TrayNotifyWnd" child, as in Explorer's taskbar
    static WATCHED: Cell<u32> = const { Cell::new(0) }; // the explorer process watch_explorer waits on
    static HOST_WAIT: Cell<(u64, bool)> = const { Cell::new((0, false)) }; // host gone: give up waiting at (ms), explorer ready last tick
}

/// Our own Shell_TrayWnd (hidden, topmost, so apps find it before explorer's): apps register their tray icons here.
pub(super) unsafe fn create_host() {
    let (hi, tc) = (GetModuleHandleW(null()), wide("Shell_TrayWnd"));
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(tray_proc), hInstance: hi, lpszClassName: tc.as_ptr(), ..zeroed() }); // again after explorer_gone: fails, the class stays
    let host = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, tc.as_ptr(), null(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), hi, null());
    HOST.set(host);
    HOST_HWND.store(host as isize, Relaxed);
    // The bar may run elevated while apps and explorer do not; UIPI would drop their messages to us (icon data).
    for m in [WM_COPYDATA, SET_OVERLAY, DESKTOP_SWIPE, SH_MSG.get()] {
        ChangeWindowMessageFilterEx(host, m, MSGFLT_ALLOW, null_mut());
    }
    // ITaskbarList::HrInit reads the task band from this property of the first Shell_TrayWnd, which is ours: without it
    // HrInit failed (E_NOTIMPL) for every app while the bar ran. DeleteTab / AddTab then come here (tray_proc).
    SetPropW(host, wide("TaskbandHWND").as_ptr(), host);
}

/// Posts EXPLORER_GONE to the bar when the process that owns explorer's taskbar `tray` ends (crash, killed, signed out).
pub(super) unsafe fn watch_explorer(bar: HWND, tray: HWND) {
    let pid = if tray.is_null() { 0 } else { window_pid(tray) };
    if pid == 0 || WATCHED.replace(pid) == pid {
        return;
    }
    use windows_sys::Win32::System::Threading::{INFINITE, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    let p = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
    if p.is_null() {
        return;
    }
    let (p, bar) = (p as usize, bar as usize);
    thread::spawn(move || unsafe {
        WaitForSingleObject(p as HANDLE, INFINITE);
        CloseHandle(p as HANDLE);
        PostMessageW(bar as HWND, EXPLORER_GONE, 0, 0);
    });
}

/// Explorer's process ended, and Winlogon starts a new one at once. That one becomes the shell only in part when it finds
/// our Shell_TrayWnd before its own: windows opened from then on got no virtual desktop (GetWindowDesktopId failed with
/// TYPE_E_ELEMENTNOTFOUND) and showed on every desktop. Like at sign-in (wait_for_explorer), the host is gone until the new
/// Explorer is the shell with its taskbar up, or 15 s have passed; at once when no Explorer is coming (rs-shell lent it).
pub(super) unsafe fn explorer_gone(bar: HWND) {
    if CLOSING.load(Relaxed) {
        return;
    }
    WATCHED.set(0);
    let host = HOST.replace(null_mut());
    HOST_HWND.store(0, Relaxed);
    if host.is_null() {
        return;
    }
    DestroyWindow(host); // and its TrayNotifyWnd child
    NOTIFY.set(null_mut());
    if !winrust_common::settings::explorer_comes() {
        create_host();
        announce();
        return;
    }
    HOST_WAIT.set((now_ms() + 15_000, false));
    SetTimer(bar, HOST_TIMER, 500, None);
}

/// HOST_TIMER: the host comes back once the new Explorer was ready on two ticks in a row (it may still be starting up when
/// its taskbar appears), and the apps register their icons with us again.
pub(super) unsafe fn host_back(bar: HWND) {
    if CLOSING.load(Relaxed) {
        KillTimer(bar, HOST_TIMER);
        return;
    }
    let (due, was) = HOST_WAIT.get();
    let ready = winrust_common::settings::explorer_ready();
    HOST_WAIT.set((due, ready));
    if !(ready && was) && now_ms() < due {
        return;
    }
    KillTimer(bar, HOST_TIMER);
    create_host();
    announce();
}

/// Tears down our Shell_TrayWnd host while handing the shell back to Explorer (or on exit).
pub(super) unsafe fn release_host(bar: HWND) {
    KillTimer(bar, HOST_TIMER);
    WATCHED.set(0);
    let host = HOST.replace(null_mut());
    HOST_HWND.store(0, Relaxed);
    if !host.is_null() {
        DestroyWindow(host);
    }
    NOTIFY.set(null_mut());
}

/// Restores our Shell_TrayWnd host after a failed or timed-out Explorer handoff.
pub(super) unsafe fn restore_host() {
    if HOST.get().is_null() {
        create_host();
        announce();
    }
}

/// The tray part of the bar in its client coordinates: from the first tray icon to the end of the clock (`span`, along the
/// bar), across the whole bar, like Explorer's TrayNotifyWnd.
fn notify_rect(span: (i32, i32), client: RECT, vertical: bool) -> RECT {
    if vertical {
        RECT { left: client.left, top: span.0, right: client.right, bottom: span.1 }
    } else {
        RECT { left: span.0, top: client.top, right: span.1, bottom: client.bottom }
    }
}

/// Apps that place their tray menu by the taskbar window itself (the rectangle of "Shell_TrayWnd" or of its "TrayNotifyWnd"
/// child) found a hidden 0×0 window in the screen's corner and opened the menu at the top left (Logitech G Hub, #804). The
/// host stays hidden but takes the bar's rectangle, and a TrayNotifyWnd child the tray's. Once a second, with the re-raise.
pub(crate) unsafe fn sync_host() {
    let (host, bar) = (HOST.get(), BAR.load(Relaxed) as HWND);
    if host.is_null() {
        return; // gone while a new explorer starts (explorer_gone)
    }
    let (mut r, mut c) = (RECT::default(), RECT::default());
    if GetWindowRect(bar, &mut r) == 0 || GetClientRect(bar, &mut c) == 0 {
        SetWindowPos(host, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        return;
    }
    // explorer re-raises its own Shell_TrayWnd now and then; ours must stay in front so apps keep finding it first
    SetWindowPos(host, HWND_TOPMOST, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
    if NOTIFY.get().is_null() {
        let (hi, class) = (GetModuleHandleW(null()), wide("TrayNotifyWnd"));
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: hi, lpszClassName: class.as_ptr(), ..zeroed() });
        NOTIFY.set(CreateWindowExW(0, class.as_ptr(), null(), WS_CHILD, 0, 0, 0, 0, host, null_mut(), hi, null()));
        if NOTIFY.get().is_null() {
            return;
        }
    }
    let l = layout(if vert() { c.bottom } else { c.right });
    let n = notify_rect((l.apps.0, l.clock.1), c, vert());
    SetWindowPos(NOTIFY.get(), null_mut(), n.left, n.top, n.right - n.left, n.bottom - n.top, SWP_NOZORDER | SWP_NOACTIVATE);
}

/// First top-level window of the class that is not our own tray host (explorer's real taskbar).
pub(crate) unsafe fn find_other(class: &str) -> HWND {
    let (c, own, mut h) = (wide(class), HOST_HWND.load(Relaxed) as HWND, null_mut());
    loop {
        h = FindWindowExW(null_mut(), h, c.as_ptr(), null());
        if h.is_null() || h != own {
            return h;
        }
    }
}

/// Explorer's taskbars: the primary first (may be null), then one per other monitor. All of them: a second monitor's taskbar
/// left visible made every tick re-hide the others, which explorer then showed again (5 Hz flicker, #252).
pub(crate) unsafe fn tray() -> Vec<HWND> {
    let (c, own, mut h, mut v) = (wide("Shell_SecondaryTrayWnd"), HOST_HWND.load(Relaxed) as HWND, null_mut(), vec![find_other("Shell_TrayWnd")]);
    loop {
        h = FindWindowExW(null_mut(), h, c.as_ptr(), null());
        if h.is_null() {
            return v;
        }
        if h != own {
            v.push(h);
        }
    }
}

/// Some apps allocate a fresh icon ID on every TaskbarCreated. Retry only missing windows (#552, #799).
unsafe extern "system" fn ask_missing(h: HWND, msg: LPARAM) -> i32 {
    if !TAPPS.with_borrow(|t| t.iter().any(|x| x.hwnd == h && x.pid == window_pid(h))) {
        PostMessageW(h, msg as u32, 0, 0);
    }
    1
}

pub(crate) unsafe fn announce() {
    let msg = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
    if HOST.get().is_null() || TAPPS.with_borrow(|t| t.is_empty()) {
        PostMessageW(HWND_BROADCAST, msg, 0, 0); // handing back to Explorer, or starting fresh
    } else {
        EnumWindows(Some(ask_missing), msg as LPARAM);
    }
}

pub(crate) fn hide_onedrive() -> bool {
    // topbar.cfg sits next to the exe (the launcher writes it); no file or no line = OneDrive hidden
    std::env::current_exe().ok().and_then(|e| std::fs::read_to_string(e.with_file_name("topbar.cfg")).ok()).is_none_or(|c| !c.contains("hide_onedrive=0"))
}

/// Explorer's volume, network and power icons ({7820AE73/74/75-23E3-4229-82C1-E41CB67D5B9C}): the bar draws those itself.
/// Its other icons (printer queue, Safely Remove Hardware, microphone in use) stay (#127).
fn own_icon(guid: &[u8; 16]) -> bool {
    matches!(guid[0], 0x73..=0x75) && guid[1..] == [0xAE, 0x20, 0x78, 0xE3, 0x23, 0x29, 0x42, 0x82, 0xC1, 0xE4, 0x1C, 0xB6, 0x7D, 0x5B, 0x9C]
}

/// WM_COPYDATA (dwData 1) from Shell_NotifyIcon: u32 magic, u32 NIM_*, then the platform-neutral NOTIFYICONDATA
/// (32-bit handles): hWnd@12 uID@16 uFlags@20 callback@24 hIcon@28 dwState@288 mask@292 version@808 guid@944.
pub(crate) const TRAY_DATA: usize = 964;

/// The process that owns a window, 0 when it is gone.
unsafe fn window_pid(h: HWND) -> u32 {
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    pid
}

/// A GUID icon belongs to the process that registered it, as in Explorer: another process may not re-bind it while the
/// owner is alive. Shell_NotifyIcon puts nid.hWnd in WM_COPYDATA wParam, which is 0 for GUID-only updates (H.NotifyIcon),
/// so ownership can only be checked when the message names a window. A GUID whose owner window is gone is free again.
unsafe fn owns_guid(x: &TIcon, h: HWND) -> bool {
    if h.is_null() {
        return true; // GUID-only update: no window to check
    }
    let pid = window_pid(h);
    pid != 0 && (x.pid == pid || (!x.hwnd.is_null() && window_pid(x.hwnd) == 0))
}

/// Any process may send this (the bar lets WM_COPYDATA through UIPI), so a short payload is dropped here as well as by the
/// caller: with panic = "abort" one bad slice would end the bar (#423). Tells `(accepted, changed)`: what Shell_NotifyIcon
/// answers its caller, and whether what the bar draws changed (an icon added, removed or replaced, or its visibility), so
/// the caller repaints at once: apps flash their tray icon by toggling NIM_MODIFY, which a one-second tick cannot
/// show (#545). Accepted is false for a request the bar cannot carry out, above all NIM_MODIFY of an icon that was never
/// added: a tray library that first tries to modify and only then adds trusts Shell_NotifyIcon's answer and would
/// otherwise never add its icon.
pub(crate) unsafe fn tray_msg(d: &[u8]) -> (bool, bool) {
    if d.len() < TRAY_DATA {
        return (false, false);
    }
    let u = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    let (op, flags, uid) = (u(4), u(20), u(16));
    let h = u(12) as i32 as isize as HWND;
    let guid: [u8; 16] = if flags & 0x20 != 0 { d[944..960].try_into().unwrap() } else { [0; 16] };
    if op == 0 && h.is_null() {
        return (false, false); // NIM_ADD without a callback window: a click would post to topbar's own message queue
    }
    let mut changed = false;
    let ok = TAPPS.with_borrow_mut(|t| {
        // A GUID icon is identified by its GUID alone: H.NotifyIcon (Wave Link) sends modify, set version and delete
        // with hWnd = 0 and uID = 0. Without a GUID, window and id identify the icon.
        let pos = if guid != [0; 16] {
            t.iter().position(|x| x.guid == guid)
        } else {
            t.iter().position(|x| x.hwnd == h && x.uid == uid && x.guid == guid)
        };
        if guid != [0; 16] && pos.is_some_and(|i| !owns_guid(&t[i], h)) {
            return false; // another process's GUID icon: refuse instead of pretending it worked
        }
        match (op, pos) {
            (2, Some(i)) => {
                DestroyIcon(t.remove(i).icon);
                changed = true;
                true
            }
            (2, None) => true, // deleting an icon that is not there: nothing to do, nothing to report
            (4, Some(i)) => {
                t[i].ver = u(808);
                true
            }
            (0 | 1, _) => {
                let i = match pos {
                    Some(i) => i,
                    None if op == 1 => return false, // modify of an icon we never saw: fail so the app adds it
                    None => {
                        let exe = exe_of(h);
                        let n = exe.rsplit('\\').next().unwrap_or("");
                        if (n == "explorer.exe" && own_icon(&guid)) || n == "topbar.exe" || (n == "onedrive.exe" && hide_onedrive()) {
                            return true; // the system's own icons are drawn by the bar itself; report success so they don't retry
                        }
                        // TaskbarCreated can change the window (#799). Intel Graphics Software also
                        // re-registers its single icon with a new uid on the same window.
                        let pid = window_pid(h);
                        if let Some(j) = t.iter().position(|x| {
                            let intel = n == "intelgraphicssoftware.exe" && x.hwnd == h && x.pid == pid;
                            pid != 0 && x.guid == guid && (x.uid == uid || intel) && window_pid(x.hwnd) == pid
                        }) {
                            j
                        } else {
                            t.push(TIcon { hwnd: h, uid, guid, pid, icon: null_mut(), cb: 0, ver: 0, hidden: false, tip: String::new(), key: n.to_string() });
                            changed = true;
                            t.len() - 1
                        }
                    }
                };
                let x = &mut t[i];
                if !h.is_null() {
                    // the owner recreated its window: NIM_ADD or NIM_MODIFY carries the new handle
                    x.hwnd = h;
                    x.uid = uid;
                }
                if flags & 1 != 0 {
                    x.cb = u(24);
                }
                if flags & 2 != 0 {
                    // hIcon = 0 is the off half of a blink, not a no-op (#622)
                    let raw = u(28) as i32 as isize as HICON;
                    let ic = if raw.is_null() { null_mut() } else { CopyIcon(raw) };
                    match tray_icon::icon_frame(!x.icon.is_null(), raw.is_null(), !ic.is_null()) {
                        tray_icon::IconFrame::Clear => {
                            DestroyIcon(x.icon);
                            x.icon = null_mut();
                            changed = true;
                        }
                        tray_icon::IconFrame::Show => {
                            if !x.icon.is_null() {
                                DestroyIcon(x.icon);
                            }
                            x.icon = ic;
                            changed = true;
                        }
                        tray_icon::IconFrame::Keep => {}
                    }
                }
                if flags & 4 != 0 {
                    let w: Vec<u16> = d[32..288].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
                    let tip = String::from_utf16_lossy(&w);
                    if x.tip != tip {
                        x.tip = tip;
                        changed = true;
                    }
                }
                if flags & 8 != 0 && u(292) & 1 != 0 {
                    let hidden = u(288) & 1 != 0; // NIS_HIDDEN
                    if x.hidden != hidden {
                        x.hidden = hidden;
                        changed = true;
                    }
                }
                true
            }
            _ => true,
        }
    });
    (ok, changed)
}

/// WM_COPYDATA (dwData 0) from SHAppBarMessage: dwMessage at 0x28, then the handle to shell32's shared copy of the caller's
/// APPBARDATA and the caller's pid: 8-byte handle at 0x30 + pid at 0x38 on x64 (0x40 bytes), WoW64 0x38 bytes with the
/// handle at 0x2C and the pid at 0x30.
fn appbar_request(d: &[u8]) -> Option<(u32, usize, u32)> {
    if d.len() < 0x34 {
        return None;
    }
    let u = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    if d.len() >= 0x40 {
        Some((u(0x28), u64::from_le_bytes(d[0x30..0x38].try_into().unwrap()) as usize, u(0x38)))
    } else {
        Some((u(0x28), u(0x2C) as usize, u(0x30)))
    }
}

/// The taskbar strip the bar itself occupies on its monitor, for ABM_GETTASKBARPOS.
unsafe fn taskbar_strip() -> (u32, RECT) {
    let [l, t, r, b] = crate::barmon::rect();
    let (cx, cy, h) = (r - l, b - t, bar_h());
    if vert() {
        if i18n::style::side() == i18n::style::Side::Left {
            (ABE_LEFT, RECT { left: l, top: t, right: l + h, bottom: t + cy })
        } else {
            (ABE_RIGHT, RECT { left: l + cx - h, top: t, right: l + cx, bottom: t + cy })
        }
    } else if at_top() {
        (ABE_TOP, RECT { left: l, top: t, right: l + cx, bottom: t + h })
    } else {
        let bottom = t + cy - dock_gap();
        (ABE_BOTTOM, RECT { left: l, top: bottom - h, right: l + cx, bottom })
    }
}

/// Answers SHAppBarMessage(ABM_GETTASKBARPOS) when explorer's taskbar is not there (rs-shell). Apps that only add their
/// tray icon when a taskbar exists (walk's NotifyIcon: Tailscale, #471) otherwise never call NIM_ADD. The reply goes into
/// shell32's shared copy of the caller's APPBARDATA: uEdge at 0x0C, rc at 0x10. SHLockShared/SHUnlockShared map it.
unsafe fn appbar_answer(d: &[u8]) -> LRESULT {
    let Some((msg, h, pid)) = appbar_request(d) else { return 0 };
    if msg != ABM_GETTASKBARPOS || h == 0 || pid == 0 {
        return 0;
    }
    let lib = LoadLibraryW(wide("shlwapi.dll").as_ptr());
    if lib.is_null() {
        return 0;
    }
    let (Some(lock), Some(unlock)) = (GetProcAddress(lib, c"SHLockShared".as_ptr().cast()), GetProcAddress(lib, c"SHUnlockShared".as_ptr().cast())) else {
        return 0;
    };
    let lock: unsafe extern "system" fn(HANDLE, u32) -> *mut core::ffi::c_void = std::mem::transmute(lock);
    let unlock: unsafe extern "system" fn(*mut core::ffi::c_void) -> i32 = std::mem::transmute(unlock);
    let p = lock(h as HANDLE, pid);
    if p.is_null() {
        return 0;
    }
    let (edge, rc) = taskbar_strip();
    let base = p as *mut u8;
    base.add(0x0C).cast::<u32>().write_unaligned(edge);
    for (i, v) in [rc.left, rc.top, rc.right, rc.bottom].into_iter().enumerate() {
        base.add(0x10 + i * 4).cast::<i32>().write_unaligned(v);
    }
    unlock(p);
    1
}

/// WM_COPYDATA (dwData 3) from Shell_NotifyIconGetRect: u32 magic, u32 op, size, pad, hWnd@16 uID@20 guid@24.
/// Op 1 wants the icon's left / top, op 2 its width / height, packed in one LRESULT.
fn icon_query(d: &[u8]) -> Option<(u32, isize, u32, [u8; 16])> {
    let u = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    (d.len() >= 40).then(|| (u(4), u(16) as i32 as isize, u(20), d[24..40].try_into().unwrap()))
}

pub(super) fn tray_px() -> i32 {
    match crate::opt(Opt::TrayIconPx) {
        0 => 16,
        v => v.clamp(16, 22) as i32, // the slot is 24 wide
    }
}

pub(super) fn main_icon_bounds(client: RECT, along: i32) -> RECT {
    let size = sc(tray_px());
    let offset = (sc(24) - size) / 2;
    let (left, top) = if vert() {
        (client.right / 2 - size / 2, along + offset)
    } else {
        (along + offset, client.bottom / 2 - size / 2)
    };
    RECT { left, top, right: left + size, bottom: top + size }
}

pub(super) fn overflow_icon_bounds(slot: usize, cols: usize) -> RECT {
    let size = fly_px(tray_px());
    let left = fly_px(8) + (slot % cols) as i32 * fly_px(FCELL) + fly_px(19) - size / 2;
    let top = fly_px(8) + (slot / cols) as i32 * fly_px(FCELL) + fly_px(18) - size / 2;
    RECT { left, top, right: left + size, bottom: top + size }
}

unsafe fn client_bounds(window: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    (IsWindowVisible(window) != 0 && GetClientRect(window, &mut rect) != 0).then_some(rect)
}

unsafe fn screen_bounds(window: HWND, rect: RECT) -> Option<RECT> {
    let mut origin = POINT::default();
    let moved = ClientToScreen(window, &mut origin);
    (moved != 0).then_some(RECT {
        left: rect.left + origin.x, top: rect.top + origin.y,
        right: rect.right + origin.x, bottom: rect.bottom + origin.y,
    })
}

unsafe fn drawn_icon_bounds(index: usize) -> Option<RECT> {
    let slot = bar_idx().iter().position(|&i| i == index);
    let bar = BAR.load(Relaxed) as HWND;
    let main = client_bounds(bar).and_then(|client| {
        let axis = if vert() { client.bottom } else { client.right };
        let tray_start = layout(axis).apps.0;
        let along = tray_start + sc(24) * slot.map_or(0, |i| i as i32 + 1);
        screen_bounds(bar, main_icon_bounds(client, along))
    });
    let fly = TRAYFLY.get();
    let overflow = if slot.is_none() && IsWindowVisible(fly) != 0 {
        let icons = over_idx();
        icons.iter().position(|&i| i == index)
            .and_then(|i| screen_bounds(fly, overflow_icon_bounds(i, icons.len().min(6))))
    } else { None };

    let primary = if slot.is_some() { main } else { overflow };
    let mut secondary = second::tray_icon_rects(index).into_iter()
        .filter_map(|(window, rect)| screen_bounds(window, rect));
    let first = primary.or_else(|| secondary.next());
    // An icon can be pinned to several monitors. Under the pointer, prefer that copy.
    let (x, y) = cursor();
    first.into_iter().chain(secondary).find(|r| {
        x >= r.left && x < r.right && y >= r.top && y < r.bottom
    }).or(first).or(main) // an icon in a collapsed overflow falls back to the chevron
}

/// Tauri and other trays use the drawn rectangle to anchor menus (#316).
/// An unrecognized icon can still be resolved by the real Explorer taskbar.
unsafe fn icon_rect(d: &[u8]) -> Option<LRESULT> {
    let (op, h, uid, guid) = icon_query(d)?;
    let index = TAPPS.with_borrow(|t| t.iter().position(|x| !x.hidden && if guid != [0; 16] {
        x.guid == guid
    } else {
        x.hwnd as isize == h && x.uid == uid
    }))?;
    let rect = drawn_icon_bounds(index)?;
    let (a, b) = match op {
        1 => (rect.left, rect.top),
        2 => (rect.right - rect.left, rect.bottom - rect.top),
        _ => return None,
    };
    Some(((a as u32 & 0xffff) | (b as u32) << 16) as i32 as LRESULT)
}

/// What ITaskbarList asks of the task band, applied to `skip`: DeleteTab (HSHELL_WINDOWDESTROYED for a window that lives
/// on) takes the window's button away, AddTab (HSHELL_WINDOWCREATED) gives it back. Closed windows are forgotten.
/// true = the window's button comes or goes.
fn taskband(skip: &mut Vec<HWND>, code: WPARAM, w: HWND, alive: impl Fn(HWND) -> bool) -> bool {
    skip.retain(|&x| alive(x));
    let had = skip.contains(&w);
    match code {
        2 if !had && alive(w) => skip.push(w),
        1 if had => skip.retain(|&x| x != w),
        _ => return false,
    }
    true
}

pub(crate) unsafe extern "system" fn tray_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == SET_OVERLAY {
        set_overlay(wp as HWND, lp as HICON);
        return 0;
    }
    if msg != 0 && msg == SH_MSG.get() {
        // ITaskbarList on the task band we named in TaskbandHWND. Tauri's skipTaskbar works this way, and Tauri sends it again
        // when the bar announces itself (TaskbarCreated), so a restarted bar learns it too.
        if SKIP.with_borrow_mut(|s| taskband(s, wp, lp as HWND, |x| IsWindow(x) != 0)) {
            let bar = BAR.load(Relaxed) as HWND;
            if !bar.is_null() && !WIN_DIRTY.replace(true) {
                SetTimer(bar, 8, 30, None);
            }
        }
        return 0;
    }
    if msg == WM_COPYDATA {
        let c = &*(lp as *const Cds);
        if c.dw == 1 && c.cb as usize >= TRAY_DATA && !c.p.is_null() {
            let (ok, changed) = tray_msg(std::slice::from_raw_parts(c.p, c.cb as usize));
            second::invalidate(); // the icons kept on the other monitors' bars
            if changed {
                crate::icon_contrast::clear_cache(); // replaced or removed icons may free handles the next icon reuses
                let bar = BAR.load(Relaxed) as HWND;
                if IsWindowVisible(TRAYFLY.get()) != 0 {
                    fly_refresh(); // startup apps can add another row while the overflow is open
                } else if !bar.is_null() {
                    super::repaint_if_changed(bar, false);
                }
            }
            return ok as LRESULT;
        }
        if c.dw == 3 && c.cb >= 40 && !c.p.is_null() {
            if let Some(r) = icon_rect(std::slice::from_raw_parts(c.p, c.cb as usize)) {
                return r;
            }
        }
        // SHAppBarMessage (our own bar's work-area reservation, ABM_SETSTATE...) also goes to "Shell_TrayWnd": hand it to explorer's
        // with a timeout: a hung explorer must not freeze the bar. Without explorer's taskbar (rs-shell), answer the bar position
        // ourselves: nobody else does.
        let other = find_other("Shell_TrayWnd");
        if !other.is_null() {
            let mut r = 0usize;
            SendMessageTimeoutW(other, msg, wp, lp, SMTO_ABORTIFHUNG, 2000, &mut r);
            return r as LRESULT;
        }
        if c.dw == 0 && c.cb >= 0x34 && !c.p.is_null() {
            return appbar_answer(std::slice::from_raw_parts(c.p, c.cb as usize));
        }
        return 0;
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

thread_local! {
    static LAST_CLICK: Cell<(usize, u32, u32)> = const { Cell::new((0, 0, 0)) }; // (icon window, icon id, tick) of the last left click
}

/// Posts the same messages explorer would for a click on the icon; the app shows its own window or menu.
pub(crate) unsafe fn tray_click(t: (HWND, u32, u32, u32), left: bool) {
    let (hwnd, uid, cb, ver) = t;
    if cb == 0 || hwnd.is_null() {
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    AllowSetForegroundWindow(pid); // so the app can bring its popup menu to the front
    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    let post = |ev: u32| {
        if ver >= 4 {
            PostMessageW(hwnd, cb, ((pt.x as u32 & 0xffff) | (pt.y as u32) << 16) as usize, (ev | (uid & 0xffff) << 16) as isize);
        } else {
            PostMessageW(hwnd, cb, uid as usize, ev as isize);
        }
    };
    // what Explorer sends: the raw button messages always, plus NIN_SELECT / WM_CONTEXTMENU from version 3 on
    // (Explorer sends these for version 3 icons too, and icons that only show their menu on WM_CONTEXTMENU missed
    // the right click when it was sent only for version 4). Many apps open only on the button-up or the double click
    // (Steam), so NIN_SELECT alone left them dead (#115).
    let now = windows_sys::Win32::System::SystemInformation::GetTickCount();
    let prev = if left { LAST_CLICK.replace((hwnd as usize, uid, now)) } else { (0, 0, 0) };
    let double = left && (prev.0, prev.1) == (hwnd as usize, uid) && now.wrapping_sub(prev.2) <= GetDoubleClickTime();
    if double {
        LAST_CLICK.set((0, 0, 0)); // a third click starts a new pair
    }
    match (left, ver >= 3) {
        (true, v3) => {
            [WM_LBUTTONDOWN, WM_LBUTTONUP].into_iter().for_each(post);
            if v3 { post(0x400); } // NIN_SELECT
            if double { post(WM_LBUTTONDBLCLK); }
        }
        (false, v3) => {
            [WM_RBUTTONDOWN, WM_RBUTTONUP].into_iter().for_each(post);
            if v3 { post(WM_CONTEXTMENU); }
        }
    }
}

/// Indices into TAPPS of the icons kept on the bar; the rest live in the chevron flyout ("every icon" keeps none there).
pub(crate) fn bar_idx() -> Vec<usize> {
    let shown = SHOWN.with_borrow(|s| s.clone());
    let all = i18n::style::tray_all();
    TAPPS.with_borrow(|t| {
        let mut v: Vec<usize> = t.iter().enumerate().filter(|(_, x)| !x.hidden && (all || shown.as_ref().is_some_and(|s| s.contains(&x.key)))).map(|(i, _)| i).collect();
        // the saved list is also the order (#821); icons not in it keep the order they registered in, after the others
        v.sort_by_key(|&i| shown.as_ref().and_then(|s| s.iter().position(|k| *k == t[i].key)).unwrap_or(usize::MAX));
        v
    })
}

/// Puts `key` where `target` is: before it when moving left, after it when moving right.
fn move_key(list: &mut Vec<String>, key: &str, target: &str) {
    let find = |l: &[String], k: &str| l.iter().position(|x| x == k);
    let (Some(from), Some(to)) = (find(list, key), find(list, target)) else { return };
    let k = list.remove(from);
    list.insert(to, k);
}

/// A tray icon dragged onto another one on the bar.
pub(crate) fn drag_shown(key: &str, target: &str) {
    let mut cur = SHOWN.with_borrow(|s| s.clone()).unwrap_or_default();
    // "show every icon": what is on the bar need not be in the list yet
    let keys: Vec<String> = TAPPS.with_borrow(|t| bar_idx().into_iter().map(|i| t[i].key.clone()).collect());
    for k in keys {
        if !cur.contains(&k) {
            cur.push(k);
        }
    }
    move_key(&mut cur, key, target);
    let _ = std::fs::write(appdata_file("topbar-tray.txt"), cur.join("\n"));
    SHOWN.set(Some(cur));
}

/// Windows 11 keeps a "show on the taskbar" choice per icon (Settings, Personalization, Taskbar, other system tray icons):
/// the bar starts from it until the user makes choices of their own here. Exe names, lowercase, as `TIcon::key`.
/// Windows 10 has only the global "Always show all icons", which `style::tray_all` follows.
pub(crate) fn windows_promoted() -> Option<Vec<String>> {
    if !winrust_common::win11() {
        return None;
    }
    use winrust_common::reg;
    const KEY: &str = r"HKCU\Control Panel\NotifyIconSettings";
    let shown: Vec<String> = reg::subkeys(KEY)
        .into_iter()
        .map(|id| format!(r"{KEY}\{id}"))
        .filter(|k| reg::get_dword(k, "IsPromoted") == Some(1))
        .filter_map(|k| reg::get_text(&k, "ExecutablePath"))
        .filter_map(|p| p.rsplit('\\').next().map(str::to_lowercase))
        .collect();
    (!shown.is_empty()).then_some(shown)
}
/// True when the chevron has something to show: at least one tray icon lives only in its flyout.
pub(crate) fn chevron_shown() -> bool {
    !over_idx().is_empty()
}

/// Bar slots of the tray: the icons kept on the bar, plus the chevron when it is shown.
pub(crate) fn tray_count() -> usize {
    bar_idx().len() + usize::from(chevron_shown())
}

/// Bar slot of tray icon `k` (0-based among the icons kept on the bar): the chevron takes slot 0 when it is shown.
pub(crate) fn tray_slot(k: usize, chevron: bool) -> usize {
    k + usize::from(chevron)
}

/// Indices into TAPPS of the icons only the flyout shows (everything not kept on the bar).
pub(crate) fn over_idx() -> Vec<usize> {
    let bar = bar_idx();
    TAPPS.with_borrow(|t| (0..t.len()).filter(|i| !t[*i].hidden && !bar.contains(i)).collect())
}

/// Adds `key` to the shown list, or removes it when it is already there.
pub(crate) fn flip_shown(cur: &mut Vec<String>, key: &str) {
    match cur.iter().position(|k| k == key) {
        Some(p) => drop(cur.remove(p)),
        None => cur.push(key.to_string()),
    }
}

/// Back to the icons a fresh install keeps on the bar.
pub(crate) fn reset_shown() {
    let _ = std::fs::remove_file(appdata_file("topbar-tray.txt"));
    SHOWN.set(windows_promoted());
}

pub(crate) fn toggle_shown(key: &str) {
    let mut cur = SHOWN.with_borrow(|s| s.clone()).unwrap_or_else(|| TAPPS.with_borrow(|t| bar_idx().into_iter().map(|i| t[i].key.clone()).collect()));
    flip_shown(&mut cur, key);
    let _ = std::fs::write(appdata_file("topbar-tray.txt"), cur.join("\n"));
    SHOWN.set(Some(cur));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chevron_takes_a_slot_only_when_it_has_icons_to_show() {
        assert_eq!(tray_slot(0, true), 1); // chevron first, icon after it
        assert_eq!(tray_slot(0, false), 0); // nothing hidden: the first kept icon starts at the edge
        assert_eq!(tray_slot(2, false), 2);
    }

    #[test]
    fn single_kept_icon_without_hidden_icons_stays_inside_its_one_slot() {
        let prior_shown = SHOWN.replace(Some(vec!["deepseek.exe".into()]));
        let prior_apps = TAPPS.replace(vec![TIcon {
            hwnd: null_mut(),
            uid: 1,
            guid: [0; 16],
            pid: 0,
            icon: null_mut(),
            cb: 0,
            ver: 0,
            hidden: false,
            tip: "DeepSeek Harness".into(),
            key: "deepseek.exe".into(),
        }]);
        assert!(!chevron_shown());
        assert_eq!(tray_count(), 1);
        assert_eq!(tray_slot(0, chevron_shown()), 0);
        // Hit-testing maps slot 0 to TAPP + 1 when the chevron is absent; tip_cx must map it back to slot 0.
        assert_eq!((1 - i32::from(!chevron_shown())).max(0), 0);
        SHOWN.set(prior_shown);
        TAPPS.set(prior_apps);
    }

    #[test]
    fn the_notify_window_spans_the_tray_to_the_clock_across_the_bar() {
        let bar = RECT { left: 0, top: 0, right: 1920, bottom: 48 };
        let n = notify_rect((1500, 1900), bar, false);
        assert_eq!((n.left, n.top, n.right, n.bottom), (1500, 0, 1900, 48));
        let side = RECT { left: 0, top: 0, right: 56, bottom: 1080 }; // a bar on the left or right edge runs downwards
        let n = notify_rect((700, 1060), side, true);
        assert_eq!((n.left, n.top, n.right, n.bottom), (0, 700, 56, 1060));
    }

    #[test]
    fn a_dragged_icon_takes_the_targets_place() {
        let mut v: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        move_key(&mut v, "a", "c");
        assert_eq!(v, ["b", "c", "a"]);
        move_key(&mut v, "a", "b");
        assert_eq!(v, ["a", "b", "c"]);
        move_key(&mut v, "a", "gone");
        assert_eq!(v, ["a", "b", "c"]);
    }

    #[test]
    fn flip_shown_adds_and_removes() {
        let mut v = vec!["a.exe".into(), "b.exe".into()];
        flip_shown(&mut v, "c.exe");
        assert_eq!(v, ["a.exe", "b.exe", "c.exe"]);
        flip_shown(&mut v, "b.exe");
        assert_eq!(v, ["a.exe", "c.exe"]);
        flip_shown(&mut v, "b.exe");
        assert_eq!(v, ["a.exe", "c.exe", "b.exe"]);
    }

    #[test]
    fn reads_an_icon_rect_query() {
        // captured from Windows 11 26300
        let mut d = vec![0x23, 0x34, 0x75, 0x34, 2, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0, 0x10, 0x02, 0x36, 0, 7, 0, 0, 0];
        assert!(icon_query(&d).is_none());
        d.resize(40, 0);
        assert_eq!(icon_query(&d), Some((2, 0x360210, 7, [0; 16])));
    }

    #[test]
    fn an_icon_update_is_reported_so_the_bar_can_repaint() {
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{LoadIconW, IDI_APPLICATION};
            let mut d = vec![0u8; TRAY_DATA];
            d[16..20].copy_from_slice(&7u32.to_le_bytes());
            let message = |op: u8, flags: u8, icon: isize| {
                let mut m = d.clone();
                m[4] = op;
                m[20] = flags;
                m[28..32].copy_from_slice(&(icon as i32).to_le_bytes());
                m
            };
            TAPPS.set(vec![TIcon { hwnd: null_mut(), uid: 7, guid: [0; 16], pid: 0, icon: null_mut(), cb: 0, ver: 0,
                hidden: false, tip: String::new(), key: "fixture".into() }]);
            assert_eq!(tray_msg(&message(1, 1, 0)), (true, false), "a callback-only modify changes nothing drawn");
            let icon = LoadIconW(null_mut(), IDI_APPLICATION) as isize;
            assert_eq!(tray_msg(&message(1, 2, icon)), (true, true), "a new icon must reach the bar at once");
            assert!(!TAPPS.with_borrow(|t| t[0].icon).is_null());
            let mut hidden = message(1, 9, 0);
            hidden[288..292].copy_from_slice(&1u32.to_le_bytes()); // NIS_HIDDEN
            hidden[292..296].copy_from_slice(&1u32.to_le_bytes()); // NIF_STATE
            assert_eq!(tray_msg(&hidden), (true, true), "showing or hiding an icon must reach the bar at once");
            assert!(TAPPS.with_borrow(|t| t[0].hidden));
            assert_eq!(tray_msg(&message(2, 0, 0)), (true, true), "removing an icon must reach the bar at once");
            assert!(TAPPS.with_borrow(|t| t.is_empty()));
            assert_eq!(tray_msg(&message(1, 2, icon)), (false, false), "modify of an icon we never saw must fail so the app adds it");
            TAPPS.set(Vec::new());
        }
    }

    #[test]
    fn a_modify_before_add_fails_and_delete_of_a_missing_icon_succeeds() {
        unsafe {
            let w = CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(),
                WS_POPUP, -28000, -24700, 10, 10, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            assert!(!w.is_null());
            let mut d = vec![0u8; TRAY_DATA];
            d[12..16].copy_from_slice(&(w as isize as i32).to_le_bytes());
            d[16..20].copy_from_slice(&5u32.to_le_bytes());
            TAPPS.set(Vec::new());
            // an app may modify first, add only when that fails
            let send = |op: u8, uid: u32| {
                let mut m = d.clone();
                m[4] = op;
                m[16..20].copy_from_slice(&uid.to_le_bytes());
                tray_msg(&m)
            };
            assert_eq!(send(1, 5), (false, false), "an unknown icon cannot be modified");
            assert_eq!(send(0, 5), (true, true));
            assert_eq!(send(1, 5), (true, false), "now the icon exists");
            assert_eq!(send(2, 6), (true, false), "deleting an icon that is not there is not an error");
            TAPPS.set(Vec::new());
            DestroyWindow(w);
        }
    }

    #[test]
    fn a_version_3_icon_gets_the_context_menu_message_too() {
        unsafe {
            let owner = CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(),
                WS_POPUP, -28000, -25000, 10, 10, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            assert!(!owner.is_null());
            const CB: u32 = WM_APP + 30;
            tray_click((owner, 9, CB, 3), false);
            let mut seen = Vec::new();
            let mut m = MSG::default();
            while PeekMessageW(&mut m, owner, CB, CB, PM_REMOVE) != 0 {
                seen.push((m.wParam, m.lParam));
            }
            assert_eq!(seen.len(), 3, "button down, button up, WM_CONTEXTMENU");
            assert_eq!(seen[0], (9, WM_RBUTTONDOWN as isize));
            assert_eq!(seen[1], (9, WM_RBUTTONUP as isize));
            assert_eq!(seen[2], (9, WM_CONTEXTMENU as isize));
            DestroyWindow(owner);
        }
    }

    #[test]
    fn an_app_that_adds_its_icon_from_a_new_window_gets_one_icon() {
        unsafe {
            let make = || CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(),
                WS_POPUP, -28000, -24900, 10, 10, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            let (a, b) = (make(), make());
            TAPPS.set(Vec::new());
            let add = |w: HWND, uid: u32| {
                let mut m = vec![0u8; TRAY_DATA];
                m[12..16].copy_from_slice(&(w as isize as i32).to_le_bytes());
                m[16..20].copy_from_slice(&uid.to_le_bytes());
                m
            };
            assert_eq!(tray_msg(&add(a, 3)), (true, true));
            // Retry reaches a second window of the same app without asking the first for another icon.
            let msg = WM_APP + 42;
            let mut m = MSG::default();
            ask_missing(a, msg as LPARAM);
            ask_missing(b, msg as LPARAM);
            assert_eq!(PeekMessageW(&mut m, a, msg, msg, PM_REMOVE), 0);
            assert_ne!(PeekMessageW(&mut m, b, msg, msg, PM_REMOVE), 0);
            tray_msg(&add(b, 3)); // same process and uid from a new window: the same icon
            assert_eq!(TAPPS.with_borrow(|t| (t.len(), t[0].hwnd)), (1, b));
            tray_msg(&add(a, 4)); // another uid is another icon
            assert_eq!(TAPPS.with_borrow(|t| t.len()), 2);
            TAPPS.set(Vec::new());
            DestroyWindow(a);
            DestroyWindow(b);
        }
    }

    #[test]
    fn intel_graphics_readds_its_icon_with_new_ids_on_the_same_window() {
        unsafe {
            let w = CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(),
                WS_POPUP, -28000, -24900, 10, 10, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            assert!(!w.is_null());
            EXE_CACHE.with_borrow_mut(|c| c.insert(w as usize, (window_pid(w), "intelgraphicssoftware.exe".into())));
            let mut m = [0u8; TRAY_DATA];
            m[12..16].copy_from_slice(&(w as i32).to_le_bytes());
            for uid in [1, 2, 4, 5, 7] {
                m[16] = uid;
                tray_msg(&m);
            }
            assert_eq!(TAPPS.with_borrow(|t| (t.len(), t[0].uid)), (1, 7));
            m[4] = 2; // a late delete for an old ID must leave the current icon alone
            m[16] = 5;
            assert!(!tray_msg(&m).1);
            m[16] = 7;
            assert!(tray_msg(&m).1);
            EXE_CACHE.with_borrow_mut(|c| c.remove(&(w as usize)));
            DestroyWindow(w);
        }
    }

    #[test]
    fn a_version_0_icon_gets_no_extra_messages() {
        unsafe {
            let owner = CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(),
                WS_POPUP, -28000, -24900, 10, 10, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            assert!(!owner.is_null());
            const CB: u32 = WM_APP + 31;
            tray_click((owner, 9, CB, 0), false);
            let mut seen = Vec::new();
            let mut m = MSG::default();
            while PeekMessageW(&mut m, owner, CB, CB, PM_REMOVE) != 0 {
                seen.push((m.wParam, m.lParam));
            }
            assert_eq!(seen, [(9, WM_RBUTTONDOWN as isize), (9, WM_RBUTTONUP as isize)]);
            DestroyWindow(owner);
        }
    }

    #[test]
    fn a_guid_icon_is_found_by_its_guid_alone() {
        unsafe {
            let make = || CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(),
                WS_POPUP, -28000, -24800, 10, 10, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            let (a, b) = (make(), make());
            assert!(!a.is_null() && !b.is_null());
            TAPPS.set(Vec::new());
            let guid = [7u8; 16];
            let mut d = vec![0u8; TRAY_DATA];
            d[944..960].copy_from_slice(&guid);
            let message = |window: HWND, op: u8, flags: u8| {
                let mut m = d.clone();
                m[4] = op;
                m[20] = flags;
                m[12..16].copy_from_slice(&(window as isize as i32).to_le_bytes());
                m
            };
            // NIM_ADD without a window is rejected
            assert_eq!(tray_msg(&message(null_mut(), 0, 0x20)), (false, false));
            assert!(TAPPS.with_borrow(|t| t.is_empty()));
            // NIM_ADD with NIF_GUID | NIF_STATE, hidden: hWnd and uID are stored
            let mut add = message(a, 0, 0x20 | 0x08);
            add[16..20].copy_from_slice(&7u32.to_le_bytes());
            add[288..292].copy_from_slice(&1u32.to_le_bytes()); // NIS_HIDDEN
            add[292..296].copy_from_slice(&1u32.to_le_bytes()); // mask
            assert_eq!(tray_msg(&add), (true, true));
            assert!(TAPPS.with_borrow(|t| t.len() == 1 && t[0].hidden && t[0].hwnd == a && t[0].uid == 7));
            // NIM_MODIFY with only the GUID (hWnd = 0, uID = 0) makes the icon visible
            let mut show = message(null_mut(), 1, 0x20 | 0x08);
            show[288..292].copy_from_slice(&0u32.to_le_bytes()); // NIS_VISIBLE
            show[292..296].copy_from_slice(&1u32.to_le_bytes()); // mask
            assert_eq!(tray_msg(&show), (true, true), "showing a GUID icon must reach the bar at once");
            assert!(!TAPPS.with_borrow(|t| t[0].hidden));
            // a message that names another process's window cannot re-add, modify or delete the icon
            TAPPS.with_borrow_mut(|t| t[0].pid = 0xFFFF_FFFF);
            let mut rebind = message(b, 0, 0x20);
            rebind[288..292].copy_from_slice(&0u32.to_le_bytes());
            rebind[292..296].copy_from_slice(&1u32.to_le_bytes());
            assert_eq!(tray_msg(&rebind), (false, false));
            let mut hide = message(b, 1, 0x20 | 0x08);
            hide[288..292].copy_from_slice(&1u32.to_le_bytes());
            assert_eq!(tray_msg(&hide), (false, false));
            assert_eq!(tray_msg(&message(b, 2, 0x20)), (false, false));
            assert!(TAPPS.with_borrow(|t| t.len() == 1 && t[0].hwnd == a && !t[0].hidden));
            // the owner adding its icon again from a new window refreshes hwnd and uid
            TAPPS.with_borrow_mut(|t| t[0].pid = window_pid(a));
            assert_eq!(tray_msg(&rebind), (true, false), "re-adding the same icon changes nothing drawn");
            assert!(TAPPS.with_borrow(|t| t.len() == 1 && t[0].hwnd == b));
            // NIM_MODIFY with a new window refreshes hwnd and uid too
            let mut moved = message(a, 1, 0x20);
            moved[16..20].copy_from_slice(&9u32.to_le_bytes());
            assert_eq!(tray_msg(&moved), (true, false));
            assert!(TAPPS.with_borrow(|t| t.len() == 1 && t[0].hwnd == a && t[0].uid == 9));
            // NIM_SETVERSION with only the GUID
            let mut ver = message(null_mut(), 4, 0x20);
            ver[808..812].copy_from_slice(&4u32.to_le_bytes());
            assert_eq!(tray_msg(&ver), (true, false));
            assert_eq!(TAPPS.with_borrow(|t| t[0].ver), 4);
            // NIM_DELETE with only the GUID (H.NotifyIcon sends hWnd = 0)
            assert_eq!(tray_msg(&message(null_mut(), 2, 0x20)), (true, true));
            assert!(TAPPS.with_borrow(|t| t.is_empty()));
            TAPPS.set(Vec::new());
            DestroyWindow(a);
            DestroyWindow(b);
        }
    }

    #[test]
    fn a_short_tray_message_is_dropped_not_a_crash() {
        // NIM_ADD with the icon flag set, cut short anywhere: nothing is read past the end, nothing is added
        let mut d = vec![0u8; TRAY_DATA];
        d[4] = 0; // NIM_ADD
        d[20] = 0x20; // NIF_GUID: the guid at 944..960 is read
        for n in [0, 4, 20, 300, 812, 950, TRAY_DATA - 1] {
            let (ok, changed) = unsafe { tray_msg(&d[..n]) };
            assert!(!ok && !changed);
        }
        assert!(TAPPS.with_borrow(|t| t.is_empty()));
    }

    #[test]
    fn icon_query_uses_the_drawn_slot_in_the_bar_or_overflow() {
        unsafe {
            let make_window = |x, y| {
                CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(),
                    WS_POPUP | WS_VISIBLE, x, y, 1000, 85, null_mut(), null_mut(), GetModuleHandleW(null()), null())
            };
            let bar = make_window(-28000, -26000);
            let overflow = make_window(-28000, -25000);
            assert!(!bar.is_null() && !overflow.is_null());
            let prior_bar = BAR.swap(bar as isize, Relaxed);
            let prior_fly = TRAYFLY.replace(overflow);
            TAPPS.set(vec![TIcon { hwnd: bar, uid: 7, guid: [0; 16], pid: 0, icon: null_mut(), cb: 0, ver: 0,
                hidden: false, tip: String::new(), key: "fixture".into() }]);
            let query = |op: u32| {
                let mut data = [0; 40];
                data[4..8].copy_from_slice(&op.to_le_bytes());
                data[16..20].copy_from_slice(&(bar as isize as i32).to_le_bytes());
                data[20..24].copy_from_slice(&7u32.to_le_bytes());
                icon_rect(&data).map(|value| ((value as u16 as i16) as i32, ((value >> 16) as u16 as i16) as i32))
            };
            SHOWN.set(Some(vec!["fixture".into()]));
            let client = client_bounds(bar).unwrap();
            let axis = if vert() { client.bottom } else { client.right };
            let pinned = main_icon_bounds(client, layout(axis).apps.0 + sc(24));
            let expected = screen_bounds(bar, pinned).unwrap();
            assert_eq!(query(1), Some((expected.left, expected.top)));
            assert_eq!(query(2), Some((pinned.right - pinned.left, pinned.bottom - pinned.top)));
            SHOWN.set(None);
            let expected = screen_bounds(overflow, overflow_icon_bounds(0, 1)).unwrap();
            assert_eq!(query(1), Some((expected.left, expected.top)));
            ShowWindow(overflow, SW_HIDE);
            let anchor = screen_bounds(bar, main_icon_bounds(client, layout(axis).apps.0)).unwrap();
            assert_eq!(query(1), Some((anchor.left, anchor.top)));
            TAPPS.with_borrow_mut(|icons| icons[0].hidden = true);
            assert_eq!(query(1), None);

            TAPPS.set(Vec::new());
            BAR.store(prior_bar, Relaxed);
            TRAYFLY.set(prior_fly);
            DestroyWindow(overflow);
            DestroyWindow(bar);
        }
    }

    #[test]
    fn reads_an_appbar_request_in_both_layouts() {
        let mut d = vec![0u8; 0x40];
        d[0x28..0x2C].copy_from_slice(&5u32.to_le_bytes()); // ABM_GETTASKBARPOS
        d[0x30..0x38].copy_from_slice(&0x1234_5678_9ABCu64.to_le_bytes());
        d[0x38..0x3C].copy_from_slice(&4242u32.to_le_bytes());
        assert_eq!(appbar_request(&d), Some((5, 0x1234_5678_9ABC, 4242)));
        // WoW64: 0x38 bytes, 4-byte handle at 0x2C, pid at 0x30
        let mut w = vec![0u8; 0x38];
        w[0x28..0x2C].copy_from_slice(&5u32.to_le_bytes());
        w[0x2C..0x30].copy_from_slice(&0x1ABCu32.to_le_bytes());
        w[0x30..0x34].copy_from_slice(&77u32.to_le_bytes());
        assert_eq!(appbar_request(&w), Some((5, 0x1ABC, 77)));
        assert!(appbar_request(&w[..0x30]).is_none());
    }

    #[test]
    fn answers_get_taskbar_pos_through_the_shared_copy() {
        unsafe {
            let lib = LoadLibraryW(wide("shlwapi.dll").as_ptr());
            assert!(!lib.is_null());
            let alloc = GetProcAddress(lib, c"SHAllocShared".as_ptr().cast()).expect("SHAllocShared");
            let free = GetProcAddress(lib, c"SHFreeShared".as_ptr().cast()).expect("SHFreeShared");
            let lock = GetProcAddress(lib, c"SHLockShared".as_ptr().cast()).expect("SHLockShared");
            let unlock = GetProcAddress(lib, c"SHUnlockShared".as_ptr().cast()).expect("SHUnlockShared");
            let alloc: unsafe extern "system" fn(*const core::ffi::c_void, u32, u32) -> HANDLE = std::mem::transmute(alloc);
            let free: unsafe extern "system" fn(HANDLE, u32) -> i32 = std::mem::transmute(free);
            let lock: unsafe extern "system" fn(HANDLE, u32) -> *mut core::ffi::c_void = std::mem::transmute(lock);
            let unlock: unsafe extern "system" fn(*mut core::ffi::c_void) -> i32 = std::mem::transmute(unlock);
            let pid = std::process::id();
            let h = alloc(core::ptr::null(), 0x28, pid); // enhanced APPBARDATA
            assert!(!h.is_null());
            let mut d = vec![0u8; 0x40];
            d[0x28..0x2C].copy_from_slice(&5u32.to_le_bytes());
            d[0x30..0x38].copy_from_slice(&(h as usize as u64).to_le_bytes());
            d[0x38..0x3C].copy_from_slice(&pid.to_le_bytes());
            assert_eq!(appbar_answer(&d), 1);
            let p = lock(h, pid);
            assert!(!p.is_null());
            let b = p as *const u8;
            let edge = b.add(0x0C).cast::<u32>().read_unaligned();
            let left = b.add(0x10).cast::<i32>().read_unaligned();
            let top = b.add(0x14).cast::<i32>().read_unaligned();
            let right = b.add(0x18).cast::<i32>().read_unaligned();
            let bottom = b.add(0x1C).cast::<i32>().read_unaligned();
            let (want_edge, want) = taskbar_strip();
            assert_eq!(edge, want_edge);
            assert_eq!((left, top, right, bottom), (want.left, want.top, want.right, want.bottom));
            unlock(p);
            free(h, pid);
        }
    }

    #[test]
    fn delete_tab_hides_and_add_tab_brings_back() {
        let (a, b, gone) = (1 as HWND, 2 as HWND, 3 as HWND);
        let alive = |x: HWND| x != gone;
        let mut skip = vec![];
        assert!(taskband(&mut skip, 2, a, alive)); // DeleteTab
        assert!(!taskband(&mut skip, 2, a, alive)); // again (Tauri repeats it on TaskbarCreated): nothing new
        assert!(!taskband(&mut skip, 1, b, alive)); // AddTab of a window that kept its button
        assert!(!taskband(&mut skip, 2, gone, alive)); // a closed window
        assert!(!taskband(&mut skip, 4, a, alive)); // ActivateTab and the rest change nothing
        assert_eq!(skip, [a]);
        assert!(taskband(&mut skip, 1, a, alive)); // AddTab
        assert!(skip.is_empty());
        skip.push(gone);
        assert!(!taskband(&mut skip, 1, b, alive));
        assert!(skip.is_empty(), "closed windows are forgotten");
    }
}

// ---------- tray overflow flyout (the chevron): every icon, click / right click work as in the real tray ----------
