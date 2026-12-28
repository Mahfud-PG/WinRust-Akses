// rs-shell              run as the user's shell: wallpaper, Run keys + Startup folders, topbar (restarted when it dies),
//                       explorer.exe as the fallback shell if topbar keeps dying
// rs-shell --enable     make it THIS user's shell (HKCU Winlogon\Shell; other users and the system are untouched)
// rs-shell --disable    back to the normal shell (deletes that one value)
// rs-shell --dry-run    print what it would start, change nothing
// rs-shell --overlay    run NEXT TO explorer.exe (it stays the shell): topbar + desktop + keep the bar alive. Started at logon by the "rs-overlay" scheduled task (HKCU Run as the fallback).
// Put it next to topbar.exe. Recovery from a black screen: Ctrl+Alt+Del -> Task Manager -> run explorer.exe,
// then `rs-shell --disable`; or sign in as another admin and run `reg delete` on the key printed by --enable.
// Also: starts `rust-explorer.exe --desktop` (desktop icons), Win+D = show desktop / bring the windows back (winrust-common),
// Win+E = file manager (rust-explorer.exe if next to us). Put rust-explorer.exe next to rs-shell.exe.
// shortcuts: Win+D only minimizes ordinary top-level windows (no per-monitor / virtual-desktop logic),
// Run .exe entries are started directly via winrust_common::launch::new_instance (CreateProcessW / ShellExecuteW; Task Manager's disabled list in StartupApproved is honoured; no
// RunOnce, no startup-delay rules), topbar's "open" still shells out to explorer.exe for /select; upgrade when those matter.
use std::{os::windows::process::CommandExt, path::PathBuf, process::Command, ptr, thread, time::{Duration, Instant}};
use windows_sys::{core::BOOL, Win32::{Foundation::{HWND, LPARAM, RECT}, UI::{Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey}, WindowsAndMessaging::*}}};
use winrust_common::{reg, startup};

const WINLOGON: &str = r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const NO_WINDOW: u32 = 0x0800_0000;

/// A Command with null std handles. After FreeConsole() the shell has no valid ones, and spawn() inheriting
/// them fails with "The handle is invalid" (this broke every start the first time).
fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    c
}

fn reg(args: &[&str]) -> Option<String> {
    let o = Command::new("reg").args(args).creation_flags(NO_WINDOW).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

type Values = [(String, u32, Vec<u8>)];

/// The command of the rust-settings colour filter's Run entry ("WinRustNightLight"), when the filter is on and the entry is
/// not turned off in Task Manager.
fn night_light_cmd(run: &Values, approved: &Values) -> Option<String> {
    let off = startup::parse_disabled(approved);
    startup::parse_run_values(run).into_iter().find(|(n, _)| n.eq_ignore_ascii_case("WinRustNightLight") && !off.contains(&n.to_lowercase())).map(|(_, c)| c)
}

/// The colour filter came up some 30 s after sign-in, with the rest of the Run keys once the bar and the desktop are up (or
/// never, when Explorer crashes before it gets to them): the screen was bright until then. The overlay starts it itself, at
/// once; the helper allows one copy per session (a mutex), so the start from the Run key later quits at once.
fn start_night_light() {
    let Some(c) = night_light_cmd(&reg::values(&format!(r"HKCU\{}", startup::RUN_KEY)), &reg::values(&startup::Scope::HkcuRun.approved_path())) else { return };
    let Some((exe, args)) = split_exe_command(&c) else { return };
    log(&format!("night light spawn -> {:?}", quiet(exe).raw_arg(&args).creation_flags(NO_WINDOW).spawn().map(|p| p.id())));
}

/// Expands `%VAR%` references present in the environment; unknown names are left untouched.
fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        let after = &rest[a + 1..];
        let Some(b) = after.find('%') else { break; };
        let name = &after[..b];
        if let Some(val) = (!name.is_empty()).then(|| std::env::var(name).ok()).flatten() {
            out.push_str(&rest[..a]);
            out.push_str(&val);
        } else {
            out.push_str(&rest[..a + b + 2]);
        }
        rest = &after[b + 1..];
    }
    out.push_str(rest);
    out
}

/// Splits a Run command line into `(exe_path, raw_args)` with `%VARS%` expanded; None when it is not an .exe we can tell apart (shortcuts, scripts, URIs).
fn split_exe_command(cmd: &str) -> Option<(String, String)> {
    let c = cmd.trim();
    if let Some(rest) = c.strip_prefix('"') {
        let (raw_exe, tail) = rest.split_once('"')?;
        let exe = expand_env(raw_exe.trim());
        return exe.to_ascii_lowercase().ends_with(".exe").then(|| (exe, expand_env(tail.trim())));
    }
    let expanded = expand_env(c);
    let low = expanded.to_ascii_lowercase();
    let mut from = 0;
    while let Some(rel) = low[from..].find(".exe") {
        let end = from + rel + 4;
        let exe = &expanded[..end];
        let tail = &expanded[end..];
        let valid_tail = tail.is_empty() || tail.starts_with(|ch: char| ch.is_ascii_whitespace());
        let valid_exe = !exe.contains('"') && (exe.contains(['\\', '/']) || !exe.chars().any(char::is_whitespace));
        if valid_tail && valid_exe {
            return Some((exe.to_string(), tail.trim().to_string()));
        }
        from = end;
    }
    None
}

/// The exe a Run command line points at, %VARS% expanded; None when it is not an .exe we can tell apart (scripts, URIs).
fn exe_path(cmd: &str) -> Option<String> {
    split_exe_command(cmd).map(|(exe, _)| exe)
}

fn exe_exists(p: &str) -> bool {
    if p.contains(['\\', '/']) {
        return std::path::Path::new(p).exists();
    }
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(p).exists()))
}

/// Everything the shell should start at logon (Run commands and Startup folder entries).
fn autostart() -> Vec<String> {
    let mut v = vec![];
    for scope in [startup::Scope::HklmRun, startup::Scope::HklmRun32, startup::Scope::HkcuRun] {
        let Some(key) = scope.run_path() else { continue };
        let disabled = startup::disabled_names(scope);
        v.extend(startup::parse_run_values(&reg::values(&key)).into_iter().filter(|(n, _)| !disabled.contains(&n.to_lowercase())).map(|(_, c)| c));
    }
    for scope in [startup::Scope::HkcuStartupFolder, startup::Scope::HklmStartupFolder] {
        let Some(d) = scope.folder_path() else { continue };
        let disabled = startup::disabled_names(scope); // Startup folder items are listed by file name
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if name == "desktop.ini" || disabled.contains(&name) { continue; }
            v.push(format!("\"{}\"", e.path().display()));
        }
    }
    let mut v = startup::dedup_commands(v); // the same program in the 64- and 32-bit keys starts once
    v.retain(|c| !c.to_lowercase().contains("rs-shell")); // never start ourselves twice
    // topbar's own helper (reshell) is started from our folder below, not from the Run entry that points into Program Files
    v.retain(|c| !c.to_lowercase().contains(r"\topbar\"));
    // a Run entry whose exe is gone is skipped silently by explorer; `cmd /c start` would pop an error dialog (Rave did)
    v.retain(|c| exe_path(c).is_none_or(|p| exe_exists(&p)));
    v
}

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

fn dir() -> PathBuf { std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())).unwrap_or_default() }

/// An exe next to us, else the one the topbar plugin installed (the rust-explorer plugin keeps only its own files in its folder).
fn find_exe(name: &str) -> PathBuf {
    let own = dir().join(name);
    if own.exists() { return own; }
    PathBuf::from(std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into())).join("topbar").join(name)
}

fn bar_up() -> bool { unsafe { !FindWindowW(wide("topbar").as_ptr(), std::ptr::null()).is_null() } }

/// Explorer is not the shell, so the dialogs it normally places (Windows' "How do you want to open this file?" chooser,
/// Properties, ...) can be created at (0,0) or off the monitor and get clipped (#191). Pull a shown top-level window back
/// inside its monitor when it sticks out. Small windows only, so a maximized or full-screen one is never touched.
unsafe fn keep_inside(h: HWND) {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL};
    unsafe {
        if h.is_null() || IsWindowVisible(h) == 0 || IsIconic(h) != 0 || IsZoomed(h) != 0 { return; }
        if GetAncestor(h, GA_ROOT) != h { return; } // top-level only: a child's rectangle is relative to its parent
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(h, &mut r) == 0 || r.right <= r.left || r.bottom <= r.top { return; }
        // not on any monitor at all = parked there on purpose; a tool or no-activate window (bars, popups sliding in) is no dialog
        if MonitorFromWindow(h, MONITOR_DEFAULTTONULL).is_null() { return; }
        if GetWindowLongW(h, GWL_EXSTYLE) as u32 & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 { return; }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 { return; }
        let a = mi.rcWork;
        if r.right - r.left > a.right - a.left || r.bottom - r.top > a.bottom - a.top { return; } // bigger than the screen: not a stray dialog
        let x = r.left.min(a.right - (r.right - r.left)).max(a.left);
        let y = r.top.min(a.bottom - (r.bottom - r.top)).max(a.top);
        if (x, y) != (r.left, r.top) {
            SetWindowPos(h, ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// Keeps stray dialogs on screen for sessions without Explorer. A WinEvent hook, not a poll: nothing runs until a window
/// shows, and only that window is looked at. Installed on its own thread, which pumps the messages the hook needs.
fn watch_stray_windows() {
    use windows_sys::Win32::UI::Accessibility::SetWinEventHook;
    unsafe extern "system" fn on_show(_hook: *mut std::ffi::c_void, _event: u32, h: HWND, id_object: i32, id_child: i32, _thread: u32, _time: u32) {
        if id_object == OBJID_WINDOW && id_child == CHILDID_SELF as i32 { unsafe { keep_inside(h) }; }
    }
    thread::spawn(|| unsafe {
        SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, ptr::null_mut(), Some(on_show), 0, 0, WINEVENT_OUTOFCONTEXT);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 { TranslateMessage(&m); DispatchMessageW(&m); }
    });
}

/// A minimized window left on screen (or minimized before the hide setting was applied) shows as a caption stub on
/// the desktop: park it where Windows itself parks hidden minimized windows.
unsafe extern "system" fn park(h: HWND, _: LPARAM) -> BOOL {
    unsafe {
        if IsWindowVisible(h) != 0 && IsIconic(h) != 0 {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            if r.left > -30000 { SetWindowPos(h, ptr::null_mut(), -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE); }
        }
        1
    }
}

/// HKCU\Control Panel\Desktop\WallPaper through the registry API: `reg query` prints in the OEM code page, which garbled
/// non-ASCII paths (a Cyrillic user name), and REG_EXPAND_SZ came back unexpanded.
/// Shell mode only: without explorer's transcoder the system desktop paints only BMP. Next to Explorer (`--overlay`) the
/// system wallpaper is never touched: Explorer shows the original itself.
fn set_wallpaper() {
    let Some(path) = winrust_common::wallpaper::bmp(false) else { return };
    unsafe { SystemParametersInfoW(0x14, 0, wide(&path.to_string_lossy()).as_ptr() as _, 0) }; // SPI_SETDESKWALLPAPER
}

/// Appends a line to %LOCALAPPDATA%\rs-shell\log.txt: a shell has no console, so this is the only way to see what it did.
fn log(msg: &str) {
    use std::io::Write;
    let Ok(base) = std::env::var("LOCALAPPDATA") else { return };
    let dir = PathBuf::from(base).join("rs-shell");
    let _ = std::fs::create_dir_all(&dir);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log.txt")) { let _ = writeln!(f, "[{t}] {msg}"); }
}

fn run_shell() {
    unsafe { windows_sys::Win32::System::Console::FreeConsole() };
    log("start");
    start_app_runtime();
    watch_stray_windows(); // Explorer is gone here: keep its dialogs (the "open this file" chooser) on screen (#191)
    // without explorer a minimized window is drawn as a little caption stub on the desktop (apps started with
    // --minimized left grey rectangles over the icons): hide them, the bar lists the windows anyway
    let mut mm = MINIMIZEDMETRICS { cbSize: size_of::<MINIMIZEDMETRICS>() as u32, iWidth: 0, iHorzGap: 0, iVertGap: 0, iArrange: ARW_HIDE };
    unsafe { SystemParametersInfoW(SPI_SETMINIMIZEDMETRICS, mm.cbSize, &mut mm as *mut _ as _, 0) };
    // the desktop is blank without explorer: repaint the user's wallpaper (again below, once the session has settled)
    thread::spawn(set_wallpaper); // the first conversion takes a second or two; do not hold up autostart
    // the desktop first: with no explorer the screen stays black until it is up
    let desktop = dir().join("rust-explorer.exe");
    // the rust-explorer desktop: class "Progman" (so Wallpaper Engine finds it), title "rs-desktop" (explorer's is "Program Manager")
    let desktop_up = || unsafe { !FindWindowW(wide("Progman").as_ptr(), wide("rs-desktop").as_ptr()).is_null() };
    log(&format!("desktop exe {} exists={} up={}", desktop.display(), desktop.exists(), desktop_up()));
    if desktop.exists() && !desktop_up() { log(&format!("desktop spawn -> {:?}", quiet(&desktop).arg("--desktop").spawn().map(|_| ()))); }
    let list = autostart();
    log(&format!("autostart: {} entries", list.len()));
    list.iter().for_each(|c| launch(c));
    thread::sleep(Duration::from_secs(4)); // topbar may already have been started by its own Run entry
    set_wallpaper();
    // no bar yet (its logon task is gone in user mode): start it and its hotkey helper from our folder, with our normal rights
    if !bar_up() { log(&format!("topbar spawn -> {:?}", quiet(find_exe("topbar.exe")).spawn().map(|_| ()))); }
    let hotkeys = find_exe("reshell.exe"); // lives in topbar's folder, not ours
    if hotkeys.exists() { log(&format!("reshell spawn -> {:?}", quiet(&hotkeys).spawn().map(|_| ()))); }
    // the supervisor runs on its own thread; this one owns the hotkeys (RegisterHotKey needs the thread's message loop)
    thread::spawn(supervise);
    hotkey_loop();
}

/// Show desktop (default Win+D) and the file manager (Win+E) for sessions where Explorer is not the shell; the keys are the
/// configurable ones (rust-shortcuts) and follow a change at once. Never returns.
fn hotkey_loop() {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use winrust_common::shortcuts::{self as sc, Action};
    use windows_sys::Win32::{Foundation::{LPARAM, WPARAM, HWND as H}, System::LibraryLoader::GetModuleHandleW, UI::Input::KeyboardAndMouse::UnregisterHotKey};
    static LAST: [AtomicU32; 2] = [const { AtomicU32::new(u32::MAX) }; 2];
    unsafe extern "system" fn proc(h: H, m: u32, w: WPARAM, l: LPARAM) -> isize {
        if m == winrust_common::shortcuts::msg() {
            winrust_common::shortcuts::reload();
            if !unsafe { sync(h) } {
                // Win+E/Win+D were still held by the shell Explorer at sign-in: RegisterHotKey does not wait for it,
                // so try again shortly (the overlay ends Explorer a few seconds later)
                unsafe { SetTimer(h, 2, 2_000, None) };
            }
            return 0;
        }
        if m == WM_TIMER {
            winrust_common::shortcuts::reload();
            if unsafe { sync(h) } {
                unsafe { KillTimer(h, 2) };
            } else {
                unsafe { SetTimer(h, 2, 2_000, None) };
            }
            return 0;
        }
        unsafe { DefWindowProcW(h, m, w, l) }
    }
    /// Registers the two shell hotkeys; false while one is held by another program, so the timer keeps retrying.
    unsafe fn sync(h: H) -> bool {
        let mut all = true;
        // While topbar's bar runs, its keyboard hook handles Win+E/Win+D itself: registering them here as well would run
        // every press twice (Win+D would toggle the desktop twice and look dead). Without the bar these are the fallback.
        let by_bar = bar_up();
        for (idx, (id, a)) in [(1, Action::ShellShowDesktop), (2, Action::ShellOpenFiles)].into_iter().enumerate() {
            let s = sc::get(a);
            let packed = if by_bar { 0 } else { s.pack() };
            if LAST[idx].load(Relaxed) == packed {
                continue;
            }
            unsafe { UnregisterHotKey(h, id) };
            if by_bar || s.is_none() {
                LAST[idx].store(packed, Relaxed);
                continue;
            }
            if unsafe { RegisterHotKey(h, id, s.mods | MOD_NOREPEAT, s.vk) } != 0 {
                LAST[idx].store(packed, Relaxed);
            } else {
                all = false;
                log(&format!("hotkey {id} ({}): register failed: {}", a.id(), std::io::Error::last_os_error()));
            }
        }
        all
    }
    unsafe {
        // a top-level window of our own: only those get the "shortcuts changed" broadcast
        let hi = GetModuleHandleW(ptr::null());
        let cls: Vec<u16> = "rs_shell_msg\0".encode_utf16().collect();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: hi, lpszClassName: cls.as_ptr(), ..std::mem::zeroed() });
        let win = CreateWindowExW(WS_EX_TOOLWINDOW, cls.as_ptr(), ptr::null(), WS_POPUP, 0, 0, 0, 0, ptr::null_mut(), ptr::null_mut(), hi, ptr::null());
        winrust_common::shortcuts::allow_broadcast(win as _);
        SetTimer(win, 1, 30_000, None);
        if !sync(win) {
            SetTimer(win, 2, 2_000, None);
        }
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
            match (m.message == WM_HOTKEY).then_some(m.wParam) {
                Some(1) => winrust_common::desktop::toggle_shortcut(), // primary-only when the user opted in
                Some(2) => { let fm = dir().join("rust-explorer.exe"); let _ = quiet(if fm.exists() { fm } else { "explorer.exe".into() }).spawn(); }
                _ => { TranslateMessage(&m); DispatchMessageW(&m); }
            }
        }
    }
}

/// Keeps topbar alive; if it will not stay up, hands the session to explorer.exe and ends the shell.
fn supervise() {
    let (mut starts, mut since, mut misses) = (0, Instant::now(), 0);
    loop {
        unsafe { EnumWindows(Some(park), 0) };
        if bar_up() { misses = 0; } else { misses += 1; }
        if misses >= 6 { // ~6 s: the loop ticks every second now
            if since.elapsed() > Duration::from_secs(120) { (starts, since) = (0, Instant::now()); }
            starts += 1;
            if starts > 3 || quiet(find_exe("topbar.exe")).spawn().is_err() {
                // topbar will not stay up: hand the session to explorer so the user is never left with nothing
                let _ = quiet(find_exe("topbar.exe")).arg("--restore").creation_flags(NO_WINDOW).status();
                start_shell_explorer(); // ends ShellAppRuntime first, or Explorer never takes the desktop
                std::process::exit(0);
            }
            misses = 0;
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// `rs-shell --overlay`: runs next to explorer.exe, which stays the real shell (Win+D / Win+E / wallpaper / Run keys are
/// its job). Starts topbar and the rust-explorer desktop on top of it and keeps the bar alive. Started from the user's
/// Run key, so it can live in a folder the user owns (Windows stopped starting our own shell at logon).
/// The rust-explorer plugin's "replace Explorer" switch (HKCU\Software\rs-shell\ReplaceExplorer = 1).
fn replace_on() -> bool {
    winrust_common::reg::get_dword(r"HKCU\Software\rs-shell", "ReplaceExplorer") == Some(1)
}

/// Wallpaper/desktop organisers need Explorer's actual shell, not a second Progman
/// painted over it. NativeDesktop overrides replacement AND suppresses our desktop.
/// Keeping Explorer alive alone would still leave two competing desktop surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DesktopPolicy {
    replace: bool,
    custom_desktop: bool,
}

impl DesktopPolicy {
    fn new(replace: bool, native: bool) -> Self {
        Self { replace: replace && !native, custom_desktop: !native }
    }
}

/// Ends the Explorer that runs as the shell (started without arguments). Folder windows (started with a path) and the COM
/// host (`/factory ... -Embedding`) are other explorer.exe processes and keep running.
fn kill_shell_explorer() -> bool {
    let n = winrust_common::proc::kill_shell_explorers();
    log(&format!("explorer shell stopped: {n}"));
    n > 0
}

/// How long after the overlay starts Explorer may be ended even without the markers below: newer Windows builds (26300)
/// no longer write them, and the overlay then waited forever. Explorer gets through the autostart well within this.
const AUTOSTART_GRACE: Duration = Duration::from_secs(90);

/// How long Explorer must have started no new program before it may go. It starts the autostart one program at a time
/// and waits up to 30 s for each GUI app to become idle (`WaitForInputIdle`), so a shorter pause does not mean the pass
/// is over: 35 s covers that wait and the gap between the Run keys and the Startup folder (#1296).
const AUTOSTART_QUIET: Duration = Duration::from_secs(35);

/// True once Explorer has begun this session's Run keys and Startup folder. The overlay starts at logon (a scheduled task),
/// before Explorer gets to them: ending Explorer earlier would lose the user's autostart apps. Explorer writes each marker
/// just before its pass, not after it (StartupHasBeenRun 30 ms before the first Startup folder app), so a marker alone
/// does not mean the programs are running: `may_end_explorer` also waits until Explorer stops starting new ones.
fn startup_run() -> bool {
    let k = format!(r"HKCU\{}", session_info());
    // read in place: this runs every 3 s during logon (it started two reg.exe processes each time)
    ["RunStuffHasBeenRun", "StartupHasBeenRun"].iter().all(|n| winrust_common::reg::exists(&format!(r"{k}\{n}"), None))
}

fn session_info() -> String {
    let mut sid = 0;
    unsafe { windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut sid) };
    format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\{sid}")
}

/// Writes a volatile value in this session's Explorer key: it must be gone at the next sign-in.
fn mark_session_value(name: &str) {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_VOLATILE, RegCloseKey, RegCreateKeyExW};
    let key = wide(&format!(r"{}\{name}", session_info()));
    let mut h = ptr::null_mut();
    let rc = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, ptr::null(), REG_OPTION_VOLATILE, KEY_WRITE, ptr::null(), &mut h, ptr::null_mut()) };
    if rc == 0 { unsafe { RegCloseKey(h) }; } else { log(&format!("session marker {name} not written: {rc}")); }
}

fn session_value(name: &str) -> bool {
    winrust_common::reg::exists(&format!(r"HKCU\{}\{name}", session_info()), None)
}

/// Tells ShellAppRuntime this session's Run keys are done. Without the marker it runs them itself, including the entries
/// turned off in Task Manager. Volatile like Explorer's own: it must be gone at the next sign-in.
fn mark_autostart_done() {
    mark_session_value("RunStuffHasBeenRun");
}

/// Our own volatile marker, written after the overlay ends Explorer and starts any autostart entries it missed.
/// A later overlay start in the same session must not reopen apps the user closed (#1296).
fn autostart_handled() -> bool {
    session_value("WinRustAutostartDone")
}

fn launch(c: &str) {
    if let Some((exe, args)) = split_exe_command(c) {
        // Uses CreateProcessW -> ShellExecuteW (or as_session_user when elevated), avoiding `cmd /c start` space/metacharacter parsing
        let ok = winrust_common::launch::new_instance(&exe, &args, "");
        log(&format!("start {c} -> {ok}"));
        return;
    }
    let r = quiet("cmd").raw_arg(format!("/c start \"\" {c}")).creation_flags(NO_WINDOW).spawn();
    log(&format!("start {c} -> {:?}", r.map(|_| ())));
}

/// Extracts the local target `.exe` path from a Windows `.lnk` (MS-SHLLINK) binary's LinkInfo block, if present.
/// Combines LocalBasePath with CommonPathSuffix (preferring Unicode offsets when LinkInfoHeaderSize >= 0x24).
fn parse_lnk_target(bytes: &[u8]) -> Option<String> {
    const CLSID: [u8; 16] = [0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46];
    let u16_le = |o: usize| bytes.get(o..o.checked_add(2)?).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_le = |o: usize| bytes.get(o..o.checked_add(4)?).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if u32_le(0)? != 0x4C || bytes.get(4..20)? != CLSID { return None; }
    let flags = u32_le(0x14)?;
    let mut pos = 76usize;
    if flags & 0x01 != 0 {
        let id_len = u16_le(pos)? as usize;
        pos = pos.checked_add(2)?.checked_add(id_len)?;
    }
    if flags & 0x02 == 0 { return None; }
    let info_size = u32_le(pos)? as usize;
    let hdr_size = u32_le(pos.checked_add(4)?)? as usize;
    let info_flags = u32_le(pos.checked_add(8)?)?;
    if hdr_size < 0x1C || info_size < hdr_size || info_flags & 1 == 0 { return None; }
    let info_end = pos.checked_add(info_size)?.min(bytes.len());
    let read_utf16 = |off_field: usize| -> Option<String> {
        let off = u32_le(pos.checked_add(off_field)?)? as usize;
        let start = pos.checked_add(off)?;
        if off == 0 || start >= info_end { return None; }
        let units: Vec<u16> = bytes[start..info_end]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    };
    let read_ansi = |off_field: usize| -> Option<String> {
        let off = u32_le(pos.checked_add(off_field)?)? as usize;
        let start = pos.checked_add(off)?;
        if off == 0 || start >= info_end { return None; }
        let slice = &bytes[start..info_end];
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        Some(String::from_utf8_lossy(&slice[..end]).into_owned())
    };
    let join_suffix = |mut base: String, suffix: Option<String>| -> String {
        if let Some(s) = suffix.filter(|s| !s.is_empty()) {
            if !base.ends_with(['\\', '/']) && !s.starts_with(['\\', '/']) {
                base.push('\\');
            }
            base.push_str(&s);
        }
        base
    };
    let path = if hdr_size >= 0x24 {
        read_utf16(0x1C).map(|b| join_suffix(b, read_utf16(0x20)))
    } else {
        None
    };
    // shortcut: ANSI LinkInfo without Unicode offsets is read as lossy UTF-8; non-ASCII Windows shortcuts normally write Unicode offsets
    let path = path.or_else(|| read_ansi(0x10).map(|b| join_suffix(b, read_ansi(0x18))))?;
    path.to_ascii_lowercase().ends_with(".exe").then_some(path)
}

/// Reads the target exe file name (lowercase) of a `.lnk` shortcut, if it points to a local `.exe`.
fn lnk_target_name(cmd: &str) -> Option<String> {
    let raw = cmd.trim().trim_matches('"');
    if !raw.to_ascii_lowercase().ends_with(".lnk") { return None; }
    let bytes = std::fs::read(raw).ok()?;
    let target = parse_lnk_target(&bytes)?;
    target.rsplit(['\\', '/']).next().filter(|n| !n.is_empty()).map(str::to_lowercase)
}

/// What Explorer's autostart should leave running: the exe names (lowercase) of the entries we can recognise
/// (including Startup folder `.lnk` shortcuts pointing at a local `.exe`), and how many we cannot (scripts, URIs, Store shortcuts).
fn expected_autostart(list: &[String]) -> (Vec<String>, usize) {
    // Script hosts and command shells run their script and quit at once: waiting for them to stay up would hold Explorer
    // until the grace time when Explorer writes no session markers.
    let transient = |name: &str| matches!(name, "wscript.exe" | "cscript.exe" | "mshta.exe" | "cmd.exe" | "powershell.exe" | "pwsh.exe");
    let exes: Vec<String> = list
        .iter()
        .filter_map(|c| {
            // Squirrel apps (Discord, Slack...) autostart as `Update.exe --processStart "App.exe"`: Update.exe quits at once,
            // the app is what keeps running
            let lc = c.to_lowercase();
            let name = if let Some(i) = lc.find("--processstart") {
                let app = c[i + "--processstart".len()..].trim_start().trim_start_matches('"');
                app.split(['"', ' ']).next().filter(|a| a.to_lowercase().ends_with(".exe")).map(str::to_lowercase)
            } else {
                exe_path(c)
                    .and_then(|p| std::path::Path::new(&p).file_name().map(|n| n.to_string_lossy().to_lowercase()))
                    .or_else(|| lnk_target_name(c))
            }?;
            (!transient(&name)).then_some(name)
        })
        .collect();
    let untracked = list.len() - exes.len();
    (exes, untracked)
}

/// Records every currently running process name (lowercase) so one-shot helpers and user-closed apps stay marked as started.
fn record_running(seen: &mut std::collections::HashSet<String>, running: &[(u32, String)]) {
    seen.extend(running.iter().map(|(_, n)| n.to_lowercase()));
}

/// The expected exes that have not been seen running yet.
fn missing_autostart<'a>(expected: &'a [String], seen: &std::collections::HashSet<String>) -> Vec<&'a str> {
    expected.iter().filter(|e| !seen.contains(e.as_str())).map(String::as_str).collect()
}

/// Explorer may go once every program we expect is running and Explorer had its startup delay (~10 s; 30 s when there
/// are entries we cannot watch, such as Startup folder shortcuts, which it runs in the same pass), or the grace time ran
/// out (an app that starts and quits at once). Explorer's own markers do not end the wait: it writes them before its pass,
/// and it can take 30 s per entry, so only `quiet` (35 s with no new child) shows the pass is done (#159, #1296).
fn may_end_explorer(since_start: Duration, all_running: bool, untracked: usize, quiet: Duration) -> bool {
    let settle = Duration::from_secs(if untracked > 0 { 30 } else { 15 });
    quiet >= AUTOSTART_QUIET && (since_start >= AUTOSTART_GRACE || (all_running && since_start >= settle))
}

/// Seconds since this session signed in; None when the session manager cannot tell.
fn session_age() -> Option<Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::RemoteDesktop::{WTSFreeMemory, WTSQuerySessionInformationW, WTS_CURRENT_SESSION, WTSLogonTime};
    let (mut buf, mut n) = (std::ptr::null_mut::<u16>(), 0u32);
    if unsafe { WTSQuerySessionInformationW(std::ptr::null_mut(), WTS_CURRENT_SESSION, WTSLogonTime, &mut buf, &mut n) } == 0 || buf.is_null() || n < 8 {
        return None;
    }
    let ft = unsafe { *(buf as *const FILETIME) };
    unsafe { WTSFreeMemory(buf as *mut _) };
    let ticks = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    let unix = (ticks / 10_000_000).checked_sub(11_644_473_600)?; // FILETIME: 100 ns since 1601-01-01
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(Duration::from_secs(now.saturating_sub(unix)))
}

/// Startup entries we cannot watch but can start ourselves: a quoted path to an existing script or shortcut file, or a
/// Run command through a script host (wscript.exe …, counted as untracked by expected_autostart). Junk in the Startup
/// folder such as a .bak is left alone, like Explorer does.
fn untracked_runnable(cmd: &str) -> bool {
    if exe_path(cmd).is_some() {
        return true;
    }
    let c = cmd.trim();
    let Some(rest) = c.strip_prefix('"') else { return false };
    let Some((path, tail)) = rest.split_once('"') else { return false };
    if !tail.trim().is_empty() {
        return false;
    }
    let p = std::path::Path::new(path);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "vbs" | "vbe" | "js" | "jse" | "wsf" | "bat" | "cmd" | "ps1" | "lnk" | "url" | "appref-ms") && p.is_file()
}

/// True when ending Explorer missed autostart entries that we must start ourselves: the first handling this session,
/// and Explorer had not finished its pass before the overlay started. A later start must not reopen closed apps.
/// `fresh_session` = we are within a couple of minutes of sign-in: Explorer writes its markers before the pass, so
/// markers at start do not mean the pass is done when the overlay itself starts at sign-in (the Startup folder was
/// never reached then: Hermes_Gateway.vbs and other scripts did not run).
fn fallback_allowed(handled: bool, markers_at_start: bool, explorer_started: bool, fresh_session: bool) -> bool {
    !handled && (!markers_at_start || explorer_started || fresh_session)
}

/// Run commands Explorer never started that we must start ourselves after ending Explorer.
fn fallback_commands(list: &[String], seen: &std::collections::HashSet<String>, relaunch: bool) -> Vec<String> {
    if !relaunch { return Vec::new(); }
    list.iter()
        .filter(|c| {
            let (exe, _) = expected_autostart(std::slice::from_ref(*c));
            if exe.is_empty() {
                untracked_runnable(c)
            } else {
                !missing_autostart(&exe, seen).is_empty()
            }
        })
        .cloned()
        .collect()
}

/// When Explorer last started a program: `kids` are its children now, `seen` the ones of the last look. Returns the
/// new `last` (now if a child is new) and keeps `kids` as the next `seen`.
fn last_start(seen: &mut Vec<u32>, kids: Vec<u32>, last: Instant, now: Instant) -> Instant {
    let new = kids.iter().any(|k| !seen.contains(k));
    *seen = kids;
    if new { now } else { last }
}

/// Store apps (Calculator) need the immersive shell services Explorer hosted: without them activation fails with "Class not
/// registered" or a hidden window (#242). ShellAppRuntime provides them without an Explorer shell.
fn start_app_runtime() {
    if winrust_common::settings::explorer_shell() { return; } // any other shell window (the topbar's, our desktop's) hosts no Store apps
    let Some(root) = std::env::var_os("SystemRoot") else { return };
    let runtime = PathBuf::from(root).join(r"System32\ShellAppRuntime.exe");
    if !runtime.exists() || winrust_common::proc::list().iter().any(|(_, n)| n.eq_ignore_ascii_case("ShellAppRuntime.exe")) { return; }
    mark_autostart_done(); // whoever calls this has run the autostart
    log(&format!("ShellAppRuntime spawn -> {:?}", quiet(runtime).spawn().map(|p| p.id())));
}

/// Gives the user Explorer back (with a normal, not elevated, token: the shell must never run elevated).
fn start_shell_explorer() {
    let r = winrust_common::proc::start_shell_explorer();
    log(&format!("explorer shell started -> {:?}", r.map(|_| ())));
}

/// Use the same desktop-session launcher as other WinRust programs: inheriting
/// an elevated overlay's token can break packaged shell experiences.
fn start_native_explorer() {
    let started = winrust_common::launch::program(r"C:\Windows\explorer.exe");
    log(&format!("native explorer start requested: {started}"));
}

fn overlay() {
    unsafe { windows_sys::Win32::System::Console::FreeConsole() };
    let policy = DesktopPolicy::new(replace_on(), reg::get_dword(r"HKCU\Software\rs-shell", "NativeDesktop") == Some(1));
    let replace = policy.replace;
    log(&format!("overlay start (replace explorer: {replace}, native desktop: {})", !policy.custom_desktop));
    if !policy.custom_desktop && winrust_common::proc::shell_explorers().is_empty() {
        start_native_explorer();
    }
    // Explorer kept as the shell: it must be up before the bar and our desktop (each waits for it too), or it never becomes the
    // shell; and the watch below must not count the waiting bar as one that keeps dying
    if !replace {
        let t = Instant::now();
        let ok = winrust_common::settings::wait_for_explorer(Duration::from_secs(45));
        log(&format!("explorer shell {} after {} s", if ok { "up" } else { "not up" }, t.elapsed().as_secs()));
    }
    if replace { watch_stray_windows(); } // Explorer is ended below: keep its dialogs on screen (#191)
    let wp = thread::spawn(|| winrust_common::wallpaper::bmp(false)); // the BMP the desktop window paints; the system wallpaper stays Explorer's
    start_night_light();
    if !bar_up() { log(&format!("topbar spawn -> {:?}", quiet(find_exe("topbar.exe")).spawn().map(|_| ()))); }
    // Win+I / Win+E / Win+D live in reshell: its Run entry may be missing (another account's HKCU), and without it Explorer's own Win+I
    // fails once the shell is gone. A second copy exits at once (one hook per session).
    let hk = find_exe("reshell.exe");
    if hk.exists() { log(&format!("reshell spawn -> {:?}", quiet(&hk).spawn().map(|_| ()))); }
    let _ = wp.join(); // the BMP conversion (only on a fresh install or a new wallpaper) finishes before the desktop paints it
    let desktop = dir().join("rust-explorer.exe");
    let up = || unsafe { !FindWindowW(wide("Progman").as_ptr(), wide("rs-desktop").as_ptr()).is_null() };
    if policy.custom_desktop && desktop.exists() && !up() { log(&format!("desktop spawn -> {:?}", quiet(&desktop).arg("--desktop").spawn().map(|_| ()))); }
    if replace {
        // Explorer is being replaced: this thread watches, the main one owns Win+D / Win+E
        thread::spawn(move || overlay_watch(policy, desktop, up));
        hotkey_loop();
    } else {
        overlay_watch(policy, desktop, up);
    }
}

/// Keeps topbar and the desktop alive. With `replace` it also ends the shell Explorer once both are up, and gives it back
/// (so the user is never left without a shell) if the bar will not stay up.
fn overlay_watch(policy: DesktopPolicy, desktop: PathBuf, up: impl Fn() -> bool) {
    let replace = policy.replace;
    let mut native_retry = Instant::now();
    let (mut starts, mut misses, mut dmiss, mut stable, mut killed) = (0, 0, 0, 0, false);
    let mut runtime_check: Option<Instant> = None;
    let began = Instant::now();
    let mut since = began; // the first of the bar restarts being counted
    // newer builds write no markers: watch for the autostart programs themselves instead of always waiting the full grace
    let (list, expected, untracked) = if replace {
        let list = autostart();
        let (expected, untracked) = expected_autostart(&list);
        (list, expected, untracked)
    } else {
        (Vec::new(), Vec::new(), 0)
    };
    let handled = replace && autostart_handled();
    let markers_at_start = replace && startup_run();
    let fresh_session = replace && session_age().is_some_and(|a| a < Duration::from_secs(180));
    if replace { log(&format!("autostart to wait for: {} exe(s) {:?}, {} other entr(ies), fresh session: {}", expected.len(), expected, untracked, fresh_session)); }
    // what the shell Explorer has started so far, and when it last started something (Startup folder shortcuts and Store
    // apps' startup tasks are its children too, even though we cannot name them in advance)
    let (mut kids, mut last) = (vec![], began);
    let mut seen_procs = std::collections::HashSet::new();
    loop {
        thread::sleep(Duration::from_secs(3));
        if !policy.custom_desktop && native_retry.elapsed() >= Duration::from_secs(15) {
            native_retry = Instant::now();
            if winrust_common::proc::shell_explorers().is_empty() { start_native_explorer(); }
        }
        if replace && !killed {
            // both our surfaces must be on screen before the system's one goes away
            stable = if bar_up() && up() { stable + 1 } else { 0 };
            record_running(&mut seen_procs, &winrust_common::proc::list());
            let missing = missing_autostart(&expected, &seen_procs);
            last = last_start(&mut kids, winrust_common::proc::children(&winrust_common::proc::shell_explorers()), last, Instant::now());
            if stable >= 3 && may_end_explorer(began.elapsed(), missing.is_empty(), untracked, last.elapsed()) {
                log(&format!("autostart done (markers: {}, after {} s, last start {} s ago, not running: {:?})", startup_run(), began.elapsed().as_secs(), last.elapsed().as_secs(), missing));
                let ended = kill_shell_explorer();
                killed = true;
                // Explorer wrote its markers before the pass and may have been stopped in the middle of it: start what
                // it never reached ourselves. Only once per session, and never when it had finished before we started.
                if ended {
                    let relaunch = fallback_allowed(handled, markers_at_start, last != began, fresh_session);
                    record_running(&mut seen_procs, &winrust_common::proc::list());
                    for c in fallback_commands(&list, &seen_procs, relaunch) {
                        log(&format!("autostart fallback: {c}"));
                        launch(&c);
                    }
                    mark_session_value("WinRustAutostartDone");
                }
            }
        }
        // The runtime can exit later, leaving Snipping Tool's clipboard formats without image data.
        // Once Explorer has ended, a shell window does not mean the runtime is up: the topbar can own it, and then no Store app opens.
        if replace && runtime_check.is_none_or(|last| last.elapsed() >= Duration::from_secs(30))
            && (unsafe { GetShellWindow().is_null() } || (killed && !winrust_common::settings::explorer_lent()))
        {
            start_app_runtime();
            runtime_check = Some(Instant::now());
        }
        // after we ended Explorer, a shell Explorer is back only because Settings needs it (common/src/settings.rs ends our
        // desktop for that and brings it back when Settings closes): a desktop raised under it leaves Store apps cloaked
        // asked only when the desktop is missing: a process snapshot plus a PEB read per explorer.exe every 3 s was for nothing
        // the marker first: Settings sets it before it ends our desktop, so the gap until Explorer shows up is covered too
        let lent = || winrust_common::settings::explorer_lent() || (replace && killed && !winrust_common::proc::shell_explorers().is_empty());
        dmiss = if policy.custom_desktop && desktop.exists() && !up() && !lent() { dmiss + 1 } else { 0 };
        if dmiss >= 2 { log(&format!("desktop respawn -> {:?}", quiet(&desktop).arg("--desktop").spawn().map(|_| ()))); dmiss = 0; }
        // After we ended the shell Explorer, a stray one may come back (Settings, an app, or a restart). End it again,
        // unless it is only lent by Settings. Kill promptly (no long cooldown) so a stray never stays visible for more
        // than one 3 s poll tick; the tick itself bounds how often we act.
        if replace && killed && !winrust_common::settings::explorer_lent() {
            let explorers = winrust_common::proc::shell_explorers();
            if !explorers.is_empty() {
                log(&format!("stray shell explorer detected: {}", explorers.len()));
                kill_shell_explorer();
            }
        }
        if bar_up() { misses = 0; continue; }
        misses += 1;
        if misses < 2 { continue; }
        if since.elapsed() > Duration::from_secs(120) { (starts, since) = (0, Instant::now()); } // as in supervise: rare crashes do not add up
        starts += 1;
        if starts > 3 || quiet(find_exe("topbar.exe")).spawn().is_err() {
            // the bar will not stay up: give the system's taskbar (and, if we ended it, Explorer) back and stop
            let _ = quiet(find_exe("topbar.exe")).arg("--restore").creation_flags(NO_WINDOW).status();
            if replace { start_shell_explorer(); }
            log("overlay: topbar keeps dying, system shell restored");
            return;
        }
        misses = 0;
    }
}

/// Windows will not start a shell from a folder the user can write to (a boot from %LOCALAPPDATA% fell back to explorer),
/// so the copy in Program Files is only a loader: it runs the real rs-shell from %LOCALAPPDATA%\plugin-launcher\bin, which
/// can be updated without admin. true = the user-folder shell took over (the loader must not run the shell logic as well).
/// A missing copy or one that dies within 3 s (it started nothing yet) leaves false: the loader then does the job itself.
fn bootstrap() -> bool {
    let Ok(base) = std::env::var("LOCALAPPDATA") else { return false };
    let real = PathBuf::from(base).join(r"plugin-launcher\bin\rs-shell.exe");
    let me = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
    let age = |p: &PathBuf| p.metadata().and_then(|m| m.modified()).ok();
    // an older user copy is a leftover (nothing writes there any more): the installed shell runs itself
    if !real.exists() || real.canonicalize().ok() == me || age(&real) < std::env::current_exe().ok().as_ref().and_then(age) {
        return false;
    }
    let t = Instant::now();
    match quiet(&real).spawn() {
        Ok(mut child) => {
            log(&format!("loader: started {}", real.display()));
            let _ = child.wait();
            t.elapsed() > Duration::from_secs(3)
        }
        Err(e) => {
            log(&format!("loader: cannot start {}: {e}", real.display()));
            false
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let code = match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => { if !bootstrap() { run_shell(); } 0 }
        ["--overlay"] => { overlay(); 0 }
        ["--dry-run"] => {
            println!("{}", winrust_common::tf!("desktop policy: {:?}", "desktop policy: {:?}", tw: "桌面原則：{:?}", DesktopPolicy::new(replace_on(), reg::get_dword(r"HKCU\Software\rs-shell", "NativeDesktop") == Some(1))));
            println!("{}", winrust_common::tf!("wallpaper: {:?}", "wallpaper: {:?}", tw: "桌布：{:?}", reg::get_text(r"HKCU\Control Panel\Desktop", "WallPaper")));
            autostart().iter().for_each(|c| println!("{}", winrust_common::tf!("autostart: {c}", "autostart: {c}", tw: "自動啟動：{c}")));
            let night = night_light_cmd(&reg::values(&format!(r"HKCU\{}", startup::RUN_KEY)), &reg::values(&startup::Scope::HkcuRun.approved_path()));
            println!("{}", winrust_common::tf!("night light (started by the overlay): {:?}", "night light (started by the overlay): {:?}", tw: "夜間光線（由浮動介面啟動）：{:?}", night.as_deref().and_then(split_exe_command)));
            println!("{}", winrust_common::tf!("topbar: {} ({})", "topbar: {} ({})", tw: "工作列：{}（{}）", find_exe("topbar.exe").display(), if find_exe("topbar.exe").exists() { winrust_common::t!("found", "found", tw: "已找到") } else { winrust_common::t!("MISSING", "MISSING", tw: "找不到") }));
            println!("{}", winrust_common::tf!("explorer ran this session's autostart: {}", "explorer ran this session's autostart: {}", tw: "檔案總管已執行本次登入的自動啟動項目：{}", startup_run()));
            0
        }
        ["--enable"] => {
            let exe = std::env::current_exe().unwrap_or_default();
            if !find_exe("topbar.exe").exists() {
                eprintln!("{}", winrust_common::tf!("refusing: topbar.exe is not next to {} (no bar = no way to launch anything)", "refusing: topbar.exe is not next to {} (no bar = no way to launch anything)", tw: "無法啟用：在 {} 所在的資料夾中找不到 topbar.exe。若沒有工作列，就無法啟動程式。", exe.display()));
                1
            } else if reg(&["add", WINLOGON, "/v", "Shell", "/t", "REG_SZ", "/d", &exe.to_string_lossy(), "/f"]).is_some() {
                println!("{}", winrust_common::tf!("done: you get rs-shell instead of explorer at the next sign-in.\nundo: rs-shell --disable   (or: reg delete \"{WINLOGON}\" /v Shell /f)", "done: you get rs-shell instead of explorer at the next sign-in.\nundo: rs-shell --disable   (or: reg delete \"{WINLOGON}\" /v Shell /f)", tw: "已完成。下次登入時，將以 rs-shell 取代檔案總管。\n若要還原，請執行 rs-shell --disable（或 reg delete \"{WINLOGON}\" /v Shell /f）"));
                0
            } else { eprintln!("{}", winrust_common::t!("reg add failed", "reg add failed", tw: "reg add 執行失敗")); 1 }
        }
        ["--disable"] => {
            // deleting a value that is not there is fine too
            let _ = reg(&["delete", WINLOGON, "/v", "Shell", "/f"]);
            println!("{}", winrust_common::t!("done: normal shell at the next sign-in", "done: normal shell at the next sign-in", tw: "已完成。下次登入時會還原 Windows 原有的桌面介面。"));
            0
        }
        _ => { eprintln!("{}", winrust_common::t!("usage: rs-shell [--enable | --disable | --dry-run]", "usage: rs-shell [--enable | --disable | --dry-run]", tw: "用法：rs-shell [--enable | --disable | --dry-run]")); 2 }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_desktop_overrides_replacement_and_prevents_desktop_respawn() {
        use super::DesktopPolicy;
        for replace in [false, true] {
            assert_eq!(DesktopPolicy::new(replace, true), DesktopPolicy { replace: false, custom_desktop: false });
        }
        assert_eq!(DesktopPolicy::new(true, false), DesktopPolicy { replace: true, custom_desktop: true });
        assert_eq!(DesktopPolicy::new(false, false), DesktopPolicy { replace: false, custom_desktop: true });
    }
    use super::{exe_path, may_end_explorer};
    use std::time::Duration;
    #[test]
    fn ends_explorer_after_the_pass_or_grace() {
        let (s, q) = (Duration::from_secs, Duration::from_secs(35)); // q: Explorer has started nothing new for 35 s
        assert!(!may_end_explorer(s(20), false, 0, q)); // apps are still missing: the grace time must end the wait
        assert!(may_end_explorer(s(90), false, 0, q)); // grace over, whatever is missing
        assert!(may_end_explorer(s(90), false, 3, q));
        // everything we watch is running: after Explorer's startup delay, longer with shortcuts we cannot watch
        assert!(!may_end_explorer(s(9), true, 0, q));
        assert!(may_end_explorer(s(15), true, 0, q));
        assert!(!may_end_explorer(s(20), true, 1, q));
        assert!(may_end_explorer(s(30), true, 1, q));
    }
    #[test]
    fn waits_while_explorer_still_starts_programs() {
        // #159, #1296: Explorer writes the markers before the Run entries and can wait 30 s for one app to become idle
        let recent = Duration::from_secs(2);
        let slow = Duration::from_secs(30); // less than AUTOSTART_QUIET (35 s)
        assert!(!may_end_explorer(Duration::from_secs(20), true, 0, recent));
        assert!(!may_end_explorer(Duration::from_secs(90), false, 0, recent));
        assert!(!may_end_explorer(Duration::from_secs(30), true, 1, recent));
        assert!(!may_end_explorer(Duration::from_secs(30), true, 0, slow));
        assert!(may_end_explorer(Duration::from_secs(30), true, 0, Duration::from_secs(35)));
    }
    #[test]
    fn starts_entries_explorer_never_reached() {
        use super::{fallback_allowed, fallback_commands};
        let list = [r"C:\a\x.exe".to_string(), r"C:\b\y.exe /bg".to_string(), r#""C:\Startup\missing.lnk""#.to_string(), "script.bat".to_string()];
        let mut seen = std::collections::HashSet::new();
        seen.insert("x.exe".to_string());
        assert_eq!(fallback_commands(&list, &seen, true), [r"C:\b\y.exe /bg".to_string()]);
        assert!(fallback_commands(&list, &seen, false).is_empty());
        assert!(fallback_allowed(false, false, false, false)); // sign-in, before Explorer's pass
        assert!(fallback_allowed(false, true, true, false)); // Explorer was in the middle of its pass
        assert!(!fallback_allowed(true, false, true, true)); // already handled this session
        assert!(!fallback_allowed(false, true, false, false)); // Explorer finished before we started
        assert!(fallback_allowed(false, true, false, true)); // at sign-in: markers written, pass not reached yet
    }
    #[test]
    fn starts_scripts_explorer_never_reached() {
        use super::fallback_commands;
        // Startup folder entries that are not .exe (Hermes_Gateway.vbs and friends): started once when Explorer was
        // ended at sign-in; a .bak is not runnable and a quoted path that does not exist is left alone.
        let dir = std::env::temp_dir().join(format!("rs-shell-autostart-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let vbs = dir.join("Hermes_Gateway.vbs");
        let bak = dir.join("9router.vbs.bak");
        std::fs::write(&vbs, "' test").unwrap();
        std::fs::write(&bak, "' test").unwrap();
        let q = |p: &std::path::Path| format!("\"{}\"", p.display());
        let list = [q(&vbs), q(&bak), r#""C:\nope\missing.vbs""#.to_string(), r#"wscript.exe "C:\x\a.vbs""#.to_string(), "script.bat".to_string()];
        let seen = std::collections::HashSet::new();
        let got = fallback_commands(&list, &seen, true);
        assert_eq!(got, [q(&vbs), r#"wscript.exe "C:\x\a.vbs""#.to_string()]);
        assert!(fallback_commands(&list, &seen, false).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn notices_each_program_explorer_starts() {
        let t0 = std::time::Instant::now();
        let (t1, t2, t3) = (t0 + Duration::from_secs(3), t0 + Duration::from_secs(6), t0 + Duration::from_secs(9));
        let mut seen = vec![];
        assert_eq!(super::last_start(&mut seen, vec![10, 11], t0, t1), t1); // the first look: everything is new
        assert_eq!(super::last_start(&mut seen, vec![10, 11], t1, t2), t1); // nothing new
        assert_eq!(super::last_start(&mut seen, vec![11], t1, t2), t1); // one quit: still nothing new
        assert_eq!(super::last_start(&mut seen, vec![11, 12], t1, t3), t3); // a new one
    }
    #[test]
    fn watches_the_autostart_exes() {
        let list = [r#""C:\a b\Steam.exe" -silent"#.to_string(), r"C:\d\y.exe /background".to_string(), r#""C:\Users\u\Startup\x.lnk""#.to_string()];
        let (exes, untracked) = super::expected_autostart(&list);
        assert_eq!((exes.clone(), untracked), (vec!["steam.exe".to_string(), "y.exe".to_string()], 1));
        let mut seen = std::collections::HashSet::new();
        super::record_running(&mut seen, &[(1, "STEAM.EXE".to_string()), (2, "explorer.exe".to_string())]);
        assert_eq!(super::missing_autostart(&exes, &seen), ["y.exe"]);
        super::record_running(&mut seen, &[(3, "y.exe".to_string())]);
        // one-shot helper exited on the next tick: still counted as started so it is not re-launched
        super::record_running(&mut seen, &[(2, "explorer.exe".to_string())]);
        assert!(super::missing_autostart(&exes, &seen).is_empty());
        // Squirrel: the app it starts, not Update.exe
        let sq = [r#"C:\Users\u\AppData\Local\Discord\Update.exe --processStart Discord.exe"#.to_string(), r#""C:\S\Update.exe" --processStart "slack.exe" --process-start-args "--startup""#.to_string()];
        assert_eq!(super::expected_autostart(&sq).0, ["discord.exe", "slack.exe"]);
        // script hosts and shells exit after their script: counted as untracked, not as apps that must keep running
        let scripts = [r#"wscript.exe "C:\x\a.vbs""#.to_string(), r#"powershell.exe -File C:\x\b.ps1"#.to_string(), r#""C:\Windows\System32\cmd.exe" /c C:\x\c.cmd"#.to_string()];
        assert_eq!(super::expected_autostart(&scripts), (vec![], 3));
    }
    #[test]
    fn finds_the_exe_in_run_commands() {
        assert_eq!(exe_path(r#""C:\a b\x.exe" --hidden"#).as_deref(), Some(r"C:\a b\x.exe"));
        assert_eq!(exe_path(r"C:\d\y.exe /background").as_deref(), Some(r"C:\d\y.exe"));
        assert_eq!(exe_path("script.bat"), None);
        assert!(exe_path(r"%windir%\system32\z.exe").unwrap().to_lowercase().ends_with(r"system32\z.exe"));
    }
    #[test]
    fn splits_and_quotes_unquoted_paths_with_spaces() {
        use super::{expand_env, split_exe_command};
        assert_eq!(
            split_exe_command(r"C:\Program Files\Realtek\Audio\HDA\RAVCpl64.exe -s"),
            Some((r"C:\Program Files\Realtek\Audio\HDA\RAVCpl64.exe".into(), "-s".into()))
        );
        assert_eq!(
            split_exe_command(r"C:\Program Files (x86)\Lenovo\Energy Management\Energy Management.exe"),
            Some((r"C:\Program Files (x86)\Lenovo\Energy Management\Energy Management.exe".into(), String::new()))
        );
        assert_eq!(
            split_exe_command(r"C:\my.exe.dir\app.exe /bg"),
            Some((r"C:\my.exe.dir\app.exe".into(), "/bg".into()))
        );
        assert_eq!(
            split_exe_command(r#""C:\Program Files\App\app.exe" --flag="a b""#),
            Some((r"C:\Program Files\App\app.exe".into(), r#"--flag="a b""#.into()))
        );
        assert_eq!(split_exe_command("launcher --run helper.exe"), None);
        assert_eq!(split_exe_command(r#""C:\Users\u\Startup\FxSound.lnk""#), None);
        assert!(expand_env(r"%NO_SUCH_VAR_12345%foo%windir%").starts_with("%NO_SUCH_VAR_12345%foo"));
    }
    #[test]
    fn night_light_entry_only_when_on() {
        let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).chain([0, 0]).collect::<Vec<u8>>();
        let run = vec![("Steam".to_string(), 1, utf16("x")), ("WinRustNightLight".to_string(), 1, utf16("\"C:\\Program Files\\rust-settings\\rust-settings.exe\" --nightlight"))];
        let c = super::night_light_cmd(&run, &[]).expect("entry found");
        assert_eq!(super::split_exe_command(&c), Some((r"C:\Program Files\rust-settings\rust-settings.exe".to_string(), "--nightlight".to_string())));
        let off = vec![("WinRustNightLight".to_string(), 3, vec![3, 0, 0, 0])];
        assert_eq!(super::night_light_cmd(&run, &off), None, "turned off in Task Manager");
        let empty = vec![("WinRustNightLight".to_string(), 1, vec![0, 0])];
        assert_eq!(super::night_light_cmd(&empty, &[]), None, "filter off: the value is empty");
    }

    #[test]
    fn parses_lnk_target_exe_from_link_info() {
        const CLSID: [u8; 16] = [0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46];
        // ANSI LocalBasePath + CommonPathSuffix
        let base = b"C:\\Program Files\\FxSound LLC\\FxSound\0";
        let suffix = b"FxSound.exe\0";
        let mut buf = vec![0u8; 76];
        buf[0..4].copy_from_slice(&76u32.to_le_bytes());
        buf[4..20].copy_from_slice(&CLSID);
        buf[0x14..0x18].copy_from_slice(&0x02u32.to_le_bytes());
        let hdr_size = 0x1Cu32;
        let suffix_off = hdr_size + base.len() as u32;
        let info_size = suffix_off + suffix.len() as u32;
        buf.extend_from_slice(&info_size.to_le_bytes());
        buf.extend_from_slice(&hdr_size.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes()); // VolumeIDAndLocalBasePath
        buf.extend_from_slice(&0u32.to_le_bytes()); // VolumeIDOffset
        buf.extend_from_slice(&hdr_size.to_le_bytes()); // LocalBasePathOffset
        buf.extend_from_slice(&0u32.to_le_bytes()); // CommonNetworkRelativeLinkOffset
        buf.extend_from_slice(&suffix_off.to_le_bytes()); // CommonPathSuffixOffset
        buf.extend_from_slice(base);
        buf.extend_from_slice(suffix);
        assert_eq!(super::parse_lnk_target(&buf).as_deref(), Some(r"C:\Program Files\FxSound LLC\FxSound\FxSound.exe"));
        let mut bad = buf.clone();
        bad[4] = 0xFF;
        assert_eq!(super::parse_lnk_target(&bad), None);
        assert_eq!(super::parse_lnk_target(b"not a lnk"), None);
    }
}
