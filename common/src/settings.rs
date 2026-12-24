//! Opens a Settings page (`ms-settings:...`). Settings is a Store app: it opens only while Explorer is the shell (activation
//! fails with 0x80040900 otherwise, also with a shell window of our own registered). So with rust-explorer in place of Explorer:
//! start Explorer for as long as Settings is open, then end it again, which keeps the RAM saving. Done on a background thread:
//! it waits for processes, a hook or UI thread must not. Shared by Win+I (reshell) and the topbar's menus.
use crate::proc;
use std::{os::windows::process::CommandExt, process::{Command, Stdio}, thread::sleep, time::Duration};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::{
        Input::KeyboardAndMouse::keybd_event,
        WindowsAndMessaging::{EnumChildWindows, EnumWindows, FindWindowExW, GA_ROOT, GetAncestor, GetClassNameW, GetDesktopWindow, GetShellWindow, GetWindow, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow},
    },
};

const SETTINGS: &str = "SystemSettings.exe";
const ENROLL: &str = "CredentialEnrollmentManager.exe"; // the PIN / Windows Hello setup dialog

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn pid_of(h: HWND) -> u32 {
    let mut p = 0;
    unsafe { GetWindowThreadProcessId(h, &mut p) };
    p
}

fn shell_pid() -> Option<u32> {
    let h = unsafe { GetShellWindow() };
    (!h.is_null()).then(|| pid_of(h))
}

pub fn explorer_shell() -> bool {
    shell_is("explorer.exe")
}

fn shell_is(exe: &str) -> bool {
    shell_pid().is_some_and(|p| proc::list().iter().any(|(i, n)| *i == p && n.eq_ignore_ascii_case(exe)))
}

/// A shell that can show Settings: Explorer, or ShellAppRuntime (since the Windows update of December 2026 it hosts the
/// immersive shell without Explorer; rs-shell starts it once Explorer is gone, #242). With it, Settings opens straight away:
/// lending the shell to Explorer only took our desktop away until Settings was closed.
fn settings_shell() -> bool {
    explorer_shell() || shell_is("ShellAppRuntime.exe")
}

/// The shell's own taskbar comes last (the topbar has a Shell_TrayWnd of its own, so only one that belongs to the shell process counts).
fn explorer_tray() -> bool {
    let Some(sp) = shell_pid() else { return false };
    let cls = w("Shell_TrayWnd");
    let mut t = std::ptr::null_mut();
    loop {
        t = unsafe { FindWindowExW(std::ptr::null_mut(), t, cls.as_ptr(), std::ptr::null()) };
        if t.is_null() {
            return false;
        }
        if pid_of(t) == sp {
            return true;
        }
    }
}

/// A Settings process's CoreWindow and the top-level frame that shows it. Older builds make the CoreWindow a top-level
/// window owned by the ApplicationFrameWindow; newer ones (26300) make it a child of that frame, so a search of the
/// top-level windows found nothing: Settings opened behind the other windows and the next Win+I ended it as "not showing".
fn settings_window(pid: u32) -> Option<(HWND, HWND)> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> i32 {
        let d = unsafe { &mut *(l as *mut (u32, HWND)) };
        if pid_of(h) != d.0 {
            return 1;
        }
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) } as usize;
        if String::from_utf16_lossy(&buf[..n]) == "Windows.UI.Core.CoreWindow" {
            d.1 = h;
            return 0;
        }
        1
    }
    let mut d: (u32, HWND) = (pid, std::ptr::null_mut());
    // from the desktop window down: every top-level window and, recursively, their children
    unsafe { EnumChildWindows(GetDesktopWindow(), Some(cb), &mut d as *mut _ as LPARAM) };
    let core = d.1;
    if core.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(core, GA_ROOT) };
    let frame = if !root.is_null() && root != core {
        root // newer builds: the frame is the CoreWindow's parent
    } else {
        let o = unsafe { GetWindow(core, 4) }; // GW_OWNER: the frame on older builds
        if o.is_null() { core } else { o }
    };
    Some((core, frame))
}

/// A fullscreen game keeps the screen: Settings opens behind it unless it is brought to the front.
fn raise() {
    let Some((_, frame)) = proc::pids(SETTINGS).into_iter().find_map(settings_window) else { return };
    unsafe {
        keybd_event(0x12, 0, 0, 0); // an Alt tap lets SetForegroundWindow through
        keybd_event(0x12, 0, 2, 0);
        if IsIconic(frame) != 0 {
            ShowWindow(frame, 9); // SW_RESTORE, only when minimized: a maximized window stays maximized
        }
        SetForegroundWindow(frame);
    }
}

unsafe extern "system" fn hung_cb(h: HWND, l: LPARAM) -> i32 {
    let d = unsafe { &mut *(l as *mut (u32, bool)) };
    if pid_of(h) == d.0 && unsafe { IsWindowVisible(h) != 0 && IsHungAppWindow(h) != 0 } {
        d.1 = true;
    }
    1
}

fn hung(pid: u32) -> bool {
    let mut d = (pid, false);
    unsafe { EnumWindows(Some(hung_cb), &mut d as *mut _ as LPARAM) };
    d.1
}

/// A window the user can see: visible and not cloaked by the shell (a minimized frame counts too).
fn seen(h: HWND) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    let mut cloaked = 0u32;
    unsafe { IsWindowVisible(h) != 0 && (IsIconic(h) != 0 || DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as _, 4) != 0 || cloaked == 0) }
}

/// Whether a Settings process shows a window. A child CoreWindow is judged by its frame only: the cloak is on the frame,
/// and asking a child window for it fails, which `seen` would take as "not cloaked".
fn showing(pid: u32) -> bool {
    settings_window(pid).is_some_and(|(core, frame)| if frame == core { seen(core) } else { seen(frame) || (unsafe { GetAncestor(core, GA_ROOT) } == core && seen(core)) })
}

/// A Settings process that is no use: hung (opened before the shell was ready), or closed but kept alive suspended with
/// its window cloaked. Either swallows every later launch, so the page never shows, and a closed one never exits, so the
/// Explorer started for it was never ended.
fn stale(pid: u32) -> bool {
    hung(pid) || !showing(pid)
}

fn any_hung() -> bool {
    proc::pids(SETTINGS).into_iter().any(hung)
}

/// Before a launch: every Settings process that does not show a window. After it: only hung ones (a fresh one has no window yet).
fn kill_stale() {
    proc::pids(SETTINGS).into_iter().filter(|&p| stale(p)).for_each(proc::kill);
}

fn kill_hung() {
    proc::pids(SETTINGS).into_iter().filter(|&p| hung(p)).for_each(proc::kill);
}

fn wait(n: u32, mut done: impl FnMut() -> bool) {
    for _ in 0..n {
        if done() {
            return;
        }
        sleep(Duration::from_millis(100));
    }
}

/// Marks this session's autostart as done, the way Explorer did itself on older builds: an Explorer started as the shell
/// runs the Run keys and the Startup folder again otherwise (a second Chrome window each time Settings opened). The keys
/// are volatile: they go with the session.
pub fn mark_autostart_done() {
    use windows_sys::Win32::System::{Registry::*, RemoteDesktop::ProcessIdToSessionId};
    let mut sid = 0u32;
    unsafe { ProcessIdToSessionId(std::process::id(), &mut sid) };
    for name in ["RunStuffHasBeenRun", "StartupHasBeenRun"] {
        let key = w(&format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\{sid}\{name}"));
        let mut h: HKEY = std::ptr::null_mut();
        if unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, std::ptr::null(), REG_OPTION_VOLATILE, KEY_WRITE, std::ptr::null(), &mut h, std::ptr::null_mut()) } == 0 {
            unsafe { RegCloseKey(h) };
        }
    }
}

/// After WinRust's shell parts are gone: makes sure Explorer is the shell with its taskbar. An explorer.exe started while
/// our desktop (a Progman window) was up stays a plain folder host, and the user was left with no taskbar (#324).
pub fn ensure_explorer_shell() {
    let up = || explorer_shell() && explorer_tray();
    wait(30, up);
    if up() {
        return;
    }
    proc::kill_shell_explorers();
    mark_autostart_done();
    let _ = proc::start_shell_explorer();
    wait(200, up);
}

/// Whether Windows starts Explorer as this user's shell (HKCU Winlogon\Shell overrides HKLM; rs-shell's user mode sets it).
fn explorer_is_configured_shell() -> bool {
    const WL: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let shell = crate::reg::get_text(&format!(r"HKCU\{WL}"), "Shell").or_else(|| crate::reg::get_text(&format!(r"HKLM\{WL}"), "Shell"));
    shell.is_none_or(|s| s.trim().is_empty() || s.to_ascii_lowercase().trim_matches('"').ends_with("explorer.exe"))
}

/// Explorer is the shell and its own taskbar is up.
pub fn explorer_ready() -> bool {
    explorer_shell() && explorer_tray()
}

/// Windows starts Explorer as the shell: at sign-in, and again at once when it crashes or is killed (Winlogon restarts it),
/// unless rs-shell replaces it (ReplaceExplorer) or another shell is configured.
pub fn explorer_comes() -> bool {
    (crate::reg::get_dword(r"HKCU\Software\rs-shell", "ReplaceExplorer") != Some(1) || crate::reg::get_dword(r"HKCU\Software\rs-shell", "NativeDesktop") == Some(1))
        && explorer_is_configured_shell()
}

/// Pure gate for [`wait_for_explorer`]: matches `rs-shell`'s `DesktopPolicy` where `NativeDesktop = 1`
/// overrides `ReplaceExplorer = 1` and keeps Windows Explorer alive as the real desktop shell.
fn should_wait_for_explorer(explorer_up: bool, replace_explorer: bool, native_desktop: bool, explorer_configured: bool) -> bool {
    !explorer_up && (!replace_explorer || native_desktop) && explorer_configured
}

/// At sign-in Explorer and WinRust start together, and Explorer becomes the shell only if no other desktop (Progman) or
/// taskbar (Shell_TrayWnd) is there yet: with the bar or the rust-explorer desktop up first, the session had no shell
/// Explorer at all, and so no Settings or Game Bar (COM activation fails with 0x80040900). While Explorer is meant to stay
/// the shell (`ReplaceExplorer` off, or `NativeDesktop = 1` overriding replacement), our windows wait for it. Returns at
/// once in every other case, gives up when no explorer.exe has appeared within 10 s (it is not coming) and after `max` in
/// any case. True when Explorer is the shell.
pub fn wait_for_explorer(max: Duration) -> bool {
    let up = || explorer_shell() && explorer_tray();
    let already_up = up();
    if already_up {
        return true;
    }
    let replace = crate::reg::get_dword(r"HKCU\Software\rs-shell", "ReplaceExplorer") == Some(1);
    let native = crate::reg::get_dword(r"HKCU\Software\rs-shell", "NativeDesktop") == Some(1);
    if !should_wait_for_explorer(already_up, replace, native, explorer_is_configured_shell()) {
        return false;
    }
    let t = std::time::Instant::now();
    while !explorer_ready() {
        let e = t.elapsed();
        if e >= max || (e >= Duration::from_secs(10) && proc::pids("explorer.exe").is_empty()) {
            return false;
        }
        sleep(Duration::from_millis(250));
    }
    true
}

fn has_desktop(p: u32) -> bool {
    proc::cmdline(p).is_some_and(|c| c.contains("--desktop"))
}

const LENT: &str = "Local\\WinRust-ExplorerLent";

/// True while a Settings page holds Explorer as the shell (rs-shell must not raise our desktop then: a desktop raised under it
/// leaves Settings cloaked, and Explorer stays forever waiting for a window that never shows). A named object, set before our
/// desktop is ended, so there is no moment where the desktop is gone and Explorer not yet visible as the shell.
pub fn explorer_lent() -> bool {
    use windows_sys::Win32::{Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError}, System::Threading::OpenMutexW};
    let h = unsafe { OpenMutexW(0x0010_0000 /* SYNCHRONIZE */, 0, w(LENT).as_ptr()) };
    if h.is_null() {
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED; // made by the elevated bar: exists, just not ours to open
    }
    unsafe { CloseHandle(h) };
    true
}

fn run(uri: &str) {
    kill_stale();
    let mut started = false;
    let mut lent = std::ptr::null_mut();
    if !settings_shell() {
        lent = unsafe { windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, w(LENT).as_ptr()) };
        // our desktop is a window of class Progman too: with it up Explorer thinks a shell exists and starts as a plain folder host
        proc::pids("rust-explorer.exe").into_iter().filter(|&p| has_desktop(p)).for_each(proc::kill);
        // a frame host left from an earlier Explorer stays tied to that dead shell: the Settings frame it hosts is cloaked for
        // good. Without a shell its windows are not on screen anyway; COM starts a fresh one for the new Explorer.
        proc::pids("ApplicationFrameHost.exe").into_iter().for_each(proc::kill);
        mark_autostart_done();
        let _ = proc::start_shell_explorer();
        wait(200, explorer_shell);
        // the shell window appears before the immersive shell services behind it are up
        wait(150, explorer_tray);
        sleep(Duration::from_secs(1));
        started = true;
    }
    // through explorer.exe: the page opens with the user's normal token even when this process is elevated
    // Explorer that never became the shell would take the address for a folder and show a file window (#328)
    for _ in 0..if settings_shell() { 2 } else { 0 } {
        let _ = Command::new(r"C:\Windows\explorer.exe").arg(uri).status();
        wait(80, || !proc::pids(SETTINGS).is_empty());
        // a cold start takes several seconds to make its window: raise it once it is there, not at a fixed moment
        wait(100, || proc::pids(SETTINGS).into_iter().any(showing));
        sleep(Duration::from_millis(300));
        raise();
        sleep(Duration::from_secs(3));
        raise();
        if !any_hung() {
            break;
        }
        kill_hung();
    }
    if started {
        // ends when Settings is closed, or when it hangs for good
        // the PIN / Windows Hello dialog is a process of its own hosted by Explorer's immersive shell, and Settings looks hung
        // while it waits on it: Explorer stays until both are gone (ending it under the dialog left it blank, #110)
        let (mut bad, mut shown, mut waited) = (0, false, 0);
        loop {
            let enrolling = !proc::pids(ENROLL).is_empty();
            // never on screen within a minute: it will not show any more (Explorer must not stay as the shell for good)
            if !enrolling && (bad >= 5 || proc::pids(SETTINGS).is_empty() || (!shown && waited >= 30)) {
                break;
            }
            sleep(Duration::from_secs(2));
            waited += 1;
            // closing Settings leaves its process suspended with the window cloaked: that counts as closed, but only once it
            // was on screen (while the blue splash shows, its window is still cloaked)
            let on_screen = proc::pids(SETTINGS).into_iter().any(showing);
            shown |= on_screen;
            bad = if !enrolling && (any_hung() || (shown && !on_screen)) { bad + 1 } else { 0 };
        }
        kill_stale();
        proc::kill_shell_explorers();
        let rx = std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join(r"rust-explorer\rust-explorer.exe");
        if rx.is_file() && !proc::pids("rust-explorer.exe").into_iter().any(has_desktop) {
            // with the user's normal token: the bar runs elevated and calls this from its own process, and an elevated desktop
            // shuts out wallpaper apps (Wallpaper Engine, Lively): Windows refuses their 0x052C request for the window behind
            // the icons, sent from a normal process to an elevated one (UIPI, #840)
            let _ = crate::launch::executable_args(&rx, &["--desktop"]);
        }
    }
    if !lent.is_null() {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(lent) };
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Own {
    Home,
    Page(&'static str),
}

/// The rust-settings target for an exact `ms-settings:` address (a bare `ms-settings:` is Win+I: the home grid).
/// Only these: any other address keeps going to Windows' own Settings.
fn own_page(uri: &str) -> Option<Own> {
    match uri.trim().to_ascii_lowercase().as_str() {
        "ms-settings:" => Some(Own::Home),
        "ms-settings:display" | "ms-settings:nightlight" => Some(Own::Page("display")),
        "ms-settings:sound" => Some(Own::Page("sound")),
        "ms-settings:personalization" | "ms-settings:colors" | "ms-settings:personalization-colors" | "ms-settings:themes" => Some(Own::Page("personalization")),
        "ms-settings:powersleep" | "ms-settings:storagesense" | "ms-settings:batterysaver" => Some(Own::Page("power")),
        "ms-settings:network-status" | "ms-settings:network-wifi" | "ms-settings:network-wifisettings" | "ms-settings:network-vpn" | "ms-settings:network-proxy" | "ms-settings:network-mobilehotspot" => Some(Own::Page("network")),
        "ms-settings:bluetooth" | "ms-settings:network-airplanemode" => Some(Own::Page("bluetooth")),
        "ms-settings:appsfeatures" => Some(Own::Page("apps")),
        "ms-settings:windowsupdate" => Some(Own::Page("update")),
        "ms-settings:about" => Some(Own::Page("about")),
        "ms-settings:shortcuts" | "ms-settings:keyboardshortcuts" => Some(Own::Page("shortcuts")),
        _ => None,
    }
}

/// rust-settings.exe where the installer puts it: Program Files is writable by administrators only (a user-writable
/// folder would let any program swap the exe that Win+I starts).
fn own_exe() -> Option<std::path::PathBuf> {
    let exe = std::path::PathBuf::from(std::env::var_os("ProgramFiles")?).join("rust-settings").join("rust-settings.exe");
    exe.is_file().then_some(exe)
}

/// `%APPDATA%\winrust-settings-native.txt`: when it exists, Win+I and every `ms-settings:` address open Windows' own
/// Settings instead of rust-settings (the bar's "Win+I opens" choice).
fn native_marker() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("winrust-settings-native.txt"))
}

/// True when Windows' own Settings is chosen over rust-settings.
pub fn native() -> bool {
    native_marker().is_some_and(|f| f.exists())
}

pub fn set_native(on: bool) {
    if let Some(f) = native_marker() {
        let _ = if on { std::fs::write(f, "1") } else { std::fs::remove_file(f) };
    }
}

/// The `ms-settings:` address of a rust-settings page: what "Open in Windows Settings" opens for it.
pub fn native_uri(page: &str) -> &'static str {
    match page {
        "display" => "ms-settings:display",
        "sound" => "ms-settings:sound",
        "power" => "ms-settings:powersleep",
        "network" => "ms-settings:network-status",
        "bluetooth" => "ms-settings:bluetooth",
        "apps" => "ms-settings:appsfeatures",
        "update" => "ms-settings:windowsupdate",
        "personalization" => "ms-settings:personalization",
        "about" => "ms-settings:about",
        _ => "ms-settings:",
    }
}

/// A second call while the first still waits is harmless.
pub fn open(uri: &str) {
    open_with(uri, !native());
}

/// Windows' own Settings at `uri`, whatever the "Win+I opens" choice is.
pub fn open_native(uri: &str) {
    open_with(uri, false);
}

fn open_with(uri: &str, own: bool) {
    if let (true, Some(target), Some(exe)) = (own, own_page(uri), own_exe()) {
        let mut cmd = Command::new(exe);
        if let Own::Page(page) = target {
            cmd.arg(page);
        }
        if cmd.stdin(Stdio::null()).creation_flags(0x0800_0000).spawn().is_ok() {
            return;
        }
    }
    // run() ends the desktop, so the desktop cannot run it itself: it died half way, with a black screen left (#412)
    if has_desktop(std::process::id()) {
        if let Ok(me) = std::env::current_exe() {
            let _ = Command::new(me).args(["--settings", uri]).stdin(Stdio::null()).spawn();
            return;
        }
    }
    let uri = uri.to_string();
    std::thread::spawn(move || run(&uri)); // shortcut: dies with the host process, which is long-lived (reshell, topbar)
}

/// `rust-explorer --settings <address>`: the desktop's helper, lives until Settings is closed.
pub fn open_and_wait(uri: &str) {
    run(uri);
}

/// Windows Settings > Default apps > this app: where the user picks the app as the default for its file types.
/// `app` is the value name under HKLM\SOFTWARE\RegisteredApplications (a per-machine install). Windows lets only the
/// user change the default, so a program can only open this page. The name is escaped for the query string.
pub fn default_apps_uri(app: &str) -> String {
    let mut s = String::from("ms-settings:defaultapps?registeredAppMachine=");
    for b in app.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::{Own, own_page, should_wait_for_explorer};

    #[test]
    fn default_apps_page_escapes_the_registered_name() {
        assert_eq!(super::default_apps_uri("WinRust Notepad"), "ms-settings:defaultapps?registeredAppMachine=WinRust%20Notepad");
        assert_eq!(super::default_apps_uri("WinRust-1.0_x~"), "ms-settings:defaultapps?registeredAppMachine=WinRust-1.0_x~");
        assert_eq!(super::default_apps_uri("Блокнот"), "ms-settings:defaultapps?registeredAppMachine=%D0%91%D0%BB%D0%BE%D0%BA%D0%BD%D0%BE%D1%82");
        assert_eq!(super::default_apps_uri("A&B=C"), "ms-settings:defaultapps?registeredAppMachine=A%26B%3DC");
    }

    #[test]
    fn wait_for_explorer_honors_native_desktop_override() {
        // Explorer is already up -> never wait.
        assert!(!should_wait_for_explorer(true, false, false, true));
        assert!(!should_wait_for_explorer(true, true, true, true));
        // Explorer is not the configured Winlogon shell -> never wait.
        assert!(!should_wait_for_explorer(false, false, false, false));
        assert!(!should_wait_for_explorer(false, true, true, false));
        // Explorer stays the shell (ReplaceExplorer off) -> wait.
        assert!(should_wait_for_explorer(false, false, false, true));
        assert!(should_wait_for_explorer(false, false, true, true));
        // Explorer is being replaced (ReplaceExplorer on, NativeDesktop off) -> do not wait.
        assert!(!should_wait_for_explorer(false, true, false, true));
        // NativeDesktop = 1 overrides ReplaceExplorer = 1 -> must wait so topbar/rs-shell do not race Explorer.
        assert!(should_wait_for_explorer(false, true, true, true));
    }

    #[test]
    fn lent_marker_lives_as_long_as_its_handle() {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::CreateMutexW};
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, super::w(super::LENT).as_ptr()) };
        assert!(!h.is_null());
        assert!(super::explorer_lent());
        unsafe { CloseHandle(h) };
        assert!(!super::explorer_lent(), "gone with the last handle (no Settings page is open during the test)");
    }

    #[test]
    fn only_exact_addresses_go_to_rust_settings() {
        assert_eq!(own_page("ms-settings:"), Some(Own::Home));
        assert_eq!(own_page("  MS-Settings: "), Some(Own::Home));
        assert_eq!(own_page("ms-settings:display"), Some(Own::Page("display")));
        assert_eq!(own_page("MS-Settings:Sound"), Some(Own::Page("sound")));
        assert_eq!(own_page("ms-settings:themes"), Some(Own::Page("personalization")));
        assert_eq!(own_page("ms-settings:powersleep"), Some(Own::Page("power")));
        assert_eq!(own_page("ms-settings:network-status"), Some(Own::Page("network")));
        assert_eq!(own_page("ms-settings:personalization-background"), None);
        assert_eq!(own_page("ms-settings:network-wifi"), Some(Own::Page("network")));
        assert_eq!(own_page("ms-settings:bluetooth"), Some(Own::Page("bluetooth")));
        assert_eq!(own_page("ms-settings:network-mobilehotspot"), Some(Own::Page("network")));
        assert_eq!(own_page("ms-settings:windowsupdate"), Some(Own::Page("update")));
        assert_eq!(own_page("ms-settings:shortcuts"), Some(Own::Page("shortcuts")));
        assert_eq!(own_page("ms-settings:easeofaccess"), None);
        assert_eq!(own_page("ms-settings:sound; calc"), None);
    }

    #[test]
    fn every_own_page_has_a_windows_address_that_comes_back_to_it() {
        for page in ["display", "sound", "power", "network", "bluetooth", "apps", "update", "personalization", "about"] {
            assert_eq!(own_page(super::native_uri(page)), Some(Own::Page(page)), "{page}");
        }
        assert_eq!(super::native_uri("nope"), "ms-settings:");
    }
}
