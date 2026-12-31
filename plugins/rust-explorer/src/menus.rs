//! rust-explorer: the context menus and "open terminal here".
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

/// The toolbar's New menu. `at`: the screen point under the button (None: at the pointer).
pub(super) fn new_menu(h: HWND, at: Option<POINT>) {
    unsafe {
        let m = CreatePopupMenu();
        let choices = newfile::populate(m);
        let id = menu::track_at(h, m, at);
        choices.run(h, id);
    }
}

/// The menu for rows inside a zip. They are no shell items, so this is a small menu of our own.
pub(super) fn zip_menu(h: HWND, paths: &[PathBuf]) {
    let id = unsafe {
        let m = CreatePopupMenu();
        let items = [
            (1usize, t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开", es: "Abrir", de: "Öffnen", fr: "Ouvrir", tr: "Aç", tw: "開啟", ko: "열기")),
            (2, t!("Копировать", "Copy", ja: "コピー", pt: "Copiar", zh: "复制", es: "Copia", de: "Kopieren", fr: "Copie", tr: "Kopyala", tw: "複製")),
            (3, t!("Извлечь сюда", "Extract here", ja: "ここに展開", pt: "Extrair aqui", zh: "解压到此处", es: "Extraer aquí", de: "Hier entpacken", fr: "Extraire ici", tr: "Buraya çıkar", tw: "解壓縮至此處")),
        ];
        for (i, lbl) in items { AppendMenuW(m, MF_STRING, i, w(lbl).as_ptr()); }
        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, h, ptr::null());
        DestroyMenu(m);
        id
    };
    let Some((arc, names)) = zip_names(paths) else { return };
    match id {
        1 => if let [p] = paths {
            let is_dir = ST.with_borrow(|st| st.rows.iter().any(|r| r.dir && st.dir.join(&r.name) == *p));
            unsafe { activate(h, p.clone(), is_dir) };
        },
        2 => match materialize(&arc, &names) {
            Ok(v) => { let _ = sh::clip_set(h, &v, false); }
            Err(e) => warn(h, &e),
        },
        3 => {
            // next to the archive, in a new folder named after it
            let (Some(parent), Some(stem)) = (arc.parent(), arc.file_stem()) else { return };
            let out = jobs::free_name(parent, &stem.to_string_lossy(), true);
            jobs::extract_names(h as isize, arc, names, out);
        }
        _ => {}
    }
}

/// Opens a command prompt in `dir`.
pub(super) fn open_cmd(dir: &Path) {
    let comspec = env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into());
    let _ = std::process::Command::new(comspec).current_dir(dir).spawn();
}

/// A folder on disk a console can start in: not the Recycle Bin, a phone or the inside of an archive.
pub(super) fn console_dir(dir: &Path) -> bool { dir.is_absolute() && dir.is_dir() && zipx::split_zip(dir).is_none() && !sh::is_portable(&dir.to_path_buf()) }

/// cmd's arguments to start in `dir`. Inside quotes only `%` still means something to cmd (file names cannot hold `"`):
/// each one goes outside the quotes as `^%`, so a folder named `%x%` is not expanded; /V:OFF keeps `!` plain.
pub(super) fn cmd_args(dir: &str) -> String { format!("/V:OFF /k pushd \"{}\"", dir.replace('%', "\"^%\"")) }

/// PowerShell's command to go to `dir`: a single-quoted literal path, PowerShell's four single-quote characters doubled.
pub(super) fn ps_cd(dir: &str) -> String {
    let q: String = dir.chars().flat_map(|c| if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') { vec![c, c] } else { vec![c] }).collect();
    format!("Set-Location -LiteralPath '{q}'")
}

/// cmd or Windows PowerShell as administrator in `dir` (UAC asks), by full path from System32. An elevated System32
/// program starts in System32 whatever folder is asked for, so the folder goes in its arguments.
pub(super) fn open_admin(h: HWND, dir: &Path, ps: bool) {
    let mut sys = [0u16; 260];
    let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(sys.as_mut_ptr(), 260) } as usize;
    if n == 0 || n >= sys.len() { return; }
    let sys = PathBuf::from(String::from_utf16_lossy(&sys[..n]));
    let d = dir.to_string_lossy();
    let (exe, args) = if ps { (sys.join(r"WindowsPowerShell\v1.0\powershell.exe"), format!("-NoExit -Command \"{}\"", ps_cd(&d))) } else { (sys.join("cmd.exe"), cmd_args(&d)) };
    let (f, a, v, cwd) = (w(&exe.to_string_lossy()), w(&args), w("runas"), w(&d));
    let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.hwnd = h;
    sei.lpVerb = v.as_ptr(); sei.lpFile = f.as_ptr(); sei.lpParameters = a.as_ptr(); sei.lpDirectory = cwd.as_ptr(); sei.nShow = SW_SHOWNORMAL;
    unsafe { ShellExecuteExW(&mut sei) }; // "No" in the prompt: nothing opens, nothing to report
}

pub(super) fn cmd_admin_label() -> &'static str { t!("Открыть cmd от имени администратора", "Open cmd as administrator", ja: "管理者としてコマンド プロンプトを開く", pt: "Abrir cmd como administrador", zh: "以管理员身份打开命令提示符", es: "Abrir cmd como administrador", de: "cmd als Administrator öffnen", fr: "Ouvrir l’invite de commandes en tant qu’administrateur", tr: "cmd'yi yönetici olarak aç", tw: "以系統管理員身分開啟命令提示字元") }

pub(super) fn ps_admin_label() -> &'static str { t!("Открыть PowerShell от имени администратора", "Open PowerShell as administrator", ja: "管理者として PowerShell を開く", pt: "Abrir PowerShell como administrador", zh: "以管理员身份打开 PowerShell", es: "Abrir PowerShell como administrador", de: "PowerShell als Administrator öffnen", fr: "Ouvrir PowerShell en tant qu’administrateur", tr: "PowerShell'i yönetici olarak aç", tw: "以系統管理員身分開啟 PowerShell") }

pub(super) fn wt() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join(r"Microsoft\WindowsApps\wt.exe")).filter(|p| p.symlink_metadata().is_ok()) // an app alias: is_file() is false for it
}

/// Visual Studio Code, installed for this user or for everybody.
pub(super) fn code() -> Option<PathBuf> {
    [("LOCALAPPDATA", r"Programs\Microsoft VS Code\Code.exe"), ("ProgramFiles", r"Microsoft VS Code\Code.exe")]
        .into_iter()
        .find_map(|(v, sub)| Some(PathBuf::from(env::var_os(v)?).join(sub)).filter(|p| p.is_file()))
}

pub(super) fn term_label() -> &'static str { t!("Открыть в Терминале", "Open in Terminal", ja: "ターミナルで開く", pt: "Abrir no Terminal", zh: "在终端中打开", es: "Abrir en Terminal", de: "In Terminal öffnen", fr: "Ouvrir dans le terminal", tr: "Terminal'de aç", tw: "在終端機中開啟") }

pub(super) fn code_label() -> &'static str { t!("Открыть в VS Code", "Open in VS Code", ja: "VS Code で開く", pt: "Abrir no VS Code", zh: "在 VS Code 中打开", es: "Abrir en VS Code", de: "In VS Code öffnen", fr: "Ouvrir dans VS Code", tr: "VS Code'da aç", tw: "在 VS Code 中開啟") }

fn term_command(exe: &Path, dir: &Path) -> std::process::Command {
    // A semicolon in a literal -d path would start a second Terminal command.
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["-d", "."]).current_dir(dir);
    cmd
}

fn code_command(exe: &Path, paths: &[PathBuf]) -> std::process::Command {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(paths);
    cmd
}

pub(super) fn open_term(h: HWND, dir: &Path) {
    if let Some(exe) = wt() {
        if let Err(e) = term_command(&exe, dir).spawn() { warn(h, &e.to_string()); }
    }
}

pub(super) fn open_code(h: HWND, paths: &[PathBuf]) {
    if let Some(exe) = code() {
        if let Err(e) = code_command(&exe, paths).spawn() { warn(h, &e.to_string()); }
    }
}

/// Where a shortcut points, when that still exists ("Open file location" on a .lnk).
pub(super) fn link_target(lnk: &Path) -> Option<PathBuf> {
    use windows::{core::{Interface, PCWSTR}, Win32::{System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ}, UI::Shell::{IShellLinkW, ShellLink}}};
    if !lnk.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) { return None; }
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        l.cast::<IPersistFile>().ok()?.Load(PCWSTR(w(&lnk.to_string_lossy()).as_ptr()), STGM_READ).ok()?;
        let mut b = [0u16; 1024];
        l.GetPath(&mut b, ptr::null_mut(), 0).ok()?; // no resolve: a dead link must not make the menu wait
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        let t = PathBuf::from(String::from_utf16_lossy(&b[..n]));
        (n > 0 && t.exists()).then_some(t)
    }
}

/// Opens a folder window on `target`'s folder with it selected (the file manager's own `/select` command line).
pub(super) fn show_in_folder(target: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new(env::current_exe().unwrap_or_default()).raw_arg(format!("/select,\"{}\"", target.display())).spawn();
}

/// "Copy as path" as Explorer writes it: quoted, one per line.
pub(super) fn path_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| format!("\"{}\"", p.display())).collect::<Vec<_>>().join("\r\n")
}

pub(super) fn open_label() -> &'static str { t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开", es: "Abrir", de: "Öffnen", fr: "Ouvrir", tr: "Aç", tw: "開啟", ko: "열기") }

pub(super) fn copy_path_label() -> &'static str { t!("Копировать как путь", "Copy as path", pt: "Copiar como caminho", zh: "复制文件地址", es: "Copiar como ruta", de: "Als Pfad kopieren", fr: "Copier en tant que chemin d’accès", tw: "複製為路徑") }

pub(super) fn properties_label() -> &'static str { t!("Свойства", "Properties", ja: "プロパティ", pt: "Propriedades", zh: "属性", es: "Propiedades", de: "Eigenschaften", fr: "Propriétés", tr: "Özellikler", tw: "內容") }

pub(super) fn more_label() -> &'static str { t!("Дополнительные параметры", "Show more options", pt: "Mostrar mais opções", zh: "显示更多选项", es: "Mostrar más opciones", de: "Weitere Optionen anzeigen", fr: "Afficher plus d’options", tw: "顯示其他選項") }

pub(super) fn cmd_label() -> &'static str { t!("Открыть командную строку здесь", "Open cmd here", ja: "ここでコマンド プロンプトを開く", pt: "Abrir cmd aqui", zh: "在此处打开命令提示符", es: "Abrir cmd aquí", de: "Eingabeaufforderung hier öffnen", fr: "Ouvrir l’invite de commandes ici", tr: "cmd'yi burada aç", tw: "在此處開啟命令提示字元") }

pub(super) fn open_tab_label() -> &'static str { t!("Открыть в новой вкладке", "Open in new tab", ja: "新しいタブで開く", pt: "Abrir em nova guia", zh: "在新标签页中打开", es: "Abrir en nueva pestaña", de: "In neuem Tab öffnen", fr: "Ouvrir dans un nouvel onglet", tr: "Yeni sekmede aç", tw: "在新分頁中開啟", ko: "새 탭에서 열기") }

pub(super) const MENU_CALC_SIZE: u32 = 0x901B;

pub(super) fn calc_size_label() -> &'static str { t!("Вычислить размер", "Calculate size", ja: "サイズを計算", pt: "Calcular tamanho", zh: "计算大小", es: "Calcular tamaño", de: "Größe berechnen", fr: "Calculer la taille", tr: "Boyutu hesapla", tw: "計算大小", ko: "크기 계산") }

pub(super) fn calc_all_sizes_label() -> &'static str { t!("Вычислить размеры папок", "Calculate folder sizes", ja: "フォルダーのサイズを計算", pt: "Calcular tamanhos das pastas", zh: "计算文件夹大小", es: "Calcular tamaños de carpetas", de: "Ordnergrößen berechnen", fr: "Calculer la taille des dossiers", tr: "Klasör boyutlarını hesapla", tw: "計算資料夾大小", ko: "폴더 크기 계산") }

/// True when the Shell's full menu is asked for directly: Shift (its extended verbs, as before) or Ctrl (the classic
/// menu right away, without the short menu and its "Show more options").
pub(super) fn full_menu() -> bool {
    unsafe { GetKeyState(0x10) < 0 || GetKeyState(0x11) < 0 } // VK_SHIFT, VK_CONTROL
}

/// The short menu for the selection: WinRust's own, so it shows at once. `extra` = the items the long menu has on top,
/// their labels are reused here. Returns `(picked_id, share_entries)` (id 0: none).
pub(super) fn quick_menu(h: HWND, paths: &[PathBuf], extra: &[(u32, &str)], at: Option<POINT>) -> (u32, Vec<share::ShareEntry>) {
    let single = paths.len() == 1;
    unsafe {
        let m = CreatePopupMenu();
        let add = |id: u32, glyph: &'static str, label: &str| menu::item(m, id as usize, glyph, label, false);
        let reuse = |id: u32, glyph: &'static str| if let Some(&(_, label)) = extra.iter().find(|e| e.0 == id) { add(id, glyph, label) };
        if single || paths.iter().all(|p| p.is_file()) {
            add(MENU_OPEN, "\u{E8E5}", open_label());
        }
        reuse(MENU_OPEN_TAB, "\u{E8A7}");
        if single && paths[0].is_file() {
            add(MENU_OPEN_WITH, "\u{E7AC}", t!("Открыть с помощью…", "Open with…", pt: "Abrir com…", zh: "打开方式…", es: "Abrir con…", de: "Öffnen mit…", fr: "Ouvrir avec…", tw: "開啟檔案…"));
        }
        reuse(MENU_WALLPAPER, "\u{E7F4}");
        if single && link_target(&paths[0]).is_some() {
            add(MENU_LOCATION, "\u{E838}", t!("Открыть расположение файла", "Open file location", ja: "ファイルの場所を開く", pt: "Abrir local do arquivo", zh: "打开文件所在的位置", es: "Abrir ubicación del archivo", de: "Dateispeicherort öffnen", fr: "Ouvrir l’emplacement du fichier", tw: "開啟檔案位置"));
        }
        menu::sep(m);
        add(MENU_CUT, "\u{E8C6}", t!("Вырезать", "Cut", ja: "切り取り", pt: "Recortar", zh: "剪切", es: "Cortar", de: "Ausschneiden", fr: "Couper", tw: "剪下"));
        add(MENU_COPY, "\u{E8C8}", t!("Копировать", "Copy", ja: "コピー", pt: "Copiar", zh: "复制", es: "Copiar", de: "Kopieren", fr: "Copier", tr: "Kopyala", tw: "複製"));
        add(MENU_COPY_PATH, "\u{E71B}", copy_path_label());
        let share_entries = share::append_submenu(m, paths);
        reuse(MENU_RENAME, "\u{E8AC}");
        add(MENU_DELETE, "\u{E74D}", t!("Удалить", "Delete", ja: "削除", pt: "Excluir", zh: "删除", es: "Eliminar", de: "Löschen", fr: "Supprimer", tr: "Sil", tw: "刪除"));
        menu::sep(m);
        reuse(MENU_EXTRACT, "\u{E896}");
        reuse(MENU_ZIP, "\u{E8B7}");
        reuse(if extra.iter().any(|e| e.0 == MENU_TERM) { MENU_TERM } else { MENU_CMD }, "\u{E756}");
        reuse(MENU_CODE, "\u{E943}");
        reuse(MENU_PIN, "\u{E718}");
        menu::sep(m);
        reuse(MENU_CALC_SIZE, "\u{E9D9}");
        add(MENU_PROPERTIES, "\u{E946}", properties_label());
        add(MENU_MORE, "\u{E712}", more_label());
        (menu::track_at(h, m, at) as u32, share_entries)
    }
}

/// The menu for the selection: the short one first, the shell's own behind "Show more options".
pub(super) fn item_menu(h: HWND, dir: &Path, paths: &[PathBuf], at: Option<POINT>) {
    if zipx::split_zip(dir).is_some() { return zip_menu(h, paths); }
    let mut extra = vec![
        (MENU_CMD, cmd_label()),
        (MENU_ZIP, t!("Сжать в ZIP", "Compress to ZIP", ja: "ZIP に圧縮", pt: "Compactar em ZIP", zh: "压缩为 ZIP", es: "Comprimir en ZIP", de: "In ZIP-Datei komprimieren", fr: "Compresser en ZIP", tr: "ZIP olarak sıkıştır", tw: "壓縮為 ZIP")),
    ];
    if !desk() && matches!(paths, [p] if p.is_dir()) { extra.insert(0, (MENU_OPEN_TAB, open_tab_label())); }
    if !paths.is_empty() && code().is_some() && (paths.len() == 1 || paths.iter().all(|p| p.is_file())) {
        extra.insert(1, (MENU_CODE, code_label()));
    }
    let here = match paths { [p] if p.is_dir() => p.as_path(), _ => dir };
    if console_dir(here) {
        if wt().is_some() { extra.insert(1, (MENU_TERM, term_label())); }
        extra.splice(1..1, [(MENU_CMD_ADMIN, cmd_admin_label()), (MENU_PS_ADMIN, ps_admin_label())]);
    } else {
        extra.retain(|(id, _)| *id != MENU_CMD);
    }
    if paths.iter().all(|p| p.is_file() && jobs::is_archive(p)) {
        extra.insert(0, (MENU_EXTRACT, t!("Извлечь сюда", "Extract here", ja: "ここに展開", pt: "Extrair aqui", zh: "解压到此处", es: "Extraer aquí", de: "Hier entpacken", fr: "Extraire ici", tr: "Buraya çıkar", tw: "解壓縮至此處")));
    }
    // the shell menu has no Rename here (it needs the shell's own folder view to answer it): the same edit box as F2
    if paths.len() == 1 { extra.push((MENU_RENAME, t!("Переименовать", "Rename", ja: "名前の変更", pt: "Renomear", zh: "重命名", es: "Cambiar nombre", de: "Umbenennen", fr: "Renommer", tr: "Yeniden adlandır", tw: "重新命名", ko: "이름 바꾸기"))); }
    // the shell's "Set as desktop background" needs Explorer's own verb handler (#571)
    if let [p] = paths { if is_wallpaper_image(p) { extra.push((MENU_WALLPAPER, t!("Сделать фоновым изображением рабочего стола", "Set as desktop background", ja: "デスクトップの背景に設定", pt: "Definir como plano de fundo da área de trabalho", zh: "设置为桌面背景", es: "Establecer como fondo de escritorio", de: "Als Desktophintergrund festlegen", fr: "Choisir comme arrière-plan du Bureau", tr: "Masaüstü arka planı olarak ayarla", tw: "設定為桌面背景"))); } }
    let pin = match paths { [path] => ui::pin_action(path), _ => None };
    if let Some(action) = pin { extra.push((MENU_PIN, action.label())); }
    if can_calc_folder_sizes(dir) && ST.with_borrow(|st| !folder_names_for(dir, &st.rows, paths).is_empty()) {
        extra.push((MENU_CALC_SIZE, calc_size_label()));
    }
    let extra = if jobs::busy() || paths.iter().any(sh::is_portable) { &[][..] } else { &extra[..] };
    // where the click was: the long menu opens at the same spot as the short one
    let at = at.or_else(|| unsafe {
        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        Some(pt)
    });
    // Windows' menu waits for every extension before it shows. It comes first only when there is nothing of ours to offer
    // (a phone, a running job), with Shift (its extended verbs), or with Ctrl (the classic menu straight away).
    let picked = if extra.is_empty() || full_menu() {
        sh::show(h, paths, extra, at, true)
    } else {
        let (id, share_entries) = quick_menu(h, paths, extra, at);
        match id {
            0 => return,
            MENU_MORE => sh::show(h, paths, extra, at, true),
            id if share::is_share_id(id) => {
                share::execute(h, id, &share_entries, paths);
                return;
            }
            id => Ok(sh::MenuChoice::Custom(id)),
        }
    };
    match picked {
        Ok(sh::MenuChoice::Custom(MENU_OPEN)) => for p in paths { unsafe { activate(h, p.clone(), p.is_dir()) } },
        Ok(sh::MenuChoice::Custom(MENU_OPEN_TAB)) => if let [p] = paths { tab_open(p.clone()); },
        Ok(sh::MenuChoice::Custom(MENU_OPEN_WITH)) => openwith::open_with(h, &paths[0]),
        Ok(sh::MenuChoice::Custom(id @ (MENU_CUT | MENU_COPY))) => if let Err(e) = sh::clip_set(h, paths, id == MENU_CUT) { warn(h, &e.message()) },
        Ok(sh::MenuChoice::Custom(MENU_COPY_PATH)) => if let Err(e) = sh::clip_text(h, &path_text(paths)) { warn(h, &e.message()) },
        Ok(sh::MenuChoice::Custom(MENU_DELETE)) | Ok(sh::MenuChoice::Delete) => {
            delete_in_background(h, paths);
        }
        Ok(sh::MenuChoice::Paste) => {
            let target = match paths { [p] if p.is_dir() => p.clone(), _ => dir.to_path_buf() };
            paste(h, &target);
            reload(h);
        }
        Ok(sh::MenuChoice::Shell { mutates }) => {
            if mutates { record_unsupported(); }
            reload(h);
        }
        Ok(sh::MenuChoice::Custom(MENU_LOCATION)) => if let Some(t) = link_target(&paths[0]) { show_in_folder(&t) },
        Ok(sh::MenuChoice::Custom(MENU_CALC_SIZE)) => {
            let items = ST.with_borrow(|st| folder_names_for(dir, &st.rows, paths));
            if !items.is_empty() { folder_sizes(h, dir.to_path_buf(), items, None); }
        }
        Ok(sh::MenuChoice::Custom(MENU_PROPERTIES)) => properties_many(h, paths),
        Ok(sh::MenuChoice::Custom(MENU_WALLPAPER)) => set_wallpaper(h, &paths[0]),
        Ok(sh::MenuChoice::Custom(MENU_CMD)) => open_cmd(here),
        Ok(sh::MenuChoice::Custom(MENU_TERM)) => open_term(h, here),
        Ok(sh::MenuChoice::Custom(MENU_CMD_ADMIN)) => open_admin(h, here, false),
        Ok(sh::MenuChoice::Custom(MENU_PS_ADMIN)) => open_admin(h, here, true),
        Ok(sh::MenuChoice::Custom(MENU_CODE)) => open_code(h, paths),
        Ok(sh::MenuChoice::Custom(MENU_PIN)) => { if let Some(action) = pin { edit_pin(h, &paths[0], action); } }
        Ok(sh::MenuChoice::Custom(MENU_RENAME)) | Ok(sh::MenuChoice::Rename) => unsafe {
            let (list, ..) = selected();
            let i = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
            if i >= 0 {
                SetFocus(list);
                put(list, LVM_EDITLABELW, i as usize, 0);
            }
        },
        Ok(sh::MenuChoice::Custom(MENU_ZIP)) => {
            let base = if paths.len() == 1 { paths[0].file_stem().unwrap_or_default().to_string_lossy().into_owned() } else { dir.file_name().map_or("Archive".into(), |n| n.to_string_lossy().into_owned()) };
            let dest = jobs::free_name(dir, &format!("{base}.zip"), false);
            jobs::zip(h as isize, paths.to_vec(), dest);
        }
        Ok(sh::MenuChoice::Custom(MENU_EXTRACT)) => _ = jobs::extract(h as isize, paths.to_vec(), dir.to_path_buf()),
        Ok(sh::MenuChoice::Dismissed) | Err(_) if desk() => {} // keep the desktop selection when no command ran
        _ => reload(h),
    }
}

pub(super) fn edit_pin(h: HWND, path: &Path, action: pins::Action) {
    pins_saved(h, ui::save_pin(path, action));
}

/// A Quick access pin dragged to place `to` of the list without it.
pub(super) fn move_pin(h: HWND, path: &Path, to: usize) {
    pins_saved(h, ui::save_pin_place(path, to));
}

/// After a change of the Quick access list: this pane and every other window show the new list, or the error.
fn pins_saved(h: HWND, saved: std::io::Result<()>) {
    if let Err(e) = saved {
        warn(h, &tf!("Не удалось сохранить быстрый доступ: {}", "Couldn't save Quick access: {}", ja: "クイック アクセスを保存できませんでした: {}", pt: "Não foi possível salvar o Acesso rápido: {}", zh: "无法保存快速访问：{}", tw: "無法儲存快速存取：{}", e));
        return;
    }
    ui::nav_refresh_pins();
    let message = pins::changed_msg();
    if message != 0 { unsafe { PostMessageW(HWND_BROADCAST, message, h as usize, 0); } }
}

/// The short menu for a row of the left pane: WinRust's own, so it shows at once; the Shell's long menu is one click away.
/// Returns the picked id (0: none).
fn quick_nav_menu(h: HWND, path: &Path, pinned: bool, onedrive: Option<(u32, &str)>, at: POINT) -> u32 {
    let real = path.is_absolute(); // no This PC / Recycle Bin: those have no folder of their own
    unsafe {
        let m = CreatePopupMenu();
        let add = |id: u32, glyph: &'static str, label: &str| menu::item(m, id as usize, glyph, label, false);
        add(MENU_OPEN, "\u{E8E5}", open_label());
        if real && !desk() { add(MENU_OPEN_TAB, "\u{E8A9}", open_tab_label()); }
        if pinned { add(MENU_PIN, "\u{E718}", pins::Action::Unpin.label()); }
        if let Some((id, label)) = onedrive { add(id, "\u{E753}", label); }
        menu::sep(m);
        if real {
            add(MENU_COPY_PATH, "\u{E71B}", copy_path_label());
            if wt().is_some() { add(MENU_TERM, "\u{E756}", term_label()); } else { add(MENU_CMD, "\u{E756}", cmd_label()); }
            add(MENU_PROPERTIES, "\u{E946}", properties_label());
        }
        menu::sep(m);
        add(MENU_MORE, "\u{E712}", more_label());
        menu::track_at(h, m, Some(at)) as u32
    }
}

/// The Shell's own long menu for a row of the left pane (Shift, "Show more options", or a disconnected pin).
fn shell_nav_menu(h: HWND, path: &Path, pinned: bool, onedrive: Option<(u32, &str)>, at: POINT) -> windows::core::Result<sh::MenuChoice> {
    let paths = [path.to_path_buf()];
    let mut extra = vec![];
    if pinned { extra.push((MENU_PIN, pins::Action::Unpin.label())); }
    extra.extend(onedrive);
    sh::show(h, &paths, &extra, (!extra.is_empty()).then_some(at), false)
}

fn open_nav(h: HWND, path: &Path) {
    if is_bin(path) { unsafe { activate(h, path.to_path_buf(), true) }; }
    else { load(h, path.to_path_buf()); }
}

pub(super) fn nav_menu(h: HWND, path: PathBuf, pinned_row: bool, row: usize, at: POINT) {
    if sh::is_portable(&path) { return; }
    // the fixed OneDrive row can be hidden; Home's menu brings it back
    let onedrive = if !pinned_row && !ui::onedrive_hidden() && ui::onedrive().is_some_and(|p| p == path) {
        Some((MENU_HIDE_ONEDRIVE, t!("Скрыть из быстрого доступа", "Hide from Quick access", ja: "クイック アクセスから非表示にする", pt: "Ocultar do Acesso rápido", zh: "从快速访问中隐藏", es: "Ocultar de Acceso rápido", de: "Aus Schnellzugriff ausblenden", fr: "Masquer de l’accès rapide", tr: "Hızlı erişimden gizle", tw: "從快速存取隱藏")))
    } else if row == ui::HOME_ROW && ui::onedrive_hidden() && ui::onedrive().is_some() {
        Some((MENU_SHOW_ONEDRIVE, t!("Показать OneDrive в быстром доступе", "Show OneDrive in Quick access", ja: "OneDrive をクイック アクセスに表示する", pt: "Mostrar o OneDrive no Acesso rápido", zh: "在快速访问中显示 OneDrive", es: "Mostrar OneDrive en Acceso rápido", de: "OneDrive im Schnellzugriff anzeigen", fr: "Afficher OneDrive dans l’accès rapide", tr: "OneDrive’ı hızlı erişimde göster", tw: "在快速存取中顯示 OneDrive")))
    } else { None };
    // Windows' menu waits for every extension it has. Ours shows at once; Shift asks the Shell for its extended verbs,
    // Ctrl for the classic full menu directly.
    let picked = if full_menu() {
        shell_nav_menu(h, &path, pinned_row, onedrive, at)
    } else {
        match quick_nav_menu(h, &path, pinned_row, onedrive, at) {
            0 => return,
            MENU_MORE => shell_nav_menu(h, &path, pinned_row, onedrive, at),
            id => Ok(sh::MenuChoice::Custom(id)),
        }
    };
    match picked {
        Ok(sh::MenuChoice::Custom(MENU_OPEN)) => open_nav(h, &path),
        Ok(sh::MenuChoice::Custom(MENU_OPEN_TAB)) => tab_open(path.clone()),
        Ok(sh::MenuChoice::Custom(MENU_PIN)) => edit_pin(h, &path, pins::Action::Unpin),
        Ok(sh::MenuChoice::Custom(c @ (MENU_HIDE_ONEDRIVE | MENU_SHOW_ONEDRIVE))) => {
            if let Err(e) = ui::set_onedrive_hidden(c == MENU_HIDE_ONEDRIVE) {
                warn(h, &tf!("Не удалось сохранить быстрый доступ: {}", "Couldn't save Quick access: {}", ja: "クイック アクセスを保存できませんでした: {}", pt: "Não foi possível salvar o Acesso rápido: {}", zh: "无法保存快速访问：{}", tw: "無法儲存快速存取：{}", e));
            }
            let message = pins::changed_msg(); // other windows rebuild their pane now, not only when activated
            if message != 0 { unsafe { PostMessageW(HWND_BROADCAST, message, h as usize, 0); } }
        }
        Ok(sh::MenuChoice::Custom(MENU_COPY_PATH)) => if let Err(e) = sh::clip_text(h, &path_text(std::slice::from_ref(&path))) { warn(h, &e.message()) },
        Ok(sh::MenuChoice::Custom(MENU_TERM)) => open_term(h, &path),
        Ok(sh::MenuChoice::Custom(MENU_CMD)) => open_cmd(&path),
        Ok(sh::MenuChoice::Custom(MENU_PROPERTIES)) => properties(&path),
        Ok(_) => ui::nav_refresh(), // e.g. a drive was ejected
        Err(_) if pinned_row => unsafe {
            // The Shell may not have a menu for a disconnected folder. Its shortcut can still be removed.
            let menu = CreatePopupMenu();
            AppendMenuW(menu, MF_STRING, MENU_PIN as usize, w(pins::Action::Unpin.label()).as_ptr());
            let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, 0, h, ptr::null());
            DestroyMenu(menu);
            if picked == MENU_PIN as i32 { edit_pin(h, &path, pins::Action::Unpin); }
        },
        _ => {}
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    #[test]
    fn editor_gets_all_files_as_separate_arguments() {
        let paths = [PathBuf::from(r"C:\my project\a b.rs"), PathBuf::from(r"D:\ä & b\test;2.rs")];
        let cmd = code_command(Path::new("Code.exe"), &paths);
        assert!(cmd.get_args().eq(paths.iter().map(|p| p.as_os_str())));
    }
    #[test]
    fn terminal_keeps_special_characters_out_of_its_command_line() {
        let dir = Path::new(r"C:\my project\ä; new-tab & b");
        let cmd = term_command(Path::new("wt.exe"), dir);
        assert_eq!(cmd.get_current_dir(), Some(dir));
        assert!(cmd.get_args().eq(["-d", "."]));
    }
}
