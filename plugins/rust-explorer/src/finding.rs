//! rust-explorer: search, folder sizes and network drives.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, OnceLock, atomic::{AtomicU32, AtomicU64, Ordering::{AcqRel, Acquire}}};

/// Server of a bare `\\server` (or `\\server\`) UNC path: no share part. Such a path lists the server's shares.
pub(super) fn unc_server(p: &Path) -> Option<String> {
    let s = p.to_string_lossy();
    let rest = s.strip_prefix(r"\\")?;
    if rest.starts_with('?') || rest.starts_with('.') { return None; }
    let rest = rest.trim_end_matches('\\');
    if rest.is_empty() || rest.contains(['\\', '/']) { return None; }
    Some(rest.to_string())
}

/// Server of a `\\server\share` root (not a folder inside the share): the parent of such a root is `\\server`.
pub(super) fn unc_root_server(p: &Path) -> Option<String> {
    let s = p.to_string_lossy();
    let rest = s.trim_end_matches('\\').strip_prefix(r"\\")?;
    if rest.starts_with('?') || rest.starts_with('.') { return None; }
    let (server, share) = rest.split_once('\\')?;
    if server.is_empty() || share.is_empty() || share.contains(['\\', '/']) { return None; }
    Some(server.to_string())
}

/// Shares of `server` as rows of `\\server` (hidden and admin shares left out). None = the server did not answer.
pub(super) fn shares_of(server: &str) -> Option<Vec<String>> {
    use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
    use windows_sys::Win32::NetworkManagement::NetManagement::{MAX_PREFERRED_LENGTH, NetApiBufferFree};
    use windows_sys::Win32::Storage::FileSystem::{NetShareEnum, SHARE_INFO_1, STYPE_DISKTREE, STYPE_MASK, STYPE_SPECIAL};
    let name = w(&format!(r"\\{server}"));
    let mut out = Vec::new();
    let mut resume = 0u32;
    loop {
        let mut buf: *mut u8 = ptr::null_mut();
        let (mut read, mut total) = (0u32, 0u32);
        let rc = unsafe { NetShareEnum(name.as_ptr(), 1, &mut buf, MAX_PREFERRED_LENGTH, &mut read, &mut total, &mut resume) };
        if !buf.is_null() {
            if rc == 0 || rc == ERROR_MORE_DATA {
                let items = unsafe { std::slice::from_raw_parts(buf as *const SHARE_INFO_1, read as usize) };
                for it in items {
                    let ty = it.shi1_type;
                    if ty & STYPE_MASK != STYPE_DISKTREE || ty & STYPE_SPECIAL != 0 || it.shi1_netname.is_null() { continue; }
                    let n = wstr(it.shi1_netname);
                    if !n.is_empty() && !n.ends_with('$') { out.push(n); }
                }
            }
            unsafe { NetApiBufferFree(buf as _); }
        }
        if rc == 0 { break; }
        if rc != ERROR_MORE_DATA { return None; }
    }
    out.sort_by_key(|a| a.to_lowercase());
    Some(out)
}

/// Last share list seen for a server: `\\server` is listed again on reload and when going up from a share root.
static SHARES: std::sync::Mutex<Option<(String, Vec<String>)>> = std::sync::Mutex::new(None);

pub(super) fn clear_shares() {
    if let Ok(mut g) = SHARES.lock() { *g = None; }
}

/// Cached `shares_of`: the worker has just enumerated the server when the folder is loaded.
pub(super) fn shares_of_cached(server: &str) -> Option<Vec<String>> {
    if let Ok(g) = SHARES.lock() {
        if let Some((s, v)) = g.as_ref() {
            if s.eq_ignore_ascii_case(server) { return Some(v.clone()); }
        }
    }
    let v = shares_of(server)?;
    if let Ok(mut g) = SHARES.lock() { *g = Some((server.to_string(), v.clone())); }
    Some(v)
}

/// Connects to `\\server` (IPC$, which asks for a login when the server wants one) and lists its shares.
/// Blocks while the server answers and the login box is open: call it on a thread of its own.
pub(super) fn net_list_shares(h: HWND, server: &str) -> Option<Vec<String>> {
    use windows_sys::Win32::NetworkManagement::WNet::{CONNECT_INTERACTIVE, CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_ANY, WNetAddConnection3W};
    let mut name = w(&format!(r"\\{server}\IPC$"));
    let mut rn: NETRESOURCEW = unsafe { std::mem::zeroed() };
    rn.dwType = RESOURCETYPE_ANY;
    rn.lpRemoteName = name.as_mut_ptr();
    let rc = unsafe { WNetAddConnection3W(h as _, &rn, ptr::null(), ptr::null(), CONNECT_INTERACTIVE | CONNECT_TEMPORARY) };
    if rc != 0 && rc != 1219 { return None; } // 1219 ERROR_SESSION_CREDENTIAL_CONFLICT: an older login may still work
    let v = shares_of(server)?;
    if let Ok(mut g) = SHARES.lock() { *g = Some((server.to_string(), v.clone())); }
    Some(v)
}

/// `\\server\share` of a UNC path (no `\\?\` or `\\.\` forms): the part Windows connects to.
pub(super) fn unc_share(p: &Path) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    match p.components().next()? {
        Component::Prefix(pf) => match pf.kind() {
            Prefix::UNC(server, share) => {
                let share = share.to_string_lossy();
                let share = share.trim_end_matches('\\');
                if share.is_empty() { None } else { Some(PathBuf::from(format!(r"\\{}\{}", server.to_string_lossy(), share))) }
            }
            _ => None,
        },
        _ => None,
    }
}

/// Opens the share of `unc` (`\\server\share`), asking for a login when needed. Blocks while the server answers and
/// the login box is open: call it on a thread of its own. True when `unc` is a folder afterwards.
pub(super) fn net_connect(h: HWND, unc: &Path) -> bool {
    use windows_sys::Win32::NetworkManagement::WNet::{CONNECT_INTERACTIVE, CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_DISK, WNetAddConnection3W};
    let Some(share) = unc_share(unc) else { return false };
    let mut name = w(&share.to_string_lossy());
    let mut rn: NETRESOURCEW = unsafe { std::mem::zeroed() };
    rn.dwType = RESOURCETYPE_DISK;
    rn.lpRemoteName = name.as_mut_ptr();
    // deviceless connection (no drive letter): the folder opens by its UNC path
    unsafe { WNetAddConnection3W(h as _, &rn, ptr::null(), ptr::null(), CONNECT_INTERACTIVE | CONNECT_TEMPORARY); }
    unc.is_dir()
}

/// The system "Map network drive" dialog, owned by `h`. Blocks until it is closed: call it on a thread of its own.
/// The dialog is the shell's wizard, so this thread needs COM; true when a drive was connected.
pub(super) fn map_drive_dialog(h: HWND) -> bool {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::NetworkManagement::WNet::{RESOURCETYPE_DISK, WNetConnectionDialog};
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let ok = WNetConnectionDialog(h as _, RESOURCETYPE_DISK) == 0;
        if com { CoUninitialize(); }
        ok
    }
}

/// Asks the rust-search service of drive `d` (see plugins/rust-search): terms in, one path per line out.
/// None = no service for that drive or no access (its pipe is admin-only unless started with --allow).
pub(super) fn ask(d: char, q: &str) -> Option<String> {
    use std::{fs::OpenOptions, io::{Read, Write}};
    let mut p = OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\rs-search-{d}")).ok()?;
    p.write_all(q.as_bytes()).ok()?;
    let (mut out, mut chunk) = (Vec::new(), [0u8; 1 << 16]);
    // the server ends its reply by hanging up, which surfaces as a read error: treat any error as EOF
    while let Ok(n @ 1..) = p.read(&mut chunk) { out.extend_from_slice(&chunk[..n]); }
    Some(String::from_utf8_lossy(&out).into_owned())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SearchScope {
    Folder,
    Drive,
    All,
}

/// Drive letter (`'C'`, `'D'`, ...) of a local disk path, if it has one.
pub(crate) fn drive_of(dir: &Path) -> Option<char> {
    use std::path::{Component, Prefix};
    match dir.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(b) | Prefix::VerbatimDisk(b) => Some((b as char).to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn is_drive_root(dir: &Path) -> bool {
    drive_of(dir).is_some() && dir.parent().is_none()
}

/// Resolves the active scope for `dir`: This PC can only search all drives, a drive root promotes
/// `Folder` to `Drive`, and paths without a drive letter fall back from `Drive` to `Folder`.
pub(crate) fn effective_scope(preferred: SearchScope, dir: &Path) -> SearchScope {
    if this_pc(dir) { return SearchScope::All; }
    match preferred {
        SearchScope::Folder if is_drive_root(dir) => SearchScope::Drive,
        SearchScope::Drive if drive_of(dir).is_none() => SearchScope::Folder,
        other => other,
    }
}

/// Cycles to the next usable scope for `dir`.
pub(crate) fn next_scope(current: SearchScope, dir: &Path) -> SearchScope {
    if this_pc(dir) { return SearchScope::All; }
    if is_drive_root(dir) {
        return match current {
            SearchScope::Drive => SearchScope::All,
            _ => SearchScope::Drive,
        };
    }
    if drive_of(dir).is_none() {
        return match current {
            SearchScope::Folder => SearchScope::All,
            _ => SearchScope::Folder,
        };
    }
    match current {
        SearchScope::Folder => SearchScope::Drive,
        SearchScope::Drive => SearchScope::All,
        SearchScope::All => SearchScope::Folder,
    }
}

pub(crate) fn search_hint(scope: SearchScope, dir: &Path) -> String {
    match effective_scope(scope, dir) {
        SearchScope::Folder => {
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.is_empty() {
                t!("Поиск в этой папке", "Search in this folder", ja: "このフォルダー内を検索", pt: "Pesquisar nesta pasta", zh: "在此文件夹中搜索", es: "Buscar en esta carpeta", de: "In diesem Ordner suchen", fr: "Rechercher dans ce dossier", tr: "Bu klasörde ara", tw: "在此資料夾中搜尋", ko: "이 폴더에서 검색").into()
            } else {
                tf!("Поиск в «{}»", "Search in {}", ja: "{} 内を検索", pt: "Pesquisar em {}", zh: "在 {} 中搜索", es: "Buscar en {}", de: "In {} suchen", fr: "Rechercher dans {}", tr: "{} içinde ara", tw: "在 {} 中搜尋", ko: "{}에서 검색", name)
            }
        }
        SearchScope::Drive => match drive_of(dir) {
            Some(d) => tf!("Поиск на диске {}:", "Search on {}:", ja: "{}: を検索", pt: "Pesquisar em {}:", zh: "在 {}: 中搜索", es: "Buscar en {}:", de: "Auf {}: suchen", fr: "Rechercher sur {} :", tr: "{}: üzerinde ara", tw: "在 {}: 中搜尋", ko: "{}:에서 검색", d),
            None => t!("Поиск на этом диске", "Search on this drive", ja: "このドライブを検索", pt: "Pesquisar nesta unidade", zh: "在此驱动器中搜索", es: "Buscar en esta unidad", de: "Auf diesem Laufwerk suchen", fr: "Rechercher sur ce lecteur", tr: "Bu sürücüde ara", tw: "在此磁碟機中搜尋", ko: "이 드라이브에서 검색").into(),
        },
        SearchScope::All => t!("Поиск файлов на всех дисках", "Search files on every drive", ja: "すべてのドライブのファイルを検索", pt: "Pesquisar arquivos em todas as unidades", zh: "在所有驱动器中搜索文件", es: "Buscar archivos en todas las unidades", de: "Dateien auf allen Laufwerken suchen", fr: "Rechercher des fichiers sur tous les lecteurs", tr: "Tüm sürücülerde dosya ara", tw: "在所有磁碟機中搜尋檔案", ko: "모든 드라이브에서 파일 검색").into(),
    }
}

pub(crate) fn scope_chip_label(scope: SearchScope, dir: &Path) -> String {
    match effective_scope(scope, dir) {
        SearchScope::Folder => t!("Эта папка", "This folder", ja: "このフォルダー", pt: "Esta pasta", zh: "当前文件夹", es: "Esta carpeta", de: "Dieser Ordner", fr: "Ce dossier", tr: "Bu klasör", tw: "目前資料夾", ko: "이 폴더").into(),
        SearchScope::Drive => match drive_of(dir) {
            Some(d) => tf!("Диск {}:", "{}: drive", ja: "{}: ドライブ", pt: "Unidade {}:", zh: "{}: 驱动器", es: "Unidad {}:", de: "Laufwerk {}:", fr: "Lecteur {} :", tr: "{}: sürücüsü", tw: "{}: 磁碟機", ko: "{}: 드라이브", d),
            None => t!("Этот диск", "This drive", ja: "このドライブ", pt: "Esta unidade", zh: "当前驱动器", es: "Esta unidad", de: "Dieses Laufwerk", fr: "Ce lecteur", tr: "Bu sürücü", tw: "目前磁碟機", ko: "이 드라이브").into(),
        },
        SearchScope::All => t!("Все диски", "All drives", ja: "全ドライブ", pt: "Todas as unidades", zh: "所有驱动器", es: "Todas las unidades", de: "Alle Laufwerke", fr: "Tous les lecteurs", tr: "Tüm sürücüler", tw: "所有磁碟機", ko: "모든 드라이브").into(),
    }
}

/// True for a path inside any drive's Recycle Bin (`$Recycle.Bin\<SID>\$R…`): deleted files are never search hits.
fn in_recycle_bin(path: &str) -> bool {
    path.split(['\\', '/']).any(|c| c.eq_ignore_ascii_case("$Recycle.Bin"))
}

fn query_pipes(drives: impl IntoIterator<Item = char>, q: &str) -> (Vec<Row>, String, bool) {
    let mut rows = vec![];
    let mut more = String::new();
    let mut indexed = false;
    // Ask the service to drop the Recycle Bin itself (one exclusion line after the query, common/src/search.rs `request`),
    // so deleted files cannot fill its 100-row cut. A service from before exclusions returns nothing for such a request:
    // ask the plain query then and filter here.
    let request = format!("{q}\n\\$Recycle.Bin");
    for d in drives {
        let reply = match ask(d, &request) {
            Some(r) if !r.trim().is_empty() => r,
            Some(_) => match ask(d, q) { Some(r) => r, None => continue },
            None => continue,
        };
        indexed = true;
        for line in reply.lines() {
            if line.starts_with("... ") { more = format!(", {}", line.trim_start_matches("... ")); continue; }
            if in_recycle_bin(line) { continue; }
            let m = fs::metadata(line).ok();
            rows.push(row(line.to_string(), m.as_ref()));
        }
    }
    (rows, more, indexed)
}

static SEARCH_LIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn search_live() -> bool {
    SEARCH_LIVE.load(Relaxed)
}

pub(crate) fn clear_search_live() {
    SEARCH_LIVE.store(false, Relaxed);
}

pub(super) struct SearchStep {
    pub era: u32,
    pub q: String,
    pub where_: String,
    pub rows: Vec<Row>,
    pub done: bool,
    pub cut: bool,
    pub flipped: bool,
}

/// Builds a null-terminated UTF-16 `\*` search pattern for `FindFirstFileExW`, adding `\\?\` or `\\?\UNC\`
/// so deep folders and SMB network shares work without MAX_PATH limits while displayed paths remain plain.
pub(crate) fn find_pattern_wide(dir: &Path) -> Vec<u16> {
    let raw = dir.to_string_lossy().replace('/', "\\");
    let trimmed = raw.trim_end_matches('\\');
    let base = if trimmed.starts_with(r"\\?\") || trimmed.starts_with(r"\\.\") {
        trimmed.to_string()
    } else if let Some(rest) = trimmed.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{rest}")
    } else if drive_of(dir).is_some() {
        format!(r"\\?\{trimmed}")
    } else {
        trimmed.to_string()
    };
    w(&format!(r"{base}\*"))
}

fn search_title(q: &str, n: usize, where_: &str, more: &str, live: bool) -> String {
    if live {
        if n == 0 {
            tf!("поиск: {} - выполняется…{}", "search: {} - searching…{}", ja: "検索: {} - 検索中…{}", pt: "pesquisa: {} - procurando…{}", zh: "搜索：{} - 正在搜索…{}", es: "búsqueda: {} - buscando…{}", de: "Suche: {} - wird gesucht…{}", fr: "recherche : {} — recherche en cours…{}", tr: "arama: {} - aranıyor…{}", tw: "搜尋：{} - 搜尋中…{}", ko: "검색: {} - 검색 중…{}", q, where_)
        } else {
            tf!("поиск: {} - выполняется… ({}){}", "search: {} - searching… ({} hits){}", ja: "検索: {} - 検索中… ({} 件){}", pt: "pesquisa: {} - procurando… ({} resultados){}", zh: "搜索：{} - 正在搜索… ({} 个结果){}", es: "búsqueda: {} - buscando… ({} resultados){}", de: "Suche: {} - wird gesucht… ({} Treffer){}", fr: "recherche : {} — recherche en cours… ({} résultats){}", tr: "arama: {} - aranıyor… ({} sonuç){}", tw: "搜尋：{} - 搜尋中… ({} 個結果){}", ko: "검색: {} - 검색 중… ({}개){}", q, n, where_)
        }
    } else if n == 0 {
        tf!("поиск: {} - ничего не найдено{}{}", "search: {} - nothing{}{}", ja: "検索: {} - 見つかりません{}{}", pt: "pesquisa: {} - nada encontrado{}{}", zh: "搜索：{} - 无结果{}{}", es: "búsqueda: {} - nada{}{}", de: "Suche: {} - nichts gefunden{}{}", fr: "recherche : {} — aucun résultat{}{}", tr: "arama: {} - sonuç yok{}{}", tw: "搜尋：{} - 找不到結果{}{}", q, where_, more)
    } else {
        tf!("поиск: {} - совпадений: {}{}{}", "search: {} - {} hits{}{}", ja: "検索: {} - {} 件{}{}", pt: "pesquisa: {} - {} resultados{}{}", zh: "搜索：{} - {} 个结果{}{}", es: "búsqueda: {} - {} resultados{}{}", de: "Suche: {} - {} Treffer{}{}", fr: "recherche : {} — {} résultats{}{}", tr: "arama: {} - {} sonuç{}{}", tw: "搜尋：{} - {} 個結果{}{}", q, n, where_, more)
    }
}

fn prepare_search_list(h: HWND, q: &str, rows: Vec<Row>, title: &str, live: bool) {
    SEARCH_LIVE.store(live, Relaxed);
    ui::set_search(Some(q.to_string()));
    unsafe {
        SetWindowTextW(h, w(title).as_ptr());
        InvalidateRect(ST.with_borrow(|st| st.tab), ptr::null(), 0);
    }
    // search hits are a flat list on the virtual list, also when the folder behind them is grouped in the icon view
    if ST.with_borrow(|st| st.grouped_icons) {
        sync_group_state();
        let (main_list, glist) = ST.with_borrow(|st| (st.main_list, st.glist));
        unsafe {
            ShowWindow(glist, SW_HIDE);
            ShowWindow(main_list, SW_SHOW);
            if GetFocus() == glist { SetFocus(main_list); }
        }
    }
    reset_thumbs(); // before the rows change, as in load()
    cancel_dir_sizes();
    let n = rows.len();
    let list = ST.with_borrow_mut(|st| {
        if st.grouped_icons { st.list = st.main_list; st.grouped_icons = false; st.hidden = std::array::from_fn(|_| Vec::new()); }
        st.rows = rows;
        st.list
    });
    list_view(list, false);
    unsafe { ui::measure_columns(list, false) };

    put(list, LVM_DELETEALLITEMS, 0, 0);
    put(list, LVM_SETITEMCOUNT, n, 0);
    unsafe { InvalidateRect(list, ptr::null(), 1) };
    details::refresh();
}

fn start_local_search(h: HWND, root: PathBuf, q: String, where_: String) {
    let title = search_title(&q, 0, &where_, "", true);
    prepare_search_list(h, &q, Vec::new(), &title, true);
    let era = GEN.load(Relaxed);
    let hw = h as usize;
    std::thread::spawn(move || {
        let send = |step: SearchStep| {
            let b = Box::into_raw(Box::new(step));
            if unsafe { PostMessageW(hw as HWND, WM_SEARCH, b as usize, 0) } == 0 {
                unsafe { drop(Box::from_raw(b)) };
            }
        };
        let (fallback, cut, flipped) = walk_local_search(
            &root,
            &q,
            2000,
            None,
            || GEN.load(Relaxed) != era,
            |rows| send(SearchStep { era, q: q.clone(), where_: where_.clone(), rows, done: false, cut: false, flipped: false }),
        );
        if GEN.load(Relaxed) == era {
            send(SearchStep { era, q, where_, rows: fallback, done: true, cut, flipped });
        }
    });
}

pub(super) fn on_search_step(h: HWND, step: SearchStep) {
    if step.era != GEN.load(Relaxed) {
        return;
    }
    let (list, n) = ST.with_borrow_mut(|st| {
        if !step.rows.is_empty() {
            st.rows.extend(step.rows);
        }
        (st.list, st.rows.len())
    });
    const LVSICF_NOSCROLL: isize = 0x0002;
    put(list, LVM_SETITEMCOUNT, n, LVSICF_NOSCROLL);
    if step.done {
        SEARCH_LIVE.store(false, Relaxed);
        let more = local_search_note(&step.q, step.cut, step.flipped);
        let title = search_title(&step.q, n, &step.where_, &more, false);
        unsafe {
            SetWindowTextW(h, w(&title).as_ptr());
            InvalidateRect(list, ptr::null(), 1);
        }
    } else {
        let title = search_title(&step.q, n, &step.where_, "", true);
        unsafe { SetWindowTextW(h, w(&title).as_ptr()) };
    }
}

/// Fills the list with search hits scoped to the current folder, current drive, or every drive.
/// Indexed `rust-search` results appear immediately; folder and network-drive searches stream in
/// the background using `FindFirstFileExW` without blocking the UI or cutting off slow shares.
/// Never call with ST borrowed.
pub(super) fn search(h: HWND, q: &str) {
    let dir = cur_dir();
    let scope = effective_scope(ui::search_scope(), &dir);
    let folder_where = || t!(" в этой папке", " in this folder", ja: "（このフォルダー内）", pt: " nesta pasta", zh: "（仅此文件夹）", es: " en esta carpeta", de: " in diesem Ordner", fr: " dans ce dossier", tr: "  bu klasörde", tw: "（僅此資料夾）", ko: " (이 폴더)").to_string();
    match scope {
        SearchScope::All => {
            let (rows, more, indexed) = query_pipes('A'..='Z', q);
            if indexed {
                let title = search_title(q, rows.len(), "", &more, false);
                prepare_search_list(h, q, rows, &title, false);
            } else {
                start_local_search(h, dir, q.to_string(), folder_where());
            }
        }
        SearchScope::Drive => match drive_of(&dir) {
            Some(d) => {
                let where_ = tf!(" на диске {}:", " on {}:", ja: "（{}: 内）", pt: " em {}:", zh: "（{}: 中）", es: " en {}:", de: " auf {}:", fr: " sur {} :", tr: " ({}:)", tw: "（{}: 中）", ko: " ({}:)", d);
                let (rows, more, indexed) = query_pipes([d], q);
                if indexed {
                    let title = search_title(q, rows.len(), &where_, &more, false);
                    prepare_search_list(h, q, rows, &title, false);
                } else {
                    start_local_search(h, PathBuf::from(format!("{d}:\\")), q.to_string(), where_);
                }
            }
            None => start_local_search(h, dir, q.to_string(), folder_where()),
        },
        SearchScope::Folder => start_local_search(h, dir, q.to_string(), folder_where()),
    }
}

fn local_search_note(q: &str, cut: bool, flipped: bool) -> String {
    let mut more = if flipped {
        tf!(" для «{}»", " for \u{201C}{}\u{201D}", ja: "「{}」として", pt: " para \u{201C}{}\u{201D}", zh: "（按「{}」）", es: " para «{}»", de: " für „{}“", fr: " pour « {} »", tr: "  “{}” için", tw: "（依「{}」）", flip_layout(q))
    } else {
        String::new()
    };
    if cut {
        more += t!(", остановлено: уточните запрос", ", stopped early: narrow the search", ja: "、中断: 検索範囲を狭めてください", pt: ", interrompido: refine a pesquisa", zh: "，已提前停止：请缩小搜索范围", es: ", se detuvo antes: afina la búsqueda", de: ", vorzeitig beendet: Suche eingrenzen", fr: ", arrêtée prématurément : affinez la recherche", tr: " , erken durduruldu: aramayı daralt", tw: "，已提前停止：請縮小搜尋範圍");
    }
    more
}

/// The same keys typed in the other layout (QWERTY <-> ЙЦУКЕН): "сфкпщ" -> "cargo", "ljrevtyns" -> "документы".
pub(super) fn flip_layout(q: &str) -> String {
    let en: Vec<char> = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>~".chars().collect();
    let ru: Vec<char> = "йцукенгшщзхъфывапролджэячсмитьбюёЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮЁ".chars().collect();
    q.chars().map(|c| en.iter().position(|&x| x == c).map(|i| ru[i]).or_else(|| ru.iter().position(|&x| x == c).map(|i| en[i])).unwrap_or(c)).collect()
}

/// True when the search text asks for wildcard matching: `*` (any run of characters) or `?` (one character).
fn has_wildcards(q: &str) -> bool {
    q.contains(['*', '?'])
}

/// Case-insensitive wildcard match for file names: `*` is any run of characters (also none), `?` is exactly one
/// character; every other character is literal. Used when the search text has `*` or `?`, like Windows search.
fn wildcard_match(name: &str, pattern: &str) -> bool {
    let n: Vec<char> = name.chars().flat_map(char::to_lowercase).collect();
    let p: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let (mut ni, mut pi) = (0usize, 0usize);
    let mut star: Option<usize> = None; // the last `*` seen, to retry the rest from the next character
    let mut mark = 0usize;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            ni += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' { pi += 1; }
    pi == p.len()
}

/// Breadth-first search using `FindFirstFileExW` (`FindExInfoBasic`, `FIND_FIRST_EX_LARGE_FETCH` with fallback to `0`)
/// so deep trees and SMB network shares need zero extra `fs::metadata` round-trips per hit.
/// Streams primary hits through `on_batch` and returns `(layout_flipped_fallback_if_primary_empty, cut, used_flipped)`.
fn walk_local_search(
    dir: &Path,
    q: &str,
    max_hits: usize,
    max_ms: Option<u128>,
    cancelled: impl Fn() -> bool,
    mut on_batch: impl FnMut(Vec<Row>),
) -> (Vec<Row>, bool, bool) {
    use windows_sys::Win32::{Foundation::{HANDLE, INVALID_HANDLE_VALUE}, Storage::FileSystem::*};
    struct Search(HANDLE);
    impl Drop for Search {
        fn drop(&mut self) { unsafe { FindClose(self.0) }; }
    }
    const FIND_FIRST_EX_LARGE_FETCH: u32 = 2;
    let q_low = q.to_lowercase();
    let wildcard = has_wildcards(&q_low);
    let alt = flip_layout(&q_low);
    let t0 = std::time::Instant::now();
    let mut last_flush = t0;
    let mut batch = Vec::new();
    let mut other = Vec::new();
    let mut hits = 0usize;
    let mut cut = false;
    let mut queue = std::collections::VecDeque::from([dir.to_path_buf()]);
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    'walk: while let Some(d) = queue.pop_front() {
        if cancelled() { break; }
        if in_recycle_bin(&d.to_string_lossy()) { continue; }
        if max_ms.is_some_and(|ms| t0.elapsed().as_millis() > ms) { cut = true; break; }
        let pat = find_pattern_wide(&d);
        let mut h = unsafe { FindFirstFileExW(pat.as_ptr(), FindExInfoBasic, &mut data as *mut _ as _, FindExSearchNameMatch, ptr::null(), FIND_FIRST_EX_LARGE_FETCH) };
        if h == INVALID_HANDLE_VALUE {
            h = unsafe { FindFirstFileExW(pat.as_ptr(), FindExInfoBasic, &mut data as *mut _ as _, FindExSearchNameMatch, ptr::null(), 0) };
        }
        if h == INVALID_HANDLE_VALUE { continue; }
        let search = Search(h);
        loop {
            if cancelled() { break 'walk; }
            if hits >= max_hits || max_ms.is_some_and(|ms| t0.elapsed().as_millis() > ms) {
                cut = true;
                break 'walk;
            }
            let raw_name = data.cFileName.split(|&c| c == 0).next().unwrap_or(&[]);
            if raw_name != [b'.' as u16] && raw_name != [b'.' as u16, b'.' as u16] && !raw_name.is_empty() {
                let name = String::from_utf16_lossy(raw_name);
                let full = d.join(&name);
                let is_dir = (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
                let recycle = is_dir && name.eq_ignore_ascii_case("$Recycle.Bin");
                if is_dir && !recycle && (data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
                    queue.push_back(full.clone());
                }
                if recycle {
                    if unsafe { FindNextFileW(search.0, &mut data) } == 0 { break; }
                    continue;
                }
                let lower = name.to_lowercase();
                let make_row = || {
                    let size = if is_dir { 0 } else { (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow) };
                    let time = (u64::from(data.ftLastWriteTime.dwHighDateTime) << 32) | u64::from(data.ftLastWriteTime.dwLowDateTime);
                    Row { name: full.to_string_lossy().into_owned(), dir: is_dir, size, time, icon: -1, thumb: -2, hdr: false, grp: -1 }
                };
                let matched = if wildcard { wildcard_match(&name, &q_low) } else { lower.contains(&q_low) };
                if matched {
                    batch.push(make_row());
                    hits += 1;
                    if batch.len() >= 16 || last_flush.elapsed().as_millis() >= 150 {
                        on_batch(std::mem::take(&mut batch));
                        last_flush = std::time::Instant::now();
                    }
                } else if !wildcard && hits == 0 && alt != q_low && other.len() < max_hits && lower.contains(&alt) {
                    other.push(make_row());
                }
            }
            if unsafe { FindNextFileW(search.0, &mut data) } == 0 { break; }
        }
    }
    if !batch.is_empty() {
        on_batch(batch);
    }
    if hits == 0 && !other.is_empty() {
        (other, cut, true)
    } else {
        (Vec::new(), cut, false)
    }
}

/// Files and folders under `dir` whose name contains `q` (any case), as rows with absolute names.
/// Synchronous wrapper kept for unit tests; interactive searches stream in the background via `start_local_search`.
#[cfg(test)]
pub(super) fn local_search(dir: &Path, q: &str) -> (Vec<Row>, bool, bool) {
    let mut out = Vec::new();
    let (fallback, cut, flipped) = walk_local_search(dir, q, 500, Some(1500), || false, |batch| out.extend(batch));
    if flipped { (fallback, cut, true) } else { (out, cut, false) }
}

/// Drops all thumbnails and invalidates in-flight ones (and icons being read); call whenever the rows are replaced.
pub(super) fn reset_thumbs() {
    GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    forget_asked();
    crate::desk_thumbs::reset(); // desktop pictures belong to the old listing too
    let (himl, ghiml) = ST.with_borrow(|st| (st.himl, st.ghiml));
    unsafe {
        ImageList_Remove(himl as _, -1);
        if ghiml != 0 { ImageList_Remove(ghiml as _, -1); }
    }
    THUMB_ICONS.with_borrow_mut(|m| m.clear());
}

/// Wide `\\?\\` path for the file APIs (local drives): deep subfolders pass the MAX_PATH limit. Forward slashes
/// become backslashes.
fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut out = Vec::new();
    if matches!(p.components().next(), Some(std::path::Component::Prefix(k)) if matches!(k.kind(), std::path::Prefix::Disk(_))) {
        out.extend(r"\\?\".encode_utf16());
    }
    out.extend(p.as_os_str().encode_wide().map(|c| if c == b'/' as u16 { b'\\' as u16 } else { c }));
    out
}

/// A folder a walk can enter: it exists and is not a reparse point (a junction, a cloud placeholder, a symlink).
fn walkable(p: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT == 0)
}

/// What reading one directory gave: the bytes of its own files and the wide paths of its subfolders.
enum Listed { Ok(u64, Vec<Vec<u16>>), Unreadable, Cancelled }

/// Reads one directory (`dir`: wide path, no trailing separator). `budget` lets a walker yield to the other threads
/// every 32 directories. `FIND_FIRST_EX_LARGE_FETCH` asks for a big read buffer: far fewer system calls on folders
/// with many entries. None of the subfolders is a reparse point: those are skipped.
fn scan_dir(dir: &[u16], budget: &mut usize, stale: &impl Fn() -> bool) -> Listed {
    use windows_sys::Win32::{Foundation::{HANDLE, INVALID_HANDLE_VALUE}, Storage::FileSystem::*};
    struct Search(HANDLE);
    impl Drop for Search {
        fn drop(&mut self) { unsafe { FindClose(self.0) }; }
    }
    const SEP: u16 = b'\\' as u16;
    const DOT: u16 = b'.' as u16;
    if *budget == 0 {
        std::thread::yield_now();
        *budget = 32;
    }
    *budget -= 1;
    if stale() { return Listed::Cancelled; }
    let mut pattern = Vec::with_capacity(dir.len() + 3);
    pattern.extend_from_slice(dir);
    pattern.extend([SEP, b'*' as u16, 0]);
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let h = unsafe { FindFirstFileExW(pattern.as_ptr(), FindExInfoBasic, &mut data as *mut _ as _, FindExSearchNameMatch, std::ptr::null(), FIND_FIRST_EX_LARGE_FETCH) };
    if h == INVALID_HANDLE_VALUE { return if stale() { Listed::Cancelled } else { Listed::Unreadable }; }
    let search = Search(h); // drop the search handle even on cancellation
    let (mut bytes, mut subs) = (0u64, Vec::new());
    loop {
        if stale() { return Listed::Cancelled; }
        let a = data.dwFileAttributes;
        if a & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            if a & FILE_ATTRIBUTE_DIRECTORY == 0 {
                bytes = bytes.saturating_add((u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow));
            } else if let Some(name) = data.cFileName.split(|&c| c == 0).next() {
                if name != [DOT] && name != [DOT, DOT] {
                    let mut child = Vec::with_capacity(dir.len() + 1 + name.len());
                    child.extend_from_slice(dir);
                    child.push(SEP);
                    child.extend_from_slice(name);
                    subs.push(child);
                }
            }
        }
        if unsafe { FindNextFileW(search.0, &mut data) } == 0 { break; }
    }
    Listed::Ok(bytes, subs)
}

// Separate from GEN so same-folder refreshes do not abort and restart active walks.
static DIRSIZE_GEN: AtomicU32 = AtomicU32::new(0);

pub(super) fn dir_size_era() -> u32 { DIRSIZE_GEN.load(Relaxed) }

pub(super) fn cancel_dir_sizes() { DIRSIZE_GEN.fetch_add(1, Relaxed); }

pub(super) const AUTO_SIZE_MAX_DIRS: usize = 5_000;
const MAX_QUEUED_CHUNKS: usize = 128;

pub(super) fn should_auto_calc_folder_sizes(
    auto_on: bool,
    thumbs: bool,
    minimized: bool,
    searching: bool,
    can_calc: bool,
    drive_root: bool,
) -> bool {
    auto_on && !thumbs && !minimized && !searching && can_calc && !drive_root
}

fn dir_count_within_limit(seen: &AtomicUsize, added: usize, max_dirs: Option<usize>) -> bool {
    let Some(max) = max_dirs else { return true };
    seen.fetch_add(added, Relaxed).saturating_add(added) <= max
}

fn can_spill(pending_len: usize, idle: usize, queued_chunks: usize) -> bool {
    pending_len >= SPILL && idle > 0 && queued_chunks < MAX_QUEUED_CHUNKS
}

struct InFlight { era: u32, active: HashMap<String, (u64, bool)> }

fn inflight() -> &'static Mutex<InFlight> {
    static ACTIVE: OnceLock<Mutex<InFlight>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(InFlight { era: 0, active: HashMap::new() }))
}

fn claim_inflight(era: u32, name: &str, time: u64, capped: bool) -> bool {
    let Ok(mut st) = inflight().lock() else { return true };
    if st.era != era {
        st.era = era;
        st.active.clear();
    }
    match st.active.get(name) {
        Some(&(cur_time, cur_capped)) if cur_time == time && (cur_capped == capped || !cur_capped) => return false,
        _ => {}
    }
    st.active.insert(name.to_string(), (time, capped));
    true
}

fn clear_inflight(era: u32, name: &str, time: u64, capped: bool) {
    let Ok(mut st) = inflight().lock() else { return };
    if st.era == era && st.active.get(name) == Some(&(time, capped)) {
        st.active.remove(name);
    }
}

struct Flight { era: u32, name: String, time: u64, capped: bool }

impl Drop for Flight {
    fn drop(&mut self) {
        if !self.capped { clear_inflight(self.era, &self.name, self.time, false); }
    }
}

/// One folder row being counted: bytes found so far and how many walkers are still busy with a part of it.
struct Agg {
    flight: Flight,
    hw: usize,
    total: AtomicU64,
    remaining: AtomicUsize,
    dirs_seen: AtomicUsize,
    max_dirs: Option<usize>,
    aborted: AtomicBool,
}

/// The jobs of the folder-size walkers: one folder row to start, or a bundle of directories a busy walker handed over.
enum Job {
    Root { flight: Flight, hw: usize, dir: Arc<PathBuf>, max_dirs: Option<usize> },
    Chunk { agg: Arc<Agg>, dirs: Vec<Vec<u16>> },
}

struct WorkQueue { roots: VecDeque<Job>, chunks: VecDeque<Job>, idle: usize }

struct Pool { q: Mutex<WorkQueue>, cv: Condvar }

/// A walker with this many directories in hand hands half of them to a free walker: one huge folder (Windows, WinSxS,
/// Program Files) is shared by all four, while a small folder finishes in one go.
const SPILL: usize = 24;

/// Folder sizes found this session, by folder path: (the folder's write time ticks when it was walked, its bytes).
/// A tab or folder opened again shows the size at once; a folder whose write time moved is walked again.
static SIZES: OnceLock<Mutex<HashMap<PathBuf, (u64, u64)>>> = OnceLock::new();

fn sizes() -> &'static Mutex<HashMap<PathBuf, (u64, u64)>> {
    SIZES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Fills in the folder sizes found earlier this session for the folder rows of `dir` (before they are sorted).
pub(super) fn fill_known_sizes(dir: &Path, rows: &mut [Row]) {
    let Ok(sizes) = sizes().lock() else { return };
    if sizes.is_empty() { return; }
    for r in rows.iter_mut().filter(|r| r.dir && !r.hdr && r.size == SIZE_UNKNOWN) {
        if let Some(&(then, bytes)) = sizes.get(&dir.join(&r.name)) {
            if then == r.time { r.size = bytes; }
        }
    }
}

/// Remembers a folder size that arrived from a walker, with the write time ticks the row was read with.
pub(super) fn remember_size(path: &Path, time: u64, bytes: u64) {
    if time == 0 { return; } // no time on the row: nothing to check a later listing against
    if let Ok(mut sizes) = sizes().lock() { sizes.insert(path.to_path_buf(), (time, bytes)); }
}

/// True when `dir` is a local folder where folder size walks make sense.
pub(super) fn can_calc_folder_sizes(dir: &Path) -> bool {
    !desk() && !this_pc(dir) && !sh::is_portable(&dir.to_path_buf())
        && !dir.to_string_lossy().starts_with(r"\\") && zipx::split_zip(dir).is_none()
}

/// Fills the Size column of `items` `(name, time)` in `dir` with four background walkers.
/// `max_dirs` caps auto-walks so huge trees bail out blank instead of saturating disk I/O.
/// Shortcut: walks with FindFirstFileEx (no MFT, no cache); a spinning HDD is skipped so walking folders does
/// not saturate mechanical disks with recursive seeks.
pub(super) fn folder_sizes(h: HWND, dir: PathBuf, items: Vec<(String, u64)>, max_dirs: Option<usize>) {
    // a running copy or delete job is using the disks: do not add folder-size walks on top of it
    if items.is_empty() || !can_calc_folder_sizes(&dir) || jobs::busy() { return; }
    static DIRSIZE_POOL: OnceLock<Arc<Pool>> = OnceLock::new();
    let pool = DIRSIZE_POOL.get_or_init(|| {
        let pool = Arc::new(Pool { q: Mutex::new(WorkQueue { roots: VecDeque::new(), chunks: VecDeque::new(), idle: 0 }), cv: Condvar::new() });
        for _ in 0..4 {
            let pool = pool.clone();
            std::thread::spawn(move || {
                use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
                unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
                loop {
                    let job = {
                        let Ok(mut q) = pool.q.lock() else { break };
                        loop {
                            if let Some(job) = q.chunks.pop_front().or_else(|| q.roots.pop_front()) {
                                break job;
                            }
                            q.idle += 1;
                            q = match pool.cv.wait(q) { Ok(g) => g, Err(_) => return };
                            q.idle = q.idle.saturating_sub(1);
                        }
                    };
                    let mut budget = 32;
                    match job {
                        Job::Root { flight, hw, dir, max_dirs } => {
                            if dir_size_era() != flight.era { continue; }
                            // Probing the volume can block. Keep it off the UI thread.
                            if jobs::seek_penalty(&dir) { continue; }
                            let folder = dir.join(&flight.name);
                            if !walkable(&folder) { continue; }
                            let era = flight.era;
                            let (bytes, subs) = match scan_dir(&wide_path(&folder), &mut budget, &|| dir_size_era() != era) {
                                Listed::Ok(bytes, subs) => (bytes, subs),
                                _ => continue,
                            };
                            let dirs_seen = AtomicUsize::new(1);
                            if !dir_count_within_limit(&dirs_seen, subs.len(), max_dirs) { continue; }
                            let agg = Arc::new(Agg { flight, hw, total: AtomicU64::new(bytes), remaining: AtomicUsize::new(1), dirs_seen, max_dirs, aborted: AtomicBool::new(false) });
                            walk(&pool, &agg, subs, &mut budget);
                        }
                        Job::Chunk { agg, dirs } => {
                            if dir_size_era() != agg.flight.era || agg.aborted.load(Acquire) { continue; }
                            walk(&pool, &agg, dirs, &mut budget);
                        }
                    }
                }
            });
        }
        pool
    });
    let dir = Arc::new(dir);
    let era = dir_size_era();
    let capped = max_dirs.is_some();
    let mut queued = Vec::new();
    for (name, time) in items {
        if claim_inflight(era, &name, time, capped) {
            queued.push(Job::Root { flight: Flight { era, name, time, capped }, hw: h as usize, dir: dir.clone(), max_dirs });
        }
    }
    if queued.is_empty() { return; }
    if let Ok(mut q) = pool.q.lock() {
        q.roots.extend(queued);
    }
    pool.cv.notify_all();
}

/// Walks the directories in `dirs` depth-first, spilling half only when another worker is idle and the chunk queue has room.
fn walk(pool: &Arc<Pool>, agg: &Arc<Agg>, mut dirs: Vec<Vec<u16>>, budget: &mut usize) {
    let stale = || dir_size_era() != agg.flight.era || agg.aborted.load(Acquire);
    let mut bytes = 0u64;
    while let Some(dir) = dirs.pop() {
        match scan_dir(&dir, budget, &stale) {
            Listed::Cancelled => return,
            Listed::Unreadable => {}
            Listed::Ok(n, subs) => {
                if !dir_count_within_limit(&agg.dirs_seen, subs.len(), agg.max_dirs) {
                    agg.aborted.store(true, std::sync::atomic::Ordering::Release);
                    return;
                }
                bytes = bytes.saturating_add(n);
                dirs.extend(subs);
                if dirs.len() >= SPILL {
                    let mut pushed = false;
                    if let Ok(mut q) = pool.q.lock() {
                        if can_spill(dirs.len(), q.idle, q.chunks.len()) {
                            let chunk: Vec<Vec<u16>> = dirs.drain(dirs.len() / 2..).collect();
                            agg.remaining.fetch_add(1, Relaxed);
                            q.chunks.push_back(Job::Chunk { agg: agg.clone(), dirs: chunk });
                            pushed = true;
                        }
                    }
                    if pushed { pool.cv.notify_one(); }
                }
            }
        }
    }
    if stale() { return; }
    agg.total.fetch_add(bytes, Relaxed);
    finish(agg);
}

fn finish(agg: &Agg) {
    if agg.remaining.fetch_sub(1, AcqRel) == 1 && !agg.aborted.load(Acquire) && dir_size_era() == agg.flight.era {
        post_size(agg.flight.era, agg.hw, &agg.flight.name, agg.flight.time, agg.total.load(Acquire));
    }
}

/// Hands a folder size to the UI thread (`WM_DIRSIZE`); the window frees the box. If the window is gone, free it here.
fn post_size(era: u32, hw: usize, name: &str, time: u64, bytes: u64) {
    let reply = Box::into_raw(Box::new((era, name.to_string(), time, bytes)));
    if unsafe { PostMessageW(hw as HWND, WM_DIRSIZE, reply as usize, 0) } == 0 {
        unsafe { drop(Box::from_raw(reply)) };
    }
}

#[test]
fn folder_sizes_walk_yields_between_directories_and_drops_cancelled_walks() {
    let root = env::temp_dir().join(format!("rx-totals-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let nested = root.join("音楽".repeat(100));
    fs::create_dir(&nested).unwrap();
    fs::write(root.join("a"), b"abc").unwrap();
    fs::write(nested.join("b"), b"de").unwrap();
    let mut budget = 1;
    let Listed::Ok(bytes, subs) = scan_dir(&wide_path(&root), &mut budget, &|| false) else { panic!("root not listed") };
    assert_eq!((bytes, subs.len(), budget), (3, 1, 0)); // the budget ran out on the first directory
    let Listed::Ok(bytes, subs) = scan_dir(&subs[0], &mut budget, &|| false) else { panic!("subfolder not listed") };
    assert_eq!((bytes, subs.len(), budget), (2, 0, 31)); // the walk yielded to the other threads, 31 directories left to go
    let calls = std::cell::Cell::new(0);
    let cancelled = scan_dir(&wide_path(&root), &mut budget, &|| calls.replace(calls.get() + 1) > 2);
    assert!(matches!(cancelled, Listed::Cancelled));
    assert!(matches!(scan_dir(&wide_path(&root.join("gone")), &mut budget, &|| false), Listed::Unreadable));
    fs::remove_file(nested.join("b")).unwrap();
    fs::remove_file(root.join("a")).unwrap();
    fs::remove_dir(nested).unwrap();
    fs::remove_dir(root).unwrap();
}

#[cfg(test)]
mod folder_size_guard_tests {
    use super::*;

    #[test]
    fn auto_calc_folder_sizes_requires_all_guards() {
        assert!(should_auto_calc_folder_sizes(true, false, false, false, true, false));
        assert!(!should_auto_calc_folder_sizes(false, false, false, false, true, false));
        assert!(!should_auto_calc_folder_sizes(true, true, false, false, true, false));
        assert!(!should_auto_calc_folder_sizes(true, false, true, false, true, false));
        assert!(!should_auto_calc_folder_sizes(true, false, false, true, true, false));
        assert!(!should_auto_calc_folder_sizes(true, false, false, false, false, false));
        assert!(!should_auto_calc_folder_sizes(true, false, false, false, true, true));
    }

    #[test]
    fn dir_count_within_limit_caps_auto_walks_only() {
        let unlimited = AtomicUsize::new(1);
        assert!(dir_count_within_limit(&unlimited, AUTO_SIZE_MAX_DIRS * 2, None));
        let capped = AtomicUsize::new(1);
        assert!(dir_count_within_limit(&capped, 3, Some(4)));
        assert!(!dir_count_within_limit(&capped, 1, Some(4)));
    }

    #[test]
    fn can_spill_waits_for_idle_worker_and_queue_cap() {
        assert!(can_spill(SPILL, 1, 0));
        assert!(!can_spill(SPILL - 1, 1, 0));
        assert!(!can_spill(SPILL, 0, 0));
        assert!(!can_spill(SPILL, 1, MAX_QUEUED_CHUNKS));
    }

    #[test]
    fn inflight_deduplicates_matching_version_and_upgrades_capped_walk() {
        let era = 700_001;
        assert!(claim_inflight(era, "alpha", 10, true));
        assert!(!claim_inflight(era, "alpha", 10, true));
        assert!(claim_inflight(era, "alpha", 10, false));
        assert!(!claim_inflight(era, "alpha", 10, true));
        clear_inflight(era, "alpha", 10, true);
        assert!(!claim_inflight(era, "alpha", 10, false));
        assert!(claim_inflight(era, "alpha", 11, false));
        clear_inflight(era, "alpha", 10, false);
        assert!(!claim_inflight(era, "alpha", 11, false));
        clear_inflight(era, "alpha", 11, false);
        assert!(claim_inflight(era, "alpha", 11, true));
        assert!(claim_inflight(era + 1, "alpha", 11, true));
        drop(Flight { era: era + 1, name: "alpha".into(), time: 11, capped: true });
        assert!(!claim_inflight(era + 1, "alpha", 11, true));
        assert!(claim_inflight(era + 1, "alpha", 11, false));
        drop(Flight { era: era + 1, name: "alpha".into(), time: 11, capped: false });
        assert!(claim_inflight(era + 1, "alpha", 11, false));
        clear_inflight(era + 1, "alpha", 11, false);
    }
}

#[cfg(test)]
mod unc_tests {
    use super::{unc_root_server, unc_server, unc_share};
    use std::path::{Path, PathBuf};

    #[test]
    fn the_share_to_connect_to_is_the_server_and_share_of_a_unc_path() {
        let share = |s: &str| unc_share(Path::new(s));
        assert_eq!(share(r"\\nas\media"), Some(PathBuf::from(r"\\nas\media")));
        assert_eq!(share(r"\\nas\media\films\2020"), Some(PathBuf::from(r"\\nas\media")), "a folder inside: the share is what is connected");
        assert_eq!(share(r"\\NAS\Media\"), Some(PathBuf::from(r"\\NAS\Media")));
        for other in [r"C:\Users", r"D:", r"\\?\C:\Users", r"\\.\COM1", r"\\nas", "", "media", r"/nas/media"] {
            assert_eq!(share(other), None, "{other}");
        }
    }

    #[test]
    fn a_bare_server_lists_its_shares_and_a_share_root_goes_up_to_the_server() {
        assert_eq!(unc_server(Path::new(r"\\nas")), Some("nas".into()));
        assert_eq!(unc_server(Path::new(r"\\192.168.31.248")), Some("192.168.31.248".into()));
        assert_eq!(unc_server(Path::new(r"\\nas\")), Some("nas".into()));
        for other in [r"\\nas\media", r"\\nas\media\films", r"C:\Users", r"\\?\UNC\nas\media", r"\\.\pipe\x", r"\\", "", r"/nas"] {
            assert_eq!(unc_server(Path::new(other)), None, "{other}");
        }
        assert_eq!(unc_root_server(Path::new(r"\\nas\media")), Some("nas".into()));
        assert_eq!(unc_root_server(Path::new(r"\\nas\media\")), Some("nas".into()));
        for other in [r"\\nas", r"\\nas\media\films", r"C:\Users", r"\\?\UNC\nas\media", ""] {
            assert_eq!(unc_root_server(Path::new(other)), None, "{other}");
        }
    }
}

#[cfg(test)]
mod scope_tests {
    use super::{SearchScope, drive_of, effective_scope, is_drive_root, next_scope, scope_chip_label, search_hint};
    use crate::THIS_PC;
    use std::path::Path;

    #[test]
    fn resolves_and_cycles_search_scope_by_location() {
        let folder = Path::new(r"d:\Work\10月份");
        let root = Path::new(r"C:\");
        let share = Path::new(r"\\nas\media\films");
        let pc = Path::new(THIS_PC);

        assert_eq!(drive_of(folder), Some('D'));
        assert_eq!(drive_of(root), Some('C'));
        assert_eq!(drive_of(share), None);
        assert!(!is_drive_root(folder));
        assert!(is_drive_root(root));

        assert_eq!(effective_scope(SearchScope::Folder, folder), SearchScope::Folder);
        assert_eq!(effective_scope(SearchScope::Drive, folder), SearchScope::Drive);
        assert_eq!(effective_scope(SearchScope::Folder, root), SearchScope::Drive);
        assert_eq!(effective_scope(SearchScope::Drive, share), SearchScope::Folder);
        assert_eq!(effective_scope(SearchScope::Folder, pc), SearchScope::All);

        assert_eq!(next_scope(SearchScope::Folder, folder), SearchScope::Drive);
        assert_eq!(next_scope(SearchScope::Drive, folder), SearchScope::All);
        assert_eq!(next_scope(SearchScope::All, folder), SearchScope::Folder);

        assert_eq!(next_scope(SearchScope::Drive, root), SearchScope::All);
        assert_eq!(next_scope(SearchScope::All, root), SearchScope::Drive);

        assert_eq!(next_scope(SearchScope::Folder, share), SearchScope::All);
        assert_eq!(next_scope(SearchScope::All, share), SearchScope::Folder);

        assert_eq!(next_scope(SearchScope::All, pc), SearchScope::All);
    }

    #[test]
    fn formats_scope_hints_and_labels() {
        let folder = Path::new(r"D:\Work\10月份");
        assert_eq!(scope_chip_label(SearchScope::Folder, folder), "Эта папка");
        assert_eq!(scope_chip_label(SearchScope::Drive, folder), "Диск D:");
        assert_eq!(scope_chip_label(SearchScope::All, folder), "Все диски");
        assert_eq!(search_hint(SearchScope::Folder, folder), "Поиск в «10月份»");
        assert_eq!(search_hint(SearchScope::Drive, folder), "Поиск на диске D:");
        assert_eq!(search_hint(SearchScope::All, folder), "Поиск файлов на всех дисках");
    }

    #[test]
    fn builds_extended_find_patterns_for_local_and_unc_paths() {
        let pat = |s: &str| {
            let v = super::find_pattern_wide(Path::new(s));
            String::from_utf16_lossy(&v[..v.len() - 1])
        };
        assert_eq!(pat(r"C:\Users\me"), r"\\?\C:\Users\me\*");
        assert_eq!(pat(r"C:\"), r"\\?\C:\*");
        assert_eq!(pat(r"\\10.10.47.254\03. 仓库\【10】外协对账"), r"\\?\UNC\10.10.47.254\03. 仓库\【10】外协对账\*");
        assert_eq!(pat(r"\\?\C:\deep"), r"\\?\C:\deep\*");
        assert_eq!(pat(r"\\?\UNC\srv\sh\dir"), r"\\?\UNC\srv\sh\dir\*");
    }

    #[test]
    fn walks_nested_subfolders_and_matches_folder_names() {
        let root = std::env::temp_dir().join(format!("rx-scope-walk-{}", std::process::id()));
        let nested = root.join("2019年").join("10月份").join("CRBC");
        std::fs::create_dir_all(&nested).unwrap();
        let mut got = Vec::new();
        let (_, cut, flipped) = super::walk_local_search(&root, "crbc", 100, None, || false, |b| got.extend(b));
        let _ = std::fs::remove_dir_all(&root);
        assert!(!cut && !flipped);
        assert_eq!(got.len(), 1);
        assert!(got[0].dir);
        assert!(got[0].name.ends_with(r"2019年\10月份\CRBC"), "{}", got[0].name);
    }

    #[test]
    fn wildcard_matches_star_and_question_in_names_case_insensitively() {
        let m = super::wildcard_match;
        assert!(m("Photo.PNG", "*.png"));
        assert!(m("photo.png", "*.png"));
        assert!(!m("photo.png.bak", "*.png"));
        assert!(m("report_2026.pdf", "report_????.pdf"));
        assert!(!m("report_26.pdf", "report_????.pdf"));
        assert!(m("a.b.c.txt", "*.*.txt"));
        assert!(m("readme", "*"));
        assert!(m("readme", "readme*"));
        assert!(!m("readme", "read?"));
        assert!(m("Фото 1.PNG", "фото*.png"));
        assert!(m("name (1).jpg", "name (*).jpg"));
        assert!(!m("name 1.jpg", "name (*).jpg"));
    }

    #[test]
    fn recycle_bin_paths_are_recognized_in_any_case() {
        assert!(super::in_recycle_bin(r"C:\$Recycle.Bin\S-1-5-21-1\$RAB12CD.zip"));
        assert!(super::in_recycle_bin(r"d:\$RECYCLE.BIN\S-1-5-21-1\$IAB12CD.zip"));
        assert!(!super::in_recycle_bin(r"C:\Users\Alice\archive.zip"));
        assert!(!super::in_recycle_bin(r"C:\$Recycle.BinBackup\a.zip"));
    }

    #[test]
    fn walks_with_wildcard_queries() {
        let root = std::env::temp_dir().join(format!("rx-wildcard-walk-{}", std::process::id()));
        let nested = root.join("sub");
        let bin = root.join("$Recycle.Bin").join("S-1-5-21-1");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        for f in ["a.png", "b.PNG", "c.jpg", "sub/d.png", "sub/e.txt"] {
            std::fs::write(root.join(f), b"x").unwrap();
        }
        std::fs::write(bin.join("$R123456.zip"), b"x").unwrap();
        std::fs::write(bin.join("$R654321.png"), b"x").unwrap();
        let mut got = Vec::new();
        let (_, cut, flipped) = super::walk_local_search(&root, "*.png", 100, None, || false, |b| got.extend(b));
        let mut zips = Vec::new();
        let (_, _, _) = super::walk_local_search(&root, "*.zip", 100, None, || false, |b| zips.extend(b));
        let _ = std::fs::remove_dir_all(&root);
        assert!(!cut && !flipped);
        let mut names: Vec<String> = got.into_iter().map(|r| r.name.to_lowercase()).collect();
        names.sort();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.iter().all(|n| n.ends_with(".png") && !n.contains("$recycle.bin")), "{names:?}");
        assert!(names.iter().any(|n| n.ends_with(r"sub\d.png")), "{names:?}");
        assert!(zips.is_empty(), "{:?}", zips.iter().map(|r| &r.name).collect::<Vec<_>>());
    }
}
