//! rust-explorer: the "New" submenu of the background menu — a folder plus the file types Windows registers under
//! `ShellNew` (per extension or under its ProgID), each with the icon Windows shows for that type.
//! (split out of main.rs; shares its items through `super::*`).
#![allow(unsafe_op_in_unsafe_fn)]

use super::*;
use std::{cell::RefCell, sync::Mutex};
use windows_sys::Win32::{Graphics::Gdi::*, UI::{Input::KeyboardAndMouse::{EnableWindow, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN, VK_TAB}, Shell::{DefSubclassProc, SetWindowSubclass}}};
use winrust_common::reg;

/// What making a new entry of a kind does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Empty,
    Directory,
    /// Copy this template file (under `%SystemRoot%\ShellNew` unless absolute).
    Template(String),
    /// Write these bytes (the `ShellNew\Data` value).
    Data(Vec<u8>),
}

/// One row of the "New" submenu.
#[derive(Clone, Debug)]
pub(super) struct Kind {
    pub ext: String,
    pub label: String,
    pub base: String,
    pub action: Action,
}

impl Kind {
    pub fn is_folder(&self) -> bool { matches!(self.action, Action::Directory) }
}

/// Registry-owned part: independent of the UI language, cached until the user adds a type.
#[derive(Clone)]
struct RawKind {
    ext: String,
    label: String,
    action: Action,
}

static CACHE: Mutex<Option<Vec<RawKind>>> = Mutex::new(None);

fn raw_kinds() -> Vec<RawKind> {
    let mut cache = CACHE.lock().unwrap();
    if cache.is_none() { *cache = Some(scan_registry()); }
    cache.as_ref().unwrap().clone()
}

/// Drops the scanned list after a new type was registered, so the next menu shows it.
fn invalidate_cache() {
    *CACHE.lock().unwrap() = None;
}

/// Every registered "New" type, sorted by its display name, behind the built-in New folder.
pub(super) fn kinds() -> Vec<Kind> {
    let mut out = vec![Kind { ext: String::new(), label: new_folder_label().into(), base: new_folder_label().into(), action: Action::Directory }];
    let new_word = t!("Новый", "New", ja: "新しい", pt: "Novo", zh: "新建", es: "Nuevo", de: "Neu", fr: "Nouveau", tr: "Yeni", tw: "新增");
    let raw = raw_kinds();
    let has_txt = raw.iter().any(|r| r.ext.eq_ignore_ascii_case(".txt"));
    let mut files: Vec<Kind> = raw.iter().map(|r| Kind {
        ext: r.ext.clone(),
        label: r.label.clone(),
        base: format!("{new_word} {}{}", r.label, r.ext),
        action: r.action.clone(),
    }).collect();
    if !has_txt {
        // Windows always offers a plain text document, even when no ShellNew key registers .txt
        files.push(Kind {
            ext: ".txt".into(),
            label: new_text_label().into(),
            base: new_text_name().into(),
            action: Action::Empty,
        });
    }
    files.sort_by_cached_key(|k| listing::name_key(&k.label));
    out.extend(files);
    out
}

/// The 32-bit icon bitmap for a "New" row (the type's shell icon, or the folder icon); null when none. The caller deletes it.
pub(super) unsafe fn icon_bitmap(kind: &Kind) -> HBITMAP {
    let (probe, attr) = if kind.is_folder() { ("Folder".to_string(), 0x10u32) } else { (format!("new{}", kind.ext), 0x80u32) }; // DIRECTORY / NORMAL
    let mut fi: SHFILEINFOW = std::mem::zeroed();
    let flags = SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES;
    if SHGetFileInfoW(w(&probe).as_ptr(), attr, &mut fi, size_of::<SHFILEINFOW>() as u32, flags) == 0 || fi.hIcon.is_null() {
        return ptr::null_mut();
    }
    let bmp = openwith::hicon_bitmap(fi.hIcon);
    DestroyIcon(fi.hIcon);
    bmp
}

// IDs high above the other menu items (layouts use 1000+) so the two ranges never overlap.
const NEW_ID: i32 = 5000; // New folder, the registry's ShellNew types and the text file fallback
const NEW_TYPE_ID: i32 = 4999; // "New file type…" at the bottom of the New submenu

fn menu_label_for(kind: &Kind, key: winrust_common::shortcuts::Shortcut) -> String {
    if kind.is_folder() && !key.is_none() { format!("{}\t{}", kind.label, key.format()) } else { kind.label.clone() }
}

/// Keep each command tied to the exact ShellNew snapshot and bitmaps used to draw this popup.
pub(super) struct Choices {
    kinds: Vec<Kind>,
    icons: Vec<HBITMAP>,
}

pub(super) unsafe fn populate(new: HMENU) -> Choices {
    let new_kinds = kinds();
    let key = winrust_common::shortcuts::get(winrust_common::shortcuts::Action::ExplorerNewFolder);
    let mut new_icons = Vec::new();
    for (i, k) in new_kinds.iter().enumerate() {
        let label = menu_label_for(k, key);
        let bmp = icon_bitmap(k);
        let id = NEW_ID as usize + i;
        if bmp.is_null() {
            menu::item(new, id, if k.is_folder() { "\u{E8F4}" } else { "\u{E8A5}" }, &label, false);
        } else {
            menu::item_icon(new, id, &label, bmp);
            new_icons.push(bmp);
        }
    }
    menu::sep(new);
    menu::item(new, NEW_TYPE_ID as usize, "\u{E710}", t!("Добавить тип файла…", "Add new file type…", ja: "ファイルの種類を追加…", pt: "Adicionar tipo de arquivo…", zh: "新建文件类型…", es: "Agregar tipo de archivo…", de: "Dateityp hinzufügen…", fr: "Ajouter un type de fichier…", tr: "Dosya türü ekle…", tw: "新增檔案類型…"), false);
    Choices { kinds: new_kinds, icons: new_icons }
}

impl Drop for Choices {
    fn drop(&mut self) {
        for b in self.icons.drain(..) { unsafe { DeleteObject(b as _); } }
    }
}

impl Choices {
    /// Called after track_at destroys the menu. Leave unrelated background commands to the caller.
    pub(super) fn run(self, h: HWND, id: i32) -> bool {
        if id == NEW_TYPE_ID {
            unsafe { add_type_dialog(h); }
            return true;
        }
        let Some(k) = self.kinds.get((id - NEW_ID) as usize) else { return false };
        let dir = cur_dir();
        if !can_create(&dir) { return true; }
        let made = create_kind(&dir, k);
        if made.is_some() { reload(h); rename_new(made); }
        true
    }
}

/// Creates the entry in `dir` (with a free name if one is taken) and returns its name, as `new_entry` does.
pub(super) fn create_kind(dir: &PathBuf, kind: &Kind) -> Option<String> {
    if !can_create(dir) { return None; }
    match try_create_kind(dir, kind) {
        Ok(name) => Some(name),
        Err(e) => {
            let list = ST.with_borrow(|st| st.list);
            warn(unsafe { GetParent(list) }, &e);
            None
        }
    }
}

fn try_create_kind(dir: &PathBuf, kind: &Kind) -> Result<String, String> {
    use std::io::Write;
    match &kind.action {
        Action::Directory | Action::Empty => new_entry(dir, &kind.base, kind.is_folder()),
        Action::Data(bytes) => new_entry_with(dir, &kind.base, false, |f| f.write_all(bytes)),
        Action::Template(name) => {
            let path = template_path(name);
            let mut src = fs::File::open(&path).map_err(|e| creation_error(dir, &kind.base, &e))?;
            new_entry_with(dir, &kind.base, false, |f| std::io::copy(&mut src, f).map(drop))
        }
    }
}

fn template_path(name: &str) -> PathBuf {
    let expanded = expand_env(name.trim().trim_matches('"'));
    let p = PathBuf::from(&expanded);
    if p.is_absolute() || p.has_root() {
        p
    } else {
        PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("ShellNew").join(p)
    }
}

fn scan_registry() -> Vec<RawKind> {
    let mut out: Vec<RawKind> = Vec::new();
    let mut exts: Vec<String> = reg::subkeys("HKCR").into_iter().filter(|k| k.starts_with('.') && k.len() > 1).collect();
    exts.sort();
    for ext in exts {
        let ext_key = format!("HKCR\\{ext}");
        let progid = reg::get_text(&ext_key, "").map(|s| s.trim().trim_matches('"').to_string()).filter(|s| !s.is_empty() && !s.starts_with('.'));
        let mut candidates = Vec::new();
        if let Some(p) = &progid {
            // Office and WPS put ShellNew under the extension's ProgID, not directly under the extension
            candidates.push(format!("{ext_key}\\{p}\\ShellNew"));
            candidates.push(format!("HKCR\\{p}\\ShellNew"));
        }
        candidates.push(format!("{ext_key}\\ShellNew"));
        for sub in reg::subkeys(&ext_key) {
            if ["ShellNew", "OpenWithProgids", "PersistentHandler", "ShellEx"].iter().any(|n| sub.eq_ignore_ascii_case(n)) { continue; }
            candidates.push(format!("{ext_key}\\{sub}\\ShellNew"));
        }
        let Some(sn_key) = candidates.into_iter().find(|p| reg::exists(p, None)) else { continue };
        let vals = reg::values(&sn_key);
        let Some(action) = parse_action(&vals) else { continue };
        let label = menu_label(&vals).or_else(|| type_label(&ext, progid.as_deref())).unwrap_or_else(|| fallback_label(&ext));
        out.push(RawKind { ext, label, action });
    }
    out.sort_by_cached_key(|k| listing::name_key(&k.label));
    out.dedup_by(|a, b| a.ext.eq_ignore_ascii_case(&b.ext));
    out
}

fn parse_action(vals: &[(String, u32, Vec<u8>)]) -> Option<Action> {
    let has = |name: &str| vals.iter().any(|(n, _, _)| n.eq_ignore_ascii_case(name));
    // a Handler/Command entry is made by a shell extension (shortcuts, libraries): we cannot make that ourselves
    if has("Handler") { return None; }
    if has("Directory") { return Some(Action::Directory); }
    if let Some(name) = str_value(vals, "FileName").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return Some(Action::Template(name));
    }
    if let Some((_, _, bytes)) = vals.iter().find(|(n, ty, _)| n.eq_ignore_ascii_case("Data") && *ty == 3) {
        return Some(Action::Data(bytes.clone()));
    }
    if has("NullFile") { return Some(Action::Empty); }
    None
}

fn str_value(vals: &[(String, u32, Vec<u8>)], name: &str) -> Option<String> {
    vals.iter().find(|(n, ty, _)| n.eq_ignore_ascii_case(name) && (*ty == 1 || *ty == 2)).and_then(|(_, ty, b)| reg::text(*ty, b))
}

fn menu_label(vals: &[(String, u32, Vec<u8>)]) -> Option<String> {
    let s = str_value(vals, "MenuText")?;
    let r = clean(&resolve_string(&s));
    (!r.is_empty()).then_some(r)
}

fn type_label(ext: &str, progid: Option<&str>) -> Option<String> {
    let ext_key = format!("HKCR\\{ext}");
    // a name the user gave this extension (our "Add new file type" dialog) wins over the ProgID's own text
    let s = reg::get_text(&ext_key, "FriendlyTypeName").unwrap_or_default();
    let r = clean(&resolve_string(&s));
    if !r.is_empty() { return Some(r); }
    if let Some(p) = progid {
        for key in [format!("HKCR\\{p}"), format!("{ext_key}\\{p}")] {
            if !reg::exists(&key, None) { continue; }
            let mut s = reg::get_text(&key, "").unwrap_or_default();
            if s.trim().is_empty() { s = reg::get_text(&key, "FriendlyTypeName").unwrap_or_default(); }
            let r = clean(&resolve_string(&s));
            if !r.is_empty() { return Some(r); }
        }
    }
    // an extension key may hold a friendly name itself when it has no ProgID key
    if let Some(d) = reg::get_text(&ext_key, "") {
        let d = d.trim();
        if !d.is_empty() && !d.starts_with('.') && !reg::exists(&format!("HKCR\\{d}"), None) && (d.starts_with('@') || d.contains(' ') || !d.is_ascii()) {
            let r = clean(&resolve_string(d));
            if !r.is_empty() { return Some(r); }
        }
    }
    None
}

fn fallback_label(ext: &str) -> String {
    tf!("Файл {}", "{} file", ja: "{} ファイル", pt: "Arquivo {}", zh: "{} 文件", es: "Archivo {}", de: "{}-Datei", fr: "{} fichier", tr: "{} dosyası", tw: "{} 檔案", ext.trim_start_matches('.').to_uppercase())
}

/// `@dll,-id` resource strings (and `%VARS%`) as the text Windows shows; plain strings pass through.
fn resolve_string(s: &str) -> String {
    let s = expand_env(s.trim());
    if !s.starts_with('@') { return s; }
    let src = w(&s);
    let mut buf = vec![0u16; 1024];
    let hr = unsafe { windows_sys::Win32::UI::Shell::SHLoadIndirectString(src.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, ptr::null()) };
    if hr >= 0 {
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let out = String::from_utf16_lossy(&buf[..n]);
        if !out.is_empty() && !out.starts_with('@') { return out; }
    }
    String::new()
}

/// Menu text without stray resource ampersands and outer whitespace.
fn clean(s: &str) -> String {
    let s = s.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&");
    s.trim().to_string()
}

fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('%') else { out.push('%'); out.push_str(after); return out };
        let var = &after[..j];
        if !var.is_empty() && var.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '(' | ')')) {
            match env::var_os(var) {
                Some(v) => out.push_str(&v.to_string_lossy()),
                None => { out.push('%'); out.push_str(var); out.push('%'); }
            }
        } else {
            out.push('%'); out.push_str(var); out.push('%');
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

// ---------- adding a new file type (registered per user under HKCU\Software\Classes) ----------

/// Accepts "md", ".md" or "*.md" and returns ".md"; None for an unusable extension.
pub(super) fn normalize_ext(input: &str) -> Option<String> {
    let s = input.trim();
    let s = s.strip_prefix('*').unwrap_or(s).trim_start_matches('.');
    if s.is_empty() || s.chars().count() > 32 || s.starts_with('.') || s.ends_with('.') { return None; }
    if !s.chars().all(|c| !c.is_whitespace() && !c.is_control() && !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '.')) { return None; }
    Some(format!(".{}", s.to_ascii_lowercase()))
}

/// Registers a new-file type for the current user: `ShellNew\NullFile` plus, when given, a friendly name. The next
/// "New" submenu shows it with the icon Windows takes from the extension. true when the registry write worked.
pub(super) fn add_type(ext: &str, name: &str) -> bool {
    let key = format!(r"HKCU\Software\Classes\{ext}");
    let sn = format!(r"{key}\ShellNew");
    if !reg::set_text(&sn, "NullFile", "") { return false; }
    let name = name.trim();
    if !name.is_empty() {
        let _ = reg::set_text(&key, "FriendlyTypeName", name);
        let has_progid = reg::get_text(&format!("HKCR\\{ext}"), "").is_some_and(|s| !s.trim().is_empty());
        if !has_progid {
            let pid = format!("WinRust.New{ext}");
            if reg::set_text(&format!(r"HKCU\Software\Classes\{pid}"), "", name) {
                let _ = reg::set_text(&key, "", &pid);
            }
        }
    }
    invalidate_cache();
    true
}

const WM_DLG_KEY: u32 = WM_APP + 50;
const WM_DLG_LEAVE: u32 = 0x02A3;
const EN_CHANGE: usize = 0x0300;
const ID_EXT: usize = 101;
const ID_NAME: usize = 102;
const ERROR_RED: u32 = 0x00C4_2B1C;

struct Dlg {
    win: HWND,
    ext: HWND,
    name: HWND,
    error: String,
    done: bool,
    hot: u8, // 0 none, 1 Cancel, 2 Add
    tracking: bool,
    brush: HBRUSH,
    font: isize,
}

thread_local! { static DLG: RefCell<Option<Dlg>> = const { RefCell::new(None) }; }

struct DlgLay { ext_pill: RECT, ext_edit: RECT, name_pill: RECT, name_edit: RECT, add: RECT, cancel: RECT }

fn dlg_lay(w: i32, h: i32) -> DlgLay {
    let pad = ui::sc(24);
    let eh = ui::sc(32);
    let ext_pill = RECT { left: pad, top: ui::sc(40), right: w - pad, bottom: ui::sc(40) + eh };
    let name_pill = RECT { left: pad, top: ui::sc(106), right: w - pad, bottom: ui::sc(106) + eh };
    let inset = |r: &RECT| RECT { left: r.left + ui::sc(10), top: r.top + ui::sc(5), right: r.right - ui::sc(10), bottom: r.bottom - ui::sc(5) };
    let (bw, bh) = (ui::sc(92), ui::sc(32));
    let bottom = h - ui::sc(20);
    let add = RECT { left: w - pad - bw, top: bottom - bh, right: w - pad, bottom };
    let cancel = RECT { left: add.left - ui::sc(8) - bw, top: add.top, right: add.left - ui::sc(8), bottom: add.bottom };
    DlgLay { ext_pill, ext_edit: inset(&ext_pill), name_pill, name_edit: inset(&name_pill), add, cancel }
}

unsafe fn dlg_paint(hw: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let dc = BeginPaint(hw, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hw, &mut rc);
    let p = ui::pal();
    ui::fill(dc, rc, p.bg, 0);
    let l = dlg_lay(rc.right, rc.bottom);
    let pad = ui::sc(24);
    let (f_lbl, f_btn) = (ui::font(13, 400, ui::ui_face()) as HFONT, ui::font(14, 400, ui::ui_face()) as HFONT);
    let old = SelectObject(dc, f_lbl);
    SetBkMode(dc, TRANSPARENT as i32);
    let ext_lbl = t!("Расширение (например, .md)", "Extension (for example .md)", ja: "拡張子 (例: .md)", pt: "Extensão (por exemplo, .md)", zh: "文件扩展名（例如 .md）", es: "Extensión (por ejemplo, .md)", de: "Erweiterung (zum Beispiel .md)", fr: "Extension (par exemple .md)", tr: "Uzantı (örneğin .md)", tw: "副檔名（例如 .md）");
    ui::text(dc, ext_lbl, RECT { left: pad, top: ui::sc(18), right: rc.right - pad, bottom: ui::sc(38) }, p.dim, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
    let name_lbl = t!("Название типа (необязательно)", "Type name (optional)", ja: "種類の名前 (省略可)", pt: "Nome do tipo (opcional)", zh: "类型名称（可选）", es: "Nombre del tipo (opcional)", de: "Typname (optional)", fr: "Nom du type (facultatif)", tr: "Tür adı (isteğe bağlı)", tw: "類型名稱（選填）");
    ui::text(dc, name_lbl, RECT { left: pad, top: ui::sc(84), right: rc.right - pad, bottom: ui::sc(104) }, p.dim, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
    ui::fill(dc, l.ext_pill, ui::pill(), ui::sc(8));
    ui::fill(dc, l.name_pill, ui::pill(), ui::sc(8));
    let err = DLG.with_borrow(|d| d.as_ref().map(|d| d.error.clone()).unwrap_or_default());
    if !err.is_empty() {
        ui::text(dc, &err, RECT { left: pad, top: ui::sc(142), right: rc.right - pad, bottom: ui::sc(162) }, ERROR_RED, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
    }
    SelectObject(dc, f_btn);
    let hot = DLG.with_borrow(|d| d.as_ref().map(|d| d.hot).unwrap_or(0));
    let draw = |r: RECT, label: &str, primary: bool, is_hot: bool| {
        let bg = if primary {
            if is_hot { winrust_common::style::mix(p.accent, p.text, 0.15) } else { p.accent }
        } else if is_hot {
            winrust_common::style::mix(p.bg, p.text, 0.14)
        } else {
            winrust_common::style::mix(p.bg, p.text, 0.08)
        };
        ui::fill(dc, r, bg, ui::sc(16));
        let fg = if primary { winrust_common::style::rgb(255, 255, 255) } else { p.text };
        ui::text(dc, label, r, fg, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
    };
    let cancel_lbl = t!("Отмена", "Cancel", ja: "キャンセル", pt: "Cancelar", zh: "取消", es: "Cancelar", de: "Abbrechen", fr: "Annuler", tr: "İptal", tw: "取消");
    let add_lbl = t!("Добавить", "Add", ja: "追加", pt: "Adicionar", zh: "添加", es: "Agregar", de: "Hinzufügen", fr: "Ajouter", tr: "Ekle", tw: "新增");
    draw(l.cancel, cancel_lbl, false, hot == 1);
    draw(l.add, add_lbl, true, hot == 2);
    SelectObject(dc, old);
    DeleteObject(f_lbl as _);
    DeleteObject(f_btn as _);
    EndPaint(hw, &ps);
}

unsafe fn dlg_text(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

unsafe fn dlg_submit() {
    let Some((win, ext_h, name_h)) = DLG.with_borrow(|d| d.as_ref().map(|d| (d.win, d.ext, d.name))) else { return };
    let Some(ext) = normalize_ext(&dlg_text(ext_h)) else {
        DLG.with_borrow_mut(|d| if let Some(d) = d { d.error = t!("Введите правильное расширение, например .md", "Enter a valid extension, for example .md", ja: "有効な拡張子を入力してください (例: .md)", pt: "Digite uma extensão válida, por exemplo .md", zh: "请输入有效的扩展名，例如 .md", es: "Escriba una extensión válida, por ejemplo .md", de: "Geben Sie eine gültige Erweiterung ein, zum Beispiel .md", fr: "Saisissez une extension valide, par exemple .md", tr: "Geçerli bir uzantı girin, örneğin .md", tw: "請輸入有效的副檔名，例如 .md").into(); });
        InvalidateRect(win, ptr::null(), 0);
        return;
    };
    let name = dlg_text(name_h);
    let ok = add_type(&ext, &name);
    DLG.with_borrow_mut(|d| if let Some(d) = d {
        if ok { d.done = true; } else { d.error = t!("Не удалось записать в реестр", "Could not write to the registry", ja: "レジストリに書き込めませんでした", pt: "Não foi possível gravar no registro", zh: "无法写入注册表", es: "No se pudo escribir en el registro", de: "Konnte nicht in die Registrierung schreiben", fr: "Impossible d’écrire dans le registre", tr: "Kayıt defterine yazılamadı", tw: "無法寫入登錄檔").into(); }
    });
    if !ok { InvalidateRect(win, ptr::null(), 0); }
}

unsafe extern "system" fn dlg_edit_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM, id: usize, _data: usize) -> LRESULT {
    match m {
        WM_KEYDOWN if matches!(wp as u16, VK_RETURN | VK_ESCAPE | VK_TAB) => {
            SendMessageW(GetParent(h), WM_DLG_KEY, wp, id as isize);
            return 0;
        }
        WM_CHAR if wp == 9 || wp == 13 || wp == 27 => return 0, // no beep; the parent handles the key
        _ => {}
    }
    DefSubclassProc(h, m, wp, lp)
}

unsafe extern "system" fn dlg_proc(hw: HWND, msg: u32, wp: usize, lp: isize) -> LRESULT {
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    match msg {
        WM_PAINT => { dlg_paint(hw); 0 },
        WM_ERASEBKGND => 1,
        WM_CTLCOLOREDIT => {
            SetTextColor(wp as HDC, ui::pal().text);
            SetBkColor(wp as HDC, ui::pill());
            DLG.with_borrow(|d| d.as_ref().map_or(0, |d| d.brush as LRESULT))
        }
        WM_COMMAND if wp >> 16 == EN_CHANGE => {
            let had = DLG.with_borrow_mut(|d| d.as_mut().is_some_and(|d| !std::mem::take(&mut d.error).is_empty()));
            if had { InvalidateRect(hw, ptr::null(), 0); }
            0
        }
        WM_DLG_KEY => {
            match wp as u16 {
                VK_RETURN => dlg_submit(),
                VK_ESCAPE => DLG.with_borrow_mut(|d| if let Some(d) = d { d.done = true; }),
                VK_TAB => {
                    let next = DLG.with_borrow(|d| d.as_ref().map(|d| if lp as usize == ID_EXT { d.name } else { d.ext }));
                    if let Some(n) = next { SetFocus(n); }
                }
                _ => {}
            }
            0
        }
        WM_MOUSEMOVE => {
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hw, &mut rc);
            let l = dlg_lay(rc.right, rc.bottom);
            let hit = if inside(&l.cancel) { 1 } else if inside(&l.add) { 2 } else { 0 };
            let (changed, track) = DLG.with_borrow_mut(|d| d.as_mut().map_or((false, false), |d| {
                let changed = d.hot != hit;
                d.hot = hit;
                let track = !d.tracking;
                d.tracking = true;
                (changed, track)
            }));
            if track {
                TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hw, dwHoverTime: 0 });
            }
            if changed { InvalidateRect(hw, ptr::null(), 0); }
            0
        }
        WM_DLG_LEAVE => {
            let changed = DLG.with_borrow_mut(|d| d.as_mut().is_some_and(|d| { d.tracking = false; std::mem::replace(&mut d.hot, 0) != 0 }));
            if changed { InvalidateRect(hw, ptr::null(), 0); }
            0
        }
        WM_LBUTTONUP => {
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hw, &mut rc);
            let l = dlg_lay(rc.right, rc.bottom);
            if inside(&l.add) {
                dlg_submit();
            } else if inside(&l.cancel) {
                DLG.with_borrow_mut(|d| if let Some(d) = d { d.done = true; });
            }
            0
        }
        WM_CLOSE => {
            DLG.with_borrow_mut(|d| if let Some(d) = d { d.done = true; });
            0
        }
        _ => DefWindowProcW(hw, msg, wp, lp),
    }
}

/// The "New file type…" dialog: asks for an extension and an optional type name, registers it per user.
pub(super) unsafe fn add_type_dialog(h: HWND) {
    let inst = GetModuleHandleW(ptr::null());
    let cls = w("RxNewFileType");
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(dlg_proc), hInstance: inst, lpszClassName: cls.as_ptr(),
        hCursor: LoadCursorW(0 as _, IDC_ARROW), hbrBackground: GetSysColorBrush(1) as _, ..std::mem::zeroed()
    });
    let title = t!("Новый тип файла", "New file type", ja: "新しいファイルの種類", pt: "Novo tipo de arquivo", zh: "新建文件类型", es: "Nuevo tipo de archivo", de: "Neuer Dateityp", fr: "Nouveau type de fichier", tr: "Yeni dosya türü", tw: "新增檔案類型");
    let owner = if desk() { ptr::null_mut() } else { GetAncestor(h, GA_ROOT) };
    let (style, ex) = (WS_POPUP | WS_CAPTION | WS_SYSMENU, WS_EX_DLGMODALFRAME);
    let mut r = RECT { left: 0, top: 0, right: ui::sc(420), bottom: ui::sc(228) };
    AdjustWindowRectEx(&mut r, style, 0, ex);
    let (ww, wh) = (r.right - r.left, r.bottom - r.top);
    let (x, y) = if owner.is_null() {
        let mut wrc: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wrc as *mut _ as _, 0);
        ((wrc.left + wrc.right - ww) / 2, (wrc.top + wrc.bottom - wh) / 2)
    } else {
        let mut orc: RECT = std::mem::zeroed();
        GetWindowRect(owner, &mut orc);
        ((orc.left + orc.right - ww) / 2, (orc.top + orc.bottom - wh) / 2)
    };
    let brush = CreateSolidBrush(ui::pill());
    let font = ui::font(14, 400, ui::ui_face());
    let win = CreateWindowExW(ex, cls.as_ptr(), w(title).as_ptr(), style, x, y, ww, wh, owner, ptr::null_mut(), inst, ptr::null());
    if win.is_null() { DeleteObject(brush as _); DeleteObject(font as _); return; }
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(win, &mut cr);
    let l = dlg_lay(cr.right, cr.bottom);
    DLG.replace(Some(Dlg { win, ext: ptr::null_mut(), name: ptr::null_mut(), error: String::new(), done: false, hot: 0, tracking: false, brush, font }));
    let mk = |rect: &RECT, id: usize, cue: &str| -> HWND {
        let e = CreateWindowExW(0, w("EDIT").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, win, id as _, inst, ptr::null());
        SendMessageW(e, WM_SETFONT, font as usize, 1);
        SendMessageW(e, 0x1501, 1, w(cue).as_ptr() as isize); // EM_SETCUEBANNER
        SetWindowSubclass(e, Some(dlg_edit_proc), id, 0);
        e
    };
    let ext = mk(&l.ext_edit, ID_EXT, ".md");
    let name_cue = t!("Например, Документ Markdown", "For example, Markdown document", ja: "例: Markdown ドキュメント", pt: "Por exemplo, documento Markdown", zh: "例如 Markdown 文档", es: "Por ejemplo, documento Markdown", de: "Zum Beispiel Markdown-Dokument", fr: "Par exemple, document Markdown", tr: "Örneğin Markdown belgesi", tw: "例如 Markdown 文件");
    let name = mk(&l.name_edit, ID_NAME, name_cue);
    DLG.with_borrow_mut(|d| if let Some(d) = d { d.ext = ext; d.name = name; });
    ui::dark_title(win);
    if !owner.is_null() { EnableWindow(owner, 0); }
    ShowWindow(win, SW_SHOW);
    SetForegroundWindow(win);
    SetFocus(ext);
    let mut msg: MSG = std::mem::zeroed();
    while !DLG.with_borrow(|d| d.as_ref().is_some_and(|d| d.done)) {
        let got = GetMessageW(&mut msg, ptr::null_mut(), 0, 0);
        if got <= 0 {
            if got == 0 { PostQuitMessage(msg.wParam as i32); }
            break;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if !owner.is_null() { EnableWindow(owner, 1); }
    DestroyWindow(win);
    if !owner.is_null() { SetForegroundWindow(owner); }
    if let Some(d) = DLG.take() { DeleteObject(d.brush as _); DeleteObject(d.font as _); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_files_keep_contents_and_never_overwrite() {
        let d = env::temp_dir().join(format!("rx-new-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&d).unwrap();
        let mut k = Kind { label: "Test".into(), ext: ".bin".into(), base: "Test.bin".into(), action: Action::Data(vec![1, 0, 2]) };
        let original = d.join("Test.bin");
        fs::write(&original, b"original").unwrap();
        let data = try_create_kind(&d, &k).unwrap();
        assert_eq!(data, "Test (2).bin");
        assert_eq!(fs::read(d.join(data)).unwrap(), [1, 0, 2]);
        k.action = Action::Template(original.to_string_lossy().into_owned());
        let copy = try_create_kind(&d, &k).unwrap();
        assert_eq!(copy, "Test (3).bin");
        assert_eq!(fs::read(d.join(copy)).unwrap(), b"original");
        assert_eq!(fs::read(&original).unwrap(), b"original");
        k.action = Action::Template(d.join("missing").to_string_lossy().into_owned());
        assert!(try_create_kind(&d, &k).is_err());
        assert!(!d.join("Test (4).bin").exists());
        fs::remove_dir_all(d).unwrap();
    }

    fn sz(vals: &mut Vec<(String, u32, Vec<u8>)>, name: &str, s: &str) {
        let b: Vec<u8> = s.encode_utf16().flat_map(|c| c.to_le_bytes()).chain([0, 0]).collect();
        vals.push((name.into(), 1, b));
    }

    #[test]
    fn parses_the_creation_methods_shellnew_uses() {
        let mut v = vec![];
        sz(&mut v, "NullFile", "");
        assert_eq!(parse_action(&v), Some(Action::Empty));

        let mut v = vec![];
        sz(&mut v, "FileName", "excel12.xlsx");
        assert_eq!(parse_action(&v), Some(Action::Template("excel12.xlsx".into())));

        let v = vec![("Data".to_string(), 3, vec![1, 2, 3])];
        assert_eq!(parse_action(&v), Some(Action::Data(vec![1, 2, 3])));

        let mut v = vec![];
        sz(&mut v, "NullFile", "");
        sz(&mut v, "Handler", "{ceefea1b-3e29-4ef1-b34c-fec79c4f70af}");
        assert_eq!(parse_action(&v), None, "shell extension handlers cannot be made by us");

        let mut v = vec![];
        sz(&mut v, "Command", "x.exe %1");
        assert_eq!(parse_action(&v), None);
    }

    #[test]
    fn only_folder_shows_the_active_binding() {
        use winrust_common::shortcuts::{Action::ExplorerNewFolder, NONE, Shortcut};
        let mut k = Kind { label: "Folder".into(), ext: String::new(), base: String::new(), action: Action::Directory };
        assert_eq!(menu_label_for(&k, ExplorerNewFolder.default()), "Folder\tCtrl+Shift+N");
        let key = Shortcut::parse("Ctrl+Alt+J", false).unwrap();
        assert_eq!(menu_label_for(&k, key), "Folder\tCtrl+Alt+J");
        assert_eq!(menu_label_for(&k, NONE), "Folder");
        k.action = Action::Empty;
        assert_eq!(menu_label_for(&k, key), "Folder");
    }

    #[test]
    fn new_type_extensions_are_normalized() {
        assert_eq!(normalize_ext("md").as_deref(), Some(".md"));
        assert_eq!(normalize_ext(" .MD ").as_deref(), Some(".md"));
        assert_eq!(normalize_ext("*.log").as_deref(), Some(".log"));
        assert_eq!(normalize_ext("笔记").as_deref(), Some(".笔记"));
        for bad in ["", "  ", ".", "a b", "a/b", "a.b", "con:", "x\\y"] {
            assert_eq!(normalize_ext(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn names_and_template_paths() {
        assert_eq!(expand_env(r"%SystemRoot%\ShellNew\x.txt"), format!(r"{}\ShellNew\x.txt", env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())));
        assert_eq!(expand_env("no vars"), "no vars");
        assert_eq!(format!("{}{}", "New ", ".txt"), "New .txt");
        #[cfg(test)]
        assert!(kinds().iter().any(|k| k.is_folder()));
    }
}
