//! rust-explorer: the icons of the file list. An icon that only the disk can tell (a program, a shortcut, a folder with its own
//! picture) is read by a background thread; the row shows the general icon of its type until then, so drawing never waits.

use super::*;
use std::collections::HashMap;
use std::sync::{OnceLock, mpsc};

pub(super) const WM_ICON: u32 = WM_APP + 15; // worker -> window: wp = Box<Found>
/// `Row.icon` of a row whose icon the worker is reading (-1 = nobody asked yet).
pub(super) const ICON_ASKED: i32 = -2;

/// One row's icon: the folder and row it was asked for, and the index in the system image list.
pub(super) struct Found { dir: PathBuf, i: usize, name: String, is_dir: bool, icon: i32 }

type Ask = (u32, isize, PathBuf, usize, String, bool); // era (GEN), window, then the row as in `Found`

thread_local! {
    static BY_TYPE: RefCell<HashMap<String, i32>> = RefCell::new(HashMap::new()); // ".txt" -> icon, "\\" -> folder; forgotten on every load
    static BEFORE: RefCell<HashMap<String, i32>> = RefCell::new(HashMap::new()); // the folder's icons before a reload, by row name
}

/// The part of a file name its type icon depends on, as the shell sees it: ".gitignore" is all extension.
fn suffix(name: &str) -> String {
    let file = name.rsplit('\\').next().unwrap_or(name);
    file.rfind('.').map_or_else(String::new, |i| file[i..].to_lowercase())
}

/// Whether the icon may differ from the general one of its type, so that the disk has to be asked.
fn needs_disk(name: &str, is_dir: bool) -> bool {
    is_dir || own_icon_type(suffix(name).trim_start_matches('.'))
}

/// The icon every file of this type has; no disk access.
fn type_icon(name: &str, is_dir: bool) -> i32 {
    let key = if is_dir { "\\".to_string() } else { suffix(name) };
    if let Some(i) = BY_TYPE.with_borrow(|m| m.get(&key).copied()) { return i; }
    let icon = general_icon(&if is_dir { "x".to_string() } else { format!("x{key}") }, is_dir);
    BY_TYPE.with_borrow_mut(|m| m.insert(key, icon));
    icon
}

/// What to draw for row `i` (its icon is not known yet) right now. Call without ST borrowed (#722).
pub(super) fn icon_soon(h: HWND, dir: &Path, i: usize, name: &str, is_dir: bool) -> i32 {
    let general = type_icon(name, is_dir);
    if !needs_disk(name, is_dir) {
        store_row_icon(dir, i, name, is_dir, general);
        return general;
    }
    // asked once: the row is marked, and unmarked by forget_asked when the rows are replaced
    if mark_asked(dir, i, name) && !ask((GEN.load(Relaxed), h as isize, dir.to_path_buf(), i, name.to_string(), is_dir)) {
        let icon = icon_of(&dir.join(name), is_dir); // no worker
        store_row_icon(dir, i, name, is_dir, icon);
        return icon;
    }
    BEFORE.with_borrow(|m| m.get(name).copied()).unwrap_or(general)
}

fn mark_asked(dir: &Path, i: usize, name: &str) -> bool {
    ST.with(|c| c.try_borrow_mut().is_ok_and(|mut st| {
        if st.dir != dir { return false; }
        st.rows.get_mut(i).filter(|r| r.name == name && r.icon == -1).map(|r| r.icon = ICON_ASKED).is_some()
    }))
}

fn ask(a: Ask) -> bool {
    static WORK: OnceLock<mpsc::Sender<Ask>> = OnceLock::new();
    WORK.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Ask>();
        std::thread::spawn(move || unsafe {
            use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for (era, h, dir, i, name, is_dir) in rx {
                if era != GEN.load(Relaxed) { continue; } // another folder by now
                let icon = icon_of(&dir.join(&name), is_dir);
                let found = Box::into_raw(Box::new(Found { dir, i, name, is_dir, icon }));
                if PostMessageW(h as HWND, WM_ICON, found as usize, 0) == 0 { drop(Box::from_raw(found)); }
            }
        });
        tx
    }).send(a).is_ok()
}

/// Puts an icon the worker read on its row; returns the row to repaint. Folding a date group moves rows without a new
/// listing, so a row that is not where it was is looked up by name, also among the folded ones.
fn place(st: &mut State, f: &Found) -> Option<usize> {
    if st.dir != f.dir { return None; }
    let is = |r: &Row| !r.hdr && r.dir == f.is_dir && r.name == f.name;
    let at = if st.rows.get(f.i).is_some_and(is) { Some(f.i) } else { st.rows.iter().position(is) };
    let row = match at { Some(i) => &mut st.rows[i], None => st.hidden.iter_mut().flatten().find(|r| is(r))? };
    if row.icon < 0 { row.icon = f.icon; }
    at
}

/// WM_ICON.
pub(super) unsafe fn on_found(wp: WPARAM) {
    let f = unsafe { Box::from_raw(wp as *mut Found) };
    let (list, at) = ST.with_borrow_mut(|st| (st.list, place(st, &f)));
    // the row shows the general icon (or the one from before a reload): most folders need no second drawing
    let shown = BEFORE.with_borrow(|m| m.get(&f.name).copied()).unwrap_or_else(|| type_icon(&f.name, f.is_dir));
    if let Some(i) = at.filter(|_| shown != f.icon) { put(list, LVM_REDRAWITEMS, i, i as isize); }
}

/// The rows are about to be replaced: a reload of the same folder shows the icons it had until they are read again.
pub(super) fn before_load(same: bool) {
    BY_TYPE.with_borrow_mut(HashMap::clear); // the user may have chosen another app for a type
    let old = BEFORE.take();
    if same { BEFORE.set(ST.with_borrow(|st| icons_by_name(st, &old))); }
}

fn icons_by_name(st: &State, old: &HashMap<String, i32>) -> HashMap<String, i32> {
    st.rows.iter().chain(st.hidden.iter().flatten()).filter(|r| !r.hdr && needs_disk(&r.name, r.dir))
        .filter_map(|r| Some((r.name.clone(), if r.icon >= 0 { r.icon } else { *old.get(&r.name)? }))).collect()
}

/// GEN moved on, so the worker drops what it was asked: rows still waiting are asked for again when they are drawn.
pub(super) fn forget_asked() {
    ST.with_borrow_mut(|st| {
        let State { rows, hidden, .. } = st;
        rows.iter_mut().chain(hidden.iter_mut().flatten()).filter(|r| r.icon == ICON_ASKED).for_each(|r| r.icon = -1);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_named(name: &str, icon: i32) -> Row { Row { name: name.into(), dir: false, size: 0, time: 0, icon, thumb: -2, hdr: false, grp: -1 } }
    fn found(dir: &str, i: usize, name: &str) -> Found { Found { dir: dir.into(), i, name: name.into(), is_dir: false, icon: 7 } }

    #[test]
    fn only_types_with_their_own_icon_need_the_disk() {
        assert!(needs_disk("setup.EXE", false) && needs_disk("a.lnk", false) && needs_disk("folder", true));
        assert!(!needs_disk("a.txt", false) && !needs_disk("exe", false) && !needs_disk("a.exe.txt", false));
        assert_eq!(suffix(r"C:\a.b\README"), "");
        assert_eq!(suffix(".gitignore"), ".gitignore");
    }

    #[test]
    fn a_found_icon_follows_its_row() {
        let cell = sample_state(r"C:\D", &["a.exe", "b.exe"]);
        let st = &mut *cell.borrow_mut();
        st.rows.iter_mut().for_each(|r| r.icon = ICON_ASKED);
        assert_eq!(place(st, &found(r"C:\Other", 0, "a.exe")), None, "another folder");
        assert_eq!(place(st, &found(r"C:\D", 0, "gone.exe")), None);
        assert_eq!(st.rows[0].icon, ICON_ASKED);
        assert_eq!(place(st, &found(r"C:\D", 0, "b.exe")), Some(1), "rows moved");
        assert_eq!(st.rows[1].icon, 7);
        st.hidden[2].push(row_named("c.exe", ICON_ASKED));
        assert_eq!(place(st, &found(r"C:\D", 0, "c.exe")), None, "folded: nothing to repaint");
        assert_eq!(st.hidden[2][0].icon, 7);
    }

    #[test]
    fn a_reload_remembers_the_icons_it_had() {
        let cell = sample_state(r"C:\D", &[]);
        let st = &mut *cell.borrow_mut();
        st.rows = vec![row_named("a.exe", 5), row_named("b.exe", ICON_ASKED), row_named("new.exe", -1), row_named("c.txt", 9)];
        let old = HashMap::from([("b.exe".to_string(), 6), ("deleted.exe".to_string(), 8)]);
        assert_eq!(icons_by_name(st, &old), HashMap::from([("a.exe".to_string(), 5), ("b.exe".to_string(), 6)]));
    }
}
