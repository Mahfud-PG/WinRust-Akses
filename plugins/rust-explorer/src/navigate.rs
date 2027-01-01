//! rust-explorer: going to folders, the address bar, tabs and drive names.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

const SEE_MASK_FLAG_NO_UI: u32 = 0x0000_0400;

/// Back / forward along the visited-folder trail.
pub(super) fn nav(h: HWND, back: bool) {
    let to = ST.with_borrow_mut(|st| if back { st.hist.back() } else { st.hist.forward() });
    if let Some(p) = to {
        NAV.store(true, Relaxed);
        load(h, p);
        NAV.store(false, Relaxed);
    }
}

pub(super) fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

/// Splits a bare command from the address bar into `(program, args)`.
/// Rejects paths, URLs, URI schemes, and shell addresses so only command names hit `ShellExecuteExW`.
fn split_address_cmd(raw: &str) -> Option<(&str, &str)> {
    let raw = raw.trim();
    if raw.is_empty() { return None; }
    let (exe, args) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
    (!exe.is_empty() && !exe.contains(['\\', '/', ':'])).then_some((exe, args.trim()))
}

fn run_address_cmd(h: HWND, raw: &str, dir: &Path) -> bool {
    let Some((exe, args)) = split_address_cmd(raw) else { return false };
    let cwd = if console_dir(dir) {
        Some(dir.to_path_buf())
    } else {
        env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_dir())
    };
    if exe.eq_ignore_ascii_case("cmd") && args.is_empty() {
        if let Some(d) = cwd.as_deref() {
            open_cmd(d);
            return true;
        }
    }
    let (verb, file, params) = (w("open"), w(exe), w(args));
    let cwd_w = cwd.as_deref().map(|d| w(&d.to_string_lossy()));
    let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.fMask = SEE_MASK_FLAG_NO_UI;
    sei.hwnd = h;
    sei.lpVerb = verb.as_ptr();
    sei.lpFile = file.as_ptr();
    sei.lpParameters = if args.is_empty() { ptr::null() } else { params.as_ptr() };
    sei.lpDirectory = cwd_w.as_ref().map_or(ptr::null(), |c| c.as_ptr());
    sei.nShow = SW_SHOWNORMAL;
    unsafe { ShellExecuteExW(&mut sei) != 0 }
}

/// Opens `p` from the address bar or the left pane: network paths connect on a worker (the server and the login box
/// can wait), virtual/portable/archive folders load directly, bare commands like `cmd` or `code .` run in the current
/// folder, and everything else loads right away.
pub(super) fn open_path(h: HWND, p: PathBuf) {
    if let Some(server) = unc_server(&p) {
        let hw = h as usize; // HWND is not Send
        std::thread::spawn(move || {
            let ok = net_list_shares(hw as HWND, &server).is_some();
            unsafe { PostMessageW(hw as HWND, WM_NET, Box::into_raw(Box::new((p, ok))) as usize, 0) };
        });
    } else if unc_share(&p).is_some() && !p.is_dir() {
        let hw = h as usize; // HWND is not Send
        std::thread::spawn(move || {
            let ok = net_connect(hw as HWND, &p);
            unsafe { PostMessageW(hw as HWND, WM_NET, Box::into_raw(Box::new((p, ok))) as usize, 0) };
        });
    } else if this_pc(&p) || is_bin(&p) || sh::is_portable(&p) || zipx::split_zip(&p).is_some() || p.is_dir() || !run_address_cmd(h, &p.to_string_lossy(), &cur_dir()) {
        load(h, p);
    }
}

pub(super) fn put(h: HWND, msg: u32, wp: usize, lp: isize) -> isize { unsafe { SendMessageW(h, msg, wp, lp) } }

pub(super) fn wstr(p: *const u16) -> String {
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 { n += 1; }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

pub fn cur_dir() -> PathBuf { ST.with_borrow(|st| st.dir.clone()) }

/// Files of these types carry their own icon.
pub(super) fn own_icon_type(ext: &str) -> bool { matches!(ext, "exe" | "lnk" | "ico" | "url" | "scr") }

/// The icon of a type of file, or of a plain folder: only the name is looked at.
pub(super) fn general_icon(name: &str, dir: bool) -> i32 {
    let mut fi: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let attr = if dir { 0x10 } else { 0x80 }; // DIRECTORY / NORMAL
    unsafe { SHGetFileInfoW(w(name).as_ptr(), attr, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES) };
    fi.iIcon
}

/// System image-list index. Extension-based (no disk access) except for files that carry their own icon.
/// Can take long on a slow disk: the file list asks through rowicons.rs.
pub(super) fn icon_of(p: &PathBuf, dir: bool) -> i32 {
    if is_bin(p) {
        use windows_sys::Win32::UI::Shell::{SHGSI_SYSICONINDEX, SHSTOCKICONINFO, SIID_RECYCLER, SIID_RECYCLERFULL, SHGetStockIconInfo};
        let mut si: SHSTOCKICONINFO = unsafe { std::mem::zeroed() };
        si.cbSize = size_of::<SHSTOCKICONINFO>() as u32;
        // the stock empty / full bin by what follow_bin last saw; not known yet: empty
        let id = if BIN_FULL.load(Relaxed) == 2 { SIID_RECYCLERFULL } else { SIID_RECYCLER };
        unsafe { SHGetStockIconInfo(id, SHGSI_SYSICONINDEX, &mut si) };
        return si.iSysImageIndex;
    }
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // a folder customized by desktop.ini is marked read-only or system: only those need the disk (#629)
    let custom = dir && {
        let a = unsafe { windows_sys::Win32::Storage::FileSystem::GetFileAttributesW(w(&p.to_string_lossy()).as_ptr()) };
        a != u32::MAX && a & 0x5 != 0 // READONLY | SYSTEM
    };
    let path = p.to_string_lossy();
    if custom || (!dir && own_icon_type(&ext)) {
        let mut fi: SHFILEINFOW = unsafe { std::mem::zeroed() };
        // it fails for what is not on the disk as a file (an entry of a ZIP): the general icon then
        if unsafe { SHGetFileInfoW(w(&path).as_ptr(), 0, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_SMALLICON) } != 0 { return fi.iIcon; }
    }
    general_icon(&path, dir)
}

fn apply_row_icon(st: &mut State, dir: &std::path::Path, i: usize, name: &str, is_dir: bool, icon: i32) {
    if st.dir != dir { return; }
    if let Some(r) = st.rows.get_mut(i).filter(|r| r.name == name && r.dir == is_dir && r.icon < 0) {
        r.icon = icon;
    }
}

/// Writes a resolved icon index back to row `i` only if the folder and row identity still match (#722).
pub(super) fn store_row_icon(dir: &std::path::Path, i: usize, name: &str, is_dir: bool, icon: i32) {
    ST.with(|c| if let Ok(mut st) = c.try_borrow_mut() {
        apply_row_icon(&mut st, dir, i, name, is_dir, icon);
    });
}

fn row_icon_with(cell: &RefCell<State>, i: usize, resolve: impl FnOnce(&PathBuf, bool) -> i32) -> i32 {
    let snap = cell.try_borrow().ok().and_then(|st| {
        let r = st.rows.get(i)?;
        if r.hdr { return Some(Err(I_IMAGENONE)); }
        if r.icon >= 0 { return Some(Err(r.icon)); }
        Some(Ok((st.dir.clone(), r.name.clone(), r.dir)))
    });
    let (dir, name, is_dir) = match snap {
        Some(Ok(v)) => v,
        Some(Err(idx)) => return idx,
        None => return -1,
    };
    let idx = resolve(&dir.join(&name), is_dir);
    if let Ok(mut st) = cell.try_borrow_mut() {
        apply_row_icon(&mut st, &dir, i, &name, is_dir, idx);
    }
    idx
}

/// Returns the cached system icon index for row `i`, resolving it outside `ST`'s borrow so Shell COM re-entrancy cannot panic (#722).
pub(super) fn row_icon(i: usize) -> i32 {
    ST.with(|c| row_icon_with(c, i, icon_of))
}

/// The tabs are painted by the chrome window from State.tabs: "setting a tab's text" is just a repaint.
pub(super) fn tab_text(tab: HWND, _i: usize, _text: &str, _insert: bool) {
    if !tab.is_null() { unsafe { InvalidateRect(tab, ptr::null(), 0) }; }
}

/// Strips a Windows shortcut extension (`.lnk` / `.url` / `.pif`) when a non-empty stem precedes it.
fn strip_link_ext(name: &str) -> &str {
    let Some(i) = name.len().checked_sub(4).filter(|&i| i > 0 && name.is_char_boundary(i)) else { return name };
    let (stem, ext) = name.split_at(i);
    if !stem.ends_with(['\\', '/']) && [".lnk", ".url", ".pif"].iter().any(|x| ext.eq_ignore_ascii_case(x)) { stem } else { name }
}

/// Display text of a row: shortcuts always hide their `.lnk` / `.url` / `.pif` extension (matching Explorer),
/// and desktop rows also reduce public-desktop paths to the file name and localize the Recycle Bin.
pub(super) fn shown_name(name: &str, desktop: bool) -> String {
    if !desktop { return strip_link_ext(name).to_string(); }
    if name == BIN { return t!("Корзина", "Recycle Bin", ja: "ごみ箱", pt: "Lixeira", zh: "回收站", es: "Papelera de reciclaje", de: "Papierkorb", fr: "Corbeille", tr: "Geri Dönüşüm Kutusu", tw: "資源回收筒", ko: "휴지통").to_string(); }
    let file = std::path::Path::new(name).file_name().map_or_else(|| name.to_string(), |n| n.to_string_lossy().into_owned());
    strip_link_ext(&file).to_string()
}

/// Type-ahead of the virtual list (LVN_ODFINDITEM): the first row at or after `start` whose name begins with `typed`, wrapping
/// round to the top. Case is ignored; `name_at(i)` is None for the date-group heading rows, which are never a match. A list
/// with LVS_OWNERDATA asks us because it has no items of its own to search: unanswered, it always lands on the first row.
pub(super) fn find_row(len: usize, start: usize, typed: &str, name_at: impl Fn(usize) -> Option<String>) -> Option<usize> {
    let typed = typed.to_lowercase();
    if typed.is_empty() || len == 0 { return None; }
    (0..len).map(|k| (start.min(len) + k) % len).find(|&i| name_at(i).is_some_and(|n| n.to_lowercase().starts_with(&typed)))
}

pub(super) fn this_pc(path: &Path) -> bool { path.as_os_str() == THIS_PC }

pub(super) fn pc_label() -> &'static str { t!("Этот компьютер", "This PC", ja: "PC", pt: "Este Computador", zh: "此电脑", es: "Este equipo", de: "Dieser PC", fr: "Ce PC", tr: "Bu Bilgisayar", tw: "本機", ko: "내 PC") }

pub(super) fn address_text(path: &Path) -> String {
    if this_pc(path) { pc_label().into() }
    else if sh::is_portable(path) { path.to_string_lossy().trim_start_matches('\\').to_string() } // the window title and address bar drop the internal leading backslash
    else { path.to_string_lossy().into_owned() }
}

pub(super) fn window_target() -> (PathBuf, Option<String>) {
    if namespace_target().as_deref().is_some_and(is_this_pc_address) { (THIS_PC.into(), None) } else { start_target() }
}

pub(super) fn up_target(path: &Path) -> Option<PathBuf> {
    if sh::is_portable(path) { return Some(THIS_PC.into()); } // a phone or the Portable devices list: up to This PC
    if unc_server(path).is_some() { return Some(THIS_PC.into()); } // \\server: up to This PC
    if let Some(server) = unc_root_server(path) { return Some(PathBuf::from(format!(r"\\{server}"))); } // \\server\share: up to the server's shares
    path.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf)
        .or_else(|| path.has_root().then(|| THIS_PC.into()))
}

pub(super) fn showing_drives() -> bool { !ui::searching() && this_pc(&cur_dir()) }

pub(super) fn drive_at(i: isize) -> Option<PathBuf> {
    ST.with_borrow(|st| usize::try_from(i).ok().and_then(|i| st.rows.get(i)).map(|r| PathBuf::from(&r.name)))
}

pub(super) fn label(dir: &PathBuf) -> String {
    if this_pc(dir) { return pc_label().into(); }
    dir.file_name().map_or_else(|| dir.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

pub(super) fn col(list: HWND, i: i32, text: &str, width: i32) {
    let mut t = w(text);
    let mut c: LVCOLUMNW = unsafe { std::mem::zeroed() };
    c.mask = LVCF_TEXT | LVCF_WIDTH | LVCF_FMT; c.pszText = t.as_mut_ptr(); c.cx = width;
    c.fmt = LVCFMT_LEFT; // every column, Size included, is drawn left-aligned by `list_draw`
    put(list, LVM_INSERTCOLUMNW, i as usize, &c as *const _ as isize);
}

fn active_list() -> Option<HWND> {
    if desk() || ui::searching() { return None; }
    let list = ST.with_borrow(|st| st.list);
    (!list.is_null()).then_some(list)
}

fn tab_scroll() -> Option<TabScroll> {
    let list = active_list()?;
    match put(list, LVM_GETVIEW, 0, 0) as u32 {
        LV_VIEW_DETAILS => Some(TabScroll::DetailsTop(put(list, LVM_GETTOPINDEX, 0, 0) as i32)),
        LV_VIEW_ICON => {
            let mut origin = POINT { x: 0, y: 0 };
            (put(list, LVM_GETORIGIN, 0, &mut origin as *mut _ as isize) != 0).then_some(TabScroll::IconY(origin.y))
        }
        _ => None,
    }
}

fn save_tab_scroll(st: &mut State, scroll: Option<TabScroll>) {
    if let (Some(tab), Some(scroll)) = (st.tabs.get_mut(st.active), scroll) { tab.scroll = Some(scroll); }
}

fn restore_details_top(list: HWND, target: i32) {
    let count = put(list, LVM_GETITEMCOUNT, 0, 0) as i32;
    if count <= 0 { return; }
    let current = put(list, LVM_GETTOPINDEX, 0, 0) as i32;
    let target = target.clamp(0, count - 1);
    if current == target { return; }
    // Make row zero visible first so Ensuring the last row of the target page
    // moves by the same amount in either direction.
    let per_page = (put(list, LVM_GETCOUNTPERPAGE, 0, 0) as i32).max(1);
    put(list, LVM_ENSUREVISIBLE, 0, 0);
    let last = target.saturating_add(per_page - 1).min(count - 1);
    put(list, LVM_ENSUREVISIBLE, last as usize, 0);
}

fn restore_icon_y(list: HWND, target_y: i32) {
    let mut now = POINT { x: 0, y: 0 };
    if put(list, LVM_GETORIGIN, 0, &mut now as *mut _ as isize) == 0 { return; }
    // Under ComCtl32 v6 (rust-explorer's manifest), LVM_GETORIGIN grows positively as the view scrolls down.
    let dy = target_y.saturating_sub(now.y);
    if dy != 0 { put(list, LVM_SCROLL, 0, dy as isize); }
}

fn restore_tab_scroll(list: HWND, scroll: TabScroll) {
    let view = put(list, LVM_GETVIEW, 0, 0) as u32;
    match (view, scroll) {
        (LV_VIEW_DETAILS, TabScroll::DetailsTop(top)) => restore_details_top(list, top),
        (LV_VIEW_ICON, TabScroll::IconY(y)) => restore_icon_y(list, y),
        _ => {}
    }
}

fn load_tab(h: HWND, i: usize) -> bool {
    let (dir, scroll) = ST.with_borrow(|st| (st.tabs[i].dir.clone(), st.tabs[i].scroll));
    load(h, dir.clone());
    if cur_dir() != dir { return false; }
    if let (Some(list), Some(scroll)) = (active_list(), scroll) {
        restore_tab_scroll(list, scroll);
    }
    true
}

/// Opens a new tab on the current folder.
pub(super) fn tab_new() {
    let scroll = tab_scroll();
    let tab = ST.with_borrow_mut(|st| {
        save_tab_scroll(st, scroll);
        st.tabs.push(Tab { dir: st.dir.clone(), scroll });
        st.active = st.tabs.len() - 1;
        st.tab
    });
    tab_text(tab, 0, "", true);
}

/// Opens `dir` in a new tab, staying on the current one (middle click on a folder row).
pub(super) fn tab_open(dir: PathBuf) {
    let tab = ST.with_borrow_mut(|st| { st.tabs.push(Tab::new(dir)); st.tab });
    tab_text(tab, 0, "", true); // insert: the bar repaints with the new tab, the listing stays
}

/// Where a dragged tab lands: `slot` is the gap (0..=len) between the tabs before the move.
pub(super) fn tab_drop_index(from: usize, slot: usize) -> usize {
    if slot > from { slot - 1 } else { slot }
}

/// The active tab's index after tab `from` moves to index `to`.
pub(super) fn moved_active(active: usize, from: usize, to: usize) -> usize {
    if active == from { to }
    else if from < active && active <= to { active - 1 }
    else if to <= active && active < from { active + 1 }
    else { active }
}

/// Moves tab `from` to index `to` (a drag on the tab bar): the active tab stays active, the listing is unchanged.
pub(super) fn tab_move(from: usize, to: usize) {
    let tab = ST.with_borrow_mut(|st| {
        if from >= st.tabs.len() || to >= st.tabs.len() || from == to { return None; }
        let moved = st.tabs.remove(from);
        st.tabs.insert(to, moved);
        st.active = moved_active(st.active, from, to);
        Some(st.tab)
    });
    if let Some(tab) = tab { tab_text(tab, 0, "", false); }
}

/// The payload of a tab moved to another explorer window: `slot\0folder`.
pub(super) fn parse_tab_move(s: &str) -> Option<(usize, PathBuf)> {
    let (slot, dir) = s.split_once('\0')?;
    if dir.is_empty() { return None; }
    Some((slot.parse().ok()?, PathBuf::from(dir)))
}

/// Inserts `dir` as a tab at `at` and, when `activate` is set, opens it in that tab.
pub(super) fn tab_insert(h: HWND, at: usize, dir: PathBuf, activate: bool) {
    let scroll = tab_scroll();
    let (tab, at) = ST.with_borrow_mut(|st| {
        let at = at.min(st.tabs.len());
        let before = st.active;
        if activate { save_tab_scroll(st, scroll); }
        st.tabs.insert(at, Tab::new(dir));
        st.active = if activate { at } else if at <= before { before + 1 } else { before };
        (st.tab, at)
    });
    if activate {
        load_tab(h, at);
    } else {
        tab_text(tab, 0, "", true);
    }
}

/// Removes tab `i` after it was dropped on another explorer window: the listing shows the next tab, or the window
/// closes when it was the last one.
pub(super) fn tab_give(h: HWND, i: usize) {
    let (count, active) = ST.with_borrow(|st| (st.tabs.len(), st.active));
    if i >= count { return; }
    if count == 1 {
        unsafe { SendMessageW(h, WM_CLOSE, 0, 0) };
        return;
    }
    let (tab, was_active) = ST.with_borrow_mut(|st| {
        st.tabs.remove(i);
        st.active = if i < active { active - 1 } else { active.min(st.tabs.len() - 1) };
        (st.tab, i == active)
    });
    if was_active {
        let a = ST.with_borrow(|st| st.active);
        load_tab(h, a);
    } else {
        tab_text(tab, 0, "", false);
    }
}

/// Opens `dir` in a window of its own, the way the explorer was started.
fn new_window(dir: &Path) -> std::io::Result<()> {
    let exe = env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--new-window");
    if !dir.as_os_str().is_empty() { cmd.arg(dir); }
    cmd.spawn().map(|_| ())
}

/// Takes tab `i` out of the tab bar into a new explorer window (a drag below or outside the tab bar).
pub(super) fn tab_detach(h: HWND, i: usize) {
    let dir = ST.with_borrow(|st| (st.tabs.len() > 1).then(|| st.tabs.get(i).map(|t| t.dir.clone())).flatten());
    let Some(dir) = dir else { return };
    if let Err(e) = new_window(&dir) {
        warn(h, &tf!("Не удалось открыть новое окно: {}", "Couldn't open a new window: {}", ja: "新しいウィンドウを開けませんでした: {}", pt: "Não foi possível abrir uma nova janela: {}", zh: "无法打开新窗口：{}", es: "No se pudo abrir una ventana nueva: {}", de: "Neues Fenster konnte nicht geöffnet werden: {}", fr: "Impossible d’ouvrir une nouvelle fenêtre : {}", tr: "Yeni pencere açılamadı: {}", tw: "無法開啟新視窗：{}", ko: "새 창을 열 수 없습니다: {}", e));
        return;
    }
    let (tab, was_active) = ST.with_borrow_mut(|st| {
        st.tabs.remove(i);
        let before = st.active;
        st.active = if i < before { before - 1 } else { before.min(st.tabs.len() - 1) };
        (st.tab, i == before)
    });
    if was_active {
        let a = ST.with_borrow(|st| st.active);
        load_tab(h, a);
    } else {
        tab_text(tab, 0, "", false);
    }
}

pub(super) fn tab_select(h: HWND, i: usize) {
    let before = ST.with_borrow(|st| st.active);
    if before == i { return; }
    let scroll = tab_scroll();
    ST.with_borrow_mut(|st| {
        save_tab_scroll(st, scroll);
        st.active = i;
    });
    if !load_tab(h, i) {
        ST.with_borrow_mut(|st| st.active = before);
    }
}

pub(super) fn tab_close(h: HWND) {
    let (count, active) = ST.with_borrow(|st| (st.tabs.len(), st.active));
    if count == 1 {
        unsafe { SendMessageW(h, WM_CLOSE, 0, 0) };
    } else {
        tab_close_at(h, active);
    }
}

/// Closes tab `i` (the last one stays). The listing changes only when the active tab was the one closed.
pub(super) fn tab_close_at(h: HWND, i: usize) {
    let (tab, was_active) = ST.with_borrow_mut(|st| {
        if st.tabs.len() < 2 || i >= st.tabs.len() { return (st.tab, None); }
        st.tabs.remove(i);
        let before = st.active;
        st.active = if i < before { before - 1 } else { before.min(st.tabs.len() - 1) };
        (st.tab, Some(i == before))
    });
    match was_active {
        Some(true) => { let a = ST.with_borrow(|st| st.active); load_tab(h, a); }
        Some(false) => tab_text(tab, 0, "", false),
        None => {}
    }
}

#[cfg(test)]
mod tab_drag_tests {
    use super::{moved_active, parse_tab_move, tab_drop_index};

    #[test]
    fn dropped_tab_lands_in_the_gap_it_was_released_on() {
        assert_eq!(tab_drop_index(0, 0), 0);
        assert_eq!(tab_drop_index(0, 1), 0); // just after itself: no move
        assert_eq!(tab_drop_index(0, 2), 1);
        assert_eq!(tab_drop_index(2, 0), 0);
        assert_eq!(tab_drop_index(2, 2), 2);
        assert_eq!(tab_drop_index(2, 3), 2); // just after itself: no move
        assert_eq!(tab_drop_index(2, 4), 3);
    }

    #[test]
    fn active_tab_stays_active_when_tabs_are_reordered() {
        assert_eq!(moved_active(0, 1, 3), 0);
        assert_eq!(moved_active(2, 0, 3), 1);
        assert_eq!(moved_active(0, 0, 3), 3);
        assert_eq!(moved_active(3, 1, 0), 3);
        assert_eq!(moved_active(1, 1, 2), 2);
        assert_eq!(moved_active(1, 2, 0), 2);
    }

    #[test]
    fn moved_tab_payload_carries_the_slot_and_the_folder() {
        assert_eq!(parse_tab_move("2\0C:\\Users"), Some((2, "C:\\Users".into())));
        assert_eq!(parse_tab_move("0\0shell:MyComputerFolder"), Some((0, "shell:MyComputerFolder".into())));
        assert_eq!(parse_tab_move("x\0C:\\Users"), None);
        assert_eq!(parse_tab_move("1\0"), None);
        assert_eq!(parse_tab_move("C:\\Users"), None);
    }
}

#[test]
fn details_view_restores_exact_top_row_in_both_directions() {
    unsafe {
        InitCommonControlsEx(&INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES });
        let inst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(ptr::null());
        let host = CreateWindowExW(0, w("STATIC").as_ptr(), ptr::null(), WS_POPUP, 0, 0, 300, 220, ptr::null_mut(), ptr::null_mut(), inst, ptr::null());
        assert!(!host.is_null());
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) { unsafe { DestroyWindow(self.0); } }
        }
        let _host = Window(host);
        let list = CreateWindowExW(0, w("SysListView32").as_ptr(), ptr::null(), WS_CHILD | LVS_REPORT | LVS_OWNERDATA, 0, 0, 280, 200, host, ptr::null_mut(), inst, ptr::null());
        assert!(!list.is_null());
        col(list, 0, "Name", 250);
        put(list, LVM_SETITEMCOUNT, 100, 0);
        for row in [15, 27, 15, 0] {
            restore_details_top(list, row);
            assert_eq!(put(list, LVM_GETTOPINDEX, 0, 0), row as isize);
        }
    }
}

#[test]
fn icon_view_restores_vertical_origin() {
    unsafe {
        InitCommonControlsEx(&INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES });
        let inst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(ptr::null());
        let host = CreateWindowExW(0, w("STATIC").as_ptr(), ptr::null(), WS_POPUP, 0, 0, 300, 220, ptr::null_mut(), ptr::null_mut(), inst, ptr::null());
        assert!(!host.is_null());
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) { unsafe { DestroyWindow(self.0); } }
        }
        let _host = Window(host);
        let list = CreateWindowExW(0, w("SysListView32").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | LVS_ICON | LVS_OWNERDATA | LVS_AUTOARRANGE, 0, 0, 280, 200, host, ptr::null_mut(), inst, ptr::null());
        assert!(!list.is_null());
        put(list, LVM_SETICONSPACING, 0, ((80isize) << 16) | 80);
        put(list, LVM_SETITEMCOUNT, 120, 0);
        put(list, LVM_ENSUREVISIBLE, 100, 0);
        let mut down = POINT { x: 0, y: 0 };
        assert_ne!(put(list, LVM_GETORIGIN, 0, &mut down as *mut _ as isize), 0);
        assert!(down.y > 0, "scrolled icon view should report a positive vertical origin, got {}", down.y);

        // Simulate tab switch resetting origin to top, then restore downward and upward.
        put(list, LVM_ENSUREVISIBLE, 0, 0);
        restore_icon_y(list, down.y);
        let mut after = POINT { x: 0, y: 0 };
        assert_ne!(put(list, LVM_GETORIGIN, 0, &mut after as *mut _ as isize), 0);
        assert_eq!(after.y, down.y);

        let mid = down.y / 2;
        restore_icon_y(list, mid);
        let mut after_up = POINT { x: 0, y: 0 };
        assert_ne!(put(list, LVM_GETORIGIN, 0, &mut after_up as *mut _ as isize), 0);
        assert_eq!(after_up.y, mid);
    }
}

pub(super) fn toggle_view(h: HWND) {
    if this_pc(&cur_dir()) && !ui::searching() { return; }
    let on = ST.with_borrow_mut(|st| { st.thumbs = !st.thumbs; st.thumbs });
    THUMBS.store(on, Relaxed);
    let f = thumbs_marker();
    if on {
        if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); }
        let _ = fs::write(&f, "");
    } else {
        let _ = fs::remove_file(&f);
    }
    if on { cancel_dir_sizes(); }
    reload(h); // picks the view's list (details, plain icons or the date-grouped icon list) and lays it out
}

/// Thumbnails (true) or details, whichever is not showing yet.
pub(super) fn set_thumbs(h: HWND, on: bool) { if ST.with_borrow(|st| st.thumbs) != on { toggle_view(h); } }

/// Replaces a ListView's `LVSIL_NORMAL` image list with a fresh `w x h` handle.
/// Calling `ImageList_SetIconSize` in place and passing the same `HIMAGELIST` back to
/// `LVM_SETIMAGELIST` can leave `SysListView32`'s cached icon size stale, clipping zoomed icons (#1111).
pub(super) unsafe fn replace_normal_imagelist(list: HWND, old: isize, w: i32, h: i32) -> isize {
    unsafe {
        let new = ImageList_Create(w, h, ILC_COLOR32, 64, 64) as isize;
        if new == 0 {
            if old != 0 {
                ImageList_SetIconSize(old as _, w, h);
                if !list.is_null() { put(list, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, old); }
            }
            return old;
        }
        if !list.is_null() { put(list, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, new); }
        if old != 0 { ImageList_Destroy(old as _); }
        new
    }
}

/// The thumbnail view at `size` logical pixels (one of THUMB_SIZES), remembered for the next windows.
pub(super) fn set_thumb_size(h: HWND, size: i32) {
    let f = thumb_size_file();
    if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); }
    let _ = fs::write(&f, size.to_string());
    let (px, on, himl, ghiml, main_list, glist) = ST.with_borrow(|st| (ui::sc(size), st.thumbs, st.himl, st.ghiml, st.main_list, st.glist));
    if px != thumb() {
        THUMB_PX.store(px, Relaxed);
        unsafe {
            // Fresh handles force SysListView32 to drop its cached icon size (#1111), and resizing empties both lists.
            let new_himl = replace_normal_imagelist(main_list, himl, px, px);
            let new_ghiml = if ghiml != 0 { replace_normal_imagelist(glist, ghiml, px, px + ui::sc(GROUP_HEAD_PAD)) } else { 0 };
            ST.with_borrow_mut(|st| { st.himl = new_himl; st.ghiml = new_ghiml; });
        }
        viewmode::size_set(size);
        THUMB_ICONS.with_borrow_mut(|m| m.clear()); // the waiting icons went with the pictures, and were the old size
        if on { reload(h); } // the pictures again, at the new size, spaced anew
    }
    if !on { toggle_view(h); }
}

/// Wheel `delta` on top of the `rest` of earlier ones -> (whole notches of 120, new rest). Fine wheels and touchpads send
/// parts of a notch; turning the other way starts again from zero.
pub(super) fn wheel_steps(rest: i32, delta: i32) -> (i32, i32) {
    let sum = if rest.signum() == delta.signum() { rest + delta } else { delta };
    (sum / 120, sum % 120)
}

/// Ctrl+wheel over the icons, as in Explorer: away from you is bigger. The desktop steps through its sizes; a folder goes
/// from details to the small icons and then through the picture sizes, and back.
pub(super) fn zoom(h: HWND, delta: i32) {
    static REST: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
    let (steps, rest) = wheel_steps(REST.load(Relaxed), delta);
    REST.store(rest, Relaxed);
    if steps == 0 { return; }
    if !desk() {
        if this_pc(&cur_dir()) && !ui::searching() { return; } // This PC has no thumbnail view, as with Ctrl+M
        let on = ST.with_borrow(|st| st.thumbs);
        let last = THUMB_SIZES.len() as i32 - 1;
        // -1 = details; otherwise the nearest size step to what is shown now
        let level = if on { THUMB_SIZES.iter().position(|&s| ui::sc(s) >= thumb()).map_or(last, |i| i as i32) } else { -1 };
        let next = (level + steps).clamp(-1, last);
        if next == level { return; }
        if next < 0 { return set_thumbs(h, false); }
        return set_thumb_size(h, THUMB_SIZES[next as usize]);
    }
    let size = (0..steps.unsigned_abs()).fold(desktop_scale(), |s, _| desktop_size_step(s, steps > 0));
    if size != desktop_scale() { set_desktop_scale(size); reload(h); }
}

#[cfg(test)]
pub(super) fn sample_state(dir: &str, names: &[&str]) -> RefCell<State> {
    RefCell::new(State {
        list: ptr::null_mut(), main_list: ptr::null_mut(), glist: ptr::null_mut(), grouped_icons: false, collapsed: 0, hidden: Default::default(), ghiml: 0, tab: ptr::null_mut(), edit: ptr::null_mut(),
        dir: PathBuf::from(dir), labels: vec![],
        rows: names.iter().map(|&n| Row { name: n.into(), dir: false, size: 0, time: 0, icon: -1, thumb: -2, hdr: false, grp: -1 }).collect(),
        thumbs: false, himl: 0, tabs: vec![], active: 0, hist: Hist::default(),
    })
}

#[cfg(test)]
mod address_cmd_tests {
    use super::*;

    #[test]
    fn splits_bare_commands_and_rejects_paths_and_urls() {
        assert_eq!(split_address_cmd("cmd"), Some(("cmd", "")));
        assert_eq!(split_address_cmd("  code .  "), Some(("code", ".")));
        assert_eq!(split_address_cmd("wt -d ."), Some(("wt", "-d .")));
        assert_eq!(split_address_cmd(""), None);
        assert_eq!(split_address_cmd("https://example.com"), None);
        assert_eq!(split_address_cmd("ms-settings:display"), None);
        assert_eq!(split_address_cmd("shell:ControlPanelFolder"), None);
        assert_eq!(split_address_cmd(r"C:\missing\folder"), None);
        assert_eq!(split_address_cmd(r"\\server\share"), None);
    }
}

#[cfg(test)]
mod icon_reentrancy_tests {
    use super::*;

    #[test]
    fn row_icon_drops_borrow_before_resolving() {
        let cell = sample_state(r"C:\Desktop", &["app.lnk"]);
        let idx = row_icon_with(&cell, 0, |_, _| {
            // Simulates a Shell COM message pump re-entering the window proc and borrowing ST mutably.
            assert_eq!(cell.borrow_mut().rows.len(), 1);
            42
        });
        assert_eq!(idx, 42);
        assert_eq!(cell.borrow().rows[0].icon, 42);
        // Subsequent lookup hits cache without invoking resolve again.
        assert_eq!(row_icon_with(&cell, 0, |_, _| panic!("must use cached icon")), 42);
    }

    #[test]
    fn row_icon_ignores_stale_write_after_reentrant_reload() {
        let cell = sample_state(r"C:\Desktop", &["old.lnk"]);
        let idx = row_icon_with(&cell, 0, |_, _| {
            cell.borrow_mut().rows[0].name = "new.lnk".into();
            7
        });
        assert_eq!(idx, 7);
        assert_eq!(cell.borrow().rows[0].icon, -1, "renamed/replaced row must not get stale icon");

        let moved = sample_state(r"C:\Desktop", &["app.lnk"]);
        row_icon_with(&moved, 0, |_, _| {
            moved.borrow_mut().dir = PathBuf::from(r"C:\Other");
            9
        });
        assert_eq!(moved.borrow().rows[0].icon, -1, "different folder must not get stale icon");
    }
}

#[cfg(test)]
mod imagelist_resize_tests {
    use super::*;

    #[test]
    fn replace_normal_imagelist_installs_a_new_handle_with_the_new_size() {
        unsafe {
            let lv = CreateWindowExW(0, w("SysListView32").as_ptr(), ptr::null(), LVS_ICON | LVS_SHAREIMAGELISTS, 0, 0, 100, 100, ptr::null_mut(), ptr::null_mut(), GetModuleHandleW(ptr::null()), ptr::null());
            assert!(!lv.is_null());
            let old = ImageList_Create(64, 64, ILC_COLOR32, 4, 4) as isize;
            assert_ne!(old, 0);
            put(lv, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, old);

            let new = replace_normal_imagelist(lv, old, 128, 128);
            assert_ne!(new, 0);
            assert_ne!(new, old);
            assert_eq!(put(lv, LVM_GETIMAGELIST, LVSIL_NORMAL as usize, 0), new);
            let (mut cx, mut cy) = (0, 0);
            assert_ne!(ImageList_GetIconSize(new as _, &mut cx, &mut cy), 0);
            assert_eq!((cx, cy), (128, 128));

            DestroyWindow(lv);
            ImageList_Destroy(new as _);
        }
    }
}
