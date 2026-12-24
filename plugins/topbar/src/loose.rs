//! Which loose .exe files that rust-search finds become Start rows. Kept apart from the Win32 code so it also compiles
//! and tests on the host (`rustc --edition 2024 --test plugins/topbar/src/loose.rs`).
//!
//! A developer's disk holds many copies of one program (bin\Debug, obj\Release, publish folders, temp copies, the
//! ClickOnce cache): each became its own row with the same name, and typing "oz" listed a column of identical "OZ".

/// false for a copy that is not an installed program: build output, a temp folder, the ClickOnce cache, the Recycle Bin.
pub(crate) fn worth_listing(path: &str) -> bool {
    let p = path.to_lowercase().replace('/', "\\");
    // WindowsApps: a Store app's own files, started by its app id (the Apps folder lists the app), never by its .exe
    if [r"\appdata\local\temp\", r"\windows\temp\", r"\appdata\local\apps\2.0\", r"\windowsapps\"].iter().any(|s| p.contains(s)) {
        return false;
    }
    let parts: Vec<&str> = p.split('\\').collect();
    let dirs = &parts[..parts.len().saturating_sub(1)]; // the file name itself does not count
    for (i, d) in dirs.iter().enumerate() {
        if matches!(*d, "obj" | "node_modules" | "$recycle.bin") {
            return false;
        }
        // bin\Debug, bin\x64\Release, target\release: build output, not an install
        if matches!(*d, "debug" | "release") && dirs[..i].iter().rev().take(2).any(|b| matches!(*b, "bin" | "target")) {
            return false;
        }
    }
    true
}

/// The folders installed apps run from, lower case and ending in `\`: the folder of each Start shortcut's program
/// (`targets`, lower case). Folders under Windows' own (System32 holds hundreds of separate tools) do not count.
pub(crate) fn app_dirs<'a>(targets: impl IntoIterator<Item = &'a str>, windir: &str) -> Vec<String> {
    let windir = format!("{}\\", windir.trim_end_matches('\\').to_lowercase());
    let mut dirs: Vec<String> = targets
        .into_iter()
        .filter_map(|t| t.rsplit_once('\\').map(|(dir, _)| format!("{dir}\\")))
        .filter(|d| d.len() > 3 && !d.starts_with(&windir))
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// A helper program of an installed app rather than an app: it sits in the folder an app runs from or one folder below
/// it (Office's OutlookUriHandler\OutlookUriLauncher.exe next to WINWORD.EXE). Started alone, such helpers do nothing.
/// Deeper folders stay: a game under Steam's steamapps\common is a program of its own.
pub(crate) fn is_helper(path: &str, app_dirs: &[String]) -> bool {
    let p = path.to_lowercase().replace('/', "\\");
    app_dirs.iter().any(|d| p.strip_prefix(d.as_str()).is_some_and(|rest| rest.matches('\\').count() <= 1))
}

/// The rows to add for `found` (paths from rust-search, best first): .exe files and desktop shortcuts worth listing, one per name, none whose
/// name `listed` already has (lower-case names of the rows Start shows), no helper of an app in `app_dirs`, at most `max`.
/// Returns (name, path).
pub(crate) fn pick<'a>(found: &'a [String], listed: &[&str], app_dirs: &[String], max: usize) -> Vec<(String, &'a str)> {
    let mut out: Vec<(String, &str)> = Vec::new();
    for line in found {
        if out.len() >= max {
            break;
        }
        let low = line.to_lowercase();
        // and the shortcuts lying on a desktop: nothing else in Start lists them (#610)
        let shortcut = low.ends_with(".lnk") && low.contains(r"\desktop\");
        if !(low.ends_with(".exe") || shortcut) || !worth_listing(line) || (!shortcut && is_helper(line, app_dirs)) {
            continue;
        }
        let name = std::path::Path::new(line.as_str()).file_stem().unwrap_or_default().to_string_lossy().to_string();
        let lower = name.to_lowercase();
        if listed.contains(&lower.as_str()) || out.iter().any(|(n, _)| n.to_lowercase() == lower) {
            continue;
        }
        out.push((name, line.as_str()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_output_and_caches_are_not_programs() {
        for p in [
            r"C:\src\oz\OZ\bin\Debug\OZ.exe",
            r"C:\src\oz\OZ\bin\Release\app.publish\OZ.exe",
            r"C:\src\oz\OZ\bin\x64\Release\OZ.exe",
            r"C:\src\api\bin\Release\net8.0\win-x64\publish\Api.exe",
            r"C:\src\oz\OZ\obj\Release\OZ.exe",
            r"C:\src\tool\target\release\tool.exe",
            r"C:\src\web\node_modules\esbuild\esbuild.exe",
            r"C:\Users\Me\AppData\Local\Temp\claude\rel-oz\OZ\OZ.exe",
            r"C:\Windows\Temp\setup.exe",
            r"C:\Users\Me\AppData\Local\Apps\2.0\L00ENO84.XYA\JM3B16X3.KV0\oz.a..tion_9edb\OZ.exe",
            r"D:\$Recycle.Bin\S-1-5-21\$R1.exe",
        ] {
            assert!(!worth_listing(p), "{p}");
        }
    }

    #[test]
    fn installed_and_portable_programs_stay() {
        for p in [
            r"C:\Games\loliland\loliland.exe",
            r"C:\tools\bin\rg.exe",                          // a bin folder alone is an install
            r"C:\Program Files\Release Notes\viewer.exe",    // "release" not under bin/target
            r"C:\Users\Me\AppData\Local\Programs\Foo\Foo.exe",
            r"C:\tools\Debug\dbg.exe",
        ] {
            assert!(worth_listing(p), "{p}");
        }
    }

    #[test]
    fn a_desktop_shortcut_is_a_row_any_other_shortcut_is_not() {
        let found = vec![r"C:\Users\Me\Desktop\Game.lnk".to_string(), r"C:\Users\Me\AppData\Roaming\Microsoft\Windows\Recent\Doc.lnk".to_string()];
        assert_eq!(pick(&found, &[], &[], 12), vec![("Game".to_string(), r"C:\Users\Me\Desktop\Game.lnk")]);
    }

    #[test]
    fn one_row_per_name_and_none_already_listed() {
        let found: Vec<String> = [
            r"C:\src\oz\OZ\bin\Debug\OZ.exe",
            r"C:\Games\oz\OZ.exe",
            r"D:\backup\OZ.exe",
            r"C:\tools\gozip.exe",
            r"C:\tools\other\GOZIP.EXE",
            r"C:\docs\oz.txt",
            r"C:\tools\ozone.exe",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let got = pick(&found, &["ozone"], &[], 12);
        assert_eq!(got, vec![("OZ".to_string(), r"C:\Games\oz\OZ.exe"), ("gozip".to_string(), r"C:\tools\gozip.exe")]);
        assert_eq!(pick(&found, &[], &[], 1).len(), 1);
        assert!(pick(&found, &["oz", "gozip", "ozone"], &[], 12).is_empty());
    }

    #[test]
    fn helpers_of_installed_apps_and_store_files_are_not_programs() {
        let targets = [
            r"c:\program files\microsoft office\root\office16\winword.exe",
            r"c:\games\steam\steam.exe",
            r"c:\windows\system32\cmd.exe",
        ];
        let dirs = app_dirs(targets, r"C:\Windows");
        assert_eq!(dirs, vec![r"c:\games\steam\".to_string(), r"c:\program files\microsoft office\root\office16\".to_string()]);
        let found: Vec<String> = [
            r"C:\Program Files\Microsoft Office\root\Office16\OutlookUriHandler\OutlookUriLauncher.exe",
            r"C:\Program Files\Microsoft Office\root\Office16\MSOHTMED.EXE",
            r"C:\Program Files\WindowsApps\microsoft.windowscommunicationsapps_16005.14326.22342.0_x64__8wekyb3d8bbwe\HxOutlook.exe",
            r"D:\WindowsApps\Some.App_1.0_x64__abc\App.exe",
            r"C:\Games\Steam\steamapps\common\Outlook Saga\OutlookSaga.exe",
            r"C:\Windows\System32\mmc.exe",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let got: Vec<&str> = pick(&found, &[], &dirs, 12).into_iter().map(|r| r.1).collect();
        assert_eq!(got, vec![r"C:\Games\Steam\steamapps\common\Outlook Saga\OutlookSaga.exe", r"C:\Windows\System32\mmc.exe"]);
    }
}
