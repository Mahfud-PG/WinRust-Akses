//! The old File Explorer shortcut and the default Rust shortcut are aliases only while
//! Rust Explorer handles folders. Native shell windows keep their own taskbar behavior.
use super::*;
use i18n::files::{Target, windows_explorer};

pub(super) const NAME: &str = "Rust Explorer";
pub(super) const UNPINNED: &str = "winrust:file-manager|";
const EXPLORER_AUMID: &str = "microsoft.windows.explorer";

// Process-wide, not thread_local: the elevated keyboard hook thread (run.rs kb_hook) reads it for Win+E, and a
// thread_local copy there was always None, so Win+E was never owned and did nothing with Explorer gone.
pub(super) static INSTALLED: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

pub(super) fn replacement() -> Option<PathBuf> {
    INSTALLED.read().ok().and_then(|p| p.clone())
}

fn default_rust_link(exe: &str, installed: &std::path::Path) -> bool {
    let key = |p: &str| p.replace('/', "\\").to_lowercase();
    let exe = key(exe);
    if key(&installed.to_string_lossy()) == exe {
        return true;
    }
    [("LOCALAPPDATA", r"plugin-launcher\bin\rust-explorer.exe"), ("ProgramFiles", r"topbar\rust-explorer.exe")]
        .iter().any(|(base, path)| std::env::var_os(base).is_some_and(|base| key(&PathBuf::from(base).join(path).to_string_lossy()) == exe))
}

/// The pin's icon can point at Explorer even for an unrelated namespace target. Read the actual
/// target for explicit executable links; the stock namespace shortcut has a known AUMID.
pub(super) unsafe fn is_alias(link: Option<&[u16]>, exe: &str, args: &str, id: &str, installed: &std::path::Path) -> bool {
    args.trim().is_empty() && (default_rust_link(exe, installed)
        || (id.eq_ignore_ascii_case(EXPLORER_AUMID) && (exe.is_empty() || windows_explorer(exe)))
        || (windows_explorer(exe) && link.is_none_or(|lnk| link_path(lnk).is_some_and(|p| windows_explorer(&p)))))
}

pub(super) unsafe fn link_path(lnk: &[u16]) -> Option<String> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
    link.cast::<IPersistFile>().ok()?.Load(PCWSTR(lnk.as_ptr()), STGM(0)).ok()?;
    let mut b = [0u16; 520];
    link.GetPath(&mut b, null_mut(), 0).ok()?;
    Some(expand_env(&wstr_of(&b)))
}

pub(super) unsafe fn target(path: &str, installed: &std::path::Path) -> Option<Target> {
    if path.to_lowercase().ends_with(".lnk") {
        let lnk = wide(path);
        let direct = link_path(&lnk)?;
        let args = lnk_args(&lnk);
        if windows_explorer(&direct) || default_rust_link(&direct, installed) {
            return Target::explorer_args(&expand_env(&args));
        }
        if direct.is_empty() && args.is_empty() && lnk_aumid(&lnk).eq_ignore_ascii_case(EXPLORER_AUMID) {
            return Some(Target::Default);
        }
        return Target::directory(&direct);
    }
    if path.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("/select,")) {
        return Target::explorer_args(&expand_env(path));
    }
    Target::directory(&expand_env(path))
}

pub(super) unsafe fn window(w: HWND, exe: &str) -> bool {
    if !std::path::Path::new(exe).file_name().is_some_and(|name| name.eq_ignore_ascii_case("rust-explorer.exe")) {
        return false;
    }
    let mut class = [0; 32];
    let n = GetClassNameW(w, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&class[..n]) == "RustExplorer"
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn shortcut(dir: &std::path::Path, name: &str, target: &str, args: &str) -> PathBuf {
        let file = dir.join(name);
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        sl.SetPath(PCWSTR(wide(target).as_ptr())).unwrap();
        sl.SetArguments(PCWSTR(wide(args).as_ptr())).unwrap();
        sl.cast::<IPersistFile>().unwrap().Save(PCWSTR(wide(&file.to_string_lossy()).as_ptr()), true).unwrap();
        file
    }

    #[test]
    fn original_and_rust_shortcuts_share_the_first_slot_only_when_replacing_explorer() {
        let dir = std::env::temp_dir().join(format!("winrust-explorer-pins-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let rx = std::env::current_exe().unwrap();
            let windows = expand_env(r"%windir%\explorer.exe");
            let folder = format!("/e,\"{}\"", dir.display());
            let old = shortcut(&dir, "File Explorer.lnk", &windows, "");
            let rust = shortcut(&dir, "Rust Explorer.lnk", &rx.to_string_lossy(), "");
            let custom = shortcut(&dir, "My Folder.lnk", &windows, &folder);
            let files = vec![old.clone(), custom.clone(), rust];
            assert!(is_alias(None, "", "", EXPLORER_AUMID, &rx)); // stock Win11 PIDL-only link
            let enabled = load_pin_files(files.clone(), Some(&rx), false);
            assert_eq!(enabled.len(), 2);
            assert_eq!(wstr_of(&enabled[0].lnk), old.to_string_lossy());
            assert!(enabled[0].file_manager && enabled[0].target.eq_ignore_ascii_case(&rx.to_string_lossy()));
            assert!(!enabled[1].file_manager);
            assert_eq!(enabled[1].args, folder);
            assert_eq!(target(&custom.to_string_lossy(), &rx), Target::directory(&dir.to_string_lossy()));
            let unpinned = load_pin_files(files.clone(), Some(&rx), true);
            assert_eq!(unpinned.len(), 1);
            let disabled = load_pin_files(files.clone(), None, false);
            assert_eq!(disabled.len(), 3);
            assert!(disabled.iter().all(|p| !p.file_manager));
            for p in enabled.into_iter().chain(unpinned).chain(disabled) { DestroyIcon(p.icon); }
            windows::Win32::System::Com::CoUninitialize();
            for f in files { std::fs::remove_file(f).unwrap(); }
        }
        std::fs::remove_dir(dir).unwrap();
    }
}
