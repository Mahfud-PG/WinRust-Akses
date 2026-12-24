//! topbar: bringing a window to the front, opening and closing apps.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

// windows topbar itself minimized while maximized: they must come back maximized even if the placement flags lost it (#268)
static WAS_MAX: Mutex<Vec<usize>> = Mutex::new(Vec::new());
// the thread that switches to other programs' windows
static SWITCH: Mutex<Option<std::sync::mpsc::Sender<(usize, bool)>>> = Mutex::new(None);

/// SetForegroundWindow that also works when the request comes from a keyboard hook (we have not "received input" then).
pub(super) unsafe fn force_fg(hw: HWND) {
    winrust_common::fg::force(hw);
}

/// Restores a minimized window without injecting a keystroke into whatever was in front: see `fg::force_restore`.
pub(super) unsafe fn force_fg_restore(hw: HWND) {
    winrust_common::fg::force_restore(hw);
}

/// Restores a minimized window without waiting on this thread for the activation: see `fg::force_restore_async`.
pub(super) unsafe fn force_fg_restore_async(hw: HWND) {
    winrust_common::fg::force_restore_async(hw);
}

/// Records that `w` is being minimized from a maximized state, so `bring` returns it maximized.
pub(super) unsafe fn note_minimize(w: HWND) {
    let mut v = WAS_MAX.lock().unwrap_or_else(|e| e.into_inner());
    v.retain(|&x| x != w as usize && IsWindow(x as HWND) != 0);
    if IsZoomed(w) != 0 {
        v.push(w as usize);
    }
}

/// Switches to a window (Alt+Tab, its button, a preview, a menu). A maximized one comes back maximized in a single step; any
/// other minimized one goes through SwitchToThisWindow, the call Windows' own Alt+Tab makes: it activates and restores in one
/// step. Restoring first and activating after made a fullscreen game get the foreground, lose it to the previous window and
/// get it again; it then gave up on fullscreen (stayed black).
/// Restoring, placing and activating another program's window wait until that program answers, and one that was busy
/// (RustCord drawing, an app stuck for seconds) held the whole bar until then: those windows are switched to on a
/// thread of their own. Only the newest request waits there, so clicks made meanwhile do not replay one after another.
pub(crate) unsafe fn bring(w: HWND) {
    switch_to(w, false);
}

/// The drag resting on an app button (#265): its app comes up the moment the drag settles there, and moving the file
/// on to the next button switches just as fast. The same paths as `bring`, but `fast`: the restore of a minimized
/// window is not confirmed on the bar's thread, because the confirmation spends up to ~120 ms asleep and the tick
/// that runs the bring would stall the bar's own messages — the drag's too — for that long on every app.
pub(crate) unsafe fn bring_fast(w: HWND) {
    switch_to(w, true);
}

unsafe fn switch_to(w: HWND, fast: bool) {
    let mut pid = 0u32;
    GetWindowThreadProcessId(w, &mut pid);
    if pid == windows_sys::Win32::System::Threading::GetCurrentProcessId() {
        return bring_ex(w, fast); // our own windows take the foreground on the bar's thread (fg::force)
    }
    let mut switch = SWITCH.lock().unwrap_or_else(|e| e.into_inner());
    if switch.as_ref().is_some_and(|s| s.send((w as usize, fast)).is_ok()) {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel::<(usize, bool)>();
    let started = std::thread::Builder::new().name("switch".into()).spawn(move || {
        while let Ok(mut req) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                req = newer;
            }
            unsafe { bring_ex(req.0 as HWND, req.1) };
        }
    });
    if started.is_ok() && tx.send((w as usize, fast)).is_ok() {
        *switch = Some(tx);
    } else {
        bring_ex(w, fast);
    }
}

unsafe fn bring_ex(w: HWND, fast: bool) {
    // the calls below wait for the window's thread: a hung one would freeze the bar, so only ask and move on
    if IsHungAppWindow(w) != 0 {
        if IsIconic(w) != 0 {
            ShowWindowAsync(w, SW_RESTORE);
        }
        SetForegroundWindow(w);
        return;
    }
    // WPF_RESTORETOMAXIMIZED: the window was maximized before it was minimized, so it must come back maximized.
    const RESTORE_TO_MAX: u32 = 0x0002;
    let mut wp: WINDOWPLACEMENT = zeroed();
    wp.length = size_of::<WINDOWPLACEMENT>() as u32;
    let placed = GetWindowPlacement(w, &mut wp) != 0;
    let was_iconic = IsIconic(w) != 0;
    let remembered = {
        let mut v = WAS_MAX.lock().unwrap_or_else(|e| e.into_inner());
        v.iter().position(|&x| x == w as usize).map(|i| { v.swap_remove(i); })
    };
    let was_max = was_iconic && (remembered.is_some() || (placed && wp.flags & RESTORE_TO_MAX != 0));
    if was_max && placed {
        // show it maximized straight away: SwitchToThisWindow first restores it, and maximizing after visibly flickers
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromRect(&wp.rcNormalPosition, MONITOR_DEFAULTTONEAREST), &mut mi) != 0 {
            clamp_rect(&mut wp.rcNormalPosition, workspace(mi.rcWork, mi.rcMonitor));
        }
        wp.showCmd = 3; // SW_SHOWMAXIMIZED
        if SetWindowPlacement(w, &wp) == 0 {
            SwitchToThisWindow(w, 1);
        }
        if GetForegroundWindow() != w {
            force_fg(w);
        }
    } else if was_iconic {
        if fast {
            force_fg_restore_async(w); // the activation finishes on its own; nothing here may put this thread to sleep
        } else {
            // `force_restore` confirms the restore before anything else asks for the foreground: `SwitchToThisWindow` returns
            // before the window is actually in front, and following it at once with a foreground call is what left Edge hung
            // (the call itself used to inject an Alt keystroke into whichever window was in front then).
            force_fg_restore(w);
        }
    } else if GetForegroundWindow() != w {
        force_fg(w); // the click that called us owns the foreground, so showing it may not have taken it
    }
}

/// Restores and raises every window in a snap group together, bringing `focus` (if live) to the front last.
pub(crate) unsafe fn bring_group(members: &[HWND], focus: Option<HWND>) {
    let live: Vec<HWND> = members.iter().copied().filter(|&w| IsWindow(w) != 0).collect();
    if live.is_empty() {
        return;
    }
    let last = focus.filter(|w| live.contains(w)).or_else(|| live.last().copied());
    for &w in &live {
        if Some(w) != last {
            bring(w);
        }
    }
    if let Some(w) = last {
        bring(w);
    }
}

/// Most recently active window in `wins`, using a Z-order snapshot with normal windows tiered before topmost overlays.
unsafe fn last_active_in(wins: &[HWND], fg: Option<HWND>) -> Option<HWND> {
    let mut v: Vec<HWND> = Vec::new();
    EnumWindows(Some(collect), &mut v as *mut _ as LPARAM);
    let with_topmost: Vec<(HWND, bool)> = v
        .into_iter()
        .filter(|w| wins.contains(w))
        .map(|w| (w, GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0))
        .collect();
    alt_order::switcher_order(&with_topmost, fg).into_iter().next()
}

/// Handles left-click on a grouped taskbar button when `Opt::GroupClick` is enabled.
/// Returns `true` if handled, or `false` to fall back to the default preview/menu behavior.
pub(crate) unsafe fn click_group(wins: &[HWND]) -> bool {
    let Some(mode) = grouping::GroupClickMode::from_opt(opt(Opt::GroupClick)) else {
        return false;
    };
    let fg = GetForegroundWindow();
    let fg_opt = (!fg.is_null()).then_some(fg);
    let active_fg = fg_opt.filter(|&w| IsIconic(w) == 0);
    let last = last_active_in(wins, fg_opt);
    // Pinned app buttons populate `wins` in EnumWindows Z-order, which shifts after every foreground change;
    // sort a local copy by HWND so Cycle visits every window instead of alternating between the top two.
    let mut ordered: Vec<HWND> = wins.to_vec();
    ordered.sort_unstable_by_key(|&w| w as usize);
    match grouping::group_click_action(mode, &ordered, active_fg, last) {
        None => false,
        Some(grouping::GroupClickAction::Minimize(w)) => {
            note_minimize(w);
            ShowWindowAsync(w, SW_MINIMIZE);
            true
        }
        Some(grouping::GroupClickAction::Focus(w)) => {
            bring(w);
            true
        }
    }
}

pub(super) fn key_input(vk: u16, flags: u32, tag: usize) -> INPUT {
    let mut i: INPUT = unsafe { zeroed() };
    i.r#type = INPUT_KEYBOARD;
    i.Anonymous.ki.wVk = vk;
    i.Anonymous.ki.dwFlags = flags;
    i.Anonymous.ki.dwExtraInfo = tag;
    i
}

/// Sends an unassigned key tap (`0xE8`) so Windows does not open its own Start menu on `Win` release.
/// Returns `false` when `SendInput` is blocked (e.g. UIPI or kernel anti-cheat while a game is foreground).
pub(super) unsafe fn tap_e8(tag: usize) -> bool {
    let v = [key_input(0xE8, 0, tag), key_input(0xE8, KEYEVENTF_KEYUP, tag)];
    SendInput(v.len() as u32, v.as_ptr(), size_of::<INPUT>() as i32) == v.len() as u32
}

/// Releases a Win or Alt key with an unassigned 0xE8 tap before it (so no Start menu or window menu bar opens): one
/// SendInput call, so no real key lands in between. false = Windows took nothing or only a part.
pub(super) unsafe fn masked_release(vk: u16, extended: bool) -> bool {
    let up = KEYEVENTF_KEYUP | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
    let v = [key_input(0xE8, 0, 0), key_input(0xE8, KEYEVENTF_KEYUP, 0), key_input(vk, up, 0)];
    SendInput(v.len() as u32, v.as_ptr(), size_of::<INPUT>() as i32) == v.len() as u32
}

/// WM_CLOSE. A window of an elevated app ignores it from our normal-rights process (UIPI), so then
/// ask for admin once (UAC) and let an elevated taskkill send the close request.
pub(super) unsafe fn close_window(w: HWND) {
    if PostMessageW(w, WM_CLOSE, 0, 0) == 0 {
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, &mut pid);
        ShellExecuteW(null_mut(), wide("runas").as_ptr(), wide("taskkill.exe").as_ptr(), wide(&format!("/PID {pid}")).as_ptr(), null(), SW_HIDE);
    }
}

/// Only Shift + left button, never Ctrl+Shift or a second mouse button.
fn instance_click(msg: u32, keys: u32, other_modifier: bool) -> bool {
    use windows_sys::Win32::System::SystemServices::{MK_LBUTTON, MK_SHIFT};
    msg == WM_LBUTTONDOWN && keys == (MK_LBUTTON | MK_SHIFT) && !other_modifier
}

/// Read the modifiers at mouse-down. On the main bar the action still waits for a matching release without a drag.
pub(super) unsafe fn shift_click(msg: u32, wp: WPARAM) -> bool {
    instance_click(msg, wp as u32, [VK_MENU, VK_LWIN, VK_RWIN].iter().any(|&vk| GetKeyState(vk as i32) < 0))
}

/// Only a real executable can be relaunched directly. A shortcut of the shell or a packaged app has its own handler.
fn direct_app(path: &str) -> bool {
    let path = path.to_lowercase().replace('/', "\\");
    let file = path.rsplit('\\').next().unwrap_or_default();
    file.ends_with(".exe") && !matches!(file, "applicationframehost.exe" | "explorer.exe") && !path.contains(r"\windowsapps\")
}

/// The same action for an idle pin, one window or a group, on both bars. Single-instance apps may reuse a window.
pub(super) unsafe fn launch_instance(button: DragButton) {
    thumbs::hide_preview();
    AllowSetForegroundWindow(u32::MAX);
    match button {
        DragButton::Pin(lnk) => {
            let path = wstr_of(&lnk);
            if let Some(rx) = file_manager::replacement() && let Some(target) = file_manager::target(&path, &rx) {
                target.launch(&rx, true);
                return;
            }
            // Read the actual link, not lnk_target's fallback to an icon path.
            let exe = file_manager::link_path(&lnk).filter(|p| direct_app(p)).unwrap_or_default();
            if exe.is_empty() && msix_app_id(&path).is_some_and(|id| activate_app(&id)) {
                return;
            }
            i18n::launch::new_instance(&exe, &lnk_args(&lnk), &path);
        }
        DragButton::Window(w) => {
            let w = w as HWND;
            let exe = exe_of(w);
            if let Some(rx) = file_manager::replacement().filter(|_| file_manager::window(w, &exe)) {
                open_file_manager(&rx, true);
            } else if std::path::Path::new(&exe).file_name().is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe")) {
                i18n::launch::program("explorer.exe"); // Explorer's windows have no app id to activate (#880)
            } else if direct_app(&exe) && !is_host(&exe) {
                i18n::launch::new_instance(&exe, "", "");
            } else {
                let id = win_aumid(w);
                if id.contains('!') { activate_app(&id); }
            }
        }
    }
}

/// App id of the Store app a .lnk of a pin points into (its package folder), None for anything else.
pub(super) unsafe fn msix_app_id(lnk: &str) -> Option<String> {
    let (family, _) = msix_family(&lnk_target(&wide(lnk)))?;
    let prefix = format!("{family}!").to_lowercase();
    fly::apps_folder().into_iter().map(|a| a.1).find(|id| id.to_lowercase().starts_with(&prefix))
}

/// Starts a Store app by its app id. false = it did not start (the caller falls back to explorer).
/// The activation manager starts the app with the CALLER's token. The bar runs elevated (the logon task), so a Store app
/// opened from it (Terminal, Notepad) came up as administrator, and an elevated app cannot receive files dragged in
/// from normal windows (UIPI). Elevated, the bar therefore has `topbar --activate <id>` do it with the desktop user's token.
/// Never with the bar's admin token: when the helper cannot start, false lets the caller's own fallback run.
pub(super) unsafe fn activate_app(aumid: &str) -> bool {
    if winrust_common::proc::elevated() {
        let Ok(exe) = std::env::current_exe() else { return false };
        AllowSetForegroundWindow(u32::MAX); // ASFW_ANY: the helper's app has to come to the front
        return winrust_common::launch::executable_args(&exe, &["--activate", aumid]);
    }
    activate_here(aumid)
}

/// `topbar --activate <app id>`: the app id after the flag, None without one.
pub(super) fn activate_request(args: &[String]) -> Option<&str> {
    let i = args.iter().position(|a| a == "--activate")?;
    args.get(i + 1).map(String::as_str).filter(|id| !id.trim().is_empty())
}

/// Starts a Store app with this process's own token.
pub(super) unsafe fn activate_here(aumid: &str) -> bool {
    use windows::Win32::UI::Shell::{ACTIVATEOPTIONS, ApplicationActivationManager, IApplicationActivationManager};
    CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_ALL)
        .and_then(|m| m.ActivateApplication(PCWSTR(wide(aumid).as_ptr()), PCWSTR::null(), ACTIVATEOPTIONS(0)))
        .is_ok()
}

/// A Store app's id is `family!app`.
fn packaged(aumid: &str) -> bool {
    aumid.contains('!')
}

/// Opens a file, shortcut, URI or program with the desktop user's normal token: the bar itself may run elevated (see the
/// launcher), and everything started from it must not inherit that.
pub(super) unsafe fn open(path: &[u16]) {
    let n = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    let p = String::from_utf16_lossy(&path[..n]);
    // the bar never takes the foreground (WS_EX_NOACTIVATE), so what it starts (via explorer / runas) may not come to the
    // front either; it did get the click, which lets it hand that right on (#207)
    AllowSetForegroundWindow(u32::MAX); // ASFW_ANY
    if winrust_common::open_this_pc(&p) {
        return;
    }
    if p.to_lowercase().ends_with(".lnk") || p.to_lowercase().ends_with(".appref-ms") {
        bump(&p);
    }
    if p.to_lowercase().starts_with("ms-settings:") {
        return winrust_common::settings::open(&p); // needs Explorer as shell: it is started for the time Settings is open
    }
    if let Some(exe) = file_manager::replacement() && let Some(target) = file_manager::target(&p, &exe) {
        target.launch(&exe, false);
        return;
    }
    // Store (MSIX) apps: by app id through the activation manager. A path into the protected package folder ("no app
    // associated") and shell:AppsFolder via explorer ("class not registered" when Explorer is not the shell) both fail.
    let aumid = if p.to_lowercase().starts_with(r"shell:appsfolder\") { Some(p[r"shell:appsfolder\".len()..].to_string()) } else { msix_app_id(&p) };
    // A desktop program listed in the Apps folder (Remote Desktop, Control Panel) has no package: the activation manager
    // cannot start it, and only an Explorer with the user's token opens its shell address (#1244).
    if let Some(id) = aumid {
        if !packaged(&id) {
            let explorer = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("explorer.exe");
            if winrust_common::launch::executable_args(&explorer, &[&p]) {
                return;
            }
        } else if activate_app(&id) {
            return;
        }
    }
    // A program is a path to Explorer, and Explorer is not the shell on a WinRust machine: `explorer.exe wt.exe` only
    // opens a folder window, so the Win+X "Terminal" item showed the file manager and a task manager never started.
    if winrust_common::launch::is_program(&p) {
        winrust_common::launch::program(&p);
        return;
    }
    // Everything else through explorer.exe: it hands paths, shortcuts, shell addresses and URIs to the shell with the
    // desktop user's normal token. ShellExecuteW from here would inherit this bar's admin rights, and an elevated app
    // cannot receive files dragged in from normal windows (UIPI), and PrtSc / Win+Shift+S (ms-screenclip:) do not work
    // when started elevated. With an argument and no explorer shell running, explorer.exe hands the target to its COM
    // host and does not become a shell or raise a taskbar.
    if Command::new("explorer.exe").arg(&p).spawn().is_err() {
        ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(&p).as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_packaged_ids_go_to_the_activation_manager() {
        assert!(packaged("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"));
        assert!(!packaged("Microsoft.Windows.RemoteDesktop"));
    }

    #[test]
    fn the_helper_gets_the_app_id_after_its_flag() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(activate_request(&args(&["topbar.exe", "--activate", "Pkg_8wekyb3d8bbwe!App"])), Some("Pkg_8wekyb3d8bbwe!App"));
        assert_eq!(activate_request(&args(&["topbar.exe", "--activate"])), None);
        assert_eq!(activate_request(&args(&["topbar.exe", "--activate", " "])), None);
        assert_eq!(activate_request(&args(&["topbar.exe"])), None);
        assert_eq!(activate_request(&args(&["topbar.exe", "--preview", "menu"])), None);
    }

    use windows_sys::Win32::System::SystemServices::{MK_CONTROL, MK_LBUTTON, MK_MBUTTON, MK_SHIFT};

    #[test]
    fn only_a_plain_shift_left_click_requests_an_instance() {
        let keys = MK_LBUTTON | MK_SHIFT;
        assert!(instance_click(WM_LBUTTONDOWN, keys, false));
        for other in [MK_LBUTTON, MK_LBUTTON | MK_CONTROL, keys | MK_CONTROL, keys | MK_MBUTTON] {
            assert!(!instance_click(WM_LBUTTONDOWN, other, false));
        }
        assert!(!instance_click(WM_LBUTTONDOWN, keys, true));
        assert!(!instance_click(WM_MBUTTONDOWN, MK_MBUTTON | MK_SHIFT, false));
        assert!(!instance_click(WM_RBUTTONDOWN, keys, false));
    }

    #[test]
    fn shift_click_does_not_run_the_shell_or_a_store_host_directly() {
        assert!(direct_app(r"C:\Program Files\App\App.EXE"));
        for path in ["", "Folder.lnk", "notes.txt", "ApplicationFrameHost.exe", r"C:\Windows\Explorer.exe", r"C:\Program Files\WindowsApps\Package\app.exe"] {
            assert!(!direct_app(path), "{path}");
        }
    }
}
