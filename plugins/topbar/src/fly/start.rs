//! topbar flyouts: Start: the app list, groups, search scoring and pins.
//! (split out of fly.rs; shares its items through `super::*`).

use super::*;

#[derive(Clone)]
pub(super) struct AppEntry {
    pub(super) name: String,
    pub(super) lower: String,
    pub(super) initials: String,
    pub(super) pinyin: Vec<(String, String)>, // (full pinyin, initials) per reading of a name with Han characters: 音乐 -> yinle/yl, yinyue/yy
    pub(super) path: Vec<u16>,
    pub(super) path_str: String,
    pub(super) is_store: bool,
    pub(super) is_group: bool,
    pub(super) loose: bool,
    pub(super) group: Option<String>, // the folder row it is listed under: its Start menu folder, or Windows Tools
}

/// Pinyin search keys of a name with Han characters: (full pinyin, initials) per reading of every polyphonic character.
/// Empty when the name has no Han characters at all, so other names keep matching by their own letters only.
fn pinyin_keys(name: &str) -> Vec<(String, String)> {
    use pinyin::ToPinyinMulti;
    const MAX: usize = 32; // readings multiply: a sane ceiling for names with many polyphonic characters
    let mut han = false;
    let mut keys: Vec<(String, String)> = vec![(String::new(), String::new())];
    for c in name.chars() {
        let parts: Vec<(String, String)> = if let Some(multi) = c.to_pinyin_multi() {
            han = true;
            let mut v: Vec<(String, String)> = Vec::new();
            for p in multi {
                let plain = p.plain();
                let full = plain.to_string();
                let first = plain.chars().next().map(String::from).unwrap_or_default();
                if !v.iter().any(|x| x.0 == full) {
                    v.push((full, first));
                }
            }
            v
        } else if c.is_ascii_alphanumeric() {
            let lower = c.to_ascii_lowercase().to_string();
            vec![(lower.clone(), lower)]
        } else {
            continue;
        };
        let mut next = Vec::with_capacity((keys.len() * parts.len()).min(MAX));
        'outer: for (full, ini) in &keys {
            for (f, i) in &parts {
                if next.len() >= MAX {
                    break 'outer;
                }
                next.push((format!("{full}{f}"), format!("{ini}{i}")));
            }
        }
        keys = next;
    }
    if han { keys } else { Vec::new() }
}

impl AppEntry {
    pub(super) fn new(name: String, path: Vec<u16>, loose: bool) -> Self {
        let lower = name.to_lowercase();
        let initials: String = lower.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next()).collect();
        let pinyin = pinyin_keys(&name);
        let path_str = wstr(&path);
        let is_store = path_str.starts_with("shell:");
        let is_group = path_str.starts_with(GROUP);
        let group = group_of(&path_str).map(str::to_string);
        Self { name, lower, initials, pinyin, path, path_str, is_store, is_group, loose, group }
    }
}

pub(super) static APPS: Mutex<Vec<AppEntry>> = Mutex::new(Vec::new()); // Start menu shortcuts + precomputed search keys
pub(super) static APPS_GEN: AtomicU64 = AtomicU64::new(0);
pub(super) static LAST_APPS_LOAD: AtomicU64 = AtomicU64::new(0);
pub(super) static APPS_LOADING: AtomicBool = AtomicBool::new(false);
pub(super) static START_HW: AtomicIsize = AtomicIsize::new(0); // current open Start HWND for background worker notifications

/// The names apps go by in the Start menu, once load_apps has read it: by exe path and by store app id (both lower case).
pub(crate) static APP_NAMES: Mutex<Option<(std::collections::HashMap<String, String>, std::collections::HashMap<String, String>)>> = Mutex::new(None);
/// Shortcuts already opened for APP_NAMES: (target exe, has arguments), by .lnk path.
pub(super) static LNK_SEEN: Mutex<Option<std::collections::HashMap<Vec<u16>, (String, bool)>>> = Mutex::new(None);

/// Start's banner: the mod store lives in the search card (rs-launcher), opened on its "mods" page (hotkey id 3).
pub(super) unsafe fn open_store() -> bool {
    let h = FindWindowW(wide("rs_launcher").as_ptr(), null());
    if h.is_null() {
        return false;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    AllowSetForegroundWindow(pid); // the card must take the keyboard
    PostMessageW(h, WM_HOTKEY, 3, 0);
    true
}

// The touch keyboard's own switch: the COM object Windows' tray button uses (an undocumented but long-stable class). Starting
// TabTip.exe again does nothing while it already runs, which is how it sits from boot on (#807).
#[windows::core::interface("37c994e7-432b-4834-a2f7-dce1f13b834b")]
unsafe trait ITipInvocation: windows::core::IUnknown {
    fn toggle(&self, wnd: *mut std::ffi::c_void) -> windows::core::HRESULT;
}

unsafe fn toggle_touch_keyboard() -> bool {
    use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance};
    let clsid = windows::core::GUID::from_u128(0x4ce576fa_83dc_4f88_951c_9d0782b4e376);
    CoCreateInstance::<_, ITipInvocation>(&clsid, None, CLSCTX_LOCAL_SERVER)
        .is_ok_and(|t| t.toggle(GetDesktopWindow()).is_ok())
}

/// The touch keyboard (TabTip), else the classic on-screen keyboard. Windows opens it by itself only for the Explorer shell.
pub fn touch_keyboard() {
    if unsafe { toggle_touch_keyboard() } {
        return;
    }
    let tip = std::env::var_os("CommonProgramFiles").map(|p| std::path::PathBuf::from(p).join(r"microsoft shared\ink\TabTip.exe"));
    let exe = tip.filter(|p| p.is_file()).unwrap_or_else(|| "osk.exe".into());
    let _ = std::process::Command::new(exe).spawn();
}

/// The app list starts under the store banner, or in its place (#352); in the macOS style under the favourites and
/// the list's caption.
pub(super) fn list_y() -> i32 { fav_y() + fav_h() + cap_h() }
/// Where the favourites row would start: under the store banner, or in its place.
pub(super) fn fav_y() -> i32 { if store_on() { 128 } else { 66 } }
/// The mod store's row: WinRust's styles show it unless it is switched off, the macOS style only when asked to.
pub(super) fn store_on() -> bool {
    if crate::mac() { i18n::style::glass_cfg().store } else { crate::opt(crate::Opt::NoStore) == 0 }
}
/// Height of Start's favourites row in the macOS style (0 when it is off, a search is typed, or nothing qualifies).
pub(super) fn fav_h() -> i32 { if fav_on() { fav_full() } else { 0 } }
/// That height with nothing typed, whatever is typed now: Start keeps its size while a search is typed.
fn fav_full() -> i32 { if fav_show() { FAV_H + FAV_ROW * (fav_rows() - 1) } else { 0 } }

// The macOS style's Start: narrower, rows a little lower, the list led by the recent apps under a caption, and a
// column of places and tools at its right while nothing is typed.
/// Start's width in logical px.
pub(super) fn start_w() -> i32 { if crate::mac() { 500 } else { 560 } }
/// One row of the list.
pub(super) fn row_h() -> i32 { if crate::mac() { 36 } else { 40 } }
/// Start's height below its app list.
pub(super) fn foot() -> i32 { if crate::mac() { 72 } else { START_FOOT } }
/// The caption over the list ("Recent", "All apps").
pub(super) fn cap_h() -> i32 { if crate::mac() && QUERY.with_borrow(|q| q.is_empty()) { CAP_H } else { 0 } }
const CAP_H: i32 = 26;
/// Rows of the list the macOS style is as tall as, with nothing typed.
const MAC_ROWS: i32 = 8;
pub(super) const SIDE_W: i32 = 152; // the column of links, from its first pixel to Start's right edge
pub(super) const LINK_H: i32 = 30;
pub(super) const LINK_PAD: i32 = 8; // above the first link and under the last

/// The links at the right of Start, as places in `START_LINKS`: the ones switched on, as many as Start is tall for.
pub(super) fn links() -> Vec<usize> {
    let mut v = i18n::style::start_links(i18n::style::glass_cfg().links);
    v.truncate(((start_h() - fav_y() - fav_full() - foot() - LINK_PAD) / LINK_H).max(0) as usize);
    v
}
/// The column is there in the macOS style while nothing is typed (results take the whole width) and Start is a list.
pub(super) fn links_on() -> bool {
    crate::mac() && i18n::style::glass_cfg().links != 0 && QUERY.with_borrow(|q| q.is_empty()) && !grid()
}
/// Where the app list ends at the right.
fn list_right(w: i32) -> i32 { if links_on() { w - SIDE_W - 8 } else { w - 12 } }

/// Opens a link of the column.
pub(super) unsafe fn link_go(i: usize) {
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::{FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath}};
    let Some(&(_, _, _, _, _, _, to)) = i18n::style::START_LINKS.get(i) else { return };
    match to {
        "!term" => crate::open_terminal(),
        "!run" => crate::run_box(),
        _ => match to.strip_prefix("folder:") {
            // the user's own folder, wherever it was moved to: as a path, so the file manager in use opens it
            Some(name) => {
                let id = match name { "Downloads" => FOLDERID_Downloads, "Documents" => FOLDERID_Documents, "Pictures" => FOLDERID_Pictures, "Music" => FOLDERID_Music, _ => FOLDERID_Videos };
                if let Ok(p) = SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None) {
                    let path = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    open(&wide(&path));
                }
            }
            None => open(&wide(to)),
        },
    }
}

/// Where the recent apps are in Start's list: `n` rows from row `at` on, the first `new` of them newly installed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Seg {
    pub(super) at: usize,
    pub(super) n: usize,
    pub(super) new: usize,
}

/// Which apps open Start's list: the ones installed in the last two weeks and not opened yet, newest first, then the
/// last used. The new ones take at most half of `n` (rounded up), and more when too few were used to fill the rest.
/// Of the shortcuts one installer made in a run (a suite of twenty tools, each within two minutes of the one before)
/// two stand for all.
/// `apps`: (index, installed, last used, launches), times in unix seconds, 0 = unknown. Returns the indices and how
/// many of them are new.
pub(super) fn pick_recent(apps: &[(usize, u64, u64, u32)], now: u64, n: usize) -> (Vec<usize>, usize) {
    const FRESH: u64 = 14 * 24 * 3600;
    let mut new: Vec<_> = apps.iter().filter(|a| a.1 > 0 && now.saturating_sub(a.1) < FRESH && a.2 == 0 && a.3 == 0).collect();
    new.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let (mut last, mut same) = (u64::MAX, 0);
    new.retain(|a| {
        if last.saturating_sub(a.1) > 120 {
            same = 0;
        }
        (last, same) = (a.1, same + 1);
        same <= 2
    });
    let mut used: Vec<_> = apps.iter().filter(|a| a.2 > 0 || a.3 > 0).collect();
    used.sort_by(|a, b| b.2.cmp(&a.2).then(b.3.cmp(&a.3)).then(a.0.cmp(&b.0)));
    new.truncate(n.div_ceil(2).max(n.saturating_sub(used.len())));
    used.truncate(n - new.len());
    (new.iter().chain(&used).map(|a| a.0).collect(), new.len())
}

/// When each Start entry was installed, unix seconds, by its path: a shortcut by the day it was made, a store app by
/// the day its data folder was. Read by load_apps.
static BORN: Mutex<Option<std::collections::HashMap<String, u64>>> = Mutex::new(None);

fn born_of(path: &str) -> u64 {
    let file = if let Some(id) = path.strip_prefix(r"shell:AppsFolder\") {
        let (Some((family, _)), Some(base)) = (id.split_once('!'), std::env::var_os("LOCALAPPDATA")) else { return 0 };
        PathBuf::from(base).join("Packages").join(family)
    } else {
        return 0;
    };
    std::fs::metadata(file).and_then(|m| m.created()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}
/// Rows of favourites: one, and more when more apps are pinned than a row holds.
fn fav_rows() -> i32 { favorites().len().div_ceil(FAV_N).clamp(1, FAV_ROWS) as i32 }
pub(super) const FAV_H: i32 = 104; // the first row, with the room for the hairline under the tiles
pub(super) const FAV_ROW: i32 = 96; // every further row
pub(super) const FAV_N: usize = 6; // tiles in a row
const FAV_ROWS: usize = 4;
pub(super) fn fav_on() -> bool {
    QUERY.with_borrow(|q| q.is_empty()) && fav_show()
}
/// The favourites are part of this Start, whether a search hides them right now or not.
fn fav_show() -> bool {
    crate::mac() && i18n::style::glass_cfg().favorites && !favorites().is_empty()
}

/// Whether favourites lead: the query is empty and no list row was explicitly chosen.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn favorites_lead(query_empty: bool, favorites_visible: bool, chosen: bool) -> bool {
    query_empty && favorites_visible && !chosen
}

/// Whether the macOS-style favourites lead: only until the user chooses a list row explicitly.
pub(super) fn favs_lead() -> bool {
    favorites_lead(QUERY.with_borrow(|q| q.is_empty()), fav_on(), CHOSEN.get())
}
/// Start's quick access in the macOS style: the apps pinned to Start, then the ones opened most. As many rows of
/// six as the settings ask for (two unless changed); more pins than those hold open further rows, up to four
/// (indices into APPS; folders are left out).
pub(super) fn favorites() -> Vec<usize> {
    // asked for on every layout and every pointer move: worked out a few times a second at most
    thread_local! { static LAST: RefCell<(u64, usize, Vec<usize>)> = const { RefCell::new((0, 0, Vec::new())) }; }
    let n = APPS.lock().unwrap().len();
    let now = unsafe { now_ms() };
    if let Some(v) = LAST.with_borrow(|l| (now.saturating_sub(l.0) < 400 && l.1 == n).then(|| l.2.clone())) {
        return v;
    }
    let v = favorites_now();
    LAST.set((now, n, v.clone()));
    v
}

/// What a pinned file is called: a program by the name it goes by (its Start menu name, else what the file says of
/// itself), anything else by its file name.
fn pin_name(p: &str) -> String {
    let stem = std::path::Path::new(p).file_stem().unwrap_or_default().to_string_lossy().to_string();
    let plain: String = stem.chars().take(1).flat_map(char::to_uppercase).chain(stem.chars().skip(1)).collect();
    if !p.to_lowercase().ends_with(".exe") {
        return winrust_common::tables::start_name(&plain).to_owned();
    }
    let exe = p.to_lowercase();
    let known = unsafe { crate::mac::real_name(&exe, null_mut(), "") };
    let known = if known.is_empty() { unsafe { crate::mac::app_name(&exe) } } else { known };
    // a file that only says its own name as it is spelled on disk ("chatgpt") reads better with a capital
    if known.is_empty() || known == stem { plain } else { known }
}

/// A pin that still leads somewhere: a store app, or a file that is there. A shortcut pinned from the dock is gone
/// once it is unpinned there, and its tile would be a name without an icon that opens nothing.
pub(super) fn pin_alive(p: &str) -> bool {
    p.starts_with("shell:") || std::path::Path::new(p).exists()
}

fn favorites_now() -> Vec<usize> {
    let pinned: Vec<String> = lock_pins().all_paths().into_iter().filter(|p| pin_alive(p)).map(str::to_string).collect();
    // names first: looking one up reads the Start menu's name table, which is not to be held together with APPS
    let named: Vec<(Vec<u16>, String)> = pinned.iter().map(|p| (wide(p), pin_name(p))).collect();
    let mut apps = APPS.lock().unwrap();
    // A pin is a Start menu shortcut or any program pinned from the dock ("Add to Start"), which the app list does
    // not hold: those join it here, as they do in the list below. Left out, they never became tiles.
    let mut v: Vec<usize> = named
        .into_iter()
        .map(|(w, name)| {
            apps.iter().position(|a| a.path == w).unwrap_or_else(|| {
                apps.push(AppEntry::new(name, w, false));
                apps.len() - 1
            })
        })
        .collect();
    let stem = |a: &AppEntry| {
        if a.is_store { a.lower.clone() } else { std::path::Path::new(&a.path_str).file_stem().unwrap_or_default().to_string_lossy().to_lowercase() }
    };
    let mut used: Vec<(u32, usize)> = apps
        .iter()
        .enumerate()
        .filter(|(i, a)| i18n::style::glass_cfg().mostused && !a.is_group && !v.contains(i))
        .map(|(i, a)| (crate::uses(&stem(a)), i))
        .filter(|(n, _)| *n > 0)
        .collect();
    used.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let pins = v.len();
    v.extend(used.into_iter().map(|(_, i)| i));
    // one tile per app: a pin and a Start menu shortcut of the same name are the same app here
    let mut seen: Vec<String> = vec![];
    let (mut at, mut kept_pins) = (0, 0usize);
    v.retain(|&i| {
        let pin = at < pins;
        at += 1;
        let n = apps[i].lower.clone();
        let keep = !seen.contains(&n) && { seen.push(n); true };
        kept_pins += (keep && pin) as usize;
        keep
    });
    // the rows the settings ask for, more when the pins need them; the most opened apps fill up what the pins leave.
    // Never so many that the list under them has no room for three apps.
    let px = match BAR_ROOM.get() { 0 => unsafe { pop_room() }, other => other };
    let room = (px as f32 / SCALE.get()) as i32;
    let fit = ((room - fav_y() - FAV_H - CAP_H - row_h() * 3 - foot()) / FAV_ROW + 1).max(1) as usize;
    let want = (i18n::style::glass_cfg().rows as usize).max(kept_pins.div_ceil(FAV_N));
    v.truncate(want.clamp(1, FAV_ROWS.min(fit)) * FAV_N);
    v
}

/// Start's height in logical px: 640, less when that does not fit next to the bar. On 1600x1200 at 175 % (or a bigger
/// scale) the panel began above the top of the screen and the search field was gone (#474). Never under three rows.
pub(super) fn start_h() -> i32 {
    let px = match BAR_ROOM.get() { 0 => unsafe { pop_room() }, other => other }; // next to the bar of another monitor: its room
    let room = (px as f32 / SCALE.get()) as i32;
    if crate::mac() {
        // as tall as its favourites and eight rows under their caption need (ten links fit beside those); the same
        // while a search is typed
        let top = fav_y() + fav_full();
        return room.min(top + CAP_H + MAC_ROWS * row_h() + foot()).max(top + CAP_H + row_h() * 3 + foot());
    }
    room.min(640 + fav_h()).max(list_y() + 40 * 3 + START_FOOT)
}

/// App rows that fit in Start; in the grid, the tiles that fit.
pub(super) fn start_rows() -> usize {
    if grid() {
        return GRID_COLS * ((start_h() - list_y() - foot()) / GRID_H).max(1) as usize;
    }
    rows_in(start_h(), list_y())
}

/// Start as a grid of tiles, like Windows 11's (Settings), while nothing is typed: search results stay a list.
pub(super) fn grid() -> bool {
    crate::opt(crate::Opt::StartGrid) != 0 && QUERY.with_borrow(|q| q.is_empty())
}

/// Apps per step of the arrow keys and the wheel: a row of tiles in the grid, one row of the list.
pub(super) fn start_step() -> usize {
    if grid() { GRID_COLS } else { 1 }
}

/// Whether `app` is listed under the expanded Start folder `open`.
pub(super) fn is_open_folder_child(app: &AppEntry, open: &str) -> bool {
    !app.is_group && !open.is_empty() && group_of(&app.path_str) == Some(open)
}

/// Apps under an expanded Start folder shift right by half an icon (the macOS style's list icon is 24 px).
pub(super) const FOLDER_HALF_ICON: i32 = 12;

/// Where the `i`th row of the macOS style's Start list sits.
pub(super) fn app_rect(w: i32, i: usize) -> RECT {
    if grid() {
        let (c, row, cw) = ((i % GRID_COLS) as i32, (i / GRID_COLS) as i32, (w - 24) / GRID_COLS as i32);
        return r(12 + c * cw, list_y() + row * GRID_H, 12 + (c + 1) * cw, list_y() + (row + 1) * GRID_H);
    }
    r(12, list_y() + row_h() * i as i32, list_right(w), list_y() + row_h() * (i as i32 + 1))
}

/// The furthest Start can scroll: whole rows of tiles in the grid.
pub(super) fn scroll_max() -> usize {
    let st = start_step();
    filtered().len().saturating_sub(start_rows()).div_ceil(st) * st
}

pub(super) fn rows_in(h: i32, top: i32) -> usize {
    ((h - top - foot()) / row_h()).clamp(0, ROWS as i32) as usize
}

// Search results include folders and documents. The last four bytes may start inside a UTF-8 character.
pub(super) fn has_exe_suffix(path: &str) -> bool {
    path.as_bytes().last_chunk::<4>().is_some_and(|tail| tail.eq_ignore_ascii_case(b".exe"))
}

// Shell objects stay on the thread that created them, including on early returns.
struct Apartment(bool);
impl Apartment {
    fn new() -> Self { Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() }) }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 { unsafe { windows::Win32::System::Com::CoUninitialize() }; }
    }
}

fn read_links(entries: &[&[u16]], next: &std::sync::atomic::AtomicUsize) -> Vec<(Vec<u16>, (String, bool))> {
    let _com = Apartment::new();
    // Reuse only the apartment-local factory. Each file gets a fresh shell link.
    use windows::Win32::System::Com::{CoGetClassObject, IClassFactory};
    let factory = unsafe { CoGetClassObject::<IClassFactory>(&ShellLink, CLSCTX_INPROC_SERVER, None) }.ok();
    let mut links = Vec::new();
    // A single slow shell extension must not hold up the other shortcuts behind it.
    while let Some(path) = entries.get(next.fetch_add(1, Relaxed)) {
        let mut args = false;
        let target = unsafe { read_link(path, Some(&mut args), factory.as_ref()) }.to_lowercase();
        links.push((path.to_vec(), (target, args)));
    }
    links
}

/// Background: collects the Start menu shortcuts and precomputes search keys.
pub fn load_apps() {
    if APPS_LOADING.swap(true, Acquire) {
        return;
    }
    fn walk(dir: &std::path::Path, depth: u8, out: &mut Vec<AppEntry>, born: &mut std::collections::HashMap<String, u64>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if depth < 4 && e.file_type().is_ok_and(|t| t.is_dir() || (t.is_symlink() && p.is_dir())) {
                walk(&p, depth + 1, out, born);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk") || x.eq_ignore_ascii_case("appref-ms")) {
                // .appref-ms: a ClickOnce app's Start entry (it has no .lnk, and the Apps folder ids below skip it)
                let name = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
                let entry = AppEntry::new(winrust_common::tables::start_name(&name).to_owned(), wide(&p.to_string_lossy()), false);
                if !entry.lower.contains("uninstall") {
                    // On Windows the directory enumeration already returned these timestamps.
                    if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
                        && let Some(time) = e.metadata().and_then(|m| m.created()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
                        born.insert(entry.path_str.clone(), time.as_secs());
                    }
                    out.push(entry);
                }
            }
        }
    }
    let folder_worker = std::thread::Builder::new().spawn(catalog);
    let mut born = std::collections::HashMap::new();
    let mut v = Vec::new();
    for (var, sub) in [("ProgramData", r"Microsoft\Windows\Start Menu\Programs"), ("APPDATA", r"Microsoft\Windows\Start Menu\Programs")] {
        if let Some(b) = std::env::var_os(var) {
            walk(&PathBuf::from(b).join(sub), 0, &mut v, &mut born);
        }
    }
    let like = crate::opt(crate::Opt::StartAll) == 0;
    // like Windows' Start: a shortcut the Apps folder also lists (by its target) is one entry, under the Apps folder's name
    // ("Magnify.lnk" is "Magnifier"). Only a target that one shortcut alone has: several command prompts all point at cmd.exe
    let mut by_target = std::collections::HashMap::<String, Option<usize>>::new();
    // what each app is called, for the dock: a shortcut's name by the exe it starts (one without arguments first, then
    // the shorter name), a store app's by its app id
    // The Windows-style list needs current targets for deduplication and filtering.
    // The full list uses the previous cache for the dock as before.
    let mut links = LNK_SEEN.lock().unwrap().take().filter(|_| !like).unwrap_or_default();
    // Resolve the shortcuts concurrently with AppsFolder. Avoid creating a thread for every link.
    let missing: Vec<_> = v.iter().map(|a| a.path.as_slice()).filter(|p| !links.contains_key(*p)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let folder = std::thread::scope(|scope| {
        let workers = std::thread::available_parallelism().map_or(1, usize::from).min(12).min(missing.len().div_ceil(8));
        let mut jobs = Vec::new();
        for _ in 1..workers {
            match std::thread::Builder::new().spawn_scoped(scope, || read_links(&missing, &next)) {
                Ok(job) => jobs.push(job),
                Err(_) => break,
            }
        }
        if !missing.is_empty() { links.extend(read_links(&missing, &next)); }
        let folder = folder_worker.map_or_else(|_| catalog(), |job| job.join().unwrap());
        for job in jobs { links.extend(job.join().unwrap()); }
        folder
    });
    {
        let mut exes = std::collections::HashMap::<String, (bool, String)>::new();
        for (i, AppEntry { name, path, .. }) in v.iter().enumerate() {
            let (target, args) = &links[path];
            if like && !target.is_empty() {
                by_target.entry(target.clone()).and_modify(|e| *e = None).or_insert(Some(i));
            }
            if !target.ends_with(".exe") {
                continue;
            }
            let better = exes.get(target).is_none_or(|old| (*args, name.len()) < (old.0, old.1.len()));
            if better {
                exes.insert(target.clone(), (*args, name.clone()));
            }
        }
        let ids = folder.iter().map(|(name, id, _, _)| (id.to_lowercase(), name.clone())).collect();
        *APP_NAMES.lock().unwrap() = Some((exes.into_iter().map(|(k, v)| (k, v.1)).collect(), ids));
    }
    // Store apps (Settings, Calculator, Terminal, Photos...) have no .lnk: the shell's Apps folder lists them
    let have: HashSet<String> = v.iter().map(|a| a.lower.clone()).collect();
    for (name, id, target, time) in folder {
        let ok = id.contains('!') || has_exe_suffix(&id) || id.starts_with("Microsoft.Windows."); // apps, not docs / web links
        if let Some(i) = target.and_then(|t| by_target.get(&t).copied().flatten()) {
            if v[i].name != name {
                let path = v[i].path.clone();
                v[i] = AppEntry::new(name, path, false);
            }
            continue;
        }
        if ok {
            let entry = AppEntry::new(name, wide(&format!(r"shell:AppsFolder\{id}")), false);
            if !have.contains(&entry.lower) && !entry.lower.contains("uninstall") {
                if time > 0 { born.insert(entry.path_str.clone(), time); }
                v.push(entry);
            }
        }
    }
    // the classic panels Windows' own search finds and neither list above has (#307)
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    for (name, file) in [
        (t!("Программы и компоненты", "Programs and Features", ja: "プログラムと機能", pt: "Programas e Recursos", zh: "程序和功能", es: "Programas y características", de: "Programme und Features", fr: "Programmes et fonctionnalités", tr: "Programlar ve Özellikler", tw: "程式和功能"), "appwiz.cpl"),
        (t!("Диспетчер устройств", "Device Manager", ja: "デバイス マネージャー", pt: "Gerenciador de Dispositivos", zh: "设备管理器", es: "Administrador de dispositivos", de: "Geräte-Manager", fr: "Gestionnaire de périphériques", tr: "Aygıt Yöneticisi", tw: "裝置管理員"), "devmgmt.msc"),
        (t!("Управление дисками", "Disk Management", ja: "ディスクの管理", pt: "Gerenciamento de Disco", zh: "磁盘管理", es: "Administración de discos", de: "Datenträgerverwaltung", fr: "Gestion des disques", tr: "Disk Yönetimi", tw: "磁碟管理"), "diskmgmt.msc"),
        (t!("Сетевые подключения", "Network Connections", ja: "ネットワーク接続", pt: "Conexões de Rede", zh: "网络连接", es: "Conexiones de red", de: "Netzwerkverbindungen", fr: "Connexions réseau", tr: "Ağ Bağlantıları", tw: "網路連線"), "ncpa.cpl"),
        (t!("Свойства системы", "System Properties", ja: "システムのプロパティ", pt: "Propriedades do Sistema", zh: "系统属性", es: "Propiedades del sistema", de: "Systemeigenschaften", fr: "Propriétés système", tr: "Sistem Özellikleri", tw: "系統內容"), "sysdm.cpl"),
    ] {
        v.push(AppEntry::new(name.to_string(), wide(&format!(r"{sys}\System32\{file}")), false));
    }
    // with wintools installed, list its programs instead of the ones it replaces
    if std::env::var_os("ProgramFiles").is_some_and(|p| PathBuf::from(p).join(r"wintools\wintools.exe").is_file()) {
        v.retain(|a| !replaced_by_wintools(&a.path_str));
    }
    // what Windows' own Start lists: no manuals, web links, installers or uninstallers; its own tools in one Windows Tools folder
    if like {
        let windir = std::env::var("SystemRoot").unwrap_or_default().to_lowercase();
        v.retain_mut(|a| {
            let shortcut = a.path_str.to_lowercase().ends_with(".lnk");
            let target = if let Some(id) = a.path_str.strip_prefix(r"shell:AppsFolder\") {
                id.to_lowercase()
            } else if shortcut {
                links.get(&a.path).map(|v| v.0.clone()).unwrap_or_default()
            } else {
                a.path_str.to_lowercase()
            };
            match shown_like_windows(a.group.as_deref(), &a.name, &target, &windir, shortcut) {
                Shown::No => false,
                Shown::Tool => { a.group = Some(windows_tools().to_string()); true }
                Shown::App => true,
            }
        });
    }
    *LNK_SEEN.lock().unwrap() = Some(links);
    v.sort_unstable_by(|a, b| a.lower.cmp(&b.lower));
    v.dedup_by(|a, b| a.lower == b.lower);
    // a row for every Start menu folder with several apps in it (#273): "group:<folder>" opens and closes it
    let mut count = std::collections::BTreeMap::<String, u32>::new();
    v.iter().filter_map(|a| a.group.clone()).for_each(|g| *count.entry(g).or_default() += 1);
    v.extend(count.into_iter().filter(|c| c.1 > 1).map(|(g, _)| { let id = wide(&format!("{GROUP}{g}")); AppEntry::new(g, id, false) }));
    v.sort_unstable_by(|a, b| a.lower.cmp(&b.lower));
    // Pre-warm every app icon so opening Start and scrolling down shows icons at once: warming only the first
    // screenful left the rows below it iconless until the worker caught up (a screenshot taken right after
    // scrolling caught blank rows).
    let px = icon_px().max(sc(48)).max(16);
    *BORN.lock().unwrap() = Some(born);
    // Only what was not there before: queueing the whole list again made the first Start after a minute reload every icon
    // and repaint itself whole for each of them, in the middle of its own animation.
    let mut apps = APPS.lock().unwrap();
    let same = apps.len() == v.len() && apps.iter().zip(&v).all(|(a, b)| a.name == b.name && a.path == b.path);
    let had: HashSet<&[u16]> = apps.iter().map(|a| a.path.as_slice()).collect();
    let warm: Vec<Vec<u16>> = v.iter().filter(|a| !a.is_group && !had.contains(a.path.as_slice())).map(|a| a.path.clone()).collect();
    if !same {
        *apps = v;
        APPS_GEN.fetch_add(1, Release);
    }
    drop(apps);
    LAST_APPS_LOAD.store(unsafe { now_ms() }, Relaxed);
    APPS_LOADING.store(false, Release);
    if same {
        return;
    }
    for path in warm {
        enqueue_icon(path, px);
    }
    let hw = START_HW.load(Relaxed);
    if hw != 0 {
        unsafe { PostMessageW(hw as HWND, WM_APP_APPS, 0, 0) };
    }
}

/// A Start entry of a Microsoft program that wintools stands in for.
pub(super) fn replaced_by_wintools(path: &str) -> bool {
    let p = path.to_lowercase();
    ["microsoft.windowscalculator_", "microsoft.windowsnotepad_", "microsoft.zunemusic_", r"\devmgmt.msc", r"\diskmgmt.msc", r"\notepad.lnk", r"\calculator.lnk", r"\registry editor.lnk", r"\event viewer.lnk", r"\windows media player legacy.lnk"]
        .iter()
        .any(|x| p.contains(x))
}

/// The Start menu folder a shortcut sits in (the first one below "Programs").
pub(super) fn group_of(path: &str) -> Option<&str> {
    path.split_once(r"\Start Menu\Programs\")?.1.split_once('\\').map(|p| p.0)
}

/// What Windows' own Start does with an entry of the list.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Shown {
    App,
    Tool, // one of Windows' own tools: in the Windows Tools folder, as Windows 11 keeps them
    No,   // a manual, web link, installer or uninstaller: Windows' Start does not list it
}

/// The folder row Windows 11 has in place of Administrative Tools, Accessories, System Tools and Windows PowerShell.
pub(super) fn windows_tools() -> &'static str {
    t!("Инструменты Windows", "Windows Tools", ja: "Windows ツール", pt: "Ferramentas do Windows", zh: "Windows 工具", es: "Herramientas de Windows", de: "Windows-Tools", fr: "Outils Windows", tr: "Windows Araçları", tw: "Windows 工具", ko: "Windows 도구")
}

/// How Windows' own Start shows an entry. `folder`: its Start menu folder (None at the top), `target`: what it opens, in lower
/// case (the Apps folder id when it has no shortcut, "" when the shortcut names no file), `windir`: %SystemRoot% in lower case,
/// `shortcut`: the entry is a .lnk of the Start menu folders.
pub(super) fn shown_like_windows(folder: Option<&str>, name: &str, target: &str, windir: &str, shortcut: bool) -> Shown {
    const TOOLS: [&str; 7] = ["administrative tools", "accessories", "system tools", "windows powershell", "windows accessories", "windows administrative tools", "windows system"];
    const NOT_APPS: [&str; 16] = ["txt", "rtf", "pdf", "chm", "hlp", "htm", "html", "md", "doc", "docx", "xps", "log", "ini", "nfo", "msi", "url"];
    let folder = folder.map(str::to_lowercase);
    if folder.as_deref().is_some_and(|f| f == "startup" || f == "maintenance") {
        return Shown::No;
    }
    let t = target.trim_matches('"');
    let file = t.rsplit(['\\', '/']).next().unwrap_or(t);
    let doc = file.rsplit_once('.').is_some_and(|(_, ext)| NOT_APPS.contains(&ext));
    if t.starts_with("http://") || t.starts_with("https://") || doc || file.starts_with("unins") {
        return Shown::No; // unins000.exe, uninstall.exe, uninst.exe
    }
    if (folder.is_none() && name.eq_ignore_ascii_case("Administrative Tools")) || t == "microsoft.windows.administrativetools" {
        return Shown::No; // the shortcut and the Apps folder item for the folder that the Windows Tools row stands for
    }
    if folder.as_deref().is_some_and(|f| TOOLS.contains(&f)) {
        return Shown::Tool; // the old folders of Windows' tools
    }
    // Windows' programs the Apps folder lists without any shortcut (Services, Print Management, the Control Panel items), by
    // path or by its known-folder ids (System32, SysWOW64, Windows). A shortcut keeps its place: a Visual Studio prompt is cmd.exe,
    // WSL and Windows Sandbox sit in the Windows folder too, and Windows' Start lists them as apps.
    const WIN_IDS: [&str; 3] = [r"{1ac14e77-02e7-4e5d-b744-2eb1ae5198b7}\", r"{d65231b0-b2f1-4857-a4ce-a8e7c6ea7d27}\", r"{f38bf404-1d43-42f2-9305-67de0b28fc23}\"];
    let in_windir = !windir.is_empty() && t.strip_prefix(windir).is_some_and(|r| r.starts_with('\\'));
    if !shortcut && (in_windir || WIN_IDS.iter().any(|i| t.starts_with(i))) {
        return Shown::Tool;
    }
    Shown::App
}

/// The file an Apps folder item of a desktop app opens, in lower case: its id is that path, often below a known folder
/// ("{6D809377-6AF0-444B-8957-A3773F02200E}\VideoLAN\VLC\vlc.exe" is in Program Files). None for packaged apps and AUMIDs.
#[cfg(test)]
pub(super) fn apps_folder_target(id: &str) -> Option<String> {
    folder_target(id, &mut Default::default())
}

fn folder_target(id: &str, roots: &mut std::collections::HashMap<String, String>) -> Option<String> {
    if id.get(1..3) == Some(r":\") {
        return Some(id.to_lowercase());
    }
    let (guid, rest) = id.strip_prefix('{')?.split_once(r"}\")?;
    let base = if let Some(base) = roots.get(guid) { base } else { unsafe {
        use windows::Win32::{System::Com::{CLSIDFromString, CoTaskMemFree}, UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath}};
        let g = CLSIDFromString(windows::core::PCWSTR(wide(&format!("{{{guid}}}")).as_ptr())).ok()?;
        let p = SHGetKnownFolderPath(&g, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        roots.entry(guid.to_string()).or_insert(s?)
    }};
    Some(format!(r"{base}\{rest}").to_lowercase())
}

/// The list with nothing typed: `first` (the pinned apps), then loose apps and folders A to Z; the open folder's apps under it.
/// `keys[i]`: (the folder entry i is listed under, the folder whose row entry i is).
pub(super) fn grouped(keys: &[(Option<&str>, Option<&str>)], first: Vec<usize>, open: &str) -> Vec<usize> {
    let has_row = |g: &str| keys.iter().any(|k| k.1 == Some(g));
    let mut v = first;
    let pinned = v.len();
    for i in 0..keys.len() {
        if v[..pinned].contains(&i) || keys[i].0.is_some_and(has_row) {
            continue;
        }
        v.push(i);
        if let Some(g) = keys[i].1.filter(|g| *g == open) {
            let own: Vec<usize> = (0..keys.len()).filter(|&k| keys[k].0 == Some(g) && !v[..pinned].contains(&k)).collect();
            v.extend(own);
        }
    }
    v
}

// Resolve package dates and shortcut aliases while the Start Menu folders are still being read.
fn catalog() -> Vec<(String, String, Option<String>, u64)> {
    let _com = Apartment::new();
    let mut roots = Default::default();
    apps_folder().into_iter().map(|(name, id)| {
        let target = folder_target(&id, &mut roots);
        let time = if id.contains('!') { born_of(&format!(r"shell:AppsFolder\{id}")) } else { 0 };
        (name, id, target, time)
    }).collect()
}

/// (display name, app id) of everything in the shell's Apps folder (what the Windows Start menu lists). Shared with the
/// search card, which finds Store apps by the same list.
pub fn apps_folder() -> Vec<(String, String)> {
    winrust_common::apps::apps_folder()
}

/// Zero-allocation scorer on precomputed lowercase name and word initials (the search card ranks apps with it too).
pub(super) use winrust_common::apps::score_pre;

/// How well an app name matches the query (both lower-case): 0 the name starts with it, 1 a word does, 2 the word
/// initials do ("vsc" = Visual Studio Code), 3 it is somewhere inside; None = no match.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn score(name: &str, q: &str) -> Option<u8> {
    let initials: String = name.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next()).collect();
    score_pre(name, &initials, q, q.chars().count())
}

pub(super) fn pin_file() -> PathBuf {
    appdata_file("topbar-start.txt")
}

pub(super) fn pinned_load() {
    let next = std::fs::read_to_string(pin_file())
        .map(|s| crate::start_pins::PinLayout::parse_with_default(&s, default_group_name()))
        .unwrap_or_default();
    let mut g = lock_pins();
    if *g != next {
        *g = next;
        PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
    }
}

pub(super) fn save_pins(layout: &crate::start_pins::PinLayout) {
    PINNED_GEN.set(PINNED_GEN.get().wrapping_add(1));
    let _ = std::fs::write(pin_file(), layout.serialize());
}

pub fn start_pinned(path: &str) -> bool {
    lock_pins().contains(path)
}

/// Files dropped on the open Start panel are added to it; the panel stays open and the new row pulses.
pub(super) unsafe fn on_files(hw: HWND, hd: HDROP) {
    let n = DragQueryFileW(hd, u32::MAX, null_mut(), 0);
    let mut added = vec![];
    for i in 0..n {
        let len = DragQueryFileW(hd, i, null_mut(), 0) as usize;
        let mut b = vec![0u16; len + 1];
        DragQueryFileW(hd, i, b.as_mut_ptr(), b.len() as u32);
        let path = String::from_utf16_lossy(&b[..len]);
        if start_pin(&path) {
            added.push(std::path::Path::new(&path).file_stem().unwrap_or_default().to_string_lossy().to_string());
        }
    }
    DragFinish(hd);
    note(&match added.len() {
        0 => t!("Уже в Пуске", "Already in Start", ja: "すでにスタートにあります", pt: "Já está no Iniciar", zh: "已在开始菜单中", es: "Ya está en Inicio", de: "Bereits im Start", fr: "Déjà dans Démarrer", tr: "Zaten Başlat'ta", tw: "已在開始功能表中").to_string(),
        1 => winrust_common::tf!("Added to Start: {}", "Added to Start: {}", tw: "已將「{}」釘選到「開始」", added[0]),
        n => winrust_common::tf!("Added {n} items to Start", "Added {n} items to Start", tw: "已將 {n} 個項目釘選到「開始」"),
    });
    KillTimer(hw, 6);
    InvalidateRect(hw, null(), 0);
    force_fg(hw); // active again, so a later click elsewhere closes it as usual
}

/// Adds the app to the Start panel unless it is already there (a drop on the Start button). true = it was added.
pub fn start_pin(path: &str) -> bool {
    let added = {
        let mut layout = lock_pins();
        let added = layout.pin(path);
        if added {
            save_pins(&layout);
        }
        added
    };
    if added {
        JUST.set((path.to_string(), unsafe { now_ms() }));
    }
    added
}

/// Adds the app to the Start panel, or removes it when it is already there.
pub fn start_toggle(path: &str) {
    let empty_now = {
        let mut layout = lock_pins();
        layout.toggle(path);
        save_pins(&layout);
        layout.is_empty()
    };
    sync_start_after_pin_change(empty_now);
}

pub(super) fn loose_worker() -> &'static (Mutex<Option<(u64, String, isize)>>, Condvar) {
    LOOSE_WORK.get_or_init(|| {
        let pair = (Mutex::new(None), Condvar::new());
        std::thread::spawn(|| {
            let rs = PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join(r"rs-search\rs.exe");
            let (lock, cvar) = LOOSE_WORK.get().unwrap();
            let mut last_done = 0u64;
            loop {
                let (gen_, q, hw) = {
                    let mut g = lock.lock().unwrap();
                    loop {
                        if let Some((gn, ref qs, h)) = *g {
                            if gn != last_done {
                                break (gn, qs.clone(), h);
                            }
                        }
                        g = cvar.wait(g).unwrap();
                    }
                };
                // Debounce 150ms: if another keystroke arrives during the wait, wake up and restart on the newer query.
                let (g, _) = cvar.wait_timeout_while(lock.lock().unwrap(), std::time::Duration::from_millis(150), |req| {
                    req.as_ref().is_none_or(|(gn, ..)| *gn == gen_)
                }).unwrap();
                if g.as_ref().is_some_and(|(gn, ..)| *gn != gen_) {
                    continue;
                }
                drop(g);
                last_done = gen_;
                if q.chars().count() < 2 || !rs.is_file() {
                    continue;
                }
                // straight to the service's pipe: no rs.exe process per query (and no full disk scan when the service is down)
                let mut found = winrust_common::search::ask_all(&q);
                // like Windows' Start: no loose .exe (every app folder's helpers), only the desktop's shortcuts (#610)
                if crate::opt(crate::Opt::StartAll) == 0 {
                    found.retain(|p| p.to_lowercase().ends_with(".lnk"));
                }
                if EXE_GEN.load(Relaxed) != gen_ {
                    continue;
                }
                // the folders the Start shortcuts' programs run from: an .exe in there is a helper (OutlookUriLauncher.exe), no app
                let windir = std::env::var("SystemRoot").unwrap_or_default();
                let app_dirs = APP_NAMES.lock().unwrap().as_ref().map(|(exes, _)| crate::loose::app_dirs(exes.keys().map(String::as_str), &windir)).unwrap_or_default();
                let mut apps = APPS.lock().unwrap();
                apps.retain(|a| !a.loose);
                // one row per name, no build output or temp copies, no app's helpers, nothing Start already lists under that name
                let listed: Vec<&str> = apps.iter().map(|a| a.lower.as_str()).collect();
                let picked: Vec<(String, Vec<u16>)> = crate::loose::pick(&found, &listed, &app_dirs, 12).into_iter().map(|(n, p)| (n, wide(p))).collect();
                let added = !picked.is_empty();
                for (name, w) in picked {
                    apps.push(AppEntry::new(name, w, true));
                }
                drop(apps);
                if added {
                    APPS_GEN.fetch_add(1, Release);
                    if START_HW.load(Relaxed) == hw {
                        unsafe { PostMessageW(hw as HWND, WM_APP_APPS, 0, 0) };
                    }
                }
            }
        });
        pair
    })
}

/// Programs that have no Start menu shortcut (a loose loliland.exe): asks rust-search for .exe files matching what is typed
/// and adds them to the app list, where the normal ranking picks them up. Debounced on a single worker thread; never blocks UI.
pub(super) fn find_loose_exes(hw: HWND) {
    let q = QUERY.with_borrow(|q| q.trim().to_string());
    let gen_ = EXE_GEN.fetch_add(1, Relaxed) + 1;
    if q.chars().count() < 2 {
        return;
    }
    let (lock, cvar) = loose_worker();
    *lock.lock().unwrap() = Some((gen_, q, hw as isize));
    cvar.notify_one();
}

const WINDOWS_RECENT_MAX: usize = 6;

thread_local! {
    // Explicit Start launches only. In-memory so switching off or restarting the bar clears this history.
    static WINDOWS_RECENT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn clear_windows_recent() {
    WINDOWS_RECENT.with_borrow_mut(Vec::clear);
}

pub(super) fn note_windows_recent(path: &str) {
    if crate::mac() || crate::start_recent_layout() == crate::StartRecentLayout::Off {
        return;
    }
    WINDOWS_RECENT.with_borrow_mut(|recent| push_windows_recent(recent, path));
}

fn push_windows_recent(recent: &mut Vec<String>, path: &str) {
    let path = path.to_lowercase();
    recent.retain(|p| *p != path);
    recent.insert(0, path);
    recent.truncate(32); // keep alternatives if some are already pinned or no longer in the app list
}

/// Do not remember document/folder shortcuts when the optional unfiltered Start list is enabled.
pub(super) unsafe fn note_windows_recent_launch(app: &AppEntry) {
    if crate::mac() || crate::start_recent_layout() == crate::StartRecentLayout::Off || app.loose || !windows_recent_candidate(app) {
        return;
    }
    if !app.is_store && app.path_str.to_ascii_lowercase().ends_with(".lnk") {
        let target = crate::lnk_target(&app.path);
        if !target.ends_with(".exe") {
            return;
        }
    }
    note_windows_recent(&app.path_str);
}

fn windows_recent_candidate(app: &AppEntry) -> bool {
    let p = app.path_str.to_ascii_lowercase();
    !app.is_group && (app.is_store || p.ends_with(".exe") || p.ends_with(".lnk") || p.ends_with(".appref-ms"))
}

fn select_windows_recent(history: &[String], eligible: impl Fn(&str) -> Option<usize>) -> Vec<usize> {
    history.iter().filter_map(|path| eligible(path)).take(WINDOWS_RECENT_MAX).collect()
}

/// Prepend Recent to the visible list while keeping All complete, so all row actions share the same indices.
fn windows_recent(all: Vec<usize>) -> (Vec<usize>, Seg) {
    if crate::start_recent_layout() == crate::StartRecentLayout::Off || !QUERY.with_borrow(|q| q.is_empty()) {
        return (all, Seg { at: 0, n: 0, new: 0 });
    }
    if WINDOWS_RECENT.with_borrow(Vec::is_empty) {
        return (all, Seg { at: 0, n: 0, new: 0 });
    }
    let pinned_key = |p: &str| std::path::Path::new(p).file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    let pins = if crate::opt(crate::Opt::NoStartPins) == 0 {
        lock_pins().all_paths().into_iter().map(|p| (p.to_lowercase(), pinned_key(p))).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let apps = lock_apps();
    let mut head = WINDOWS_RECENT.with_borrow(|history| select_windows_recent(history, |path| {
        apps.iter().position(|app| {
            !app.loose && (app.path_str.eq_ignore_ascii_case(path) || (!app.path_str.is_ascii() && app.path_str.to_lowercase() == path))
                && windows_recent_candidate(app)
                && !pins.iter().any(|(p, n)| p == path || n == &app.lower)
        })
    }));
    let seg = Seg { at: 0, n: head.len(), new: 0 };
    head.extend(all);
    (head, seg)
}

#[cfg(test)]
mod windows_recent_tests {
    use super::*;

    #[test]
    fn explicit_launches_are_case_folded_most_recent_first_and_bounded() {
        let mut history = vec![];
        for i in 0..40 {
            push_windows_recent(&mut history, &format!("App{i}.exe"));
        }
        push_windows_recent(&mut history, "APP20.EXE");
        assert_eq!(&history[..3], &["app20.exe", "app39.exe", "app38.exe"]);
        assert_eq!(history.len(), 32);
        assert_eq!(history.iter().filter(|p| *p == "app20.exe").count(), 1);
        history.clear();
        assert!(select_windows_recent(&history, |_| Some(1)).is_empty());
    }

    #[test]
    fn recent_limits_to_six_eligible_entries_and_keeps_all_unchanged() {
        let history = (0..12).map(|i| i.to_string()).collect::<Vec<_>>();
        let recent = select_windows_recent(&history, |p| {
            p.parse::<usize>().ok().filter(|n| ![0, 2, 4].contains(n))
        });
        assert_eq!(recent, [1, 3, 5, 6, 7, 8]); // stale/grouped/pinned exclusions don't consume a slot
        let all = (0..12).collect::<Vec<_>>();
        let prefix_len = recent.len();
        let combined = recent.into_iter().chain(all.iter().copied()).collect::<Vec<_>>();
        assert_eq!(combined[prefix_len..], all);
    }
}

pub(super) fn filtered() -> Vec<usize> {
    let (mut all, mut seg) = filtered_all();
    if !crate::mac() {
        (all, seg) = windows_recent(all);
    }
    if !(crate::mac() && i18n::style::glass_cfg().favorites) || !QUERY.with_borrow(|q| q.is_empty()) {
        SEG.set(seg);
        return all;
    }
    // the macOS style shows the favourites as tiles over the list: the list does not repeat them
    let fav = favorites();
    let a = APPS.lock().unwrap();
    let names: Vec<&str> = fav.iter().filter_map(|&i| a.get(i).map(|x| x.lower.as_str())).collect();
    let keep: Vec<bool> = all.iter().map(|&i| a.get(i).is_none_or(|x| !names.contains(&x.lower.as_str()))).collect();
    // the recent apps move up by the rows that went from before them, and lose the ones that went from among them
    let kept = |from: usize, to: usize| keep[from.min(keep.len())..to.min(keep.len())].iter().filter(|k| **k).count();
    SEG.set(Seg { at: kept(0, seg.at), n: kept(seg.at, seg.at + seg.n), new: kept(seg.at, seg.at + seg.new) });
    all.into_iter().zip(keep).filter(|k| k.1).map(|k| k.0).collect()
}

/// The list as WinRust shows it: what matches the typed text, or the pinned apps and then the rest.
fn filtered_all() -> (Vec<usize>, Seg) {
    let cfg = i18n::style::glass_cfg();
    let recent = if crate::mac() { cfg.recent as usize } else { 0 };
    let key = (QUERY_GEN.get(), APPS_GEN.load(Acquire), PINNED_GEN.get(), OPEN_GROUP_GEN.get(), crate::RECENT_GEN.load(Relaxed) << 8 | (recent as u64) << 1 | cfg.favorites as u64);
    if let Some(cached) = FILTER_CACHE.with_borrow(|c| c.as_ref().filter(|(k, ..)| *k == key).map(|(_, v, seg)| (v.clone(), *seg))) {
        return cached;
    }
    let q = QUERY.with_borrow(|q| q.to_lowercase());
    // the tiles over the list are not recent apps a second time (asked for before APPS is held: it takes it too)
    let tiles = if recent > 0 && q.is_empty() && cfg.favorites { favorites() } else { vec![] };
    let mut seg = Seg { at: 0, n: 0, new: 0 };
    let mut apps = lock_apps();
    let res: Vec<usize> = if q.is_empty() {
        // Windows Start renders pinned apps in its dedicated Pinned grid above All; macOS/Oxid Start keeps them at the top of the list.
        let v: Vec<usize> = if crate::mac() {
            lock_pins()
                .all_paths()
                .into_iter()
                .filter(|p| pin_alive(p))
                .map(|p| {
                    let w = wide(p);
                    apps.iter().position(|a| a.path == w).unwrap_or_else(|| {
                        apps.push(AppEntry::new(pin_name(p), w, false));
                        apps.len() - 1
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        let keys: Vec<(Option<&str>, Option<&str>)> = apps.iter().map(|a| (a.group.as_deref(), a.path_str.strip_prefix(GROUP))).collect();
        let mut v = v;
        if recent > 0 {
            // the macOS style: the recent apps lead the list, after what is pinned
            let taken: Vec<&str> = v.iter().chain(&tiles).filter_map(|&i| apps.get(i).map(|a| a.lower.as_str())).collect();
            let born = BORN.lock().unwrap();
            let known: Vec<(usize, u64, u64, u32)> = apps
                .iter()
                .enumerate()
                .filter(|(_, a)| !a.is_group && !taken.contains(&a.lower.as_str()))
                .map(|(i, a)| {
                    let name = if a.is_store { a.lower.clone() } else { std::path::Path::new(&a.path_str).file_stem().unwrap_or_default().to_string_lossy().to_lowercase() };
                    (i, born.as_ref().and_then(|b| b.get(&a.path_str)).copied().unwrap_or(0), crate::last_used(&name), crate::uses(&name))
                })
                .collect();
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let (first, new) = pick_recent(&known, now, recent);
            seg = Seg { at: v.len(), n: first.len(), new };
            v.extend(first);
        }
        grouped(&keys, v, &lock_open_group())
    } else {
        // typed in the wrong layout: those matches come after the direct ones
        let fq = flip_layout(&q);
        let q_chars = q.chars().count();
        let fq_chars = fq.chars().count();
        let same_layout = fq == q;
        let mut v: Vec<(u8, u32, u8, usize)> = winrust_common::usage::with(|usage_map| apps
            .iter()
            .enumerate()
            .filter(|(_, a)| !a.is_group)
            .filter_map(|(i, a)| {
                // a Chinese name's pinyin (full and initials) matches after its own letters
                let s = score_pre(&a.lower, &a.initials, &q, q_chars)
                    .or_else(|| a.pinyin.iter().filter_map(|(full, ini)| score_pre(full, ini, &q, q_chars)).min().map(|s| s + 4))
                    .or_else(|| if same_layout { None } else { score_pre(&a.lower, &a.initials, &fq, fq_chars).map(|s| s + 4) })?;
                let u = usage_map.get(&a.lower).copied().unwrap_or(0);
                Some((winrust_common::apps::rank_level(s), u32::MAX - u, s, i))
            })
            .collect());
        v.sort_unstable(); // kind of match (rank_level), then most launched, then best match, then alphabetical (the list is sorted by name)
        v.into_iter().map(|x| x.3).collect()
    };
    FILTER_CACHE.set(Some((key, res.clone(), seg)));
    (res, seg)
}

/// The row the arrows pick. With no explicit selection, Down starts at the first row and Up at the last;
/// otherwise they move by a list row or grid row and clamp to the available entries.
pub(super) fn arrow_row(chosen: Option<usize>, down: bool, step: usize, n: usize) -> usize {
    debug_assert!(step > 0);
    debug_assert!(n > 0);
    match chosen {
        None if down => 0,
        None => (n - 1) / step * step,
        Some(i) if down => i.saturating_add(step).min(n - 1),
        Some(i) => i.saturating_sub(step),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum EnterHover {
    App(usize),
    Favorite(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum EnterTarget {
    Row(usize),
    Favorite(usize),
}

/// Enter follows a live hover when the pointer is inside Start, then the selected row; favorites are the untouched default.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn enter_choice(pointer_inside: bool, hover: Option<EnterHover>, chosen: bool, selected: usize, first_favorite: Option<usize>) -> EnterTarget {
    if pointer_inside {
        match hover {
            Some(EnterHover::App(i)) => return EnterTarget::Row(i),
            Some(EnterHover::Favorite(i)) => return EnterTarget::Favorite(i),
            None => {}
        }
    }
    if !chosen {
        if let Some(i) = first_favorite {
            return EnterTarget::Favorite(i);
        }
    }
    EnterTarget::Row(selected)
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    #[test]
    fn first_down_selects_first_row() {
        assert_eq!(arrow_row(None, true, 1, 5), 0);
    }

    #[test]
    fn first_up_selects_last_grid_row() {
        assert_eq!(arrow_row(None, false, 2, 5), 4);
    }

    #[test]
    fn arrows_move_by_step_and_clamp() {
        assert_eq!(arrow_row(Some(0), true, 2, 5), 2);
        assert_eq!(arrow_row(Some(4), true, 2, 5), 4);
        assert_eq!(arrow_row(Some(1), false, 2, 5), 0);
    }

    #[test]
    fn favourites_lead_only_until_selection_or_search() {
        assert!(favorites_lead(true, true, false));
        assert!(!favorites_lead(true, true, true));
        assert!(!favorites_lead(false, true, false));
        assert!(!favorites_lead(true, false, false));
    }

    #[test]
    fn enter_prefers_hover_over_default_or_keyboard_selection() {
        assert_eq!(enter_choice(true, Some(EnterHover::App(3)), false, 0, Some(8)), EnterTarget::Row(3));
        assert_eq!(enter_choice(true, Some(EnterHover::Favorite(4)), true, 2, None), EnterTarget::Favorite(4));
        assert_eq!(enter_choice(false, Some(EnterHover::App(3)), false, 2, Some(8)), EnterTarget::Favorite(8));
    }

    #[test]
    fn enter_uses_keyboard_selection_before_default_favorite() {
        assert_eq!(enter_choice(false, None, true, 2, Some(8)), EnterTarget::Row(2));
        assert_eq!(enter_choice(false, None, false, 0, Some(8)), EnterTarget::Favorite(8));
        assert_eq!(enter_choice(false, None, false, 0, None), EnterTarget::Row(0));
    }
}

#[cfg(test)]
mod pinyin_tests {
    use super::*;

    fn has(name: &str, full: &str, ini: &str) -> bool {
        pinyin_keys(name).iter().any(|(f, i)| f == full && i == ini)
    }

    #[test]
    fn han_names_get_full_pinyin_and_initials() {
        let keys = pinyin_keys("微信");
        assert_eq!(keys[0], ("weixin".to_string(), "wx".to_string())); // the common reading comes first
        assert!(keys.contains(&("weixin".to_string(), "wx".to_string())));
        assert!(has("音乐", "yinyue", "yy"));
        assert!(has("音乐", "yinle", "yl"));
        assert!(has("重庆", "chongqing", "cq"));
        assert!(has("银行", "yinhang", "yh"));
        assert!(has("QQ音乐", "qqyinyue", "qqyy"));
        assert!(has("WPS 文字", "wpswenzi", "wpswz"));
    }

    #[test]
    fn names_without_han_get_no_pinyin_keys() {
        assert!(pinyin_keys("Visual Studio Code").is_empty());
        assert!(pinyin_keys("7-Zip").is_empty());
    }

    #[test]
    fn pinyin_matches_by_score_pre() {
        let (full, ini) = &pinyin_keys("微信")[0];
        assert_eq!(score_pre(full, ini, "weixin", 6), Some(0));
        assert_eq!(score_pre(full, ini, "wx", 2), Some(2));
        assert_eq!(score_pre(full, ini, "xin", 3), Some(3));
    }
}
