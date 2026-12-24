//! rust-explorer --bin: the Recycle Bin window. It reads the bin itself ($Recycle.Bin\<user SID>\$I* on every local drive)
//! and restores / deletes by moving or removing the $R files, so it works without Explorer. It looks like the file
//! manager: a painted header (bin icon, title, summary, search box, pill buttons) over a list whose rows are drawn by hand.
#![allow(unsafe_op_in_unsafe_fn)] // Win32 calls throughout, as in main.rs
use super::{icon_of, menu, name_key, put, size_text, sort_by, ui, w, warn, SORT_ASC, SORT_COL};
use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}, fs, io, path::{Path, PathBuf}, ptr, sync::atomic::{AtomicU8, AtomicUsize, Ordering::Relaxed}};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW, UI::{Controls::*, Input::KeyboardAndMouse::{GetFocus, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT}, Shell::*, WindowsAndMessaging::*}};
use winrust_common::{style::mix, t, tf};

#[derive(Clone)]
pub struct Item { pub info: PathBuf, pub data: PathBuf, pub orig: PathBuf, pub size: u64, pub deleted: u64, pub dir: bool, icon: i32 }

const RESTORE: usize = 101;
const DELETE: usize = 102;
const RESTORE_ALL: usize = 103;
const EMPTY: usize = 104;
const BTNS: [usize; 4] = [RESTORE, DELETE, RESTORE_ALL, EMPTY];
const HEAD_H: i32 = 136;
const EDIT_ID: usize = 200;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_BIN_LOADED: u32 = WM_APP + 50; // loader worker -> UI: wp = generation, lp = Box<Vec<Item>>
const TIMER_LOAD: usize = 1;

// how far the background scan of `list()` is: the header shows it while the window is still responsive
static PHASE: AtomicU8 = AtomicU8::new(0); // 0 idle, 1 looking at the bin folders, 2 reading the $I files
static READ: AtomicUsize = AtomicUsize::new(0); // $I files taken up so far
static TOTAL: AtomicUsize = AtomicUsize::new(0); // $I files to read

thread_local! {
    static ALL: RefCell<Vec<Item>> = const { RefCell::new(Vec::new()) }; // the whole bin, in the current order
    static ITEMS: RefCell<Vec<Item>> = const { RefCell::new(Vec::new()) }; // what the search leaves: the list's rows
    static GEN: Cell<u64> = const { Cell::new(0) }; // reload counter: a scan older than the last reload is dropped
    static LOADING: Cell<bool> = const { Cell::new(false) }; // a scan is under way: show progress, grey the buttons
    static QUERY: RefCell<String> = const { RefCell::new(String::new()) };
    static EDIT: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
    static EDIT_BRUSH: Cell<isize> = const { Cell::new(0) };
    static LIST: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
    static HOT: Cell<usize> = const { Cell::new(0) }; // header button under the pointer, 0: none
    static FONTS: Cell<[isize; 4]> = const { Cell::new([0; 4]) }; // title, body, small, glyphs
    static BIG_ICON: Cell<isize> = const { Cell::new(0) };
}

/// A `$I` file: u64 version (1 up to Windows 8, 2 since Windows 10), u64 size, u64 FILETIME of the deletion, then the
/// original path: version 1 a fixed 260 chars, version 2 a u32 length (chars with the nul) and the chars.
pub fn parse_info(b: &[u8]) -> Option<(u64, u64, String)> {
    let u = |o: usize| b.get(o..o + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()));
    let (ver, size, time) = (u(0)?, u(8)?, u(16)?);
    let (start, n): (usize, usize) = match ver {
        1 => (24, 260),
        2 => (28, u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize),
        _ => return None,
    };
    let raw = b.get(start..start.checked_add(n.checked_mul(2)?)?)?;
    let chars: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    (!chars.is_empty()).then(|| (size, time, String::from_utf16_lossy(&chars)))
}

/// The SID of the user this runs as: each user's bin is a folder named after it (an elevated window must not show others').
pub(super) fn user_sid() -> Option<String> {
    use windows_sys::Win32::{Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER}, System::Threading::{GetCurrentProcess, OpenProcessToken}};
    unsafe {
        let mut tok = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 { return None; }
        let mut buf = [0u64; 64];
        let mut need = 0;
        let ok = GetTokenInformation(tok, TokenUser, buf.as_mut_ptr() as _, size_of_val(&buf) as u32, &mut need) != 0;
        CloseHandle(tok);
        if !ok { return None; }
        let mut s = ptr::null_mut();
        if ConvertSidToStringSidW((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid, &mut s) == 0 { return None; }
        let out = super::wstr(s);
        LocalFree(s as _);
        Some(out)
    }
}

/// Fixed and removable drives: those have a bin (network and optical drives have none).
pub(super) fn drives() -> Vec<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| format!("{}:\\", (b'A' + i) as char)).filter(|d| matches!(unsafe { GetDriveTypeW(w(d).as_ptr()) }, 2 | 3)).collect()
}

/// One item found by a directory listing, before its `$I` file is read.
struct Found { info: PathBuf, data: PathBuf, dir: bool }

fn item_from_info(info: &Path, data: &Path, only: Option<&[PathBuf]>) -> Option<Item> {
    let m = fs::symlink_metadata(data).ok()?; // a $I left without its file
    item_from_found(&Found { info: info.to_path_buf(), data: data.to_path_buf(), dir: m.is_dir() }, only, false)
}

/// Reads a `$I` file with one open and one read into a stack buffer. `fs::read` asks for the size and grows a buffer,
/// which on 27k tiny files is a second call and an allocation each; longer ones (very long original paths) fall back.
fn read_info(p: &Path) -> Option<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, ReadFile, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let h = unsafe { CreateFileW(wide.as_ptr(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, ptr::null(), OPEN_EXISTING, 0, ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE { return None; }
    let mut buf = [0u8; 2048];
    let mut got = 0u32;
    let ok = unsafe { ReadFile(h, buf.as_mut_ptr().cast(), buf.len() as u32, &mut got, ptr::null_mut()) };
    unsafe { CloseHandle(h) };
    if ok == 0 { return None; }
    let n = got as usize;
    if n < buf.len() { return Some(buf[..n].to_vec()); }
    fs::read(p).ok()
}

fn item_from_found(f: &Found, only: Option<&[PathBuf]>, progress: bool) -> Option<Item> {
    if progress { READ.fetch_add(1, Relaxed); }
    let (size, deleted, orig) = parse_info(&read_info(&f.info)?)?;
    if let Some(only) = only {
        if !only.iter().any(|p| crate::pins::same_path(p, Path::new(&orig))) { return None; }
    }
    Some(Item { info: f.info.clone(), data: f.data.clone(), orig: orig.into(), size, deleted, dir: f.dir, icon: -1 })
}

/// Rebuilds a bin item from its `$R...` data path (and the adjacent `$I...` metadata file).
pub fn item_for_data(data: &Path) -> Option<Item> {
    let name = data.file_name()?.to_str()?;
    let rest = name.strip_prefix("$R")?;
    let info = data.with_file_name(format!("$I{rest}"));
    item_from_info(&info, data, None)
}

/// One bin folder from a single listing: every `$I` with the `$R` next to it. Whether the `$R` exists and is a folder
/// comes from that same listing (the entry's cached attributes), so no per-item open is needed.
fn collect_root(root: &str, sid: &str) -> Vec<Found> {
    let dir = PathBuf::from(format!(r"{root}$Recycle.Bin\{sid}"));
    let Ok(rd) = fs::read_dir(&dir) else { return vec![] };
    let (mut infos, mut datas) = (vec![], HashMap::new());
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(rest) = name.strip_prefix("$R") {
            let is_dir = e.metadata().is_ok_and(|m| m.is_dir());
            datas.insert(rest.to_lowercase(), (e.path(), is_dir));
        } else if let Some(rest) = name.strip_prefix("$I") {
            infos.push((rest.to_lowercase(), e.path()));
        }
    }
    infos.into_iter().filter_map(|(k, info)| datas.remove(&k).map(|(data, dir)| Found { info, data, dir })).collect()
}

/// Reads and parses the `$I` files on a thread pool: each one is a file open, and a full bin has tens of thousands.
fn read_items(found: Vec<Found>, only: Option<&[PathBuf]>, progress: bool) -> Vec<Item> {
    if found.is_empty() { return vec![]; }
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 8);
    let chunk = found.len().div_ceil(workers);
    let parts: Vec<Vec<Item>> = std::thread::scope(|s| {
        let hs: Vec<_> = found.chunks(chunk).map(|part| s.spawn(move || part.iter().filter_map(|f| item_from_found(f, only, progress)).collect::<Vec<Item>>())).collect();
        hs.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    parts.into_iter().flatten().collect()
}

/// Everything in the user's bin. The drives are looked at at once and the `$I` files are read in parallel; `PHASE`,
/// `READ` and `TOTAL` let the window paint how far it is.
pub fn list() -> Vec<Item> {
    let Some(sid) = user_sid() else { return vec![] };
    PHASE.store(1, Relaxed);
    READ.store(0, Relaxed);
    TOTAL.store(0, Relaxed);
    let roots = drives();
    let found: Vec<Found> = std::thread::scope(|s| {
        let sid: &str = &sid;
        let hs: Vec<_> = roots.iter().map(|root| s.spawn(move || collect_root(root, sid))).collect();
        hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    TOTAL.store(found.len(), Relaxed);
    PHASE.store(2, Relaxed);
    let v = read_items(found, None, true);
    PHASE.store(0, Relaxed);
    v
}

fn drive_root(p: &Path) -> Option<String> {
    use std::path::{Component, Prefix};
    match p.components().next()? {
        Component::Prefix(pre) => match pre.kind() {
            Prefix::Disk(b) | Prefix::VerbatimDisk(b) => Some(format!("{}:\\", b as char)),
            _ => None,
        },
        _ => None,
    }
}

/// Bin items whose original paths are in `paths`, scanning only the volumes those paths live on.
pub fn list_for(paths: &[PathBuf]) -> Vec<Item> {
    let Some(sid) = user_sid() else { return vec![] };
    let mut roots: Vec<String> = vec![];
    for root in paths.iter().filter_map(|p| drive_root(p)) {
        if !roots.iter().any(|r| crate::pins::same_path(Path::new(r), Path::new(&root))) { roots.push(root); }
    }
    let found: Vec<Found> = roots.iter().flat_map(|root| collect_root(root, &sid)).collect();
    read_items(found, Some(paths), false)
}

/// Where a restored item goes: its old place, or "name (2).ext", "name (3).ext"... when something is there now.
pub fn free_name(p: &Path, taken: impl Fn(&Path) -> bool) -> PathBuf {
    if !taken(p) { return p.to_path_buf(); }
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|n| p.with_file_name(format!("{stem} ({n}){ext}"))).find(|c| !taken(c)).unwrap()
}

/// Move without MOVEFILE_REPLACE_EXISTING: a name that appears between free_name and the move must not be overwritten.
fn move_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let ok = unsafe { MoveFileExW(wide(from).as_ptr(), wide(to).as_ptr(), 0) };
    if ok != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Puts an item back where it was deleted from (the $R file is on the same drive: a rename).
pub fn restore(it: &Item) -> io::Result<PathBuf> {
    let mut to = free_name(&it.orig, |p| fs::symlink_metadata(p).is_ok());
    for _ in 0..100 {
        if let Some(d) = to.parent() { fs::create_dir_all(d)?; }
        match move_no_replace(&it.data, &to) {
            Ok(()) => {
                let _ = fs::remove_file(&it.info);
                return Ok(to);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                to = free_name(&it.orig, |p| fs::symlink_metadata(p).is_ok());
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free restore name"))
}

/// A `$R...` file dragged out of the bin: its `$I` neighbour and the name it had.
pub fn bin_item(data: &Path) -> Option<(PathBuf, std::ffi::OsString)> {
    let rest = data.file_name()?.to_str()?.strip_prefix("$R")?;
    let info = data.with_file_name(format!("$I{rest}"));
    let (.., orig) = parse_info(&fs::read(&info).ok()?)?;
    Some((info, Path::new(&orig).file_name()?.to_os_string()))
}

/// Restores a dropped item into `dir` under its old name (#282).
// shortcut: a rename, so the same drive only; copy then delete if people need other drives
pub fn restore_into(data: &Path, dir: &Path) -> io::Result<()> {
    let Some((info, name)) = bin_item(data) else { return Err(io::ErrorKind::InvalidInput.into()) };
    let orig = dir.join(name);
    let mut to = free_name(&orig, |p| fs::symlink_metadata(p).is_ok());
    for _ in 0..100 {
        match move_no_replace(data, &to) {
            Ok(()) => {
                let _ = fs::remove_file(info);
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                to = free_name(&orig, |p| fs::symlink_metadata(p).is_ok());
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free restore name"))
}

/// Deletes an item for good.
pub fn purge(it: &Item) -> io::Result<()> {
    remove_all(&it.data)?;
    let _ = fs::remove_file(&it.info);
    Ok(())
}

/// Removes a file or a folder tree, read-only files too. Links and junctions are removed, never followed.
fn remove_all(p: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(p)?;
    if m.permissions().readonly() {
        let mut pm = m.permissions();
        #[allow(clippy::permissions_set_readonly_false)] // Windows only: no Unix mode bits to widen
        pm.set_readonly(false);
        let _ = fs::set_permissions(p, pm);
    }
    if m.is_dir() && !m.file_type().is_symlink() {
        for e in fs::read_dir(p)? { remove_all(&e?.path())?; }
        fs::remove_dir(p)
    } else if std::os::windows::fs::FileTypeExt::is_symlink_dir(&m.file_type()) {
        fs::remove_dir(p) // a junction or folder link: only the link goes (is_dir() is false for it)
    } else {
        fs::remove_file(p)
    }
}

/// Orders the items by the sorted column: 0 name, 1 original folder, 2 date deleted, 3 size.
fn sort(v: &mut [Item], col: usize, asc: bool) {
    let name = |i: &Item| i.orig.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = |i: &Item| i.orig.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    match col {
        1 => sort_by(v, asc, |i| name_key(&dir(i))),
        2 => sort_by(v, asc, |i| i.deleted),
        3 => sort_by(v, asc, |i| i.size),
        _ => sort_by(v, asc, |i| name_key(&name(i))),
    }
}

/// The search: every word of `q` somewhere in the item's original path, case ignored.
fn matches(it: &Item, q: &str) -> bool {
    let p = it.orig.to_string_lossy().to_lowercase();
    q.split_whitespace().all(|w| p.contains(&w.to_lowercase()))
}

// ---------- the window ----------

fn rc(l: i32, t: i32, r: i32, b: i32) -> RECT { RECT { left: l, top: t, right: r, bottom: b } }
fn inside(r: &RECT, x: i32, y: i32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }
fn title() -> &'static str { t!("Корзина", "Recycle Bin", ja: "ごみ箱", pt: "Lixeira", zh: "回收站", es: "Papelera de reciclaje", de: "Papierkorb", fr: "Corbeille", tr: "Geri Dönüşüm Kutusu", tw: "資源回收筒", ko: "휴지통") }

fn fonts() -> [HFONT; 4] {
    if FONTS.get()[0] == 0 {
        FONTS.set([ui::font(22, 600, ui::ui_face()), ui::font(14, 500, ui::ui_face()), ui::font(13, 400, ui::ui_face()), ui::font(14, 400, winrust_common::style::icon_face())]);
    }
    FONTS.get().map(|f| f as HFONT)
}

fn label(id: usize) -> &'static str {
    match id {
        RESTORE => t!("Восстановить", "Restore", ja: "元に戻す", pt: "Restaurar", zh: "还原", es: "Restaurar", de: "Wiederherstellen", fr: "Restaurer", tr: "Geri yükle", tw: "還原"),
        DELETE => t!("Удалить", "Delete", ja: "削除", pt: "Excluir", zh: "删除", es: "Eliminar", de: "Löschen", fr: "Supprimer", tr: "Sil", tw: "刪除"),
        // with a search it acts on what is shown, and says so
        RESTORE_ALL if !QUERY.with_borrow(|q| q.trim().is_empty()) => t!("Восстановить найденные", "Restore found", ja: "見つかった項目を元に戻す", pt: "Restaurar encontrados", zh: "还原找到的项目", es: "Restaurar los encontrados", de: "Gefundene wiederherstellen", fr: "Restaurer les éléments trouvés", tr: "Bulunanları geri yükle", tw: "還原找到的項目"),
        RESTORE_ALL => t!("Восстановить все", "Restore all", ja: "すべて元に戻す", pt: "Restaurar tudo", zh: "全部还原", es: "Restaurar todo", de: "Alle wiederherstellen", fr: "Tout restaurer", tr: "Hepsini geri yükle", tw: "全部還原"),
        _ => t!("Очистить корзину", "Empty Recycle Bin", ja: "ごみ箱を空にする", pt: "Esvaziar Lixeira", zh: "清空回收站", es: "Vaciar la Papelera de reciclaje", de: "Papierkorb leeren", fr: "Vider la Corbeille", tr: "Geri Dönüşüm Kutusu'nu boşalt", tw: "清理資源回收筒"),
    }
}

fn glyph(id: usize) -> &'static str {
    match id { RESTORE => "\u{E7A7}", DELETE => "\u{E74D}", RESTORE_ALL => "\u{E777}", _ => "\u{E894}" }
}

fn count() -> usize { ITEMS.with_borrow(|v| v.len()) }

fn enabled(id: usize) -> bool {
    if LOADING.get() { return false; }
    match id { RESTORE | DELETE => !selected().is_empty(), _ => count() > 0 }
}

/// The header buttons, in a row under the title, as wide as their labels.
unsafe fn buttons(h: HWND) -> Vec<(usize, RECT)> {
    let dc = GetDC(h);
    let of = SelectObject(dc, fonts()[1] as _);
    let (y0, y1) = (ui::sc(84), ui::sc(120));
    let mut x = ui::sc(20);
    let v: Vec<(usize, RECT)> = BTNS.iter().map(|&id| {
        let s: Vec<u16> = label(id).encode_utf16().collect();
        let mut sz: SIZE = std::mem::zeroed();
        GetTextExtentPoint32W(dc, s.as_ptr(), s.len() as i32, &mut sz);
        let width = ui::sc(14) + ui::sc(16) + ui::sc(8) + sz.cx + ui::sc(16);
        let r = rc(x, y0, x + width, y1);
        x += width + ui::sc(8);
        (id, r)
    }).collect();
    SelectObject(dc, of);
    ReleaseDC(h, dc);
    v
}

/// The search pill, top right.
unsafe fn search_rect(h: HWND) -> RECT {
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let right = cr.right - ui::sc(20);
    rc((right - ui::sc(360)).max(ui::sc(300)), ui::sc(28), right, ui::sc(64))
}

/// "Scanning the Recycle Bin…" while the folders are listed, then "Loading 12,400 / 27,259 (45%)".
fn progress_text() -> String {
    let (done, total) = (READ.load(Relaxed), TOTAL.load(Relaxed));
    if PHASE.load(Relaxed) == 2 && total > 0 {
        let (n, pct) = (done.min(total), done.min(total) * 100 / total);
        tf!("Загрузка {} из {} ({}%)", "Loading {} of {} ({}%)", ja: "読み込み中 {} / {} ({}%)", pt: "Carregando {} de {} ({}%)", zh: "正在加载 {} / {}（{}%）", es: "Cargando {} de {} ({}%)", de: "Lade {} von {} ({}%)", fr: "Chargement de {} sur {} ({}%)", tr: "{} / {} yükleniyor (%{})", tw: "正在載入 {} / {}（{}%）", cs: "Načítání {} z {} ({}%)", ko: "{} / {} 불러오는 중 ({}%)", n, total, pct)
    } else {
        t!("Сканирование корзины…", "Scanning the Recycle Bin…", ja: "ごみ箱をスキャンしています…", pt: "Verificando a Lixeira…", zh: "正在扫描回收站…", es: "Analizando la Papelera de reciclaje…", de: "Papierkorb wird durchsucht…", fr: "Analyse de la Corbeille…", tr: "Geri Dönüşüm Kutusu taranıyor…", tw: "正在掃描資源回收筒…", cs: "Prohledávání koše…", ko: "휴지통을 살펴보는 중…").to_string()
    }
}

/// "5 275 items · 12.4 GB", or that the bin is empty.
fn summary() -> String {
    if LOADING.get() { return progress_text(); }
    ALL.with_borrow(|v| {
        if v.is_empty() { return t!("Пусто", "Empty", ja: "空です", pt: "Vazia", zh: "空", es: "Vaciar", de: "Leer", fr: "Vider", tr: "Boşalt", tw: "空").to_string(); }
        let shown = ITEMS.with_borrow(|s| s.len());
        if shown != v.len() { return tf!("Найдено: {} из {}", "{} of {} items", ja: "{} / {} 個の項目", pt: "{} de {} itens", zh: "{} / {} 个项目", es: "{} de {} elementos", de: "{} von {} Elementen", fr: "{} sur {} éléments", tr: "{} / {} öğe", tw: "{} / {} 個項目", shown, v.len()); }
        let total: u64 = v.iter().map(|i| i.size).sum();
        tf!("Объектов: {} · {}", "{} items · {}", ja: "{} 個の項目 · {}", pt: "{} itens · {}", zh: "{} 个项目 · {}", es: "{} elementos · {}", de: "{} Elemente · {}", fr: "{} éléments · {}", tr: "{} öğe · {}", tw: "{} 個項目 · {}", v.len(), size_text(total))
    })
}

unsafe fn paint(h: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(h, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let (dc, bmp) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, cr.right, cr.bottom));
    let old = SelectObject(dc, bmp as _);
    let pal = ui::pal();
    let b = CreateSolidBrush(pal.bg);
    FillRect(dc, &cr, b);
    DeleteObject(b as _);
    winrust_common::style::backdrop(dc, cr, ui::sc(100) as f32 / 100.0);
    SetBkMode(dc, TRANSPARENT as i32);
    let [f_title, f_body, f_small, f_glyph] = fonts();
    // the bin's own icon, full or empty, on a soft tile
    let tile = rc(ui::sc(20), ui::sc(24), ui::sc(20) + ui::sc(44), ui::sc(68));
    ui::fill(dc, tile, mix(pal.bg, pal.text, 0.07), ui::sc(12));
    if BIG_ICON.get() == 0 {
        let mut si: SHSTOCKICONINFO = std::mem::zeroed();
        si.cbSize = size_of::<SHSTOCKICONINFO>() as u32;
        let id = if count() > 0 { SIID_RECYCLERFULL } else { SIID_RECYCLER };
        if SHGetStockIconInfo(id, SHGSI_ICON | SHGSI_LARGEICON, &mut si) >= 0 { BIG_ICON.set(si.hIcon as isize); }
    }
    let isz = ui::sc(32);
    DrawIconEx(dc, tile.left + (ui::sc(44) - isz) / 2, tile.top + (ui::sc(44) - isz) / 2, BIG_ICON.get() as HICON, isz, isz, 0, ptr::null_mut(), DI_NORMAL);
    let tx = tile.right + ui::sc(14);
    let of = SelectObject(dc, f_title as _);
    ui::text(dc, title(), rc(tx, ui::sc(22), cr.right, ui::sc(48)), pal.text, DT_LEFT);
    SelectObject(dc, f_small as _);
    ui::text(dc, &summary(), rc(tx, ui::sc(48), cr.right, ui::sc(70)), pal.dim, DT_LEFT);
    // a thin bar along the header while the bin is being scanned, so a full bin shows how far it is
    if LOADING.get() {
        let bar = rc(ui::sc(20), ui::sc(126), cr.right - ui::sc(20), ui::sc(130));
        ui::fill(dc, bar, mix(pal.bg, pal.text, 0.08), ui::sc(2));
        let total = TOTAL.load(Relaxed);
        if total > 0 {
            let done = READ.load(Relaxed).min(total);
            let w = (bar.right - bar.left) as i64 * done as i64 / total as i64;
            if w > 0 { ui::fill(dc, rc(bar.left, bar.top, bar.left + w as i32, bar.bottom), pal.accent, ui::sc(2)); }
        }
    }
    // the search pill around the edit box: an accent ring while it has the focus
    let sr = search_rect(h);
    if GetFocus() == EDIT.get() { ui::fill(dc, sr, pal.accent, ui::sc(12)); }
    ui::fill(dc, rc(sr.left + 2, sr.top + 2, sr.right - 2, sr.bottom - 2), ui::pill(), ui::sc(10));
    SelectObject(dc, f_glyph as _);
    ui::text(dc, "\u{E721}", rc(sr.left + ui::sc(14), sr.top, sr.left + ui::sc(34), sr.bottom), pal.dim, DT_LEFT);
    // pill buttons: restore in the accent colour, the rest plain; greyed when they have nothing to act on
    for (id, r) in buttons(h) {
        let (en, hot) = (enabled(id), HOT.get() == id);
        let (bg, fg) = match id {
            _ if !en => (mix(pal.bg, pal.text, 0.04), ui::off()),
            RESTORE => (if hot { mix(pal.accent, 0xFF_FFFF, 0.12) } else { pal.accent }, 0xFF_FFFF),
            _ => (mix(pal.bg, pal.text, if hot { 0.13 } else { 0.08 }), pal.text),
        };
        ui::fill(dc, r, bg, ui::sc(10));
        SelectObject(dc, f_glyph as _);
        ui::text(dc, glyph(id), rc(r.left + ui::sc(14), r.top, r.left + ui::sc(30), r.bottom), fg, DT_LEFT);
        SelectObject(dc, f_body as _);
        ui::text(dc, label(id), rc(r.left + ui::sc(38), r.top, r.right - ui::sc(12), r.bottom), fg, DT_LEFT);
    }
    SelectObject(dc, of);
    BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old);
    DeleteObject(bmp as _);
    DeleteDC(dc);
    EndPaint(h, &ps);
}

/// The rows, painted like the file manager's: accent pill for the selection, a soft one under the pointer.
unsafe fn draw(lp: LPARAM) -> LRESULT {
    let cd = &*(lp as *const NMLVCUSTOMDRAW);
    let list = cd.nmcd.hdr.hwndFrom;
    let dc = cd.nmcd.hdc;
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(list, &mut cr);
    let pal = ui::pal();
    let [_, f_body, f_small, _] = fonts();
    match cd.nmcd.dwDrawStage {
        CDDS_PREPAINT => (CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT) as isize,
        CDDS_POSTPAINT => {
            ui::clear_below_rows(list, dc, cr, count() as isize);
            if count() == 0 && LOADING.get() {
                let mid = cr.bottom / 3;
                SetBkMode(dc, TRANSPARENT as i32);
                let of = SelectObject(dc, f_body as _);
                ui::text(dc, &progress_text(), rc(0, mid - ui::sc(10), cr.right, mid + ui::sc(14)), pal.dim, DT_CENTER);
                SelectObject(dc, of);
            } else if count() == 0 {
                let big = ui::font(44, 400, winrust_common::style::icon_face()) as HFONT;
                SetBkMode(dc, TRANSPARENT as i32);
                let mid = cr.bottom / 3;
                let of = SelectObject(dc, big as _);
                ui::text(dc, "\u{E74D}", rc(0, mid - ui::sc(44), cr.right, mid + ui::sc(10)), mix(ui::listbg(), pal.dim, 0.5), DT_CENTER);
                SelectObject(dc, f_body as _);
                let msg = if QUERY.with_borrow(|q| q.trim().is_empty()) { t!("Корзина пуста", "The Recycle Bin is empty", ja: "ごみ箱は空です", pt: "A Lixeira está vazia", zh: "回收站为空", es: "La Papelera de reciclaje está vacía", de: "Der Papierkorb ist leer", fr: "La Corbeille est vide", tr: "Geri Dönüşüm Kutusu boş", tw: "資源回收筒是空的") } else { t!("Ничего не найдено", "Nothing found", ja: "何も見つかりません", pt: "Nada encontrado", zh: "未找到任何内容", es: "No se encontró nada", de: "Nichts gefunden", fr: "Aucun résultat", tr: "Bir şey bulunamadı", tw: "找不到任何項目", ko: "검색 결과가 없습니다") };
                ui::text(dc, msg, rc(0, mid + ui::sc(16), cr.right, mid + ui::sc(42)), pal.dim, DT_CENTER);
                SelectObject(dc, of);
                DeleteObject(big as _);
            }
            CDRF_DODEFAULT as isize
        }
        CDDS_ITEMPREPAINT => {
            let i = cd.nmcd.dwItemSpec;
            let row = ITEMS.with(|c| {
                let v = c.try_borrow().ok()?;
                let it = v.get(i)?;
                let fetch = (it.icon < 0).then(|| (it.orig.clone(), it.dir));
                let name = it.orig.file_name().map_or_else(|| it.orig.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
                Some((name, it.orig.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(), it.deleted, it.size, it.icon, fetch))
            });
            let Some((name, from, deleted, size, mut icon, fetch)) = row else { return CDRF_DODEFAULT as isize };
            if let Some((orig, dir)) = fetch {
                icon = icon_of(&orig, dir);
                ITEMS.with(|c| if let Ok(mut v) = c.try_borrow_mut() {
                    if let Some(it) = v.get_mut(i).filter(|it| it.orig == orig && it.dir == dir && it.icon < 0) {
                        it.icon = icon;
                    }
                });
            }
            let mut r = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
            put(list, LVM_GETITEMRECT, i, &mut r as *mut _ as isize);
            let b = CreateSolidBrush(ui::listbg());
            FillRect(dc, &rc(0, r.top, cr.right, r.bottom), b);
            DeleteObject(b as _);
            let sel = put(list, LVM_GETITEMSTATE, i, LVIS_SELECTED as isize) as u32 & LVIS_SELECTED != 0;
            let hot = ui::row_hot() == i as isize;
            let focus = GetFocus() == list;
            let pill = rc(ui::sc(6), r.top + ui::sc(2), cr.right - ui::sc(6), r.bottom - ui::sc(2));
            let bg = match (sel, focus) {
                (true, true) => mix(ui::listbg(), pal.accent, if hot { 0.26 } else { 0.20 }),
                (true, false) => mix(ui::listbg(), pal.text, 0.10),
                _ if hot => mix(ui::listbg(), pal.text, 0.055),
                _ => ui::listbg(),
            };
            if bg != ui::listbg() { ui::fill(dc, pill, bg, ui::sc(10)); }
            if sel { ui::fill(dc, rc(pill.left, pill.top + ui::sc(8), pill.left + ui::sc(3), pill.bottom - ui::sc(8)), if focus { pal.accent } else { pal.dim }, ui::sc(3)); }
            let cw: Vec<i32> = (0..4).map(|k| put(list, LVM_GETCOLUMNWIDTH, k, 0) as i32).collect();
            let x: Vec<i32> = (0..4).map(|k| r.left + cw[..k].iter().sum::<i32>()).collect();
            let himl = put(list, LVM_GETIMAGELIST, LVSIL_SMALL as usize, 0);
            let (mut iw, mut ih) = (0, 0);
            ImageList_GetIconSize(himl as _, &mut iw, &mut ih);
            if icon >= 0 { ImageList_Draw(himl as _, icon, dc, x[0] + ui::sc(16), (r.top + r.bottom - ih) / 2, ILD_TRANSPARENT); }
            SetBkMode(dc, TRANSPARENT as i32);
            let of = SelectObject(dc, f_body as _);
            ui::text(dc, &name, rc(x[0] + ui::sc(16) + iw + ui::sc(12), r.top, x[1] - ui::sc(8), r.bottom), pal.text, DT_LEFT);
            SelectObject(dc, f_small as _);
            let dim = if sel { mix(pal.dim, pal.text, 0.45) } else { pal.dim };
            ui::text(dc, &from, rc(x[1] + ui::sc(10), r.top, x[2] - ui::sc(8), r.bottom), dim, DT_LEFT | DT_PATH_ELLIPSIS);
            ui::text(dc, &ui::friendly_date(deleted), rc(x[2] + ui::sc(10), r.top, x[3] - ui::sc(8), r.bottom), dim, DT_LEFT);
            ui::text(dc, &size_text(size), rc(x[3], r.top, x[3] + cw[3] - ui::sc(14), r.bottom), dim, DT_RIGHT);
            SelectObject(dc, of);
            CDRF_SKIPDEFAULT as isize
        }
        _ => CDRF_DODEFAULT as isize,
    }
}

pub fn run() {
    unsafe {
        SORT_COL.store(2, Relaxed); // the header's arrow: newest deletion first
        SORT_ASC.store(false, Relaxed);
        let inst = GetModuleHandleW(ptr::null());
        let cls = w("RxBin");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: cls.as_ptr(), hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW), hIcon: LoadIconW(inst, 1 as _), hbrBackground: CreateSolidBrush(ui::pal().bg), ..std::mem::zeroed() });
        let p = winrust_common::place::centered(ui::sc(1040), ui::sc(640));
        let h = CreateWindowExW(0, cls.as_ptr(), w(title()).as_ptr(), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, p.x, p.y, p.w, p.h, ptr::null_mut(), ptr::null_mut(), inst, ptr::null());
        ui::dark_title(h);
        winrust_common::icons::apply(h, 1);
        ShowWindow(h, SW_SHOWNORMAL);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn create(h: HWND) {
    let inst = GetModuleHandleW(ptr::null());
    let style = WS_CHILD | WS_VISIBLE | WS_TABSTOP | LVS_REPORT | LVS_SHOWSELALWAYS | LVS_SHAREIMAGELISTS | LVS_OWNERDATA;
    let list = CreateWindowExW(0, w("SysListView32").as_ptr(), ptr::null(), style, 0, 0, 0, 0, h, ptr::null_mut(), inst, ptr::null());
    put(list, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize);
    let mut fi: SHFILEINFOW = std::mem::zeroed();
    let il = SHGetFileInfoW(w("C:\\").as_ptr(), 0, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_SMALLICON);
    put(list, LVM_SETIMAGELIST, LVSIL_SMALL as usize, il as isize);
    let cols = [
        (t!("Имя", "Name", ja: "名前", pt: "Nome", zh: "名称", es: "Nombre", fr: "Nom", tr: "Ad", tw: "名稱", ko: "이름"), 300),
        (t!("Откуда удалено", "Deleted from", ja: "元の場所", pt: "Excluído de", zh: "原位置", es: "Eliminado de", de: "Gelöscht aus", fr: "Supprimé de", tr: "Silindiği konum", tw: "原位置"), 340),
        (t!("Удалено", "Deleted", ja: "削除日時", pt: "Excluído em", zh: "删除时间", es: "Eliminado", de: "Gelöscht", fr: "Supprimé", tr: "Silinme tarihi", tw: "刪除日期"), 170),
        (t!("Размер", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小", es: "Tamaño", de: "Größe", fr: "Taille", tr: "Boyut", tw: "大小", ko: "크기"), 110),
    ];
    for (i, (text, width)) in cols.into_iter().enumerate() {
        let mut s = w(text);
        let mut c: LVCOLUMNW = std::mem::zeroed();
        c.mask = LVCF_TEXT | LVCF_WIDTH | LVCF_FMT;
        c.fmt = if i == 3 { LVCFMT_RIGHT } else { LVCFMT_LEFT };
        c.pszText = s.as_mut_ptr();
        c.cx = ui::sc(width);
        put(list, LVM_INSERTCOLUMNW, i, &c as *const _ as isize);
    }
    ui::style_list(list);
    LIST.set(list);
    let edit = CreateWindowExW(0, w("EDIT").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32, 0, 0, 0, 0, h, EDIT_ID as _, inst, ptr::null());
    EDIT.set(edit);
    style_edit(edit);
    SetWindowSubclass(edit, Some(edit_sub), 1, 0);
    reload(h);
}

/// Reads the bin again on a worker thread and shows it in the current order. The window is up at once and stays
/// responsive; the header shows the scan's progress. A result that arrives after a newer reload is dropped.
unsafe fn reload(h: HWND) {
    let era = GEN.get().wrapping_add(1);
    GEN.set(era);
    LOADING.set(true);
    READ.store(0, Relaxed);
    TOTAL.store(0, Relaxed);
    PHASE.store(1, Relaxed);
    SetTimer(h, TIMER_LOAD, 100, None);
    invalidate_header(h);
    let hw = h as usize;
    std::thread::spawn(move || {
        let items = list();
        let p = Box::into_raw(Box::new(items));
        if PostMessageW(hw as HWND, WM_BIN_LOADED, era as usize, p as isize) == 0 { drop(Box::from_raw(p)); }
    });
}

unsafe fn invalidate_header(h: HWND) {
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let head = rc(0, 0, cr.right, ui::sc(HEAD_H));
    InvalidateRect(h, &head, 0);
}

/// The bin's own icon is full or empty: throw the cached one away when that may have changed.
unsafe fn drop_big_icon() {
    let old = BIG_ICON.replace(0);
    if old != 0 { DestroyIcon(old as HICON); }
}

/// Shows what the search leaves of the bin, in the current order.
unsafe fn apply(h: HWND) {
    let lst = LIST.get();
    let q = QUERY.with_borrow(|q| q.clone());
    let items: Vec<Item> = ALL.with_borrow(|v| v.iter().filter(|it| matches(it, &q)).cloned().collect());
    let n = items.len();
    ITEMS.set(items);
    let mut none: LVITEMW = std::mem::zeroed();
    none.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
    put(lst, LVM_SETITEMSTATE, usize::MAX, &none as *const _ as isize); // rows moved: nothing stays selected
    put(lst, LVM_SETITEMCOUNT, n, 0);
    InvalidateRect(lst, ptr::null(), 0);
    InvalidateRect(h, ptr::null(), 0);
}

/// The search box: borderless, in the window's font and colours, with a hint while empty.
unsafe fn style_edit(edit: HWND) {
    SendMessageW(edit, WM_SETFONT, ui::font(14, 400, ui::ui_face()) as usize, 1);
    let hint = w(t!("Поиск в корзине", "Search the Recycle Bin", ja: "ごみ箱を検索", pt: "Pesquisar na Lixeira", zh: "搜索回收站", es: "Buscar en la Papelera de reciclaje", de: "Papierkorb durchsuchen", fr: "Rechercher dans la Corbeille", tr: "Geri Dönüşüm Kutusu'nda ara", tw: "搜尋資源回收筒"));
    SendMessageW(edit, 0x1501, 1, hint.as_ptr() as isize); // EM_SETCUEBANNER, shown while focused too
    let old = EDIT_BRUSH.replace(0);
    if old != 0 { DeleteObject(old as _); }
}

/// Esc clears the search, Down / Enter go to the list.
unsafe extern "system" fn edit_sub(h: HWND, m: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if m == WM_KEYDOWN {
        match wp as u32 {
            0x1B => { SetWindowTextW(h, w("").as_ptr()); return 0; }
            0x28 | 0x0D => { SetFocus(LIST.get()); return 0; }
            _ => {}
        }
    }
    if m == WM_CHAR && (wp == 0x1B || wp == 0x0D) { return 0; } // no beep
    DefSubclassProc(h, m, wp, lp)
}

fn selected() -> Vec<usize> {
    let list = LIST.get();
    let (mut v, mut i) = (vec![], -1isize);
    loop {
        i = put(list, LVM_GETNEXTITEM, i as usize, LVNI_SELECTED as isize);
        if i < 0 { return v; }
        v.push(i as usize);
    }
}

fn ask(h: HWND, text: &str) -> bool {
    unsafe { MessageBoxW(h, w(text).as_ptr(), w(title()).as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES }
}

/// Runs `op` on the items at `idx`; the ones that failed are named in one message. The ones that succeeded leave the
/// list right here: rescanning the bin after restoring one item of a full one would read every `$I` file again.
unsafe fn each(h: HWND, idx: &[usize], op: impl Fn(&Item) -> io::Result<()>) {
    let (done, failed): (HashSet<PathBuf>, Vec<String>) = ITEMS.with_borrow(|v| {
        let (mut done, mut failed) = (HashSet::new(), vec![]);
        for &i in idx {
            let Some(it) = v.get(i) else { continue };
            match op(it) {
                Ok(()) => { done.insert(it.info.clone()); }
                Err(e) => failed.push(format!("{}: {e}", it.orig.display())),
            }
        }
        (done, failed)
    });
    if !done.is_empty() {
        ALL.with_borrow_mut(|v| v.retain(|it| !done.contains(&it.info)));
        drop_big_icon(); // full / empty may have changed
        apply(h);
    }
    if !failed.is_empty() { warn(h, &failed.join("\n")); }
}

unsafe fn command(h: HWND, id: usize) {
    let all: Vec<usize> = (0..count()).collect();
    match id {
        RESTORE => each(h, &selected(), |it| restore(it).map(|_| ())),
        RESTORE_ALL => {
            if !all.is_empty() && ask(h, &tf!("Восстановить все объекты ({}) на прежние места?", "Restore all {} item(s) to where they were?", ja: "{} 個の項目をすべて元の場所に戻しますか?", pt: "Restaurar todos os {} itens para onde estavam?", zh: "将全部 {} 个项目还原到原位置？", es: "¿Restaurar los {} elemento(s) a su ubicación original?", de: "Alle {} Elemente an ihren ursprünglichen Ort wiederherstellen?", fr: "Restaurer les {} élément(s) à leur emplacement d’origine ?", tr: "{} öğe eski konumlarına geri yüklensin mi?", tw: "要將全部 {} 個項目還原到原位置嗎？", all.len())) {
                each(h, &all, |it| restore(it).map(|_| ()));
            }
        }
        DELETE => {
            let sel = selected();
            if !sel.is_empty() && ask(h, &tf!("Удалить навсегда ({})? Это нельзя отменить.", "Delete {} item(s) permanently? This cannot be undone.", ja: "{} 個の項目を完全に削除しますか? 元に戻せません。", pt: "Excluir {} item(ns) permanentemente? Isso não pode ser desfeito.", zh: "永久删除 {} 个项目？此操作无法撤消。", es: "¿Eliminar {} elemento(s) de forma permanente? No se puede deshacer.", de: "{} Elemente endgültig löschen? Das kann nicht rückgängig gemacht werden.", fr: "Supprimer définitivement {} élément(s) ? Cette action est irréversible.", tr: "{} öğe kalıcı olarak silinsin mi? Bu işlem geri alınamaz.", tw: "確定要永久刪除 {} 個項目嗎？此動作無法復原。", sel.len())) {
                each(h, &sel, purge);
            }
        }
        EMPTY => {
            let all: Vec<usize> = (0..ALL.with_borrow(|v| v.len())).collect(); // the whole bin, whatever the search shows
            if !all.is_empty() && ask(h, &tf!("Очистить корзину ({})? Это нельзя отменить.", "Empty the Recycle Bin ({} item(s))? This cannot be undone.", ja: "ごみ箱を空にしますか ({} 個)? 元に戻せません。", pt: "Esvaziar a Lixeira ({} item(ns))? Isso não pode ser desfeito.", zh: "清空回收站（{} 个项目）？此操作无法撤消。", es: "¿Vaciar la Papelera de reciclaje ({} elemento(s))? No se puede deshacer.", de: "Papierkorb leeren ({} Elemente)? Das kann nicht rückgängig gemacht werden.", fr: "Vider la Corbeille ({} élément(s)) ? Cette action est irréversible.", tr: "Geri Dönüşüm Kutusu boşaltılsın mı ({} öğe)? Bu işlem geri alınamaz.", tw: "確定要清理資源回收筒（{} 個項目）嗎？此動作無法復原。", all.len())) {
                if SHEmptyRecycleBinW(h, ptr::null(), SHERB_NOCONFIRMATION) >= 0 {
                    ALL.with_borrow_mut(|v| v.clear());
                    drop_big_icon();
                    apply(h);
                } else {
                    reload(h); // the shell could not empty it: show what is really there
                }
            }
        }
        _ => {}
    }
}

unsafe fn layout(h: HWND) {
    let mut r: RECT = std::mem::zeroed();
    GetClientRect(h, &mut r);
    let (pad, top) = (ui::sc(12), ui::sc(HEAD_H));
    let list = LIST.get();
    MoveWindow(list, pad, top, (r.right - 2 * pad).max(0), (r.bottom - top - pad).max(0), 1);
    ui::fit_columns(list);
    let sr = search_rect(h);
    let eh = ui::sc(20);
    MoveWindow(EDIT.get(), sr.left + ui::sc(42), (sr.top + sr.bottom - eh) / 2, (sr.right - sr.left - ui::sc(56)).max(0), eh, 1);
    InvalidateRect(h, ptr::null(), 0);
}

unsafe fn hit(h: HWND, lp: LPARAM) -> usize {
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    buttons(h).into_iter().find(|(_, r)| inside(r, x, y)).map_or(0, |(id, _)| id)
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let style_changed = m == winrust_common::style::msg() || (m == WM_SETTINGCHANGE && wp == SPI_SETNONCLIENTMETRICS as usize);
    let windows_changed = (m == WM_THEMECHANGED || (m == WM_SETTINGCHANGE && wp == 0))
        && winrust_common::style::refresh_windows_look();
    if style_changed || windows_changed {
        // the topbar switched the WinRust style: new colours and fonts now, like the file manager
        if style_changed { winrust_common::style::reload(); }
        let old = FONTS.replace([0; 4]);
        for f in old.into_iter().filter(|&f| f != 0) { DeleteObject(f as _); }
        style_edit(EDIT.get());
        ui::restyle(h);
        winrust_common::icons::apply(h, 1);
        layout(h);
        return 0;
    }
    match m {
        WM_CREATE => { create(h); 0 }
        WM_BIN_LOADED => {
            let mut all = *Box::from_raw(lp as *mut Vec<Item>);
            if wp as u64 == GEN.get() {
                sort(&mut all, SORT_COL.load(Relaxed), SORT_ASC.load(Relaxed));
                ALL.set(all);
                LOADING.set(false);
                KillTimer(h, TIMER_LOAD);
                drop_big_icon(); // full / empty may have changed
                apply(h);
            }
            0
        }
        WM_TIMER if wp == TIMER_LOAD => {
            if LOADING.get() { invalidate_header(h); } else { KillTimer(h, TIMER_LOAD); }
            0
        }
        WM_COMMAND if wp & 0xFFFF == EDIT_ID => {
            match (wp >> 16) as u32 {
                EN_CHANGE => {
                    let mut buf = [0u16; 512];
                    let n = GetWindowTextW(EDIT.get(), buf.as_mut_ptr(), 512).max(0) as usize;
                    QUERY.set(String::from_utf16_lossy(&buf[..n]));
                    apply(h);
                }
                EN_SETFOCUS | EN_KILLFOCUS => { InvalidateRect(h, ptr::null(), 0); } // the accent ring
                _ => {}
            }
            0
        }
        WM_CTLCOLOREDIT => {
            let dc = wp as HDC;
            SetTextColor(dc, ui::pal().text);
            SetBkColor(dc, ui::pill());
            if EDIT_BRUSH.get() == 0 { EDIT_BRUSH.set(CreateSolidBrush(ui::pill()) as isize); }
            EDIT_BRUSH.get()
        }
        WM_SIZE => { layout(h); 0 }
        WM_ERASEBKGND => 1, // WM_PAINT covers it all, double buffered
        WM_PAINT => { paint(h); 0 }
        WM_GETMINMAXINFO => {
            let mm = &mut *(lp as *mut MINMAXINFO);
            mm.ptMinTrackSize = POINT { x: ui::sc(820), y: ui::sc(420) };
            0
        }
        WM_MOUSEMOVE => {
            let id = hit(h, lp);
            if HOT.replace(id) != id {
                let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                TrackMouseEvent(&mut tme);
                InvalidateRect(h, ptr::null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => { if HOT.replace(0) != 0 { InvalidateRect(h, ptr::null(), 0); } 0 }
        WM_SETCURSOR if HOT.get() != 0 && enabled(HOT.get()) => { SetCursor(LoadCursorW(ptr::null_mut(), IDC_HAND)); 1 }
        WM_LBUTTONUP => {
            let id = hit(h, lp);
            if id != 0 && enabled(id) { command(h, id); }
            0
        }
        WM_DRAWITEM | WM_MEASUREITEM if menu::message(h, m, lp) => 1,
        WM_NOTIFY => {
            let nm = &*(lp as *const NMHDR);
            let list = LIST.get();
            if nm.hwndFrom != list { return DefWindowProcW(h, m, wp, lp); }
            match nm.code {
                NM_CUSTOMDRAW => return draw(lp),
                LVN_BEGINDRAG => {
                    let sel = selected();
                    let mut paths: Vec<PathBuf> = ITEMS.with_borrow(|v| sel.iter().filter_map(|&i| v.get(i).map(|it| it.data.clone())).collect());
                    // shortcut: one drag takes one drive's bin (the shell needs one parent folder)
                    if let Some(first) = paths.first().and_then(|p| p.parent()).map(Path::to_path_buf) { paths.retain(|p| p.parent() == Some(first.as_path())); }
                    if !paths.is_empty() { let _ = crate::sh::drag(h as _, list as _, &paths, None); reload(h); }
                }
                LVN_ITEMCHANGED => { InvalidateRect(h, ptr::null(), 0); } // the buttons follow the selection
                LVN_COLUMNCLICK => {
                    let c = (*(lp as *const NMLISTVIEW)).iSubItem as usize;
                    let asc = if SORT_COL.load(Relaxed) == c { !SORT_ASC.load(Relaxed) } else { c != 2 && c != 3 }; // dates and sizes start big
                    SORT_COL.store(c, Relaxed);
                    SORT_ASC.store(asc, Relaxed);
                    ALL.with_borrow_mut(|v| sort(v, c, asc));
                    apply(h);
                    InvalidateRect(put(list, LVM_GETHEADER, 0, 0) as HWND, ptr::null(), 0);
                }
                LVN_KEYDOWN => {
                    use winrust_common::shortcuts::{current_mods, get, Action};
                    let vk = (*(lp as *const NMLVKEYDOWN)).wVKey as u32;
                    let mods = current_mods();
                    if get(Action::ExplorerRefresh).matches(mods, vk) {
                        reload(h);
                    } else if get(Action::ExplorerSearch).matches(mods, vk) {
                        SetFocus(EDIT.get());
                    } else {
                        match vk {
                            0x2E => command(h, DELETE),
                            0x0D => command(h, RESTORE),
                            0x41 if mods == winrust_common::shortcuts::MOD_CONTROL => {
                                let mut all: LVITEMW = std::mem::zeroed();
                                (all.stateMask, all.state) = (LVIS_SELECTED, LVIS_SELECTED);
                                put(list, LVM_SETITEMSTATE, usize::MAX, &all as *const _ as isize);
                            }
                            _ => {}
                        }
                    }
                }
                NM_RCLICK if !selected().is_empty() => {
                    let pm = CreatePopupMenu();
                    menu::item(pm, RESTORE, "\u{E7A7}", label(RESTORE), false);
                    menu::item(pm, DELETE, "\u{E74D}", t!("Удалить навсегда", "Delete permanently", ja: "完全に削除", pt: "Excluir permanentemente", zh: "永久删除", es: "Eliminar permanentemente", de: "Endgültig löschen", fr: "Supprimer définitivement", tr: "Kalıcı olarak sil", tw: "永久刪除"), false);
                    let id = menu::track(h, pm);
                    if id > 0 { command(h, id as usize); }
                }
                _ => {}
            }
            0
        }
        WM_DESTROY => { PostQuitMessage(0); 0 }
        _ => DefWindowProcW(h, m, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::process::CommandExt; // creation_flags: the test exe has no console, so a console child would open a window

    fn v2(path: &str) -> Vec<u8> {
        let p: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut b = [2u64, 1234, 99].iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        b.extend((p.len() as u32).to_le_bytes());
        b.extend(p.iter().flat_map(|c| c.to_le_bytes()));
        b
    }

    #[test]
    fn a_folder_with_a_junction_is_deleted_and_the_target_stays() {
        let d = std::env::temp_dir().join(format!("rx-bin-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("item")).unwrap();
        std::fs::create_dir_all(d.join("target")).unwrap();
        std::fs::write(d.join("target/keep.txt"), "x").unwrap();
        let ok = std::process::Command::new("cmd").creation_flags(0x0800_0000).args(["/c", "mklink", "/J"]).arg(d.join("item").join("link")).arg(d.join("target")).output().unwrap().status.success();
        assert!(ok, "mklink /J");
        super::remove_all(&d.join("item")).unwrap();
        assert!(!d.join("item").exists());
        assert!(d.join("target/keep.txt").is_file(), "the junction's target is not the bin's to delete");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn reads_info_files() {
        assert_eq!(super::parse_info(&v2(r"C:\Users\a\Отчёт.txt")), Some((1234, 99, r"C:\Users\a\Отчёт.txt".into())));
        let mut v1 = [1u64, 5, 7].iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        v1.extend(r"D:\x".encode_utf16().chain(std::iter::repeat(0)).take(260).flat_map(|c| c.to_le_bytes()));
        assert_eq!(super::parse_info(&v1), Some((5, 7, r"D:\x".into())));
        assert!(super::parse_info(&v2("")).is_none()); // no path
        assert!(super::parse_info(&v2(r"C:\a")[..30]).is_none()); // cut short
        assert!(super::parse_info(&[3u8; 40]).is_none()); // unknown version
    }

    #[test]
    fn drop_from_bin_gets_the_old_name_back() {
        use std::fs;
        let d = std::env::temp_dir().join(format!("rx-bin-drop-{}", std::process::id()));
        fs::create_dir_all(d.join("to")).unwrap();
        fs::write(d.join("$RAB.txt"), "x").unwrap();
        fs::write(d.join("$IAB.txt"), v2("C:/old/note.txt")).unwrap();
        super::restore_into(&d.join("$RAB.txt"), &d.join("to")).unwrap();
        assert!(d.join("to").join("note.txt").is_file() && !d.join("$IAB.txt").exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn restore_picks_a_free_name() {
        use std::path::Path;
        let taken = |p: &Path| [r"C:\a\b.txt", r"C:\a\b (2).txt"].contains(&p.to_str().unwrap());
        assert_eq!(super::free_name(Path::new(r"C:\a\c.txt"), taken), Path::new(r"C:\a\c.txt"));
        assert_eq!(super::free_name(Path::new(r"C:\a\b.txt"), taken), Path::new(r"C:\a\b (3).txt"));
    }

    #[test]
    fn search_matches_every_word_of_the_path() {
        let it = super::Item { info: Default::default(), data: Default::default(), orig: r"C:\Users\a\Desktop\YoloTask\frame_0057.jpg".into(), size: 0, deleted: 0, dir: false, icon: -1 };
        assert!(super::matches(&it, ""));
        assert!(super::matches(&it, "FRAME yolo"));
        assert!(super::matches(&it, "  desktop  "));
        assert!(!super::matches(&it, "frame png"));
    }

    #[test]
    fn sorts_by_column() {
        use std::path::PathBuf;
        let it = |p: &str, t: u64, s: u64| super::Item { info: PathBuf::new(), data: PathBuf::new(), orig: p.into(), size: s, deleted: t, dir: false, icon: -1 };
        let mut v = vec![it(r"C:\b\x.txt", 1, 30), it(r"C:\a\Y.txt", 3, 10), it(r"D:\c\a.txt", 2, 20)];
        let names = |v: &[super::Item]| v.iter().map(|i| i.orig.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        super::sort(&mut v, 2, false);
        assert_eq!(names(&v), ["Y.txt", "a.txt", "x.txt"]); // newest deletion first
        super::sort(&mut v, 0, true);
        assert_eq!(names(&v), ["a.txt", "x.txt", "Y.txt"]); // names ignore case
        super::sort(&mut v, 3, false);
        assert_eq!(names(&v), ["x.txt", "a.txt", "Y.txt"]);
    }
}
