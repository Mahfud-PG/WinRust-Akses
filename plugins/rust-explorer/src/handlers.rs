//! rust-explorer: the main window's message handlers
//! (one function per arm of `proc`; shares the parent's items through `super::*`).
#![allow(unsafe_op_in_unsafe_fn)] // the arms sat inside an unsafe block

use super::*;

thread_local! { static LOOKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; } // a WM_LOOK is on its way

/// A row drawn without its picture: the rows on screen are looked up once this drawing is over.
fn look_soon(list: HWND, row: usize) {
    if !LOOKING.replace(true) && unsafe { PostMessageW(GetParent(list), WM_LOOK, row, 0) } == 0 { LOOKING.set(false); }
}

/// WM_LOOK: the pictures of the rows on screen (`row` is one of them) are made first; their neighbours' come after them, so
/// that they are there when the list is scrolled.
pub(super) unsafe fn look(row: usize) {
    LOOKING.set(false);
    let (list, n) = ST.with_borrow(|st| (st.list, st.rows.len()));
    let on_screen = |i: usize| i < n && put(list, LVM_ISITEMVISIBLE, i, 0) != 0;
    if !on_screen(row) { return; }
    let first = (0..row).rev().take_while(|&i| on_screen(i)).last().unwrap_or(row);
    let last = (row + 1..n).take_while(|&i| on_screen(i)).last().unwrap_or(row);
    thumbq::THUMBS.look_at(first, last);
    ST.with_borrow_mut(|st| if st.thumbs && !viewmode::small() {
        let State { dir, rows, .. } = st;
        for i in thumbq::neighbours(first, last, n) { ask_picture(dir, &mut rows[i], i); }
    });
}

/// Has the picture of row `i` made, unless it was asked for already.
fn ask_picture(dir: &Path, r: &mut Row, i: usize) {
    if r.thumb != -2 || r.hdr { return; }
    r.thumb = -1;
    thumbq::THUMBS.push(thumbq::Ask { era: GEN.load(Relaxed), row: i, path: dir.join(&r.name), make: false });
}

thread_local! { static RETRY: std::cell::RefCell<Option<(usize, String, String)>> = const { std::cell::RefCell::new(None) }; } // a rename refused for bad characters: (row, name it was for, typed text) to reopen the editor on (#683)

pub(super) unsafe fn on_create(h: HWND) -> LRESULT {
        ui::set_dpi(GetDpiForWindow(h));
        let inst = GetModuleHandleW(ptr::null());
        // desktop mode has no tab bar / address bar: the null handles are harmless to every SendMessage below
        let (mut tab, mut edit) = (0 as HWND, 0 as HWND);
        if !desk() {
            ui::dark_title(h);
            // the chrome (tabs, toolbar, address pill) is one painted window; the address box is a real edit inside its pill
            tab = CreateWindowExW(0, w("RxChrome").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN, 0, 0, 0, 0, h, 0 as _, inst, ptr::null());
            a11y::init_chrome(tab as isize);
            ui::nav_init(CreateWindowExW(0, w("RxNav").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE, 0, 0, 0, 0, h, 0 as _, inst, ptr::null()));
            edit = CreateWindowExW(0, w("EDIT").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32, 0, 0, 0, 0, tab, 0 as _, inst, ptr::null());
            EDIT_OLD.store(SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize), std::sync::atomic::Ordering::Relaxed);
        }
        let view = if desk() { LVS_ICON | WS_CLIPCHILDREN } else { LVS_REPORT };
        let mut glist: HWND = ptr::null_mut();
        let mut ghiml: isize = 0;
        let list = CreateWindowExW(0, w("SysListView32").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE | view | if desk() { 0 } else { LVS_OWNERDATA } | LVS_EDITLABELS | LVS_SHOWSELALWAYS | LVS_SHAREIMAGELISTS, 0, 0, 0, 0, h, 0 as _, inst, ptr::null());
        put(list, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize);
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        let il = SHGetFileInfoW(w("C:\\").as_ptr(), 0, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_SMALLICON);
        put(list, LVM_SETIMAGELIST, LVSIL_SMALL as usize, il as isize);
        if desk() {
            SetWindowTheme(list, w("Explorer").as_ptr(), ptr::null()); // modern translucent selection instead of classic solid blue
            apply_icon_size(list);
            // transparent background (the desktop paints it) and shadowed labels, readable on light wallpapers too
            let ex = LVS_EX_TRANSPARENTBKGND | 0x0080_0000; // LVS_EX_TRANSPARENTSHADOWTEXT
            put(list, LVM_SETEXTENDEDLISTVIEWSTYLE, ex as usize, ex as isize);
            for msg in [LVM_SETBKCOLOR, LVM_SETTEXTBKCOLOR] { put(list, msg, 0, CLR_NONE); }
            put(list, LVM_SETTEXTCOLOR, 0, 0x00FF_FFFF);
            desk_alpha::attach(list);
            reload_wall();
            // like explorer's desktop: wallpaper apps look for a SHELLDLL_DefView under Progman
            CreateWindowExW(WS_EX_LAYERED, w("SHELLDLL_DefView").as_ptr(), ptr::null(), WS_CHILD, 0, 0, 0, 0, h, 0 as _, inst, ptr::null());
            watch_desktop(h as isize);
            SetTimer(h, 7, 2000, None); // live wallpaper on / off (desk::check_live)
        } else {
            SetTimer(h, 11, 1500, None); // refresh_if_changed
            THUMB_PX.store(ui::sc(saved_thumb_size()), Relaxed);
            viewmode::size_set(saved_thumb_size());
            let himl = ImageList_Create(thumb(), thumb(), ILC_COLOR32, 64, 64);
            put(list, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, himl as isize);
            sh::start_thumbs(h as isize);
            let thumbs = thumbs_marker().exists();
            THUMBS.store(thumbs, Relaxed);
            ST.with_borrow_mut(|st| { st.himl = himl as isize; st.thumbs = thumbs; });
            // the same columns, in the same order, as Explorer's details view
            col(list, 0, t!("Имя", "Name", ja: "名前", pt: "Nome", zh: "名称", es: "Nombre", fr: "Nom", tr: "Ad", tw: "名稱", ko: "이름"), ui::sc(360));
            col(list, 1, t!("Дата изменения", "Date modified", ja: "更新日時", pt: "Data de modificação", zh: "修改日期", es: "Fecha de modificación", de: "Änderungsdatum", fr: "Date de modification", tr: "Değiştirilme tarihi", tw: "修改日期"), ui::sc(160));
            col(list, 2, t!("Тип", "Type", ja: "種類", pt: "Tipo", zh: "类型", es: "Tipo", de: "Typ", tr: "Tür", tw: "類型", ko: "유형"), ui::sc(140));
            col(list, 3, t!("Размер", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小", es: "Tamaño", de: "Größe", fr: "Taille", tr: "Boyut", tw: "大小", ko: "크기"), ui::sc(96));
            ui::style_browser_list(list, edit);
            if single_click() { put(list, LVM_SETEXTENDEDLISTVIEWSTYLE, LVS_EX_ONECLICKACTIVATE as usize, LVS_EX_ONECLICKACTIVATE as isize); }
            preview::attach(list);
            // the grouped icon view: a real list view (not LVS_OWNERDATA) because only that draws, folds and unfolds the
            // system's own groups; it is shown instead of `list` while the folder is grouped by date in the icon view
            glist = CreateWindowExW(0, w("SysListView32").as_ptr(), ptr::null(), WS_CHILD | LVS_ICON | LVS_EDITLABELS | LVS_SHOWSELALWAYS | LVS_SHAREIMAGELISTS, 0, 0, 0, 0, h, 0 as _, inst, ptr::null());
            put(glist, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize);
            // own image list with `GROUP_HEAD_PAD` blank pixels above each picture (see pad_group)
            let gl = ImageList_Create(thumb(), thumb() + ui::sc(GROUP_HEAD_PAD), ILC_COLOR32, 64, 64);
            ghiml = gl as isize;
            put(glist, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, gl as isize);
            put(glist, LVM_SETIMAGELIST, LVSIL_SMALL as usize, ui::small_icons()); // the system's own list, for "Small icons"
            ui::style_browser_list(glist, edit);
            if single_click() { put(glist, LVM_SETEXTENDEDLISTVIEWSTYLE, LVS_EX_ONECLICKACTIVATE as usize, LVS_EX_ONECLICKACTIVATE as isize); }
            preview::attach(glist);
        }
        ST.with_borrow_mut(|st| { st.list = list; st.main_list = list; st.glist = glist; st.ghiml = ghiml; st.tab = tab; st.edit = edit; st.tabs = vec![Tab::new(PathBuf::new())]; });
        if !desk() { details::init(h); }
        if !desk() { ui::place_edit(tab); }
        clipcue::listen(h); // cut / copied files wait with a cue (#681)
        let _ = sh::register_drop(list as _, h as isize);
        if !glist.is_null() { let _ = sh::register_drop(glist as _, h as isize); }
        if !desk() { let _ = sh::register_drop(ui::nav_window() as _, h as isize); } // drops onto the left pane's folders
        if !desk() { let _ = sh::register_tab_drop(tab as _, h as isize); } // files dropped onto a tab go to its folder
        if desk() && icons_hidden() { ShowWindow(list, SW_HIDE); }
        // live wallpaper: the list is see-through (colour key), so over empty desktop OLE finds the wallpaper window under it,
        // and walks up from there to the desktop window: it must accept the drop too
        if desk() { let _ = sh::register_drop(h as _, h as isize); }
        let (start, pick) = if desk() { (sh::desktop_dirs().into_iter().next().unwrap_or_default(), None) } else { window_target() };
        load(h, start);
        // the list is still 0x0 here, so scrolling to the row now is lost: select it once the window is shown and sized
        if let Some(name) = pick { PostMessageW(h, WM_SELECT, Box::into_raw(Box::new(name)) as usize, 0); }
        if desk() {
            use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos};
            let mut dirs: Vec<PathBuf> = [&FOLDERID_Desktop, &FOLDERID_Downloads, &FOLDERID_Documents, &FOLDERID_Pictures, &FOLDERID_Music, &FOLDERID_Videos].iter().filter_map(|id| sh::known_dir(id)).collect();
            dirs.extend(pins::load(&[]));
            shellwin::register_resident(&dirs);
            classic::start(h);
        } else {
            shellwin::navigated(&cur_dir());
            shellwin::register(h as isize);
        }
        0
}

pub(super) unsafe fn on_ui(h: HWND, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match wp {
            1 => { let n = ST.with_borrow(|st| st.tabs.len()); if (lp as usize) < n { tab_select(h, lp as usize); } }
            2 => tab_close_at(h, lp as usize),
            3 => tab_new(),
            4 => nav(h, true),
            5 => nav(h, false),
            6 => { if let Some(p) = up_target(&cur_dir()) { load(h, p) } }
            7 => { clear_shares(); ui::nav_refresh(); reload(h) }
            8 => viewmode::drop_down(h),
            9 => search_focus(),
            10..=14 => {
                let (list, dir, paths) = selected();
                match wp {
                    10 | 11 if !paths.is_empty() => match real_paths(&paths) { Ok(p) => { let _ = sh::clip_set(h, &p, wp == 10 && !in_zip()); } Err(e) => warn(h, &e) },
                    12 if !this_pc(&dir) => { paste(h, &dir); reload(h); }
                    13 if !this_pc(&dir) && !in_zip() => {
                        let i = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                        if i >= 0 { SetFocus(list); put(list, LVM_EDITLABELW, i as usize, 0); }
                    }
                    14 if !paths.is_empty() && !in_zip() => { delete_in_background(h, &paths); }
                    _ => {}
                }
            }
            20 if ui::nav_path(lp as usize).is_some_and(|p| p.as_os_str() == ui::MAPDRIVE) => {
                // the dialog is the shell's wizard and stays open as long as the user likes: on a worker, then refresh the pane
                let hw = h as usize; // HWND is not Send
                std::thread::spawn(move || {
                    map_drive_dialog(hw as HWND);
                    unsafe { PostMessageW(hw as HWND, ui::WM_UI, 7, 0) };
                });
            }
            20 => { if let Some(p) = ui::nav_path(lp as usize) { if is_bin(&p) { activate(h, p, true); } else { open_path(h, p); } } } // a folder in the left pane
            23 => bg_menu(h, None), // the folder menu: a long list leaves no empty spot to right-click (#320)
            24 => new_menu(h, ui::new_menu_anchor()), // the New button's drop-down
            25 => {
                let dir = cur_dir();
                let next = next_scope(effective_scope(ui::search_scope(), &dir), &dir);
                ui::set_search_scope(next);
                let tab = ST.with_borrow(|st| st.tab);
                if ui::asking() {
                    update_search_hint();
                    let edit = ST.with_borrow(|st| st.edit);
                    unsafe { SetFocus(edit); }
                } else if let Some(q) = ui::search_query() {
                    search(h, &q);
                    ui::place_edit(tab);
                }
                unsafe { InvalidateRect(tab, ptr::null(), 0); }
            }
            26 => details::toggle(h), // the toolbar's details pane button
            27 => tab_move((lp as usize) & 0xffff, ((lp as usize) >> 16) & 0xffff), // a tab was dragged to a new place on the bar
            28 => tab_detach(h, lp as usize), // a tab was dragged out of the bar: open it in a new window
            29 => tab_give(h, lp as usize), // a tab was dropped on another explorer window: remove it, or close this window if it was the last
            21 => { if let Some(p) = ui::crumb_path(lp as usize) { load(h, p); } } // a part of the path in the address pill
            _ => {}
        }
        0
}

/// A rename typed with bad characters was refused: say why (as Explorer does), then reopen the editor on the same row;
/// LVN_BEGINLABELEDIT puts the typed text back and selects it (#683).
pub(super) unsafe fn retry_rename(h: HWND) {
    let Some((i, _, _)) = RETRY.with_borrow(|r| r.clone()) else { return };
    warn(h, t!("Имя файла не может содержать ни один из следующих символов:\n\\ / : * ? \" < > |", "A file name can't contain any of the following characters:\n\\ / : * ? \" < > |", ja: "ファイル名に次の文字を含めることはできません:\n\\ / : * ? \" < > |", pt: "Um nome de arquivo não pode conter nenhum dos seguintes caracteres:\n\\ / : * ? \" < > |", zh: "文件名不能包含以下任何字符:\n\\ / : * ? \" < > |", es: "Un nombre de archivo no puede contener ninguno de los siguientes caracteres:\n\\ / : * ? \" < > |", de: "Ein Dateiname darf keines der folgenden Zeichen enthalten:\n\\ / : * ? \" < > |", fr: "Un nom de fichier ne peut contenir aucun des caractères suivants :\n\\ / : * ? \" < > |", tr: "Dosya adı aşağıdaki karakterlerden hiçbirini içeremez:\n\\ / : * ? \" < > |", tw: "檔案名稱不能包含以下任何字元:\n\\ / : * ? \" < > |"));
    let list = ST.with_borrow(|st| st.list);
    SetFocus(list);
    put(list, LVM_EDITLABELW, i, 0); // LVN_BEGINLABELEDIT consumes RETRY and restores the text
    RETRY.with_borrow_mut(|r| *r = None); // still there: the editor never opened, do not restore it on a later rename
}

/// A rename finished in a folder window: change that row where it stands (name, label, icon), as Explorer does,
/// so the list keeps its order and the selection. Only the row is repainted once the label box is gone (`WM_RENAMED`).
unsafe fn renamed(h: HWND, i: usize, old: &str, from: &Path, new: &str, dir: &Path, is_dir: bool) {
    let stored = if Path::new(old).is_absolute() { from.with_file_name(new).to_string_lossy().into_owned() } else { new.to_string() };
    let ext = |n: &str| Path::new(n).extension().map(|e| e.to_string_lossy().to_lowercase());
    let retype = ext(old) != ext(new);
    let known_size = ST.with_borrow_mut(|st| {
        let r = st.rows.get_mut(i)?;
        r.name = stored.clone();
        r.icon = -1; // another extension is another file type: ask for its icon again
        if retype || r.thumb == -1 { r.thumb = -2; } // a picture asked for under the old path has to be asked for again
        if let Some(l) = st.labels.get_mut(i) { l.clear(); }
        Some((r.time, r.size))
    });
    let Some((time, size)) = known_size else { return };
    SEEN_CHANGE.set(changed_at(dir)); // the folder's own change is this rename: do not reload and re-sort for it
    ABSORB_POLLS.set(2); // the folder's write time can land after the rename returns: take it late without a reload
    if is_dir && size != SIZE_UNKNOWN { remember_size(&dir.join(&stored), time, size); }
    let payload = Box::into_raw(Box::new((i, stored)));
    if PostMessageW(h, WM_RENAMED, payload as usize, 0) == 0 { show_renamed(*Box::from_raw(payload)); }
}

/// Shows the new name of row `i` after the rename box closed: the grouped icon list keeps its items' text outside
/// the callback, the rest ask for the text themselves on the repaint caused by `LVM_REDRAWITEMS`.
pub(super) unsafe fn show_renamed((i, name): (usize, String)) {
    let (list, grouped) = ST.with_borrow(|st| (st.list, st.grouped_icons));
    if !ST.with_borrow(|st| st.rows.get(i).is_some_and(|r| r.name == name)) { return; }
    if grouped {
        let mut text = w(&name);
        let mut it: LVITEMW = std::mem::zeroed();
        it.mask = LVIF_TEXT;
        it.iItem = i as i32;
        it.pszText = text.as_mut_ptr();
        put(list, LVM_SETITEMTEXTW, i, &it as *const _ as isize);
    }
    put(list, LVM_REDRAWITEMS, i, i as isize);
}

thread_local! {
    /// The folder and name the open name box belongs to.
    static EDITING: std::cell::RefCell<Option<(PathBuf, String)>> = const { std::cell::RefCell::new(None) };
}

/// Number of UTF-16 code units of `s` that fit in `limit` without splitting a surrogate pair.
fn utf16_prefix_len(s: &str, limit: usize) -> usize {
    let mut n = 0;
    for ch in s.chars() {
        let need = ch.len_utf16();
        if n + need > limit { break; }
        n += need;
    }
    n
}

pub(super) unsafe fn on_notify(h: HWND, lp: LPARAM) -> LRESULT {
        let nm = &*(lp as *const NMHDR);
        let list = ST.with_borrow(|st| st.list);
        match nm.code {
            NM_CUSTOMDRAW if nm.hwndFrom == list && !desk() => return ui::list_draw(lp), // the rows are painted by hand
            LVN_ITEMCHANGING => {
                // a date heading is a handle, not a file: clicking it must not select or focus it
                let lv = &*(lp as *const NMLISTVIEW);
                if lv.uChanged & LVIF_STATE != 0 && lv.uNewState & LVIS_SELECTED != 0 && lv.uOldState & LVIS_SELECTED == 0 {
                    let hdr = ST.with_borrow(|st| usize::try_from(lv.iItem).ok().and_then(|i| st.rows.get(i)).is_some_and(|r| r.hdr));
                    if hdr { return 1; }
                }
            }
            LVN_ITEMCHANGED | LVN_ODSTATECHANGED => { ui::status_dirty(h); details::refresh(); if desk() { desk_alpha::request_render(list); } }
            // typing a letter jumps to the next row that starts with it (#81): a virtual list asks us to search
            LVN_ODFINDITEMW if nm.hwndFrom == list => {
                let f = &*(lp as *const NMLVFINDITEMW);
                if f.lvfi.flags & (LVFI_STRING | LVFI_PARTIAL) == 0 || f.lvfi.psz.is_null() { return -1; }
                let mut n = 0;
                while *f.lvfi.psz.add(n) != 0 { n += 1; }
                let q = String::from_utf16_lossy(std::slice::from_raw_parts(f.lvfi.psz, n)).to_lowercase();
                return ST.with_borrow(|st| {
                    let len = st.rows.len();
                    let start = usize::try_from(f.iStart).unwrap_or(0);
                    let drives = this_pc(&st.dir) && !ui::searching();
                    (0..len).map(|k| (start + k) % len).find(|&i| {
                        let row = &st.rows[i];
                        !row.hdr && (row.name.to_lowercase().starts_with(&q)
                            || (drives && ui::drive_text(&row.name, 0).to_lowercase().starts_with(&q)))
                    }).map_or(-1, |i| i as isize)
                });
            }
            LVN_GETDISPINFOW => {
                let it = &mut (*(lp as *mut NMLVDISPINFOW)).item;
                // a request that arrives while ST is borrowed is skipped; icon extraction runs outside the borrow (#722)
                let need_icon = ST.with(|c| {
                    let Ok(mut st) = c.try_borrow_mut() else { return None };
                    let State { dir, rows, labels, thumbs, himl, grouped_icons, .. } = &mut *st;
                    let drives = this_pc(dir) && !ui::searching();
                    let i = usize::try_from(it.iItem).ok()?;
                    let n = rows.len();
                    let r = rows.get_mut(i)?;
                    if it.mask & LVIF_TEXT != 0 && it.cchTextMax > 0 {
                        let s = if drives { ui::drive_text(&r.name, it.iSubItem) }
                            else if r.hdr { if it.iSubItem == 0 { r.name[1..].to_string() } else { String::new() } }
                            else { match it.iSubItem { 0 if *thumbs && !viewmode::small() => {
                                // thumbnail labels are built only for the items the list asks for (visible ones)
                                if labels.len() != n { labels.resize(n, String::new()); }
                                if labels[i].is_empty() { labels[i] = ui::thumb_label(list, &shown_name(&r.name, false)); }
                                labels[i].clone()
                            }, 0 => shown_name(&r.name, desk()), 1 => date_text(r.time), 2 => type_text(&r.name, r.dir), _ if r.size == SIZE_UNKNOWN => String::new(), _ => size_text(r.size) } };
                        let u: Vec<u16> = s.encode_utf16().take(utf16_prefix_len(&s, it.cchTextMax as usize - 1)).collect();
                        ptr::copy_nonoverlapping(u.as_ptr(), it.pszText, u.len());
                        *it.pszText.add(u.len()) = 0;
                    }
                    if r.hdr { if it.mask & LVIF_IMAGE != 0 { it.iImage = I_IMAGENONE; } return None; }
                    // the thumbnail view's own drawing dims a cut file's picture (LVIS_CUT); the details rows are painted by hand (ui.rs)
                    if it.mask & LVIF_STATE != 0 && it.stateMask & LVIS_CUT != 0 && !drives && clipcue::state(&dir.join(&r.name)) == clipcue::CUT { it.state |= LVIS_CUT; }
                    if it.mask & LVIF_IMAGE != 0 && *thumbs && !drives && !viewmode::small() {
                        if r.thumb < 0 { look_soon(list, i); }
                        ask_picture(dir, r, i);
                        it.iImage = if r.thumb >= 0 { r.thumb } else { I_IMAGENONE };
                        // until the picture comes: the file type's icon, not an empty square (made below, outside the borrow).
                        // Not in the date-grouped icon view: its pictures sit in their own, taller image list (ghiml).
                        if r.thumb < 0 && !*grouped_icons {
                            return Some((r.icon, (r.icon < 0).then(|| (dir.clone(), r.name.clone(), r.dir)), i, Some(*himl)));
                        }
                    } else if it.mask & LVIF_IMAGE != 0 {
                        return Some((r.icon, (r.icon < 0).then(|| (dir.clone(), r.name.clone(), r.dir)), i, None));
                    }
                    None
                });
                if let Some((cached, fetch, i, thumb_list)) = need_icon {
                    let sys = match fetch {
                        Some((dir, name, is_dir)) if !desk() => icon_soon(h, &dir, i, &name, is_dir),
                        Some((dir, name, is_dir)) => {
                            let idx = icon_of(&dir.join(&name), is_dir);
                            store_row_icon(&dir, i, &name, is_dir, idx);
                            idx
                        }
                        None => cached,
                    };
                    it.iImage = match thumb_list {
                        Some(himl) => thumb_icon(himl, sys).unwrap_or(I_IMAGENONE),
                        None if desk() => desktop_icon(sys),
                        None => sys,
                    };
                }
            }
            LVN_ODFINDITEMW if nm.hwndFrom == list => {
                // typing a name in the list selects the matching row (#130); -1 = no match, the selection stays
                let f = &*(lp as *const NMLVFINDITEMW);
                if f.lvfi.flags & LVFI_STRING == 0 || f.lvfi.psz.is_null() { return -1; }
                let mut n = 0;
                while *f.lvfi.psz.add(n) != 0 { n += 1; }
                let typed = String::from_utf16_lossy(std::slice::from_raw_parts(f.lvfi.psz, n));
                let start = usize::try_from(f.iStart).unwrap_or(0);
                let hit = ST.with(|c| c.try_borrow().ok().and_then(|st| {
                    find_row(st.rows.len(), start, &typed, |i| st.rows.get(i).filter(|r| !r.hdr).map(|r| shown_name(&r.name, desk())))
                }));
                return hit.map_or(-1, |i| i as LRESULT);
            }
            LVN_ITEMACTIVATE => {
                let a = &*(lp as *const NMITEMACTIVATE);
                // single-click mode: Ctrl / Shift clicks (2 | 4) only extend the selection
                if !desk() && a.uKeyFlags & 6 != 0 && single_click() { return 0; }
                let i = a.iItem;
                let hit = ST.with_borrow(|st| usize::try_from(i).ok().and_then(|i| st.rows.get(i)).filter(|r| !r.hdr).map(|r| (st.dir.join(&r.name), r.dir)));
                if let Some((p, is_dir)) = hit { activate(h, p, is_dir); }
            }
            NM_CLICK | NM_DBLCLK if nm.hwndFrom == list && !desk() => {
                let a = &*(lp as *const NMITEMACTIVATE);
                if a.iItem >= 0 {
                    // a click on a date heading folds or unfolds its group (details view; the icon view's groups do this themselves)
                    if nm.code == NM_CLICK {
                        let b = ST.with_borrow(|st| usize::try_from(a.iItem).ok().and_then(|i| st.rows.get(i)).filter(|r| r.hdr).map(|r| r.grp as usize));
                        if let Some(b) = b { toggle_collapse(h, b); return 1; }
                    }
                } else if (nm.code == NM_CLICK) == single_click() {
                    // a double click on empty space (a single one in single-click mode) goes up one folder, like QTTabBar (#139)
                    PostMessageW(h, WM_NAV, 4, 0);
                }
            }
            NM_RCLICK if nm.hwndFrom == list && !desk() => {
                let a = &*(lp as *const NMITEMACTIVATE);
                let mut at = a.ptAction;
                windows_sys::Win32::Graphics::Gdi::ClientToScreen(list, &mut at);
                list_menu(h, a.iItem as isize, at);
                return 1; // else WM_CONTEXTMENU opens a second menu (#262)
            }
            LVN_COLUMNCLICK => {
                if showing_drives() { return 0; } // volumes stay in drive-letter order
                let c = (*(lp as *const NMLISTVIEW)).iSubItem as usize;
                let asc = if SORT_COL.load(Relaxed) == c { !SORT_ASC.load(Relaxed) } else { true };
                SORT_COL.store(c, Relaxed);
                SORT_ASC.store(asc, Relaxed);
                let n = ST.with_borrow_mut(|st| sort_and_regroup(st, c, asc));
                ui::measure_columns(list, true); // the sort arrow moved: keep the widths the user set, widen if the arrow needs it
                // a new era would also stop a search still streaming in; its list has no pictures to drop
                if !search_live() { reset_thumbs(); }
                if ST.with_borrow(|st| st.thumbs) { ui::thumb_spacing(list); } // rows moved: fit their labels again
                put(list, LVM_REDRAWITEMS, 0, n as isize - 1);
                if c == 3 && !desk() { calc_dir_folder_sizes(h, true, None); }
            }
            LVN_BEGINDRAG => {
                let (_, _, paths) = selected();
                let paths = match real_paths(&paths) { Ok(p) => p, Err(e) => { warn(h, &e); return 0; } }; // out of a zip: real files first
                drag_log(&format!("BEGINDRAG desk={} selected={}", desk(), paths.len()));
                if desk() && paths.is_empty() { // only the Recycle Bin: no file for OLE (#261)
                    let p = (*(lp as *const NMLISTVIEW)).ptAction;
                    desk::drag_start((p.x, p.y));
                    desk::drag_icon(h, list);
                }
                if !paths.is_empty() {
                    if desk() { let p = (*(lp as *const NMLISTVIEW)).ptAction; desk::drag_start((p.x, p.y)); }
                    let drag_bmp = if desk() {
                        let i = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                        let sys = usize::try_from(i).map_or(-1, row_icon);
                        let px = ui::sc(desk_metrics::desktop_metrics(desktop_scale()).0).max(1);
                        (sys >= 0).then(|| desk_icons::make_drag_hbitmap(sys, px, paths.len()))
                    } else { None };
                    let r = sh::drag(h, list as _, &paths, drag_bmp);
                    drag_log(&format!("drag finished: {r:?}"));
                    if desk() { desk::forget_if_cancelled(); }
                    // dropped on the desktop itself: the icons were moved (or went into a folder icon), no reload needed
                    let handled = desk() && desk::drag_end(h, list);
                    drag_log(&format!("moved on the desktop: {handled}"));
                    if !handled { reload(h); }
                }
            }
            LVN_KEYDOWN => {
                return 0; // handled in the message loop via handle_list_key

            }
            LVN_BEGINLABELEDITW => {
                EDITING.take();
                if showing_drives() { return 1; }
                let idx = usize::try_from((*(lp as *const NMLVDISPINFOW)).item.iItem).ok();
                let row = idx.and_then(|i| ST.with_borrow(|st| st.rows.get(i).map(|r| (r.hdr, r.dir, r.name.clone()))));
                if row.as_ref().is_some_and(|(hdr, _, name)| *hdr || name == BIN) { return 1; } // a heading or the Recycle Bin cannot be renamed
                let orig = row.as_ref().map(|r| r.2.clone());
                EDITING.set(orig.clone().map(|name| (cur_dir(), name)));
                let e = SendMessageW(list, LVM_GETEDITCONTROL, 0, 0) as HWND;
                if e != 0 as HWND {
                    LABEL_OLD.store(SetWindowLongPtrW(e, GWLP_WNDPROC, label_proc as *const () as isize), std::sync::atomic::Ordering::Relaxed);
                    if let (Some(i), Some((_, is_dir, name))) = (idx, row) {
                        if desk() { ui::select_rename_stem(e, is_dir, &name); } // only the stem: no details-view alignment on the desktop (#682)
                        else { ui::begin_rename(list, e, i, is_dir, &name); }
                    }
                    if let Some((at, for_name, typed)) = RETRY.with_borrow_mut(|r| r.take()) {
                        if idx == Some(at) && orig.as_deref() == Some(for_name.as_str()) {
                            // a refused rename reopening (#683): the typed text back in, selected to fix; posted so it lands after begin_rename's own label and selection
                            let full = Box::into_raw(Box::new((w(&typed), usize::MAX))); // usize::MAX: select it all
                            PostMessageW(e, WM_LABEL_FULL, 0, full as isize);
                        }
                    }
                }
                if desk() { desk_alpha::request_render(list); }
            }
            LVN_ENDLABELEDITW => {
                if !desk() { ui::end_rename(list); }
                let it = &(*(lp as *const NMLVDISPINFOW)).item;
                // the rows may have shifted under the name box (a reload): go by the name it opened on, never by the index
                let row = EDITING.take().and_then(|(dir, old)| ST.with_borrow(|st| {
                    if st.dir != dir { return None; }
                    let i = st.rows.iter().position(|r| !r.hdr && r.name == old)?;
                    Some((i, dir, old, st.rows[i].dir))
                }));
                if !it.pszText.is_null() {
                    let new = wstr(it.pszText);
                    if !new.is_empty() && ui::has_invalid_name_chars(&new) {
                        // refused (#683): returning FALSE ends this editor, so retry_rename reopens it on the typed text with an explanation; separators alone would also move the item
                        if let Some((i, _, orig, _)) = row {
                            RETRY.with_borrow_mut(|r| *r = Some((i, orig, new)));
                            PostMessageW(h, WM_RETRY, 0, 0);
                        }
                    } else if !new.is_empty() {
                        if let Some((i, dir, old, is_dir)) = row {
                            let from = dir.join(&old);
                            let new = ui::keep_link_ext(&from, new);
                            let old_file = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            if new != old_file {
                                RENAMING.store(true, Relaxed);
                                let done = matches!(sh::rename(h as _, &from, &new), sh::Outcome::Done);
                                RENAMING.store(false, Relaxed);
                                if done {
                                    record_rename(&from, &new);
                                    // the desktop maps its saved cells by name: reload there; a folder window keeps the row in place
                                    if desk() { PostMessageW(h, WM_APP, 0, 0); }
                                    else { renamed(h, i, &old, &from, &new, &dir, is_dir); }
                                } // shell reports failures itself; cancelled does nothing
                            }
                        }
                    }
                }
                if desk() { desk_alpha::request_render(list); }
            }
            _ => {}
        }
        0
}

/// The menu for row `i` (-1: none) of a folder window, opened at `at` (screen): a drive's own menu, the item menu of the
/// selection, or the background menu. A right click and the keyboard (#670) both open it.
unsafe fn list_menu(h: HWND, i: isize, at: POINT) {
    if showing_drives() {
        if let Some(drive) = drive_at(i) {
            if full_menu() {
                // Ctrl or Shift: the Shell's classic menu for the drive or pinned folder, plus our "Open in new tab"
                let extra = [(MENU_OPEN_TAB, open_tab_label())];
                if let Ok(sh::MenuChoice::Custom(MENU_OPEN_TAB)) = sh::show(h, std::slice::from_ref(&drive), &extra, Some(at), false) {
                    tab_open(drive);
                }
                reload(h);
                return;
            }
            let menu = CreatePopupMenu();
            menu::item(menu, 1, "\u{E838}", t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开", es: "Abrir", de: "Öffnen", fr: "Ouvrir", tr: "Aç", tw: "開啟", ko: "열기"), false);
            menu::item(menu, 3, "\u{E8A7}", open_tab_label(), false);
            menu::item(menu, 2, "\u{E946}", t!("Свойства", "Properties", ja: "プロパティ", pt: "Propriedades", zh: "属性", es: "Propiedades", de: "Eigenschaften", fr: "Propriétés", tr: "Özellikler", tw: "內容"), false);
            match menu::track(h, menu) { 1 => load(h, drive), 3 => tab_open(drive), 2 => properties(&drive), _ => {} }
        } else { bg_menu(h, Some(at)); }
        return;
    }
    // A right click with Ctrl held does not select the row under the pointer (a plain right click does). The menu must
    // still act on the clicked row, like the desktop's own menu does: select it when it is not part of the selection.
    if i >= 0 {
        let normal = ST.with_borrow(|st| st.rows.get(i as usize).is_some_and(|r| !r.hdr));
        if normal {
            let list = ST.with_borrow(|st| st.list);
            if put(list, LVM_GETITEMSTATE, i as usize, LVIS_SELECTED as isize) == 0 {
                let mut item: LVITEMW = std::mem::zeroed();
                item.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
                put(list, LVM_SETITEMSTATE, usize::MAX, &item as *const _ as isize);
                item.state = LVIS_SELECTED | LVIS_FOCUSED;
                put(list, LVM_SETITEMSTATE, i as usize, &item as *const _ as isize);
            }
        }
    }
    let (_, dir, paths) = selected();
    if !paths.is_empty() { item_menu(h, &dir, &paths, Some(at)); }
    else { bg_menu(h, Some(at)); }
}

/// The context-menu key and Shift+F10 in a folder window: the menu under the focused selected row, or the background menu
/// at the list's corner when nothing is selected. The desktop has its own desk::context_menu (#670).
pub(super) unsafe fn keyboard_menu(h: HWND, list: HWND) {
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    let i = put(list, LVM_GETNEXTITEM, usize::MAX, (LVNI_FOCUSED | LVNI_SELECTED) as isize);
    let mut r = RECT { left: LVIR_LABEL as i32, ..std::mem::zeroed() };
    let mut at = if i >= 0 && put(list, LVM_GETITEMRECT, i as usize, &mut r as *mut _ as isize) != 0 { POINT { x: r.left, y: r.bottom } } else { POINT { x: ui::sc(8), y: ui::sc(8) } };
    ClientToScreen(list, &mut at);
    list_menu(h, i, at);
}

pub(super) fn allow_close_tab_globally(on_list: bool, mods: u32) -> bool {
    on_list || mods & (winrust_common::shortcuts::MOD_CONTROL | winrust_common::shortcuts::MOD_ALT | winrust_common::shortcuts::MOD_WIN) != 0
}

pub(super) fn allow_fullscreen_key(in_text_input: bool, mods: u32, vk: u32) -> bool {
    !in_text_input
        || mods & (winrust_common::shortcuts::MOD_CONTROL | winrust_common::shortcuts::MOD_ALT | winrust_common::shortcuts::MOD_WIN) != 0
        || matches!(vk, 0x70..=0x87)
}

/// Resolves a key press in the file list to a configurable Explorer action (or legacy Ctrl+N / F3 / F4 / Alt+D fallback).
fn resolve_explorer_shortcut(table: &winrust_common::shortcuts::Table, vk: u32, mods: u32, is_desk: bool, is_this_pc: bool) -> Option<winrust_common::shortcuts::Action> {
    use winrust_common::shortcuts::{ALL, Action, Tool, MOD_ALT, MOD_CONTROL};
    let is = |a: Action| table[a as usize].matches(mods, vk);
    if !is_desk {
        // Backspace is Back, as in Windows Explorer; the Up key (Alt+Up) and the Up button stay Up
        if vk == 0x08 && mods == 0 { return Some(Action::ExplorerBack); }
        for a in [
            Action::ExplorerParent,
            Action::ExplorerQuickLook,
            Action::ExplorerSearch,
            Action::ExplorerAddress,
            Action::ExplorerToggleView,
            Action::ExplorerNewTab,
            Action::ExplorerCloseTab,
            Action::ExplorerNextTab,
            Action::ExplorerBack,
            Action::ExplorerForward,
        ] {
            if is(a) { return Some(a); }
        }
        let free = |m: u32, k: u32| !ALL.iter().any(|&a| a.tool() == Tool::Explorer && table[a as usize].matches(m, k));
        if vk == 0x72 && mods == 0 && free(0, 0x72) {
            return Some(Action::ExplorerSearch);
        }
        if (vk == 0x73 && mods == 0 && free(0, 0x73)) || (vk == 0x44 && mods == MOD_ALT && free(MOD_ALT, 0x44)) {
            return Some(Action::ExplorerAddress);
        }
    }
    for a in [
        Action::ExplorerProperties,
        Action::ExplorerRename,
        Action::ExplorerDelete,
        Action::ExplorerCopyPath,
        Action::ExplorerPasteShortcut,
        Action::ExplorerNewFolder,
        Action::ExplorerToggleHidden,
        Action::ExplorerRefresh,
    ] {
        if is(a) { return Some(a); }
    }
    // Ctrl+N: another tab in normal folders, or a new folder on the desktop (unless an Explorer shortcut overrides Ctrl+N).
    let free = |m: u32, k: u32| !ALL.iter().any(|&a| a.tool() == Tool::Explorer && table[a as usize].matches(m, k));
    if mods == MOD_CONTROL && vk == 0x44 && !table[Action::ExplorerDelete as usize].is_none() && free(MOD_CONTROL, 0x44) {
        return Some(Action::ExplorerDelete);
    }
    if mods == MOD_CONTROL && vk == 0x4E && free(MOD_CONTROL, 0x4E) && !is_this_pc {
        return Some(if is_desk { Action::ExplorerNewFolder } else { Action::ExplorerNewTab });
    }
    None
}

/// Handles configurable shortcuts and fixed list keys for the file list. Returns true when consumed.
pub(super) unsafe fn handle_list_key(h: HWND, vk: u32, mods: u32) -> bool {
    use winrust_common::shortcuts::{self as sc, Action};
    if sc::is_modifier_vk(vk) {
        return false;
    }
    if vk == 0x1B && jobs::busy() {
        jobs::cancel();
        return true;
    }
    let (list, dir, paths) = selected();
    // Desktop: Tab / Shift+Tab hands keyboard focus to the bar (Start, Search, ... and back to the desktop), like
    // Windows' taskbar. The bar takes the real focus; walking past its last control posts WM_KB_TO_DESKTOP back here.
    if desk() && vk == 0x09 && (mods == 0 || mods == sc::MOD_SHIFT) {
        const WM_KB_FROM_DESKTOP: u32 = WM_APP + 61;
        unsafe {
            let bar = FindWindowW(w("topbar").as_ptr(), ptr::null());
            if !bar.is_null() {
                let mut pid = 0u32;
                GetWindowThreadProcessId(bar, &mut pid);
                AllowSetForegroundWindow(pid);
                PostMessageW(bar, WM_KB_FROM_DESKTOP, if mods == sc::MOD_SHIFT { -1isize as usize } else { 1 }, 0);
                return true;
            }
        }
    }
    // Enter / Space / Left / Right on a date heading folds or unfolds its group
    let focus_hdr = ST.with_borrow(|st| {
        let i = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_FOCUSED as isize);
        usize::try_from(i).ok().and_then(|i| st.rows.get(i)).filter(|r| r.hdr).map(|r| r.grp as usize)
    });
    if let Some(b) = focus_hdr {
        if mods == 0 && matches!(vk, 0x0D | 0x20 | 0x25 | 0x27) { toggle_collapse(h, b); return true; }
    }
    if let Some(act) = resolve_explorer_shortcut(&sc::snapshot(), vk, mods, desk(), this_pc(&dir)) {
        match act {
            Action::ExplorerParent => if let Some(p) = up_target(&dir) { load(h, p); }
            Action::ExplorerQuickLook => if let Some(p) = paths.first().filter(|p| p.is_file()) { unsafe { activate(h, p.clone(), false) }; }
            Action::ExplorerSearch => search_focus(),
            Action::ExplorerAddress => address_focus(),
            Action::ExplorerToggleView => toggle_view(h),
            Action::ExplorerNewTab => { tab_new(); reload(h); }
            Action::ExplorerCloseTab => tab_close(h),
            Action::ExplorerNextTab => {
                let next = ST.with_borrow(|st| (st.active + 1) % st.tabs.len());
                tab_select(h, next);
            }
            Action::ExplorerBack => {
                if ST.with_borrow(|st| st.hist.can_back()) {
                    unsafe { PostMessageW(h, WM_NAV, 1, 0) };
                } else if vk == 0x08 {
                    // Backspace at the start of the trail still goes up one folder, as it did before
                    if let Some(p) = up_target(&dir) { load(h, p); }
                }
            }
            Action::ExplorerForward => unsafe { PostMessageW(h, WM_NAV, 2, 0); },
            Action::ExplorerProperties => unsafe { PostMessageW(h, WM_NAV, 3, 0); },
            Action::ExplorerRename => if !this_pc(&dir) && !in_zip() {
                let i = put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                if i >= 0 { put(list, LVM_EDITLABELW, i as usize, 0); }
            }
            Action::ExplorerDelete => if !paths.is_empty() && !in_zip() {
                delete_in_background(h, &paths);
            }
            Action::ExplorerCopyPath => if !paths.is_empty() {
                let _ = sh::clip_text(h, &path_text(&paths));
            }
            Action::ExplorerPasteShortcut => if !this_pc(&dir) && !in_zip() {
                let made = paste_shortcuts(h, &dir);
                reload(h);
                if !desk() && !made.is_empty() { select_paths(&made); }
            }
            Action::ExplorerNewFolder => if !this_pc(&dir) && !in_zip() {
                create_entry(h, &dir, true);
            }
            Action::ExplorerToggleHidden => { SHOW_HIDDEN.fetch_xor(true, Relaxed); reload(h); }
            Action::ExplorerRefresh => { // reload, then keep the selected rows (the renamed file) selected and in view
                if showing_drives() { ui::nav_refresh(); }
                let keep = if desk() { Vec::new() } else { paths.clone() };
                reload(h);
                if !desk() && !keep.is_empty() { select_paths(&keep); }
            }
            _ => return false,
        }
        return true;
    }
    if mods == sc::MOD_SHIFT && vk == 0x2E && !paths.is_empty() && !in_zip() {
        // permanent delete: ask first (like Explorer), then background, multi-threaded, so a huge folder never freezes the UI
        let title = t!("Удаление файлов", "Delete File", ja: "ファイルの削除", pt: "Excluir arquivo", zh: "删除文件", es: "Eliminar archivo", de: "Datei löschen", fr: "Supprimer le fichier", tr: "Dosyayı sil", tw: "刪除檔案", ko: "파일 삭제");
        let prompt = if paths.len() == 1 {
            let name = paths[0].file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            tf!("Вы действительно хотите безвозвратно удалить «{}»?", "Are you sure you want to permanently delete \"{}\"?", ja: "「{}」を完全に削除してもよろしいですか?", pt: "Tem certeza de que deseja excluir \"{}\" permanentemente?", zh: "确实要永久删除“{}”吗？", es: "¿Seguro que quieres eliminar \"{}\" de forma permanente?", de: "Möchten Sie \"{}\" wirklich endgültig löschen?", fr: "Voulez-vous vraiment supprimer définitivement « {} » ?", tr: "\"{}\" öğesini kalıcı olarak silmek istediğinizden emin misiniz?", tw: "確定要永久刪除「{}」嗎？", ko: "\"{}\"을(를) 영구적으로 삭제하시겠습니까?", name)
        } else {
            tf!("Вы действительно хотите безвозвратно удалить эти элементы ({})?", "Are you sure you want to permanently delete these {} items?", ja: "これらの {} 個の項目を完全に削除してもよろしいですか?", pt: "Tem certeza de que deseja excluir estes {} itens permanentemente?", zh: "确定要永久删除这 {} 个项目吗？", es: "¿Seguro que quieres eliminar estos {} elementos de forma permanente?", de: "Möchten Sie diese {} Elemente wirklich endgültig löschen?", fr: "Voulez-vous vraiment supprimer définitivement ces {} éléments ?", tr: "Bu {} öğeyi kalıcı olarak silmek istediğinizden emin misiniz?", tw: "確定要永久刪除這 {} 個項目嗎？", ko: "이 {}개 항목을 영구적으로 삭제하시겠습니까?", paths.len())
        };
        if MessageBoxW(h, w(&prompt).as_ptr(), w(title).as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES {
            if paths.iter().all(|p| p.has_root() && fs::symlink_metadata(p).is_ok()) {
                jobs::delete(h as isize, paths.clone());
            } else if matches!(sh::fileop(h, sh::Op::Erase, &paths, &dir), sh::Outcome::Done) {
                record_unsupported();
            }
            reload(h);
        }
        return true;
    }
    if mods == 0 && vk == 0x5D && !desk() {
        unsafe { keyboard_menu(h, list) };
        return true;
    }
    if mods == (sc::MOD_CONTROL | sc::MOD_SHIFT) {
        if !desk() && matches!(vk, 0x31..=0x34 | 0x36) {
            if vk == 0x36 { set_thumbs(h, false); } else { set_thumb_size(h, [256, 96, 48, viewmode::SMALL][vk as usize - 0x31]); }
            return true;
        }
        if desk() && matches!(vk, 0x32..=0x34) {
            set_desktop_scale([125, 100, 75][vk as usize - 0x32]);
            reload(h);
            return true;
        }
    }
    if mods == sc::MOD_SHIFT && vk == 0x2D && !this_pc(&dir) {
        paste(h, &dir);
        reload(h);
        return true;
    }
    if mods == sc::MOD_CONTROL {
        match vk {
            0x2D if !paths.is_empty() => {
                match real_paths(&paths) { Ok(p) => { let _ = sh::clip_set(h, &p, false); } Err(e) => warn(h, &e) }
                return true;
            }
            0x43 | 0x58 if !paths.is_empty() => {
                match real_paths(&paths) { Ok(p) => { let _ = sh::clip_set(h, &p, vk == 0x58 && !in_zip()); } Err(e) => warn(h, &e) }
                return true;
            }
            0x41 => {
                let mut it: LVITEMW = unsafe { std::mem::zeroed() };
                it.stateMask = LVIS_SELECTED;
                it.state = LVIS_SELECTED;
                put(list, LVM_SETITEMSTATE, usize::MAX, &it as *const _ as isize);
                return true;
            }
            0x56 if !this_pc(&dir) => {
                paste(h, &dir);
                reload(h);
                return true;
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn ctrl_n_opens_tab_and_ctrl_shift_n_creates_folder_by_default() {
        use winrust_common::shortcuts::{defaults, Action, Shortcut, MOD_CONTROL, MOD_SHIFT};
        let t = defaults();
        assert_eq!(Action::ExplorerNewFolder.default(), Shortcut::new(MOD_CONTROL | MOD_SHIFT, 0x4E));
        assert_eq!(Action::ExplorerNewTab.default(), Shortcut::new(MOD_CONTROL, 0x54));

        // Normal folder: Ctrl+N and Ctrl+T open a tab, Ctrl+Shift+N creates a new folder
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x4E, MOD_CONTROL, false, false), Some(Action::ExplorerNewTab));
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x54, MOD_CONTROL, false, false), Some(Action::ExplorerNewTab));
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x4E, MOD_CONTROL | MOD_SHIFT, false, false), Some(Action::ExplorerNewFolder));

        // Desktop: both Ctrl+N and Ctrl+Shift+N create a new folder
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x4E, MOD_CONTROL, true, false), Some(Action::ExplorerNewFolder));
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x4E, MOD_CONTROL | MOD_SHIFT, true, false), Some(Action::ExplorerNewFolder));

        // This PC: neither Ctrl+N tab fallback nor Ctrl+N folder applies
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x4E, MOD_CONTROL, false, true), None);

        // Remapping an Explorer action to Ctrl+N overrides the fallback
        let mut custom = t;
        custom[Action::ExplorerNewFolder as usize] = Shortcut::new(MOD_CONTROL, 0x4E);
        assert_eq!(super::resolve_explorer_shortcut(&custom, 0x4E, MOD_CONTROL, false, false), Some(Action::ExplorerNewFolder));

        // F3 -> Search, Alt+D -> Address bar
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x72, 0, false, false), Some(Action::ExplorerSearch));
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x44, winrust_common::shortcuts::MOD_ALT, false, false), Some(Action::ExplorerAddress));
    }

    #[test]
    fn delete_and_copy_path_are_configurable() {
        use winrust_common::shortcuts::{defaults, Action, Shortcut, MOD_CONTROL, MOD_SHIFT};
        let t = defaults();
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x2E, 0, false, false), Some(Action::ExplorerDelete));
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x43, MOD_CONTROL | MOD_SHIFT, false, false), Some(Action::ExplorerCopyPath));
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x2E, 0, true, false), Some(Action::ExplorerDelete));
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x43, MOD_CONTROL | MOD_SHIFT, true, false), Some(Action::ExplorerCopyPath));
        // Ctrl+Shift+V: Paste shortcut, in folders and on the desktop; plain Ctrl+V stays the fixed Paste key
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x56, MOD_CONTROL | MOD_SHIFT, false, false), Some(Action::ExplorerPasteShortcut));
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x56, MOD_CONTROL | MOD_SHIFT, true, false), Some(Action::ExplorerPasteShortcut));
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x56, MOD_CONTROL, false, false), None);

        let mut custom = t;
        custom[Action::ExplorerCopyPath as usize] = Shortcut::new(MOD_CONTROL | MOD_SHIFT, 0x50);
        assert_eq!(super::resolve_explorer_shortcut(&custom, 0x50, MOD_CONTROL | MOD_SHIFT, false, false), Some(Action::ExplorerCopyPath));
        assert_eq!(super::resolve_explorer_shortcut(&custom, 0x43, MOD_CONTROL | MOD_SHIFT, false, false), None);
    }

    #[test]
    fn ctrl_d_delete_fallback_respects_disable_and_override() {
        use winrust_common::shortcuts::{defaults, Action, Shortcut, MOD_CONTROL, NONE};
        let t = defaults();
        assert_eq!(super::resolve_explorer_shortcut(&t, 0x44, MOD_CONTROL, false, false), Some(Action::ExplorerDelete));

        let mut off = t;
        off[Action::ExplorerDelete as usize] = NONE;
        assert_eq!(super::resolve_explorer_shortcut(&off, 0x44, MOD_CONTROL, false, false), None);

        let mut taken = t;
        taken[Action::ExplorerRefresh as usize] = Shortcut::new(MOD_CONTROL, 0x44);
        assert_eq!(super::resolve_explorer_shortcut(&taken, 0x44, MOD_CONTROL, false, false), Some(Action::ExplorerRefresh));
    }

    #[test]
    fn close_tab_requires_a_modifier_outside_the_file_list() {
        use winrust_common::shortcuts::{MOD_CONTROL, MOD_SHIFT};
        assert!(super::allow_close_tab_globally(true, 0));
        assert!(!super::allow_close_tab_globally(false, 0));
        assert!(!super::allow_close_tab_globally(false, MOD_SHIFT));
        assert!(super::allow_close_tab_globally(false, MOD_CONTROL));
    }

    #[test]
    fn fullscreen_key_allows_function_keys_and_modifiers_in_text_input() {
        use winrust_common::shortcuts::{MOD_ALT, MOD_CONTROL};
        assert!(super::allow_fullscreen_key(true, 0, 0x7A)); // F11 works in edit boxes
        assert!(super::allow_fullscreen_key(true, MOD_CONTROL, b'F' as u32));
        assert!(super::allow_fullscreen_key(true, MOD_ALT, b'F' as u32));
        assert!(!super::allow_fullscreen_key(true, 0, b'F' as u32)); // bare letter blocked while typing
        assert!(super::allow_fullscreen_key(false, 0, b'F' as u32));
    }

    #[test]
    fn utf16_prefix_len_never_splits_surrogate_pairs() {
        let s = "中𠀀"; // 1 BMP code unit + 2 supplementary Han code units = 3 total
        assert_eq!(super::utf16_prefix_len(s, 0), 0);
        assert_eq!(super::utf16_prefix_len(s, 1), 1);
        assert_eq!(super::utf16_prefix_len(s, 2), 1); // leave out the half surrogate
        assert_eq!(super::utf16_prefix_len(s, 3), 3);
        let decoded = String::from_utf16(&s.encode_utf16().take(super::utf16_prefix_len(s, 2)).collect::<Vec<_>>()).unwrap();
        assert_eq!(decoded, "中");
        let full = String::from_utf16(&s.encode_utf16().take(super::utf16_prefix_len(s, 3)).collect::<Vec<_>>()).unwrap();
        assert_eq!(full, s);
    }
}
