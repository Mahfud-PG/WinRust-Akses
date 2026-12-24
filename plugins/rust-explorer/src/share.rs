//! Share submenu: Windows 11 ModernSharing, auto-detected apps (Telegram, LocalSend), and `share.txt` targets.
use std::{
    env, fs,
    mem::size_of,
    path::{Path, PathBuf},
    process::Command,
    ptr,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::{CreatePopupMenu, HMENU, SW_SHOWNORMAL}},
};
use winrust_common::{reg, t, tf};
use crate::{menu, sh, w, warn};

pub const MENU_SHARE_BASE: u32 = 0x9100;
const MENU_SHARE_MAX: u32 = 0x91FF;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomTarget {
    pub label: String,
    pub exe: String,
    pub args: String,
    pub exts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareConfig {
    pub targets: Vec<CustomTarget>,
}

#[derive(Clone, Debug)]
pub enum ShareKind {
    SystemShare,
    Telegram(PathBuf),
    LocalSend(PathBuf),
    Custom(CustomTarget),
    OpenConfig,
}

#[derive(Clone, Debug)]
pub struct ShareEntry {
    pub id: u32,
    pub glyph: &'static str,
    pub label: String,
    pub kind: ShareKind,
    pub sep_before: bool,
}

pub fn config_path() -> Option<PathBuf> {
    env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"WinRust\share.txt"))
}

pub fn parse_config(text: &str) -> ShareConfig {
    let mut cfg = ShareConfig::default();
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') { continue; }
        let Some((k, v)) = line.split_once('=') else { continue };
        if !k.trim().eq_ignore_ascii_case("target") { continue; }
        let parts: Vec<&str> = v.split('|').map(str::trim).collect();
        if parts.len() >= 2 && !parts[0].is_empty() && !parts[1].is_empty() {
            let args = parts.get(2).copied().unwrap_or("{paths}").to_string();
            let exts = parts.get(3).copied().unwrap_or("")
                .split([',', ';', ' '])
                .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            cfg.targets.push(CustomTarget {
                label: parts[0].to_string(),
                exe: parts[1].trim_matches('"').to_string(),
                args, exts,
            });
        }
    }
    cfg
}

pub fn load_config() -> ShareConfig {
    config_path().and_then(|p| fs::read_to_string(p).ok()).map(|s| parse_config(&s)).unwrap_or_default()
}

pub fn ext_matches(exts: &[String], paths: &[PathBuf]) -> bool {
    exts.is_empty() || paths.iter().all(|p| {
        p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|want| want.eq_ignore_ascii_case(e)))
    })
}

fn is_batch_target(exe: &str) -> bool {
    let low = exe.trim().trim_matches('"').to_ascii_lowercase();
    low.ends_with(".bat") || low.ends_with(".cmd") || low == "cmd" || low.ends_with("\\cmd.exe") || low == "cmd.exe"
}

fn quote_arg(s: &str, batch_target: bool) -> String {
    // Strip control characters that could break command lines; neutralize quotes and batch env expansion.
    let mut clean = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\r' | '\n' | '\0') { continue; }
        if batch_target && c == '%' { clean.push_str("%%"); }
        else if batch_target && c == '"' { clean.push_str("\"\""); }
        else if c == '"' { clean.push_str("\\\""); }
        else { clean.push(c); }
    }
    let needs_quote = clean.is_empty()
        || clean.contains([' ', '\t', '"', '&', '|', '<', '>', '^', '%', '!']);
    if !needs_quote { return clean; }
    // Escape trailing backslashes so a path ending in `\` doesn't escape the closing quote.
    let trailing_bs = clean.chars().rev().take_while(|&c| c == '\\').count();
    let mut out = String::with_capacity(clean.len() + trailing_bs + 2);
    out.push('"');
    out.push_str(&clean);
    for _ in 0..trailing_bs { out.push('\\'); }
    out.push('"');
    out
}

/// Single-pass placeholder expansion: substituted values are never re-scanned, and all path-derived
/// tokens are safely quoted (with extra `%` / metacharacter protection when invoking `.bat`/`.cmd`).
pub fn expand_placeholders(template: &str, paths: &[PathBuf], batch_target: bool) -> String {
    let first = paths.first().map(|p| p.as_path()).unwrap_or(Path::new(""));
    let first_path = first.to_string_lossy();
    let first_dir = first.parent().map(|p| p.to_string_lossy()).unwrap_or_default();
    let first_name = first.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    let first_stem = first.file_stem().map(|n| n.to_string_lossy()).unwrap_or_default();
    let first_ext = first.extension().map(|n| n.to_string_lossy()).unwrap_or_default();

    let mut out = String::with_capacity(template.len() + 64);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open..];
        let matched = if let Some(tail) = after.strip_prefix("{paths}") {
            let joined = paths.iter().map(|p| quote_arg(&p.to_string_lossy(), batch_target)).collect::<Vec<_>>().join(" ");
            out.push_str(&joined);
            Some(tail)
        } else if let Some(tail) = after.strip_prefix("{path}") {
            out.push_str(&quote_arg(&first_path, batch_target));
            Some(tail)
        } else if let Some(tail) = after.strip_prefix("{dir}") {
            out.push_str(&quote_arg(&first_dir, batch_target));
            Some(tail)
        } else if let Some(tail) = after.strip_prefix("{name}") {
            out.push_str(&quote_arg(&first_name, batch_target));
            Some(tail)
        } else if let Some(tail) = after.strip_prefix("{stem}") {
            out.push_str(&quote_arg(&first_stem, batch_target));
            Some(tail)
        } else if let Some(tail) = after.strip_prefix("{ext}") {
            out.push_str(&quote_arg(&first_ext, batch_target));
            Some(tail)
        } else {
            None
        };
        if let Some(tail) = matched {
            rest = tail;
        } else {
            out.push('{');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out
}

pub fn extract_exe_from_command(cmd: &str) -> Option<PathBuf> {
    let s = cmd.trim();
    let exe = if let Some(rest) = s.strip_prefix('"') { rest.split('"').next()? } else { s.split_whitespace().next()? };
    (!exe.is_empty()).then(|| PathBuf::from(exe))
}

fn detect_telegram() -> Option<PathBuf> {
    if let Some(exe) = reg::get_text(r"HKCR\tg\shell\open\command", "").and_then(|c| extract_exe_from_command(&c)).filter(|p| p.is_file()) {
        return Some(exe);
    }
    [("APPDATA", r"Telegram Desktop\Telegram.exe"), ("LOCALAPPDATA", r"Telegram Desktop\Telegram.exe"), ("ProgramFiles", r"Telegram Desktop\Telegram.exe")]
        .into_iter().find_map(|(v, rel)| Some(PathBuf::from(env::var_os(v)?).join(rel)).filter(|p| p.is_file()))
}

fn detect_localsend() -> Option<PathBuf> {
    [("LOCALAPPDATA", r"Programs\LocalSend\localsend_app.exe"), ("ProgramFiles", r"LocalSend\localsend_app.exe"), ("ProgramFiles(x86)", r"LocalSend\localsend_app.exe")]
        .into_iter().find_map(|(v, rel)| Some(PathBuf::from(env::var_os(v)?).join(rel)).filter(|p| p.is_file()))
}

pub fn build_entries(paths: &[PathBuf]) -> Vec<ShareEntry> {
    let cfg = load_config();
    let mut out = Vec::new();
    let mut next_id = MENU_SHARE_BASE;
    let mut push = |glyph: &'static str, label: String, kind: ShareKind, sep_before: bool| {
        if next_id <= MENU_SHARE_MAX {
            out.push(ShareEntry { id: next_id, glyph, label, kind, sep_before });
            next_id += 1;
        }
    };

    push(
        "\u{E72D}",
        t!("Системный обмен", "Windows Share", ja: "Windows 共有", pt: "Compartilhar do Windows", zh: "系统分享", es: "Compartir de Windows", de: "Windows-Freigabe", fr: "Partage Windows", tr: "Windows Paylaşımı", tw: "系統分享", ko: "Windows 공유").into(),
        ShareKind::SystemShare,
        false,
    );

    if !paths.is_empty() && paths.iter().all(|p| p.is_file()) {
        if let Some(tg) = detect_telegram() { push("\u{E724}", "Telegram".into(), ShareKind::Telegram(tg), false); }
    }
    if let Some(ls) = detect_localsend() { push("\u{E701}", "LocalSend".into(), ShareKind::LocalSend(ls), false); }

    let mut first_custom = true;
    for target in cfg.targets {
        if !ext_matches(&target.exts, paths) { continue; }
        push("\u{E8A7}", target.label.clone(), ShareKind::Custom(target), first_custom);
        first_custom = false;
    }
    push(
        "\u{E713}",
        t!("Изменить…", "Edit…", ja: "編集…", pt: "Editar…", zh: "编辑…", es: "Editar…", de: "Bearbeiten…", fr: "Modifier…", tr: "Düzenle…", tw: "編輯…", ko: "편집…").into(),
        ShareKind::OpenConfig,
        true,
    );
    out
}

pub unsafe fn append_submenu(parent_menu: HMENU, paths: &[PathBuf]) -> Vec<ShareEntry> {
    let entries = build_entries(paths);
    if entries.is_empty() { return entries; }
    let sub = unsafe { CreatePopupMenu() };
    for e in &entries {
        if e.sep_before { unsafe { menu::sep(sub) }; }
        unsafe { menu::item(sub, e.id as usize, e.glyph, &e.label, false) };
    }
    let lbl = t!("Поделиться", "Share", ja: "共有", pt: "Compartilhar", zh: "分享", es: "Compartir", de: "Teilen", fr: "Partager", tr: "Paylaş", tw: "分享", ko: "공유");
    unsafe { menu::submenu(parent_menu, "\u{E72D}", lbl, sub) };
    entries
}

pub fn is_share_id(id: u32) -> bool { (MENU_SHARE_BASE..=MENU_SHARE_MAX).contains(&id) }

pub fn execute(h: HWND, id: u32, entries: &[ShareEntry], paths: &[PathBuf]) -> bool {
    let Some(entry) = entries.iter().find(|e| e.id == id) else { return false };
    match &entry.kind {
        ShareKind::SystemShare => {
            if let Err(e) = show_system_share(h, paths) {
                let msg = tf!("Не удалось открыть системный обмен: {}", "Couldn't open Windows Share: {}", ja: "Windows 共有を開けませんでした: {}", pt: "Não foi possível abrir o Compartilhamento do Windows: {}", zh: "无法打开系统分享面板：{}", es: "No se pudo abrir Compartir de Windows: {}", de: "Windows-Freigabe konnte nicht geöffnet werden: {}", fr: "Impossible d’ouvrir le partage Windows : {}", tr: "Windows Paylaşımı açılamadı: {}", tw: "無法開啟系統分享面板：{}", ko: "Windows 공유를 열 수 없습니다: {}", e);
                warn(h, &msg);
            }
        }
        ShareKind::Telegram(exe) => {
            let mut cmd = Command::new(exe);
            cmd.arg("-sendpath");
            for p in paths { cmd.arg(p); }
            if let Some(dir) = exe.parent() { cmd.current_dir(dir); }
            let _ = cmd.spawn();
        }
        ShareKind::LocalSend(exe) => {
            let mut cmd = Command::new(exe);
            for p in paths { cmd.arg(p); }
            let _ = cmd.spawn();
        }
        ShareKind::Custom(target) => {
            let args = expand_placeholders(&target.args, paths, is_batch_target(&target.exe));
            let cwd = paths.first().and_then(|p| p.parent()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let (verb_w, exe_w, args_w, cwd_w) = (w("open"), w(&target.exe), w(&args), w(&cwd));
            unsafe {
                ShellExecuteW(
                    h, verb_w.as_ptr(), exe_w.as_ptr(),
                    if args.is_empty() { ptr::null() } else { args_w.as_ptr() },
                    if cwd.is_empty() { ptr::null() } else { cwd_w.as_ptr() },
                    SW_SHOWNORMAL,
                );
            }
        }
        ShareKind::OpenConfig => open_config_file(h),
    }
    true
}

fn open_config_file(h: HWND) {
    let Some(path) = config_path() else { return };
    if !path.exists() {
        if let Some(dir) = path.parent() { let _ = fs::create_dir_all(dir); }
        let template = "\
# target = Label | Executable | Args | [ext1,ext2]
# Placeholders: {path} {paths} {dir} {name} {stem} {ext}
";
        let _ = fs::write(&path, template);
    }
    let (verb_w, path_w) = (w("open"), w(&path.to_string_lossy()));
    unsafe { ShellExecuteW(h, verb_w.as_ptr(), path_w.as_ptr(), ptr::null(), ptr::null(), SW_SHOWNORMAL) };
}

// ---------- Native Windows 11 Share Sheet (ModernSharing COM + IOleWindow site) ----------

fn show_system_share(h: HWND, paths: &[PathBuf]) -> std::result::Result<(), String> {
    use windows::{
        Win32::{
            Foundation::{E_NOINTERFACE, E_POINTER, HWND as WinHwnd, POINT},
            System::{Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IServiceProvider, IServiceProvider_Impl}, Ole::{IObjectWithSite, IOleWindow, IOleWindow_Impl}},
            UI::{
                Shell::{CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, IContextMenu, IShellExtInit},
                WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, GetCursorPos, GetMenuItemCount, GetMenuItemID, SW_SHOWNORMAL, SetForegroundWindow},
            },
        },
        core::{GUID, IUnknown, IUnknownImpl, Interface, PCSTR, Result as WinResult, implement},
    };

    #[implement(IOleWindow, IServiceProvider)]
    struct ShareSite(WinHwnd);
    impl IOleWindow_Impl for ShareSite_Impl {
        fn GetWindow(&self) -> WinResult<WinHwnd> { Ok(self.0) }
        fn ContextSensitiveHelp(&self, _: windows_core::BOOL) -> WinResult<()> { Ok(()) }
    }
    impl IServiceProvider_Impl for ShareSite_Impl {
        fn QueryService(&self, _: *const GUID, riid: *const GUID, ppv: *mut *mut std::ffi::c_void) -> WinResult<()> {
            unsafe {
                if ppv.is_null() { return Err(E_POINTER.into()); }
                *ppv = ptr::null_mut();
                if !riid.is_null() && *riid == IOleWindow::IID {
                    let w: IOleWindow = self.to_interface();
                    *ppv = w.into_raw();
                    return Ok(());
                }
                Err(E_NOINTERFACE.into())
            }
        }
    }

    const CLSID_MODERN_SHARING: GUID = GUID::from_u128(0xe2bf9676_5f8f_435c_97eb_11607a5bedf7);
    unsafe {
        let data = sh::data_object_for(h, paths).map_err(|e| e.message())?;
        let cm: IContextMenu = CoCreateInstance(&CLSID_MODERN_SHARING, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        let ows = cm.cast::<IObjectWithSite>().ok();
        if let Some(ref s) = ows {
            let site: IUnknown = ShareSite(WinHwnd(h)).into();
            let _ = s.SetSite(&site);
        }
        let res = (|| -> std::result::Result<(), String> {
            let init: IShellExtInit = cm.cast().map_err(|e| e.message())?;
            init.Initialize(None, &data, None).map_err(|e| e.message())?;
            let menu = CreatePopupMenu().map_err(|e| e.message())?;
            let q = cm.QueryContextMenu(menu, 0, 1, 16, CMF_NORMAL);
            if q.is_err() || GetMenuItemCount(Some(menu)) <= 0 {
                let _ = DestroyMenu(menu);
                return Err(t!("Системный обмен недоступен для выбранных элементов", "Windows Share is not available for this selection", ja: "この選択では Windows 共有を利用できません", pt: "O Compartilhamento do Windows não está disponível para esta seleção", zh: "当前所选项目不支持系统分享", es: "Compartir de Windows no está disponible para esta selección", de: "Windows-Freigabe ist für diese Auswahl nicht verfügbar", fr: "Le partage Windows n’est pas disponible pour cette sélection", tr: "Windows Paylaşımı bu seçim için kullanılamıyor", tw: "目前所選項目不支援系統分享", ko: "이 선택 항목에서는 Windows 공유를 사용할 수 없습니다").into());
            }
            let cmd_offset = (0..GetMenuItemCount(Some(menu)))
                .map(|i| GetMenuItemID(menu, i))
                .find(|id| (1..=16).contains(id))
                .map_or(0, |id| (id - 1) as usize);
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(WinHwnd(h));
            let ci = CMINVOKECOMMANDINFOEX {
                cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: CMIC_MASK_PTINVOKE,
                hwnd: WinHwnd(h),
                lpVerb: PCSTR(cmd_offset as *const u8),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: pt,
                ..Default::default()
            };
            let inv = cm.InvokeCommand(&ci as *const _ as *const CMINVOKECOMMANDINFO);
            let _ = DestroyMenu(menu);
            inv.map_err(|e| e.message())
        })();
        if let Some(s) = ows { let _ = s.SetSite(None); }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_share_config_and_custom_targets() {
        let txt = "\
# comment
target = Upload Script | C:\\Tools\\upload.exe | --file {paths}
target = Image Compress | C:\\bin\\opt.exe | {path} | png, .jpg
";
        let cfg = parse_config(txt);
        assert_eq!(cfg.targets.len(), 2);
        assert_eq!(cfg.targets[0].label, "Upload Script");
        assert_eq!(cfg.targets[1].exts, vec!["png", "jpg"]);
        assert!(ext_matches(&cfg.targets[1].exts, &[PathBuf::from("a.JPG")]));
        assert!(!ext_matches(&cfg.targets[1].exts, &[PathBuf::from("a.pdf")]));
    }

    #[test]
    fn extracts_exe_from_registry_command_strings() {
        assert_eq!(extract_exe_from_command(r#""D:\Telegram Desktop\Telegram.exe" -- "%1""#), Some(PathBuf::from(r"D:\Telegram Desktop\Telegram.exe")));
        assert_eq!(extract_exe_from_command(r"C:\bin\app.exe %1"), Some(PathBuf::from(r"C:\bin\app.exe")));
    }

    #[test]
    fn expands_placeholders_single_pass_with_safe_quoting_and_batch_escaping() {
        let paths = vec![PathBuf::from(r"C:\My Docs\hello world.pdf"), PathBuf::from(r"C:\My Docs\b.txt")];
        assert_eq!(expand_placeholders("--send {paths}", &paths, false), "--send \"C:\\My Docs\\hello world.pdf\" \"C:\\My Docs\\b.txt\"");
        assert_eq!(expand_placeholders("{name}|{stem}|{ext}", &paths, false), "\"hello world.pdf\"|\"hello world\"|pdf");

        // No double expansion when a path itself contains placeholder syntax
        let tricky = vec![PathBuf::from(r"C:\{dir}\{name}&calc.txt")];
        assert_eq!(expand_placeholders("{path} {name}", &tricky, false), "\"C:\\{dir}\\{name}&calc.txt\" \"{name}&calc.txt\"");

        // Batch targets quote shell metacharacters and escape %VAR%
        let batch_evil = vec![PathBuf::from(r"C:\tmp\a&calc|%TEMP%.txt")];
        assert_eq!(expand_placeholders("{path}", &batch_evil, true), "\"C:\\tmp\\a&calc|%%TEMP%%.txt\"");
        assert!(is_batch_target(r"C:\Tools\send.cmd"));
        assert!(!is_batch_target(r"C:\Tools\send.exe"));
    }
}
