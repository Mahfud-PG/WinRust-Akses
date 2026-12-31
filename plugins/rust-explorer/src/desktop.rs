//! rust-explorer: the desktop: icon options and its background menu.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

thread_local! {
    pub(super) static DESK_IL: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    pub(super) static DESK_FONT: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    pub(super) static DESK_ICON_MAP: std::cell::RefCell<std::collections::HashMap<i32, i32>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

type BinStamp = Vec<(String, Option<std::time::SystemTime>)>;

fn bin_query_needed(last: Option<&BinStamp>, now: &BinStamp, known: bool) -> bool {
    !known || last.map(Vec::as_slice) != Some(now.as_slice())
}

/// Write times of each local drive's user `$Recycle.Bin\<sid>` folder; no handle is kept open (safe for eject).
fn bin_stamp(sid: &str) -> BinStamp {
    recycle::drives()
        .into_iter()
        .map(|root| {
            let mtime = fs::metadata(format!(r"{root}$Recycle.Bin\{sid}")).and_then(|m| m.modified()).ok();
            (root, mtime)
        })
        .collect()
}

fn wake_bin_worker() {
    use std::sync::{OnceLock, mpsc::{SyncSender, sync_channel}};
    static BIN_TX: OnceLock<SyncSender<()>> = OnceLock::new();
    let tx = BIN_TX.get_or_init(|| {
        let (tx, rx) = sync_channel::<()>(1);
        std::thread::spawn(move || {
            use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
            let sid = recycle::user_sid();
            let mut last: Option<BinStamp> = None;
            while rx.recv().is_ok() {
                let stamp = sid.as_deref().map(bin_stamp);
                let known = BIN_FULL.load(Relaxed) != 0;
                if let Some(now) = stamp.as_ref() {
                    if !bin_query_needed(last.as_ref(), now, known) { continue; }
                }
                let mut q = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
                if unsafe { SHQueryRecycleBinW(ptr::null(), &mut q) } >= 0 {
                    BIN_FULL.store(if q.i64NumItems > 0 { 2 } else { 1 }, Relaxed);
                    last = stamp;
                }
            }
        });
        tx
    });
    let _ = tx.try_send(());
}

pub(super) fn is_bin(p: &std::path::Path) -> bool { p.file_name().is_some_and(|n| n == BIN) }

/// The desktop's 2 s timer: the bin icon turns empty / full when its contents change, whoever emptied or filled it.
pub(super) fn follow_bin(list: HWND) {
    if bin_hidden() { return; }
    wake_bin_worker();
    let now = BIN_FULL.load(Relaxed);
    if now == 0 || BIN_SHOWN.replace(now) == now { return; }
    let i = ST.with_borrow_mut(|st| st.rows.iter_mut().position(|r| r.name == BIN).inspect(|&i| st.rows[i].icon = -1));
    if let Some(i) = i {
        put(list, LVM_REDRAWITEMS, i, i as isize);
        unsafe { desk_alpha::request_render(list) };
    }
}

/// The desktop follows its folders without F5 (#286).
pub(super) fn watch_desktop(hw: isize) {
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    for dir in sh::desktop_dirs() {
        std::thread::spawn(move || unsafe {
            let c = FindFirstChangeNotificationW(w(&dir.to_string_lossy()).as_ptr(), 0, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME);
            if c == INVALID_HANDLE_VALUE { return; }
            while WaitForSingleObject(c, INFINITE) == 0 {
                PostMessageW(hw as HWND, WM_DESKCHANGED, 0, 0);
                if FindNextChangeNotification(c) == 0 { break; }
            }
        });
    }
}

/// A picture Windows can show as the wallpaper.
pub(super) fn is_wallpaper_image(p: &Path) -> bool {
    p.is_file() && p.extension().is_some_and(|e| matches!(e.to_string_lossy().to_lowercase().as_str(), "jpg" | "jpeg" | "png" | "bmp" | "gif" | "tif" | "tiff" | "jfif" | "heic" | "webp"))
}

pub(super) fn set_wallpaper(h: HWND, p: &Path) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE};
    let ok = unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, w(&p.to_string_lossy()).as_ptr() as _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) } != 0;
    if ok { winrust_common::live_wallpaper::off(); } else { warn(h, &std::io::Error::last_os_error().to_string()); }
}

/// "Hide desktop icons" is a marker file, so it survives restarts.
pub(super) fn icons_marker() -> PathBuf { PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join(r"WinRust\desktop-icons-hidden.txt") }

pub(super) fn small_marker() -> PathBuf { icons_marker().with_file_name("small-icons") }

pub(super) fn desktop_menu_theme() -> PathBuf { icons_marker().with_file_name("desktop-menu-theme.txt") }

pub(super) fn desktop_scale_file() -> PathBuf { icons_marker().with_file_name("desktop-scale.txt") }

/// "Hide Recycle Bin on the desktop" marker file (#1073); absent by default, so the bin shows.
pub(super) fn bin_hidden_marker() -> PathBuf { icons_marker().with_file_name("desktop-bin-hidden.txt") }

pub(super) fn bin_hidden() -> bool { bin_hidden_marker().exists() }

/// The desktop sizes, smallest first: the "Desktop size" menu and Ctrl+wheel step through them.
pub(super) const DESKTOP_SIZES: [u32; 4] = [75, 85, 100, 125];

pub(super) fn desktop_scale() -> u32 {
    fs::read_to_string(desktop_scale_file()).ok().and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|v| DESKTOP_SIZES.contains(v))
        .unwrap_or(if small_marker().exists() { 75 } else { 100 })
}

/// The next desktop size up or down from `size`, staying at the ends.
pub(super) fn desktop_size_step(size: u32, bigger: bool) -> u32 {
    let i = DESKTOP_SIZES.iter().position(|&s| s == size).unwrap_or(2);
    DESKTOP_SIZES[if bigger { (i + 1).min(DESKTOP_SIZES.len() - 1) } else { i.saturating_sub(1) }]
}

/// Saves the desktop size and resizes icons, labels and grid; a reload after it maps the saved positions to the new grid.
pub(super) fn set_desktop_scale(size: u32) {
    let k = desktop_scale_file();
    if let Some(parent) = k.parent() { let _ = fs::create_dir_all(parent); }
    let _ = fs::write(k, size.to_string());
    unsafe { apply_icon_size(ST.with_borrow(|st| st.list)) };
}

/// Fit one more usable row when the remaining desktop height is nearly a full icon cell.
pub(super) fn desktop_row_spacing(height: i32, desired: i32) -> i32 {
    if height <= 0 || desired <= 0 { return desired; }
    let rows = (height + desired - 1) / desired;
    let fitted = height / rows;
    if fitted * 5 >= desired * 4 { fitted } else { desired }
}

pub(super) fn set_desktop_spacing(list: HWND) -> bool {
    let (_, cx, desired_cy) = desk_metrics::desktop_metrics(desktop_scale());
    // the list spans every monitor (#125): rows are fitted to the primary monitor's free height, where desk::Grid starts
    let height = (unsafe { GetSystemMetrics(SM_CYSCREEN) }) - desk_top() - desk_bottom();
    let cy = desktop_row_spacing(height, ui::sc(desired_cy));
    let want = ((cy as isize) << 16) | ui::sc(cx) as isize;
    if put(list, LVM_GETITEMSPACING, 0, 0) == want { return false; }
    put(list, LVM_SETICONSPACING, 0, want);
    true
}

/// Resize an icon from the high-DPI shell list (SHIL_EXTRALARGE / SHIL_JUMBO) into the desktop's image list.
#[allow(unsafe_op_in_unsafe_fn)]
pub(super) unsafe fn desktop_icon(system_index: i32) -> i32 {
    if system_index < 0 { return I_IMAGENONE; }
    if let Some(index) = DESK_ICON_MAP.with_borrow(|map| map.get(&system_index).copied()) { return index; }
    let px = ui::sc(desk_metrics::desktop_metrics(desktop_scale()).0).max(1);
    let mut icon = desk_icons::build_hd_hicon(system_index, px);
    if icon.is_null() {
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        let source = SHGetFileInfoW(w("C:\\").as_ptr(), 0, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_LARGEICON);
        let raw = ImageList_GetIcon(source as _, system_index, ILD_NORMAL);
        if raw.is_null() { return I_IMAGENONE; }
        let resized = CopyImage(raw as _, IMAGE_ICON, px, px, 0) as HICON;
        if !resized.is_null() { DestroyIcon(raw); icon = resized; } else { icon = raw; }
    }
    let index = ImageList_ReplaceIcon(DESK_IL.get() as _, -1, icon);
    DestroyIcon(icon);
    if index >= 0 { DESK_ICON_MAP.with_borrow_mut(|map| { map.insert(system_index, index); }); }
    index
}

/// Change desktop icons, labels, and grid spacing together. The regular file manager keeps its own scale.
#[allow(unsafe_op_in_unsafe_fn)]
pub(super) unsafe fn apply_icon_size(list: HWND) {
    let px = ui::sc(desk_metrics::desktop_metrics(desktop_scale()).0).max(1);
    desk_icons::clear_cache(px);
    crate::desk_thumbs::reset(); // pictures were made for the old icon size
    desk_alpha::clear_label_cache();
    let il = ImageList_Create(px, px, ILC_COLOR32 | ILC_MASK, 64, 64);
    if il == 0 { return; }
    let old = DESK_IL.replace(il as isize);
    DESK_ICON_MAP.with_borrow_mut(|map| map.clear());
    put(list, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, il as isize);
    if old != 0 { ImageList_Destroy(old as _); }
    set_desktop_spacing(list);
    let font = windows_sys::Win32::Graphics::Gdi::CreateFontW(-ui::sc(12), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, w(ui::ui_face()).as_ptr());
    put(list, WM_SETFONT, font as usize, 1);
    let old_font = DESK_FONT.replace(font as isize);
    if old_font != 0 { windows_sys::Win32::Graphics::Gdi::DeleteObject(old_font as _); }
    desk_alpha::request_render(list);
}

pub(super) fn icons_hidden() -> bool { icons_marker().exists() }

pub(super) fn set_icons_hidden(hide: bool) {
    let m = icons_marker();
    if hide { if let Some(d) = m.parent() { let _ = fs::create_dir_all(d); } let _ = fs::write(&m, "1"); } else { let _ = fs::remove_file(&m); }
    let list = ST.with_borrow(|st| st.list);
    unsafe {
        if !hide { place_desk_list(list); }
        ShowWindow(list, if hide { SW_HIDE } else { SW_SHOW });
        desk::check_live(GetParent(list), list);
        if !hide { desk_alpha::request_render(list); }
    }
}

/// Right click on empty space: the folder's own menu.
#[allow(unsafe_op_in_unsafe_fn)]
pub(super) unsafe fn bg_menu(h: HWND, at: Option<POINT>) {
    if this_pc(&cur_dir()) {
        let menu = CreatePopupMenu();
        menu::item(menu, 1, "\u{E72C}", t!("Обновить", "Refresh", ja: "最新の情報に更新", pt: "Atualizar", zh: "刷新", es: "Actualizar", de: "Aktualisieren", fr: "Actualiser", tr: "Yenile", tw: "重新整理"), false);
        if menu::track(h, menu) == 1 { ui::nav_refresh(); reload(h); }
        return;
    }
    // Ctrl + right click on empty space: the Shell's classic folder menu (New, Paste, Sort by, Open in Terminal, ...)
    // straight away, like Ctrl on a file row. The desktop keeps its own menu (WinRust's icon arrangement switches).
    if crate::menus::full_menu() && !desk() && !in_zip() && !ui::searching() && cur_dir().is_dir() {
        let at = at.or_else(|| { let mut pt = POINT::default(); GetCursorPos(&mut pt); Some(pt) });
        let dir = cur_dir();
        let mut extra: Vec<(u32, &str)> = Vec::new();
        if sh::can_paste() {
            extra.push((crate::MENU_BG_PASTE, t!("Вставить", "Paste", ja: "貼り付け", pt: "Colar", zh: "粘贴", es: "Pegar", de: "Einfügen", fr: "Coller", tr: "Yapıştır", tw: "貼上")));
        }
        extra.push((crate::MENU_BG_REFRESH, t!("Обновить", "Refresh", ja: "最新の情報に更新", pt: "Atualizar", zh: "刷新", es: "Actualizar", de: "Aktualisieren", fr: "Actualiser", tr: "Yenile", tw: "重新整理")));
        match sh::show_background(h, &dir, &extra, at, true) {
            Ok(sh::MenuChoice::Paste) | Ok(sh::MenuChoice::Custom(crate::MENU_BG_PASTE)) => paste(h, &dir),
            _ => {}
        }
        reload(h);
        return;
    }
    let m = CreatePopupMenu();
    let mut layouts_menu = layouts::Menu::default();
    // One row per family: two kinds of "new", five ways to open a terminal here, six switches of how the desktop looks.
    // A column of nineteen equal rows is read from the top every time; each family is a submenu now.
    let disk = env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join(r"winrust-disk\wiztree.exe")).filter(|p| p.is_file());
    let paste_lbl = t!("Вставить", "Paste", ja: "貼り付け", pt: "Colar", zh: "粘贴", es: "Pegar", de: "Einfügen", fr: "Coller", tr: "Yapıştır", tw: "貼上");
    let new = CreatePopupMenu();
    let choices = newfile::populate(new);
    menu::submenu(m, "\u{E710}", new_label(), new);
    if sh::can_paste() { menu::item(m, 3, "\u{E77F}", paste_lbl, false); } else { menu::item_off(m, 3, "\u{E77F}", paste_lbl); }
    // Explorer's "Paste shortcut": a .lnk to each copied file or folder, right under Paste
    if sh::can_paste_link() && !in_zip() { menu::item(m, 48, "\u{E71B}", paste_shortcut_label(), false); } else { menu::item_off(m, 48, "\u{E71B}", paste_shortcut_label()); }
    if console_dir(&cur_dir()) {
        let term = CreatePopupMenu();
        menu::item(term, 17, "\u{E756}", t!("Открыть командную строку здесь", "Open cmd here", ja: "ここでコマンド プロンプトを開く", pt: "Abrir cmd aqui", zh: "在此处打开命令提示符", es: "Abrir cmd aquí", de: "Eingabeaufforderung hier öffnen", fr: "Ouvrir l’invite de commandes ici", tr: "cmd'yi burada aç", tw: "在此處開啟命令提示字元"), false);
        menu::item(term, 33, "\u{E7EF}", cmd_admin_label(), false);
        menu::item(term, 34, "\u{E7EF}", ps_admin_label(), false);
        if wt().is_some() { menu::item(term, 18, "\u{E756}", term_label(), false); }
        if code().is_some() { menu::item(term, 19, "\u{E943}", code_label(), false); }
        menu::submenu(m, "\u{E756}", t!("Терминал", "Terminal", ja: "ターミナル", pt: "Terminal", zh: "在终端中打开", es: "Terminal", de: "Terminal", fr: "Terminal", tr: "Terminal", tw: "在終端機中開啟"), term);
    }
    menu::sep(m);
    if !desk() {
        let sort = CreatePopupMenu();
        let (col, asc) = (SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed));
        // columns of sort_rows: 0 name, 1 modified, 2 type, 3 size
        let cols = [
            (0usize, "\u{E8D2}", t!("По имени", "Name", ja: "名前", pt: "Nome", zh: "名称", es: "Nombre", fr: "Nom", tr: "Ad", tw: "名稱")),
            (1, "\u{E787}", t!("По дате изменения", "Date modified", ja: "更新日時", pt: "Data de modificação", zh: "修改日期", es: "Fecha de modificación", de: "Änderungsdatum", fr: "Date de modification", tr: "Değiştirilme tarihi", tw: "修改日期")),
            (2, "\u{E7C3}", t!("По типу", "Type", ja: "種類", pt: "Tipo", zh: "类型", es: "Tipo", de: "Typ", tr: "Tür", tw: "類型")),
            (3, "\u{E9D9}", t!("По размеру", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小", es: "Tamaño", de: "Größe", fr: "Taille", tr: "Boyut", tw: "大小")),
        ];
        for (c, glyph, lbl) in cols { menu::item(sort, 20 + c, glyph, lbl, col == c); }
        menu::sep(sort);
        menu::item(sort, 30, "\u{E74A}", t!("По возрастанию", "Ascending", ja: "昇順", pt: "Crescente", zh: "升序", es: "Ascendente", de: "Aufsteigend", fr: "Croissant", tr: "Artan", tw: "遞增"), asc);
        menu::item(sort, 31, "\u{E74B}", t!("По убыванию", "Descending", ja: "降順", pt: "Decrescente", zh: "降序", es: "Descendente", de: "Absteigend", fr: "Décroissant", tr: "Azalan", tw: "遞減"), !asc);
        menu::sep(sort);
        menu::item(sort, 14, "\u{E8B7}", t!("Папки сверху", "Folders first", ja: "フォルダーを先頭に表示", pt: "Pastas primeiro", zh: "文件夹优先", es: "Carpetas primero", de: "Ordner zuerst", fr: "Dossiers en premier", tr: "Önce klasörler", tw: "資料夾優先"), !mixed_marker().exists());
        if !this_pc(&cur_dir()) {
            let views = CreatePopupMenu();
            viewmode::append(views);
            menu::submenu(m, "\u{E890}", viewmode::title(), views);
        }
        menu::submenu(m, "\u{E8CB}", t!("Сортировка", "Sort by", ja: "並べ替え", pt: "Classificar por", zh: "排序方式", es: "Ordenar por", de: "Sortieren nach", fr: "Trier par", tr: "Sırala", tw: "排序方式"), sort);
        menu::item(m, 15, "\u{E91B}", t!("Предпросмотр при наведении", "Preview on hover", ja: "ポイントしてプレビュー", pt: "Pré-visualizar ao passar o mouse", zh: "悬停预览", es: "Vista previa al pasar el ratón", de: "Vorschau beim Zeigen", fr: "Aperçu au survol", tr: "Üzerine gelince önizle", tw: "游標懸停預覽"), !preview::off_marker().exists());
        // the same switch as Ctrl+H, here because nobody finds the shortcut (#264)
        menu::item(m, 16, "\u{E7B3}", t!("Скрытые элементы", "Hidden items", ja: "隠しファイル", pt: "Itens ocultos", zh: "隐藏的项目", es: "Elementos ocultos", de: "Ausgeblendete Elemente", fr: "Éléments masqués", tr: "Gizli öğeler", tw: "隱藏的項目"), SHOW_HIDDEN.load(Relaxed));
        menu::item(m, 13, "\u{E81C}", t!("Группировать по дате", "Group by date", ja: "日付でグループ化", pt: "Agrupar por data", zh: "按日期分组", es: "Agrupar por fecha", de: "Nach Datum gruppieren", fr: "Grouper par date", tr: "Tarihe göre grupla", tw: "依日期分組"), group_on(&cur_dir()));
        menu::item(m, 32, "\u{E737}", t!("Все папки в одном окне", "All folders in one window", ja: "すべてのフォルダーを 1 つのウィンドウで", pt: "Todas as pastas em uma janela", zh: "所有文件夹使用同一窗口", es: "Todas las carpetas en una ventana", de: "Alle Ordner in einem Fenster", fr: "Tous les dossiers dans une seule fenêtre", tr: "Tüm klasörler tek pencerede", tw: "所有資料夾使用同一視窗"), single_marker().exists());
        menu::item(m, 47, "\u{E9D9}", t!("Автовычисление размеров папок", "Auto-calculate folder sizes", ja: "フォルダーサイズを自動計算", pt: "Calcular tamanho das pastas automaticamente", zh: "自动计算文件夹大小", es: "Calcular tamaño de carpetas automáticamente", de: "Ordnergrößen automatisch berechnen", fr: "Calculer automatiquement la taille des dossiers", tr: "Klasör boyutlarını otomatik hesapla", tw: "自動計算資料夾大小", ko: "폴더 크기 자동 계산", cs: "Automaticky počítat velikost složek"), auto_sizes_marker().exists());
        menu::sep(m);
        if can_calc_folder_sizes(&cur_dir()) && ST.with_borrow(|st| st.rows.iter().chain(st.hidden.iter().flatten()).any(|r| r.dir && !r.hdr)) {
            menu::item(m, 46, "\u{E9D9}", calc_all_sizes_label(), false);
        }
        menu::item(m, 4, "\u{E72C}", t!("Обновить", "Refresh", ja: "最新の情報に更新", pt: "Atualizar", zh: "刷新", es: "Actualizar", de: "Aktualisieren", fr: "Actualiser", tr: "Yenile", tw: "重新整理"), false);
        if disk.is_some() { menu::item(m, 6, "\u{EDA2}", t!("Занятое место (WinRust Disk)", "Disk usage (WinRust Disk)", ja: "ディスク使用量 (WinRust Disk)", pt: "Uso do disco (WinRust Disk)", zh: "磁盘占用（WinRust Disk）", es: "Uso del disco (WinRust Disk)", de: "Speicherbelegung (WinRust Disk)", fr: "Utilisation du disque (WinRust Disk)", tr: "Disk kullanımı (WinRust Disk)", tw: "磁碟使用量（WinRust Disk）"), false); }
        menu::item(m, 5, "\u{E946}", t!("Свойства", "Properties", ja: "プロパティ", pt: "Propriedades", zh: "属性", es: "Propiedades", de: "Eigenschaften", fr: "Propriétés", tr: "Özellikler", tw: "內容"), false);
    } else {
        let sort = CreatePopupMenu();
        menu::item(sort, 8, "\u{E8D2}", t!("Упорядочить значки по имени", "Sort icons by name", ja: "名前順にアイコンを並べ替え", pt: "Classificar ícones por nome", zh: "按名称排列图标", es: "Ordenar íconos por nombre", de: "Symbole nach Name sortieren", fr: "Trier les icônes par nom", tr: "Simgeleri ada göre sırala", tw: "依名稱排列圖示"), false);
        menu::item(sort, 9, "\u{E787}", t!("Упорядочить значки по дате", "Sort icons by date", ja: "日付順にアイコンを並べ替え", pt: "Classificar ícones por data", zh: "按日期排列图标", es: "Ordenar íconos por fecha", de: "Symbole nach Datum sortieren", fr: "Trier les icônes par date", tr: "Simgeleri tarihe göre sırala", tw: "依日期排列圖示"), false);
        menu::item(sort, 10, "\u{E9D9}", t!("Упорядочить значки по размеру", "Sort icons by size", ja: "サイズ順にアイコンを並べ替え", pt: "Classificar ícones por tamanho", zh: "按大小排列图标", es: "Ordenar íconos por tamaño", de: "Symbole nach Größe sortieren", fr: "Trier les icônes par taille", tr: "Simgeleri boyuta göre sırala", tw: "依大小排列圖示"), false);
        menu::submenu(m, "\u{E8CB}", t!("Сортировка", "Sort by", ja: "並べ替え", pt: "Classificar por", zh: "排序方式", es: "Ordenar por", de: "Sortieren nach", fr: "Trier par", tr: "Sırala", tw: "排序方式"), sort);
        let view = CreatePopupMenu();
        let sizes = CreatePopupMenu();
        // Explorer's three names, plus the step between that only we have
        for (id, size, name) in [(43usize, 125, Some(viewmode::large_label())), (42, 100, Some(viewmode::medium_label())), (41, 85, None), (40, 75, Some(viewmode::small_label()))] {
            menu::item(sizes, id, "\u{E8A9}", &name.map_or_else(|| format!("{size}%"), |n| format!("{n} ({size}%)")), desktop_scale() == size);
        }
        menu::submenu(view, "\u{E8A9}", t!("Размер значков рабочего стола", "Desktop icon size", ja: "デスクトップ アイコンのサイズ", pt: "Tamanho dos ícones da área de trabalho", zh: "桌面图标大小", es: "Tamaño de los iconos del escritorio", de: "Größe der Desktopsymbole", fr: "Taille des icônes du bureau", tr: "Masaüstü simge boyutu", tw: "桌面圖示大小"), sizes);
        menu::item(view, 11, "\u{E80A}", t!("Выровнять значки", "Arrange icons", ja: "アイコンの整列", pt: "Alinhar ícones", zh: "排列图标", es: "Organizar íconos", de: "Symbole anordnen", fr: "Organiser les icônes", tr: "Simgeleri düzenle", tw: "排列圖示"), false);
        let lbl = if icons_hidden() { t!("Показать значки рабочего стола", "Show desktop icons", ja: "デスクトップ アイコンを表示", pt: "Mostrar ícones da área de trabalho", zh: "显示桌面图标", es: "Mostrar íconos del escritorio", de: "Desktopsymbole anzeigen", fr: "Afficher les icônes du bureau", tr: "Masaüstü simgelerini göster", tw: "顯示桌面圖示") } else { t!("Скрыть значки рабочего стола", "Hide desktop icons", ja: "デスクトップ アイコンを非表示", pt: "Ocultar ícones da área de trabalho", zh: "隐藏桌面图标", es: "Ocultar íconos del escritorio", de: "Desktopsymbole ausblenden", fr: "Masquer les icônes du bureau", tr: "Masaüstü simgelerini gizle", tw: "隱藏桌面圖示") };
        menu::item(view, 7, "\u{E7B3}", lbl, false);
        menu::item(view, 45, "\u{E74D}", t!("Показать корзину", "Show Recycle Bin", ja: "ごみ箱を表示", pt: "Mostrar Lixeira", zh: "显示回收站", es: "Mostrar Papelera de reciclaje", de: "Papierkorb anzeigen", fr: "Afficher la Corbeille", tr: "Geri Dönüşüm Kutusu'nu göster", tw: "顯示資源回收筒", ko: "휴지통 표시"), !bin_hidden());
        menu::item(view, 44, "\u{E790}", t!("Стиль WinRust для меню значков", "Use WinRust theme for icon menus",
            ja: "アイコンのメニューに WinRust テーマを使う", pt: "Usar o tema WinRust nos menus dos ícones",
            zh: "图标右键菜单使用 WinRust 主题", tw: "圖示選單使用 WinRust 佈景主題"), desktop_menu_theme().exists());
        menu::submenu(m, "\u{E890}", t!("Просмотр", "View", ja: "表示", pt: "Exibir", zh: "查看", es: "Ver", de: "Ansicht", fr: "Affichage", tr: "Görünüm", tw: "檢視"), view);
        layouts_menu.append(m, layouts::Store::local());
        menu::sep(m);
        menu::item(m, 4, "\u{E72C}", t!("Обновить", "Refresh", ja: "最新の情報に更新", pt: "Atualizar", zh: "刷新", es: "Actualizar", de: "Aktualisieren", fr: "Actualiser", tr: "Yenile", tw: "重新整理"), false);
        if disk.is_some() { menu::item(m, 6, "\u{EDA2}", t!("Занятое место (WinRust Disk)", "Disk usage (WinRust Disk)", ja: "ディスク使用量 (WinRust Disk)", pt: "Uso do disco (WinRust Disk)", zh: "磁盘占用（WinRust Disk）", es: "Uso del disco (WinRust Disk)", de: "Speicherbelegung (WinRust Disk)", fr: "Utilisation du disque (WinRust Disk)", tr: "Disk kullanımı (WinRust Disk)", tw: "磁碟使用量（WinRust Disk）"), false); }
        menu::item(m, 5, "\u{E946}", t!("Свойства", "Properties", ja: "プロパティ", pt: "Propriedades", zh: "属性", es: "Propiedades", de: "Eigenschaften", fr: "Propriétés", tr: "Özellikler", tw: "內容"), false);
        menu::sep(m);
        menu::item(m, 35, "\u{E7F4}", t!("Параметры экрана", "Display settings", ja: "ディスプレイ設定", pt: "Configurações de exibição", zh: "显示设置", es: "Configuración de pantalla", de: "Anzeigeeinstellungen", fr: "Paramètres d’affichage", tr: "Ekran ayarları", tw: "顯示設定"), false);
        menu::item(m, 36, "\u{E771}", t!("Персонализация", "Personalize", ja: "個人用設定", pt: "Personalizar", zh: "个性化", es: "Personalizar", de: "Anpassen", fr: "Personnaliser", tr: "Kişiselleştir", tw: "個人化"), false);
    }
    let id = menu::track_at(h, m, at);
    if choices.run(h, id) { return; }
    let dir = cur_dir();
    match id {
        90 | 91 | 1000.. if desk() => return layouts_menu.run(h, id),
        7 => return set_icons_hidden(!icons_hidden()), // the list is still filled: no reload (#267)
        46 => { calc_dir_folder_sizes(h, false, None); return; }
        47 => {
            flip_marker(&auto_sizes_marker());
            if auto_sizes_marker().exists() {
                maybe_auto_calc_folder_sizes(h, &dir);
            } else {
                cancel_dir_sizes();
            }
            return;
        }
        45 => flip_marker(&bin_hidden_marker()), // the reload below adds or removes the Recycle Bin row (#1073)
        50..=54 => return viewmode::pick(h, id as usize),
        44 => return flip_marker(&desktop_menu_theme()),
        16 => { SHOW_HIDDEN.fetch_xor(true, Relaxed); } // the reload below lists them
        17 => open_cmd(&dir),
        33 | 34 => return open_admin(h, &dir, id == 34),
        35 => return winrust_common::settings::open("ms-settings:display"),
        36 => return winrust_common::settings::open("ms-settings:personalization"),
        20..=23 => SORT_COL.store(id as usize - 20, Relaxed), // the reload below sorts again
        30 | 31 => SORT_ASC.store(id == 30, Relaxed),
        13 => set_group(&dir, !group_on(&dir)),
        14 => flip_marker(&mixed_marker()),
        15 => flip_marker(&preview::off_marker()),
        18 => open_term(h, &dir),
        19 => open_code(h, std::slice::from_ref(&dir)),
        32 => flip_marker(&single_marker()),
        40..=43 => set_desktop_scale(DESKTOP_SIZES[id as usize - 40]), // keep saved icon positions, mapped to the new grid
        8..=11 => { // the saved cells are dropped: reload lays every icon out again, down the columns in sort order
            if !layouts::before_arrange(h) { return; }
            if id != 11 { SORT_COL.store([0, 1, 3][id as usize - 8], Relaxed); SORT_ASC.store(true, Relaxed); }
        }
        6 => { // wiztree takes the drive letter and asks for admin rights itself
            let drive: String = dir.to_string_lossy().chars().take(2).collect();
            if let Some(exe) = disk { let _ = std::process::Command::new(exe).arg(drive).spawn(); }
        }
        3 => paste(h, &dir),
        48 => {
            let made = paste_shortcuts(h, &dir);
            reload(h);
            if !desk() && !made.is_empty() { select_paths(&made); }
            return;
        }
        5 => properties(&dir),
        _ => {}
    }
    if id != 0 { reload(h); }
    if id == 23 && !desk() { calc_dir_folder_sizes(h, true, None); }
}

pub(super) struct DesktopGuard(HANDLE);

impl Drop for DesktopGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Atomic single-instance guard for `rust-explorer --desktop`: `FindWindowW` alone races while
/// an earlier instance is still initializing or waiting in `wait_for_explorer`, leaving two
/// `rs-desktop` windows fighting over `HWND_BOTTOM` on every click and drag.
pub(super) fn claim_desktop_instance() -> Option<DesktopGuard> {
    claim_named_desktop_mutex(r"Local\WinRust-RustExplorer-Desktop").filter(|_| unsafe {
        FindWindowW(w("Progman").as_ptr(), w("rs-desktop").as_ptr()).is_null()
    })
}

fn claim_named_desktop_mutex(name: &str) -> Option<DesktopGuard> {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    unsafe {
        let h = CreateMutexW(ptr::null(), 0, w(name).as_ptr());
        let err = GetLastError();
        if h.is_null() {
            // ERROR_ACCESS_DENIED means an elevated desktop instance already owns the mutex.
            return None;
        }
        if err == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return None;
        }
        Some(DesktopGuard(h))
    }
}

#[cfg(test)]
mod tests {
    use super::{bin_query_needed, claim_named_desktop_mutex};
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn bin_query_needed_only_when_unknown_or_stamp_changes() {
        let t1 = UNIX_EPOCH + Duration::from_secs(10);
        let t2 = UNIX_EPOCH + Duration::from_secs(20);
        let s1 = vec![("C:\\".to_string(), Some(t1))];
        let s2 = vec![("C:\\".to_string(), Some(t2))];
        let s_drive = vec![("C:\\".to_string(), Some(t1)), ("D:\\".to_string(), None)];
        let s_none = vec![("C:\\".to_string(), None)];
        assert!(bin_query_needed(None, &s1, false));
        assert!(bin_query_needed(Some(&s1), &s1, false));
        assert!(!bin_query_needed(Some(&s1), &s1, true));
        assert!(bin_query_needed(Some(&s1), &s2, true));
        assert!(bin_query_needed(Some(&s1), &s_drive, true));
        assert!(bin_query_needed(Some(&s_none), &s1, true));
    }

    #[test]
    fn desktop_mutex_allows_only_one_owner_until_dropped() {
        let name = format!(r"Local\WinRust-RustExplorer-Desktop-Test-{}", std::process::id());
        let first = claim_named_desktop_mutex(&name);
        assert!(first.is_some(), "first desktop claim should succeed");
        assert!(claim_named_desktop_mutex(&name).is_none(), "second desktop claim must be rejected while first lives");
        drop(first);
        assert!(claim_named_desktop_mutex(&name).is_some(), "desktop claim should succeed again after release");
    }
}
