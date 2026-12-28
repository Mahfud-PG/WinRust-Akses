//! Process helpers on plain Win32, so nobody has to start PowerShell (30-60 MB and 0.3 s) just to list or end a process.
use std::{ffi::c_void, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::{
            Debug::ReadProcessMemory,
            ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        },
        Threading::{OpenProcess, TerminateProcess},
    },
};

const _: () = assert!(size_of::<usize>() == 8, "the PEB offsets below are x64"); // shortcut: x64 only, add the x86 offsets if a 32-bit build appears

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(h: *mut c_void, class: u32, out: *mut c_void, len: u32, ret: *mut u32) -> i32;
}

/// Calls `f` with every running process (one snapshot).
fn each(mut f: impl FnMut(&PROCESSENTRY32W)) {
    unsafe {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if s == INVALID_HANDLE_VALUE {
            return;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(s, &mut e) != 0;
        while ok {
            f(&e);
            ok = Process32NextW(s, &mut e) != 0;
        }
        CloseHandle(s);
    }
}

/// `(pid, exe name)` of every running process.
pub fn list() -> Vec<(u32, String)> {
    let mut v = vec![];
    each(|e| {
        let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
        v.push((e.th32ProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
    });
    v
}

/// Pids of the running processes that one of `parents` started.
pub fn children(parents: &[u32]) -> Vec<u32> {
    let mut v = vec![];
    if !parents.is_empty() {
        each(|e| if parents.contains(&e.th32ParentProcessID) { v.push(e.th32ProcessID) });
    }
    v
}

/// Exe file name of one process (`SearchHost.exe`), without a snapshot of all of them. None when it cannot be opened.
pub fn exe_name(pid: u32) -> Option<String> {
    exe_path(pid).map(|path| path.rsplit('\\').next().unwrap_or("").to_string())
}

/// Full path of the exe of one process. None when it cannot be opened.
pub fn exe_path(pid: u32) -> Option<String> {
    use windows_sys::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let (mut b, mut n) = ([0u16; 520], 520u32);
        let ok = QueryFullProcessImageNameW(h, 0, b.as_mut_ptr(), &mut n) != 0;
        CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&b[..n as usize]))
    }
}

/// Ends every process started from the exe at `path`. By path, not by name: `taskkill /im wiztree.exe` also ends the real
/// WizTree (its 32-bit exe is WizTree.exe), and names are no proof of anything. Returns how many were ended.
pub fn kill_exe(path: &std::path::Path) -> usize {
    let want = path.to_string_lossy().to_lowercase();
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return 0 };
    let hits: Vec<u32> = pids(&name).into_iter().filter(|&p| exe_path(p).is_some_and(|e| e.to_lowercase() == want)).collect();
    hits.iter().for_each(|&p| kill(p));
    hits.len()
}

/// Pids of the processes with this exe name (case-insensitive, e.g. `explorer.exe`).
pub fn pids(name: &str) -> Vec<u32> {
    list().into_iter().filter(|(_, n)| n.eq_ignore_ascii_case(name)).map(|p| p.0).collect()
}

/// Reads the command line from an already-opened process handle (`PROCESS_QUERY_INFORMATION | PROCESS_VM_READ`).
unsafe fn cmdline_handle(h: *mut c_void) -> Option<String> {
    unsafe {
        let read = |addr: usize, buf: *mut c_void, n: usize| ReadProcessMemory(h, addr as *const c_void, buf, n, null_mut()) != 0;
        let mut pbi = [0usize; 6]; // PROCESS_BASIC_INFORMATION: [1] = PebBaseAddress
        if NtQueryInformationProcess(h, 0, pbi.as_mut_ptr().cast(), 48, null_mut()) != 0 {
            return None;
        }
        let mut params = 0usize; // PEB.ProcessParameters
        if !read(pbi[1] + 0x20, (&mut params as *mut usize).cast(), 8) {
            return None;
        }
        let mut us = [0u8; 16]; // RTL_USER_PROCESS_PARAMETERS.CommandLine, a UNICODE_STRING: len u16, max u16, pad, buffer ptr
        if !read(params + 0x70, us.as_mut_ptr().cast(), 16) {
            return None;
        }
        let len = crate::utf16::whole_units(u16::from_le_bytes([us[0], us[1]]) as usize);
        let buf = usize::from_le_bytes(us[8..16].try_into().ok()?);
        let mut w = vec![0u16; len / 2];
        if !read(buf, w.as_mut_ptr().cast(), len) {
            return None;
        }
        Some(String::from_utf16_lossy(&w))
    }
}

/// The command line of a process of the same user, read from its PEB. None when it cannot be opened.
pub fn cmdline(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(0x0410, 0, pid); // QUERY_INFORMATION | VM_READ
        if h.is_null() {
            return None;
        }
        let r = cmdline_handle(h);
        CloseHandle(h);
        r
    }
}

pub fn kill(pid: u32) {
    unsafe {
        let h = OpenProcess(1, 0, pid); // PROCESS_TERMINATE
        if !h.is_null() {
            TerminateProcess(h, 1);
            CloseHandle(h);
        }
    }
}

/// The executable token of a command line (unquoted) and the rest, trimmed.
pub fn split_exe(c: &str) -> Option<(&str, &str)> {
    let c = c.trim();
    if let Some(stripped) = c.strip_prefix('"') {
        stripped.find('"').map(|i| (&stripped[..i], stripped[i + 1..].trim()))
    } else {
        Some(match c.find(char::is_whitespace) {
            Some(i) => (&c[..i], c[i..].trim()),
            None => (c, ""),
        })
    }
}

/// Whether the token names the explorer.exe executable (its last path element).
fn is_explorer(exe: &str) -> bool {
    exe.rsplit(['\\', '/']).next().unwrap_or(exe).eq_ignore_ascii_case("explorer.exe")
}

/// Whether `rest` contains only simple shell switches (no path, comma, or colon). Switches with a comma or a path
/// (`/e,C:\Users`, `/select,...`, `/root,...`, `/factory,{...}`) start folder windows or the COM host; on Windows 11 26H2
/// the stray shell Explorer can also restart with other switches (#1362), so any simple `/switch` counts as the shell.
fn is_shell_args(rest: &str) -> bool {
    rest.split_whitespace().all(|tok| {
        tok.strip_prefix('/').is_some_and(|name| !name.is_empty() && !name.contains([',', '\\', '/', ':', '"']))
    })
}

/// An explorer.exe started with no path: the one that runs as the shell. Folder windows (started with a path) and the COM host
/// (`/factory ... -Embedding`) are other explorer.exe processes and must stay while their window is open.
fn is_shell_cmdline(c: &str) -> bool {
    split_exe(c).is_some_and(|(exe, rest)| is_explorer(exe) && is_shell_args(rest))
}

/// An explorer.exe that is not the shell: a folder window (a path, `/e,`, `/select,`) or the COM host a folder open starts
/// (`/factory,{...} -Embedding`). Windows starts one process per such command, and it outlives its window when the window
/// is closed from outside (#1957).
fn is_folder_host_cmdline(c: &str) -> bool {
    split_exe(c).is_some_and(|(exe, rest)| is_explorer(exe) && !is_shell_args(rest))
}

/// Whether `path` is the real Windows `explorer.exe` under `%SystemRoot%`.
fn is_windows_explorer_path(path: &str) -> bool {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    path.eq_ignore_ascii_case(&format!(r"{}\explorer.exe", root.trim_end_matches('\\')))
}

/// Whether `pid` is such a folder host: the real `%SystemRoot%\explorer.exe` whose command line is not the shell's.
pub fn is_folder_host(pid: u32) -> bool {
    exe_path(pid).is_some_and(|p| is_windows_explorer_path(&p)) && cmdline(pid).is_some_and(|c| is_folder_host_cmdline(&c))
}

/// Verifies `pid` is a Windows folder host and terminates it using the same process handle (no PID-reuse race).
pub fn kill_folder_host(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;
    unsafe {
        let h = OpenProcess(0x0411, 0, pid); // TERMINATE | QUERY_INFORMATION | VM_READ
        if h.is_null() {
            return false;
        }
        let (mut b, mut n) = ([0u16; 520], 520u32);
        let ok = QueryFullProcessImageNameW(h, 0, b.as_mut_ptr(), &mut n) != 0
            && is_windows_explorer_path(&String::from_utf16_lossy(&b[..n as usize]))
            && cmdline_handle(h).is_some_and(|c| is_folder_host_cmdline(&c));
        if ok {
            TerminateProcess(h, 1);
        }
        CloseHandle(h);
        ok
    }
}

/// Pids of the explorer.exe processes that are a shell.
pub fn shell_explorers() -> Vec<u32> {
    pids("explorer.exe").into_iter().filter(|&p| cmdline(p).is_some_and(|c| is_shell_cmdline(&c))).collect()
}

/// How many shell Explorers were ended.
pub fn kill_shell_explorers() -> usize {
    let v = shell_explorers();
    v.iter().for_each(|&p| kill(p));
    v.len()
}

/// Whether this process runs with an elevated (administrator) token.
pub fn elevated() -> bool {
    use windows_sys::Win32::{Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation}, System::Threading::{GetCurrentProcess, OpenProcessToken}};
    let (mut t, mut e, mut n) = (null_mut(), TOKEN_ELEVATION { TokenIsElevated: 0 }, 0u32);
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t) == 0 {
            return false;
        }
        let ok = GetTokenInformation(t, TokenElevation, &mut e as *mut _ as _, size_of::<TOKEN_ELEVATION>() as u32, &mut n);
        CloseHandle(t);
        ok != 0 && e.TokenIsElevated != 0
    }
}

/// Starts Explorer as the shell with the user's normal token. From an elevated caller (the installer's uninstall, the bar)
/// that is the session's own token (`launch`): under the old `runas /trustlevel` one Explorer was a shell that never showed
/// a Store app, so after uninstalling WinRust Start and Settings did not open until a restart.
pub fn start_shell_explorer() -> std::io::Result<()> {
    // rs-shell's stand-in shell (#242) would keep the shell window and stop Explorer from taking the desktop (#498)
    pids("ShellAppRuntime.exe").into_iter().for_each(kill);
    crate::launch::executable_args(std::path::Path::new(r"C:\Windows\explorer.exe"), &[]).then_some(()).ok_or_else(|| std::io::Error::other("explorer.exe was not started"))
}

#[cfg(test)]
mod tests {
    use super::{is_folder_host_cmdline, is_shell_cmdline};

    #[test]
    fn only_a_bare_explorer_is_the_shell() {
        assert!(is_shell_cmdline(r"C:\Windows\explorer.exe"));
        assert!(is_shell_cmdline(r#""C:\Windows\explorer.exe""#));
        assert!(is_shell_cmdline(r#""C:\Windows\EXPLORER.EXE" /NoUACCheck "#));
        assert!(is_shell_cmdline(r"C:\Windows\explorer.exe /LOADSAVEDWINDOWS"));
        assert!(is_shell_cmdline(r"C:\Windows\explorer.exe /NoUACCheck /LOADSAVEDWINDOWS"));
        assert!(is_shell_cmdline(r"C:\Windows\explorer.exe /SomeNewSwitch")); // 26H2 stray shell (#1362)
        assert!(!is_shell_cmdline(r"C:\Windows\explorer.exe C:\Users"));
        assert!(!is_shell_cmdline(r"C:\Windows\explorer.exe /factory,{5BD95610-9434-43C2-886C-57852CC8A120} -Embedding"));
        assert!(!is_shell_cmdline(r"C:\Windows\explorer.exe /e,C:\Users"));
        assert!(!is_shell_cmdline(r"C:\Windows\explorer.exe /root,C:\Users"));
        assert!(!is_shell_cmdline(r"C:\Windows\explorer.exe /select,C:\Users\a.txt"));
        assert!(!is_shell_cmdline(r#"C:\Windows\explorer.exe /select,"C:\Users\a b.txt""#));
        assert!(!is_shell_cmdline(r"C:\Windows\explorer.exe ms-settings:"));
    }

    #[test]
    fn folder_hosts_are_explorer_processes_that_are_not_the_shell() {
        assert!(is_folder_host_cmdline(r"C:\Windows\explorer.exe /factory,{75dff2b7-6936-4c06-a8bb-676a7b00b24b} -Embedding"));
        assert!(is_folder_host_cmdline(r#""C:\Windows\explorer.exe" /factory,{5BD95610-9434-43C2-886C-57852CC8A120} -Embedding"#));
        assert!(is_folder_host_cmdline(r"C:\Windows\explorer.exe C:\Users"));
        assert!(is_folder_host_cmdline(r"C:\Windows\explorer.exe /e,C:\Users"));
        assert!(is_folder_host_cmdline(r"C:\Windows\explorer.exe /select,C:\Users\a.txt"));
        assert!(!is_folder_host_cmdline(r"C:\Windows\explorer.exe"));
        assert!(!is_folder_host_cmdline(r"C:\Windows\explorer.exe /NoUACCheck"));
        assert!(!is_folder_host_cmdline(r"C:\Program Files\Not Explorer\myexplorer.exe C:\Users"));
        assert!(!is_folder_host_cmdline(r"C:\Windows\notepad.exe C:\Users"));
    }

    #[test]
    fn lists_own_process() {
        let me = std::process::id();
        assert!(super::list().iter().any(|(p, _)| *p == me));
        assert!(super::cmdline(me).is_some_and(|c| !c.is_empty()));
        let name = super::exe_name(me).unwrap();
        assert!(name.to_lowercase().ends_with(".exe") && !name.contains('\\'), "{name}");
        assert!(super::list().iter().any(|(p, n)| *p == me && n.eq_ignore_ascii_case(&name)));
    }

    #[test]
    fn lists_the_children_of_a_process() {
        let mut child = std::process::Command::new("cmd").args(["/c", "ping -n 30 127.0.0.1 >nul"]).spawn().unwrap();
        let kids = super::children(&[std::process::id()]);
        let _ = child.kill();
        let _ = child.wait();
        assert!(kids.contains(&child.id()), "{kids:?}");
        assert!(super::children(&[]).is_empty());
    }
}
