//! rust-explorer --desktop: Explorer's own folder windows, which apps and scripts that start `explorer.exe /select,<file>`
//! themselves still get (#342: rust-explorer only answers `SHOpenFolderAndSelectItems`), come here instead. Such a window is hidden as soon as it shows, its folder and selected file are
//! read through `IShellWindows`, it is closed, and a window of ours opens on the same folder with the same file selected.
//! Namespace folders (This PC, Control Panel, Recycle Bin, ZIP files...) have no file system folder: those stay in Explorer,
//! where rust-explorer itself sends them (the "explore" verb).
use std::{cell::RefCell, os::windows::process::CommandExt, path::PathBuf, sync::atomic::{AtomicIsize, Ordering::Relaxed}, time::{Duration, Instant}};
use windows::Win32::{System::{Com::*, Variant::VARIANT}, UI::Shell::*};
use windows_core::Interface;
use windows_sys::Win32::{Foundation::HWND, UI::{Accessibility::{HWINEVENTHOOK, SetWinEventHook}, WindowsAndMessaging::*}};

/// The desktop window's timer that follows the hidden windows.
pub const TIMER: usize = 14;
static OWNER: AtomicIsize = AtomicIsize::new(0);
thread_local! {
    static PENDING: RefCell<Vec<(isize, Instant)>> = const { RefCell::new(Vec::new()) };
    static KEPT: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) }; // given back: showing them again is not a new window
}

/// Explorer selects the `/select` file a moment after its window shows: a window still without a selection then is a plain folder.
const SELECT_WAIT: Duration = Duration::from_millis(1500);
/// A window whose folder never shows (hung, or no folder window after all) is given back.
const GIVE_UP: Duration = Duration::from_secs(5);
/// How long the Explorer window has to go after WM_CLOSE before its process is left alone.
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// Starts watching (the desktop process, on its UI thread: the hook calls back through its message loop). Only when
/// the file manager stands in for Explorer (ReplaceExplorer): next to Explorer its windows are left alone.
pub fn start(owner: HWND) {
    if winrust_common::replacement_file_manager().is_none() {
        return;
    }
    OWNER.store(owner as isize, Relaxed);
    unsafe { SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, std::ptr::null_mut(), Some(shown), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) };
}

unsafe extern "system" fn shown(_: HWINEVENTHOOK, _: u32, hwnd: HWND, obj: i32, child: i32, _: u32, _: u32) {
    if obj != OBJID_WINDOW || child != 0 || !is_explorer_window(hwnd) {
        return;
    }
    let h = hwnd as isize;
    if KEPT.with_borrow_mut(|k| { k.retain(|&w| unsafe { IsWindow(w as HWND) } != 0); k.contains(&h) }) {
        return;
    }
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
        PENDING.with_borrow_mut(|p| if !p.iter().any(|&(w, _)| w == h) { p.push((h, Instant::now())) });
        SetTimer(OWNER.load(Relaxed) as HWND, TIMER, 50, None);
    }
}

fn is_explorer_window(hwnd: HWND) -> bool {
    let mut c = [0u16; 32];
    let n = unsafe { GetClassNameW(hwnd, c.as_mut_ptr(), c.len() as i32) } as usize;
    String::from_utf16_lossy(&c[..n]) == "CabinetWClass"
}

/// What a hidden window shows so far.
enum Seen {
    NotYet,
    Namespace,
    Folder(PathBuf, Option<PathBuf>),
}

fn look(h: isize) -> Seen {
    let text = |b: windows_core::Result<windows_core::BSTR>| b.ok().map(|s| PathBuf::from(s.to_string()));
    unsafe {
        let Ok(sw) = CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL) else { return Seen::NotYet };
        for i in 0..sw.Count().unwrap_or(0) {
            let Some(b) = sw.Item(&VARIANT::from(i)).ok().and_then(|d| d.cast::<IWebBrowser2>().ok()) else { continue };
            if b.HWND().map(|x| x.0).ok() != Some(h) {
                continue;
            }
            let Some(view) = b.Document().ok().and_then(|d| d.cast::<IShellFolderViewDual>().ok()) else { return Seen::NotYet };
            let Some(dir) = text(view.Folder().and_then(|f| f.cast::<Folder2>()).and_then(|f| f.Self_()).and_then(|s| s.Path())) else { return Seen::NotYet };
            if !dir.is_dir() {
                return Seen::Namespace;
            }
            let picked = view.SelectedItems().ok().filter(|s| s.Count().unwrap_or(0) > 0).and_then(|s| text(s.Item(&VARIANT::from(0)).and_then(|it| it.Path())));
            return Seen::Folder(dir, picked);
        }
    }
    Seen::NotYet
}

/// The command line that opens `dir` here, `file` selected: what rust-explorer's start understands.
pub(crate) fn open_args(dir: &std::path::Path, file: Option<&std::path::Path>) -> String {
    match file {
        Some(f) => format!("/select,\"{}\"", f.display()),
        // "C:\" quoted would end in \" (an escaped quote): the backslash is doubled before the closing quote
        None => {
            let d = dir.display().to_string();
            format!("\"{d}{}\"", if d.ends_with('\\') { "\\" } else { "" })
        }
    }
}

fn give_back(h: isize) {
    KEPT.with_borrow_mut(|k| k.push(h));
    unsafe { ShowWindow(h as HWND, SW_SHOW) };
}

fn hand_over(h: isize, dir: PathBuf, file: Option<PathBuf>) {
    let started = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).raw_arg(open_args(&dir, file.as_deref())).spawn());
    match started {
        Ok(_) => {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(h as HWND, &mut pid);
                PostMessageW(h as HWND, WM_CLOSE, 0, 0);
            }
            end_host(h, pid);
        }
        Err(_) => give_back(h),
    }
}

/// The window's process is not the shell but a folder host: Windows starts one explorer.exe per folder command the shell
/// does not handle (`explorer.exe <path>`, `/e,`, `/select,`, the COM host `/factory,{...} -Embedding`), and it stays as a
/// windowless process after its window is closed from outside (#1957). Once the window is gone, end it unless it shows
/// another one.
fn end_host(h: isize, pid: u32) {
    if pid == 0 || pid == std::process::id() || !winrust_common::proc::is_folder_host(pid) {
        return;
    }
    std::thread::spawn(move || {
        let deadline = Instant::now() + CLOSE_WAIT;
        loop {
            if unsafe { IsWindow(h as HWND) } == 0 {
                if !shows_a_window(pid) {
                    winrust_common::proc::kill_folder_host(pid);
                }
                return;
            }
            if Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
}

/// Whether the process owns a visible top-level window or another pending Explorer folder window.
fn shows_a_window(pid: u32) -> bool {
    unsafe extern "system" fn visit(h: HWND, pid: isize) -> i32 {
        let mut owner = 0u32;
        unsafe {
            GetWindowThreadProcessId(h, &mut owner);
            if owner == pid as u32 && (IsWindowVisible(h) != 0 || is_explorer_window(h)) {
                return 0;
            }
        }
        1
    }
    unsafe { EnumWindows(Some(visit), pid as isize) == 0 }
}

/// One timer tick: hands over or gives back what is ready. False = nothing left to follow (the timer can stop).
pub fn tick() -> bool {
    let now = Instant::now();
    let mut left = Vec::new();
    for (h, since) in PENDING.take() {
        if unsafe { IsWindow(h as HWND) } == 0 {
            continue;
        }
        let waited = now.duration_since(since);
        match look(h) {
            Seen::Folder(dir, file) if file.is_some() || waited >= SELECT_WAIT => hand_over(h, dir, file),
            Seen::Namespace => give_back(h),
            _ if waited >= GIVE_UP => give_back(h),
            _ => left.push((h, since)),
        }
    }
    let more = !left.is_empty();
    PENDING.with_borrow_mut(|p| p.extend(left));
    more
}

#[cfg(test)]
mod tests {
    use super::open_args;
    use std::path::Path;

    #[test]
    fn hand_over_command_lines() {
        assert_eq!(open_args(Path::new(r"C:\Windows\System32\drivers\etc"), Some(Path::new(r"C:\Windows\System32\drivers\etc\services"))), r#"/select,"C:\Windows\System32\drivers\etc\services""#);
        assert_eq!(open_args(Path::new(r"D:\Mes jeux"), None), r#""D:\Mes jeux""#);
        assert_eq!(open_args(Path::new(r"C:\"), None), r#""C:\\""#); // read back as C:\ , not C:"
    }
}
