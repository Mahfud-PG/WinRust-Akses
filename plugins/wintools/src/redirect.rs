//! Standing in for Windows' programs (IFEO Debugger): which tool opens, and passing everything else to the real one.
use crate::gui::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::{Diagnostics::Debug::DebugActiveProcessStop, Diagnostics::Debug::DebugSetProcessKillOnExit, Environment::GetCommandLineW, Threading::*};

#[derive(PartialEq, Debug)]
pub enum To {
    Tool(&'static str, Option<String>),
    Windows,
    /// A COM/OLE server start of a program we only stand in for: nothing to show, end at once.
    Exit,
}

pub fn route(program: &str, args: &[String]) -> To {
    let name = |p: &str| p.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase();
    match name(program).as_str() {
        // Notepad takes an unquoted path with spaces; its switches (/p prints) stay Windows'
        "notepad.exe" if !args.iter().any(|a| a.starts_with('/')) => To::Tool("notepad", (!args.is_empty()).then(|| args.join(" "))),
        "calc.exe" => To::Tool("calc", None),
        // silent imports and exports (/s, /e, file.reg) must keep working
        "regedit.exe" if args.iter().all(|a| a.eq_ignore_ascii_case("-m") || a.eq_ignore_ascii_case("/m")) => To::Tool("regedit", None),
        "mmc.exe" if !args.iter().any(|a| a.to_lowercase().starts_with("/computer")) => {
            match args.iter().map(|a| name(a)).find(|a| a.ends_with(".msc")).as_deref() {
                Some("eventvwr.msc") => To::Tool("events", None),
                Some("devmgmt.msc") => To::Tool("devices", None),
                Some("diskmgmt.msc") => To::Tool("disks", None),
                _ => To::Windows,
            }
        }
        // Windows also starts Media Player as its OLE server (`wmplayer.exe /Play -Embedding`) for its own
        // file types: the file is not on the command line, it comes through COM. wintools cannot be that
        // server, and an empty Player window would leave the program that asked for it waiting.
        "wmplayer.exe" => {
            let embedding = args.iter().any(|a| matches!(a.to_ascii_lowercase().as_str(), "-embedding" | "/embedding" | "-automation" | "/automation"));
            match args.iter().find(|a| std::path::Path::new(a).is_file()) {
                _ if embedding => To::Exit,
                Some(f) => To::Tool("player", Some(f.clone())),
                None => To::Tool("player", None),
            }
        }
        _ => To::Windows,
    }
}

/// The command line without its first (our own) word.
pub fn tail(line: &str) -> &str {
    let line = line.trim_start();
    let end = match line.strip_prefix('"') {
        Some(rest) => rest.find('"').map_or(line.len(), |i| i + 2),
        None => line.find([' ', '\t']).unwrap_or(line.len()),
    };
    line[end..].trim_start()
}

/// Starts the real program with the same command line. A process created for debugging skips IFEO.
pub fn pass_through(program: &str) {
    let line = unsafe {
        let p = GetCommandLineW();
        let n = (0..).take_while(|&i| *p.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    };
    let tail = tail(&line);
    let mut cmd = w(tail);
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        if CreateProcessW(w(program).as_ptr(), cmd.as_mut_ptr(), null(), null(), 0, DEBUG_ONLY_THIS_PROCESS, null(), null(), &si, &mut pi) != 0 {
            DebugSetProcessKillOnExit(0);
            DebugActiveProcessStop(pi.dwProcessId);
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
        } else if GetLastError() == ERROR_ELEVATION_REQUIRED {
            // ask UAC for ourselves with the same arguments; elevated, the start above succeeds
            if let Ok(me) = std::env::current_exe() {
                windows_sys::Win32::UI::Shell::ShellExecuteW(null_mut(), w("runas").as_ptr(), w(&me.display().to_string()).as_ptr(), cmd.as_ptr(), null(), SW_SHOW);
            }
        } else {
            os_error(null_mut(), program, GetLastError());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_we_replace_is_taken_over() {
        let r = |p: &str, a: &[&str]| route(p, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let sys = r"C:\Windows\System32\";
        assert_eq!(r(&format!("{sys}NOTEPAD.EXE"), &["C:\\my", "file.txt"]), To::Tool("notepad", Some("C:\\my file.txt".into())));
        assert_eq!(r("notepad.exe", &["/p", "a.txt"]), To::Windows);
        assert_eq!(r("regedit.exe", &[]), To::Tool("regedit", None));
        assert_eq!(r("regedit.exe", &["/s", "x.reg"]), To::Windows);
        assert_eq!(r("mmc.exe", &[&format!("{sys}devmgmt.msc")]), To::Tool("devices", None));
        assert_eq!(r("mmc.exe", &["services.msc"]), To::Windows);
        assert_eq!(r("mmc.exe", &["eventvwr.msc", "/computer=srv"]), To::Windows);
        let media = format!(r"{}\Cargo.toml", env!("CARGO_MANIFEST_DIR"));
        assert_eq!(r("wmplayer.exe", &["/prefetch:6", "/Open", &media]), To::Tool("player", Some(media)));
        assert_eq!(r("wmplayer.exe", &["/Play", "-Embedding"]), To::Exit);
        assert_eq!(r("wmplayer.exe", &["/Enqueue", "-Embedding"]), To::Exit);
        assert_eq!(r("wmplayer.exe", &[]), To::Tool("player", None));
        assert_eq!(tail(r#""C:\a b\wintools.exe"  "C:\x\mmc.exe" gpedit.msc"#), r#""C:\x\mmc.exe" gpedit.msc"#);
        assert_eq!(tail("w.exe"), "");
    }
}
