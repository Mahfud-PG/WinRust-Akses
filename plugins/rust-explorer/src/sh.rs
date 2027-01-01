//! Shell integration through COM (windows crate): file operations, context menu, drag and drop.

use std::{cell::RefCell, ffi::c_void, os::windows::ffi::OsStrExt, path::{Path, PathBuf}};
use winrust_common::t;
use windows::{core::*, Win32::{Foundation::*, System::{Com::*, DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW}, Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock}, Ole::*, SystemServices::MODIFIERKEYS_FLAGS}, UI::{Shell::{Common::ITEMIDLIST, *}, WindowsAndMessaging::*}}};

#[derive(Clone, Copy)]
pub enum Op { Copy, Move, Delete, Erase } // Delete: into the bin. Erase: for good, the shell asks first

/// The three outcomes a Shell file operation can have. Cancelling one of its confirmation boxes can still
/// return S_OK from PerformOperations; GetAnyOperationsAborted is the authoritative cancellation flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome { Done, Cancelled, Failed(String) }

unsafe fn finish(fo: &IFileOperation, r: Result<()>) -> Outcome {
    match r {
        Err(e) if matches!(e.code(), COPYENGINE_E_USER_CANCELLED | COPYENGINE_E_CANCELLED | E_ABORT)
            || e.code() == ERROR_CANCELLED.to_hresult() => Outcome::Cancelled,
        Err(e) => Outcome::Failed(e.message()),
        Ok(()) => match unsafe { fo.GetAnyOperationsAborted() } {
            Ok(aborted) if aborted.as_bool() => Outcome::Cancelled,
            Ok(_) => Outcome::Done,
            Err(e) => Outcome::Failed(e.message()),
        },
    }
}

unsafe fn perform(fo: IFileOperation) -> Outcome {
    let r = unsafe { fo.PerformOperations() };
    unsafe { finish(&fo, r) }
}

pub struct DeleteResult {
    pub outcome: Outcome,
    pub new_paths: Vec<PathBuf>,
    pub deleted: Vec<PathBuf>,
}

#[implement(IFileOperationProgressSink)]
struct DeleteSink {
    new_items: std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>>,
    deleted: std::sync::Arc<std::sync::Mutex<Vec<PathBuf>>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>, // set by the dialog's Cancel button
    pause: std::sync::Arc<std::sync::atomic::AtomicBool>, // set by the dialog's Pause button
    files: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

/// A sink callback that returns an error stops the shell operation: E_ABORT when Cancel was pressed; while Pause is
/// on the callback blocks, which holds the shell operation where it is.
fn wait_abort(cancel: &std::sync::atomic::AtomicBool, pause: &std::sync::atomic::AtomicBool) -> Result<()> {
    loop {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(Error::from_hresult(E_ABORT));
        }
        if !pause.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

impl IFileOperationProgressSink_Impl for DeleteSink_Impl {
    fn StartOperations(&self) -> Result<()> { Ok(()) }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> { Ok(()) }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> Result<()> { wait_abort(&self.cancel, &self.pause) }
    fn PostDeleteItem(&self, _: u32, psiitem: Ref<IShellItem>, hrdelete: HRESULT, psinewlycreated: Ref<IShellItem>) -> Result<()> {
        if hrdelete.is_ok() {
            if let Ok(it) = psiitem.ok() {
                if let Some(p) = unsafe { name_of(it, SIGDN_DESKTOPABSOLUTEPARSING) } {
                    self.deleted.lock().unwrap().push(PathBuf::from(p));
                    self.files.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
            if let Ok(it) = psinewlycreated.ok() {
                if let Some(p) = unsafe { name_of(it, SIGDN_DESKTOPABSOLUTEPARSING) } { self.new_items.lock().unwrap().push(PathBuf::from(p)); }
            }
        }
        wait_abort(&self.cancel, &self.pause)
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn UpdateProgress(&self, _total: u32, _done: u32) -> Result<()> {
        // The shell counts copy units here (two per recycled item), not items; the item count comes from
        // PostDeleteItem. Keep only the pause/cancel responsiveness.
        wait_abort(&self.cancel, &self.pause)
    }
    fn ResetTimer(&self) -> Result<()> { Ok(()) }
    fn PauseTimer(&self) -> Result<()> { Ok(()) }
    fn ResumeTimer(&self) -> Result<()> { Ok(()) }
}

/// [user Desktop, public Desktop] (the user one may be redirected, e.g. to OneDrive).
pub fn desktop_dirs() -> Vec<PathBuf> {
    [&FOLDERID_Desktop, &FOLDERID_PublicDesktop].iter().filter_map(|id| unsafe {
        let p = SHGetKnownFolderPath(*id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s.map(PathBuf::from)
    }).collect()
}

/// A known folder where Windows says it is (it may be moved to another drive).
pub fn known_dir(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s.map(PathBuf::from)
    }
}

pub fn init() { unsafe { let _ = OleInitialize(None); } }

// ---------- phones, cameras and other portable (MTP) devices ----------
// They are not drives: Windows shows them under This PC through the shell. Their folders get readable paths here
// ("\Portable devices\Nothing Phone\Internal storage\DCIM"), mapped to the shell's own items. Their parsing names do not survive
// SHCreateItemFromParsingName on some phones: the storage folder then never opened (#319).
// The leading backslash keeps the path rooted: rows of This PC are joined with the window's own folder
// ("shell:MyComputerFolder".join(name)), and a rooted name replaces that folder instead of nesting under it.

pub const PORTABLE: &str = r"\Portable devices";

/// One device listed in This PC: its shell name, the shell's type text ("Mobile Phone") and its small icon index.
#[derive(Clone)]
pub struct PortableEntry {
    pub name: String,
    pub kind: String,
    pub icon: i32,
}

thread_local! {
    static ITEMS: RefCell<std::collections::HashMap<PathBuf, IShellItem>> = RefCell::new(std::collections::HashMap::new());
}

pub fn is_portable(p: &Path) -> bool { p.starts_with(PORTABLE) }

unsafe fn name_of(it: &IShellItem, sigdn: SIGDN) -> Option<String> {
    unsafe {
        let p = it.GetDisplayName(sigdn).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

/// None when the folder cannot be opened (the device is gone).
unsafe fn children(parent: &IShellItem) -> Option<Vec<IShellItem>> { unsafe {
    let mut out = vec![];
    let en: IEnumShellItems = parent.BindToHandler(None, &BHID_EnumItems).ok()?;
    loop {
        let mut got = [None];
        let mut n = 0;
        if en.Next(&mut got, Some(&mut n)).is_err() || n == 0 { break; }
        if let Some(it) = got[0].take() { out.push(it); }
    }
    Some(out)
} }

/// The devices under This PC that are not drives (no file-system path): phones, cameras, media players.
pub fn portable_devices() -> Vec<String> {
    portable_entries().into_iter().map(|e| e.name).collect()
}

/// Like `portable_devices`, with the shell's type text (e.g. "Mobile Phone") and the small icon index.
pub fn portable_entries() -> Vec<PortableEntry> {
    unsafe {
        let Ok(pc) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None) else { return vec![] };
        let mut out: Vec<PortableEntry> = children(&pc).unwrap_or_default().iter().filter_map(|it| {
            use windows::Win32::System::SystemServices::{SFGAO_FILESYSANCESTOR, SFGAO_FILESYSTEM, SFGAO_FOLDER};
            let a = it.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM | SFGAO_FILESYSANCESTOR).ok()?.0;
            // drives and known folders carry a file-system path or contain one; a device has neither
            if a & SFGAO_FOLDER.0 == 0 || a & (SFGAO_FILESYSTEM.0 | SFGAO_FILESYSANCESTOR.0) != 0 { return None; }
            let parse = name_of(it, SIGDN_DESKTOPABSOLUTEPARSING)?;
            if !parse.contains(r"\\?\") { return None; } // device paths (\\?\usb#..., \\?\swd#wpdbusenum#...), not shell folders like Network
            let shown = name_of(it, SIGDN_NORMALDISPLAY)?;
            ITEMS.with_borrow_mut(|m| m.insert(PathBuf::from(PORTABLE).join(&shown), it.clone()));
            let (kind, icon) = item_face(it);
            Some(PortableEntry { name: shown, kind, icon })
        }).collect();
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        out
    }
}

/// The shell's type text and small system-image-list icon of an item; ("", -1) when the shell has none.
unsafe fn item_face(it: &IShellItem) -> (String, i32) {
    unsafe {
        let Ok(pidl) = SHGetIDListFromObject(it) else { return (String::new(), -1) };
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        let ok = SHGetFileInfoW(
            PCWSTR(pidl as *const u16), windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut fi), size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_TYPENAME | SHGFI_SYSICONINDEX | SHGFI_SMALLICON,
        );
        CoTaskMemFree(Some(pidl as *const c_void));
        if ok == 0 { return (String::new(), -1); }
        let kind = String::from_utf16_lossy(&fi.szTypeName).trim_end_matches('\0').to_string();
        (kind, fi.iIcon)
    }
}

/// The rows of a portable-device folder: (name, is folder). None when the device is gone.
pub fn portable_rows(dir: &PathBuf) -> Option<Vec<(String, bool)>> {
    if dir.as_os_str() == PORTABLE {
        return Some(portable_devices().into_iter().map(|n| (n, true)).collect());
    }
    let it = ITEMS.with_borrow(|m| m.get(dir).cloned()).or_else(|| { portable_devices(); ITEMS.with_borrow(|m| m.get(dir).cloned()) })?;
    unsafe {
        Some(children(&it)?.iter().filter_map(|c| {
            let shown = name_of(c, SIGDN_NORMALDISPLAY)?;
            use windows::Win32::System::SystemServices::SFGAO_FOLDER;
            let folder = c.GetAttributes(SFGAO_FOLDER).is_ok_and(|a| a.0 & SFGAO_FOLDER.0 != 0);
            ITEMS.with_borrow_mut(|m| m.insert(dir.join(&shown), c.clone()));
            Some((shown, folder))
        }).collect())
    }
}

/// Opens a file on a device with its default app (the shell copies it out first, as Explorer does).
pub fn open_portable(h: *mut c_void, p: &PathBuf) -> Result<()> {
    let it = ITEMS.with_borrow(|m| m.get(p).cloned()).ok_or(Error::empty())?;
    unsafe {
        let pidl = SHGetIDListFromObject(&it)?;
        let mut ei = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_IDLIST, hwnd: HWND(h), lpIDList: pidl as *mut c_void, nShow: SW_SHOWNORMAL.0, ..Default::default() };
        let r = ShellExecuteExW(&mut ei);
        CoTaskMemFree(Some(pidl as *const c_void));
        r
    }
}

fn wide(p: &PathBuf) -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() }

/// The shell item of a path: a file, or something on a phone (listed before).
fn item(p: &PathBuf) -> Result<IShellItem> {
    match ITEMS.with_borrow(|m| m.get(p).cloned()) {
        Some(it) => Ok(it),
        None => unsafe { SHCreateItemFromParsingName(PCWSTR(wide(p).as_ptr()), None) },
    }
}

fn has_format(data: &IDataObject, name: PCWSTR) -> bool {
    unsafe {
        let fmt = FORMATETC { cfFormat: RegisterClipboardFormatW(name) as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        data.QueryGetData(&fmt) == S_OK
    }
}

fn has_virtual_files(data: &IDataObject) -> bool {
    has_format(data, w!("FileGroupDescriptorW")) || has_format(data, w!("FileGroupDescriptor"))
}

/// Pastes clipboard items without filesystem paths: shell items from portable devices (#160)
/// and virtual files such as RDP clipboard transfers (`FileGroupDescriptorW` + `FileContents`, #617).
pub fn paste_items(h: *mut c_void, to: &PathBuf) -> Outcome {
    unsafe {
        let data = match OleGetClipboard() { Ok(d) => d, Err(e) => return Outcome::Failed(e.message()) };
        match paste_data_object(HWND(h), &data, to) {
            Ok(true) => Outcome::Done,
            Ok(false) => Outcome::Cancelled,
            // A shell data object that cannot render CF_HDROP (e.g. its source window is gone): plain words, not the raw
            // COM text "Invalid FORMATETC structure".
            Err(e) if e.code() == DV_E_FORMATETC => Outcome::Failed(t!("В буфере обмена нет файлов, которые можно вставить", "The clipboard doesn't contain files that can be pasted", ja: "クリップボードに貼り付けられるファイルがありません", pt: "A área de transferência não contém arquivos que possam ser colados", zh: "剪贴板中没有可粘贴的文件", es: "El portapapeles no contiene archivos que se puedan pegar", de: "Die Zwischenablage enthält keine Dateien, die eingefügt werden können", fr: "Le presse-papiers ne contient aucun fichier à coller", tr: "Panoda yapıştırılabilecek dosya yok", tw: "剪貼簿中沒有可貼上的檔案", ko: "클립보드에 붙여넣을 수 있는 파일이 없습니다").to_string()),
            Err(e) => Outcome::Failed(e.message()),
        }
    }
}

/// Ok(true) = done, Ok(false) = cancelled in a Shell prompt.
fn paste_data_object(h: HWND, data: &IDataObject, to: &PathBuf) -> Result<bool> {
    unsafe {
        let dest = item(to)?;
        let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        fo.SetOwnerWindow(h)?;
        fo.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR)?; // a taken name is asked about, like Explorer (#433)
        if fo.CopyItems(data, &dest).is_ok() {
            fo.PerformOperations()?;
            return Ok(!fo.GetAnyOperationsAborted()?.as_bool());
        }
        if has_virtual_files(data) {
            drop_onto_folder(h, data, &dest)?;
            return Ok(true);
        }
        Err(DV_E_FORMATETC.into())
    }
}

/// Delegates a virtual clipboard data object (e.g. `FileGroupDescriptorW` + `FileContents` from RDP)
/// to the destination folder's own shell `IDropTarget`, matching Explorer's Paste path.
fn drop_onto_folder(h: HWND, data: &IDataObject, dest: &IShellItem) -> Result<()> {
    unsafe {
        let folder: IShellFolder = dest.BindToHandler(None, &BHID_SFObject)?;
        let target: IDropTarget = folder.CreateViewObject(h)?;
        let mut eff = preferred_drop_effect(data)
            .map(|v| DROPEFFECT(v & (DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0)))
            .filter(|&e| e != DROPEFFECT_NONE)
            .unwrap_or(DROPEFFECT_COPY | DROPEFFECT_MOVE);
        target.DragEnter(data, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut eff)?;
        if eff == DROPEFFECT_NONE {
            let _ = target.DragLeave();
            return Err(E_FAIL.into());
        }
        target.Drop(data, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut eff)
    }
}

/// Copy / move into `to`, or recycle. Must not be called while ST is borrowed (the shell pumps messages).
/// A name that is taken in `to` gets Explorer's own box (replace, skip, decide for each); a copy into the folder it came
/// from still becomes "name - Copy". Renaming every clash on the quiet doubled folders and left the old file under the
/// name people open (#433).
pub fn fileop(h: *mut c_void, op: Op, from: &[PathBuf], to: &PathBuf) -> Outcome {
    unsafe {
        let run = || -> Result<IFileOperation> {
            let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            fo.SetOwnerWindow(HWND(h))?;
            fo.SetOperationFlags(match op {
                Op::Delete => FOF_ALLOWUNDO,
                Op::Erase => FILEOPERATION_FLAGS(0), // no undo and no FOF_NOCONFIRMATION: Windows' "delete permanently?" box
                _ => FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR,
            })?;
            let dest = if matches!(op, Op::Delete | Op::Erase) { None } else { Some(item(to)?) };
            for p in from {
                let it = item(p)?;
                match (op, &dest) {
                    (Op::Copy, Some(d)) => fo.CopyItem(&it, d, PCWSTR::null(), None)?,
                    (Op::Move, Some(d)) => fo.MoveItem(&it, d, PCWSTR::null(), None)?,
                    _ => fo.DeleteItem(&it, None)?,
                }
            }
            Ok(fo)
        };
        match run() {
            Ok(fo) => perform(fo),
            Err(e) => Outcome::Failed(e.message()),
        }
    }
}

/// Moves one item to an exact destination path through the shell. Using the destination's name directly avoids
/// a staging move under the source's current name, which may already exist in the destination folder.
pub fn move_as(h: *mut c_void, from: &Path, to: &Path) -> Outcome {
    unsafe {
        let run = || -> Result<IFileOperation> {
            let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            fo.SetOwnerWindow(HWND(h))?;
            fo.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR)?;
            let dest = item(&to.parent().ok_or_else(Error::empty)?.to_path_buf())?;
            let name = to.file_name().ok_or_else(Error::empty)?;
            let name: Vec<u16> = name.encode_wide().chain([0]).collect();
            fo.MoveItem(&item(&from.to_path_buf())?, &dest, PCWSTR(name.as_ptr()), None)?;
            Ok(fo)
        };
        match run() {
            Ok(fo) => perform(fo),
            Err(e) => Outcome::Failed(e.message()),
        }
    }
}

/// Copies one item to an exact destination path through the shell (used when redoing a paste).
pub fn copy_as(h: *mut c_void, from: &Path, to: &Path) -> Outcome {
    unsafe {
        let run = || -> Result<IFileOperation> {
            let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            fo.SetOwnerWindow(HWND(h))?;
            fo.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR)?;
            let dest = item(&to.parent().ok_or_else(Error::empty)?.to_path_buf())?;
            let name = to.file_name().ok_or_else(Error::empty)?;
            let name: Vec<u16> = name.encode_wide().chain([0]).collect();
            fo.CopyItem(&item(&from.to_path_buf())?, &dest, PCWSTR(name.as_ptr()), None)?;
            Ok(fo)
        };
        match run() {
            Ok(fo) => perform(fo),
            Err(e) => Outcome::Failed(e.message()),
        }
    }
}

/// Delete to the Recycle Bin with a progress sink, so the undo record knows exactly which items succeeded and
/// where the shell put them without scanning every drive twice.
pub fn delete_recycle(h: *mut c_void, from: &[PathBuf], cancel: std::sync::Arc<std::sync::atomic::AtomicBool>, pause: std::sync::Arc<std::sync::atomic::AtomicBool>, files: std::sync::Arc<std::sync::atomic::AtomicU64>) -> DeleteResult {
    let new_items = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let deleted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    unsafe {
        let run = || -> Result<Outcome> {
            let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            fo.SetOwnerWindow(HWND(h))?;
            fo.SetOperationFlags(FOF_ALLOWUNDO)?;
            for p in from {
                fo.DeleteItem(&item(p)?, None)?;
            }
            let sink: IFileOperationProgressSink = DeleteSink { new_items: new_items.clone(), deleted: deleted.clone(), cancel, pause, files }.into();
            let cookie = fo.Advise(&sink)?;
            let outcome = perform(fo.clone());
            let _ = fo.Unadvise(cookie);
            Ok(outcome)
        };
        let outcome = run().unwrap_or_else(|e| Outcome::Failed(e.message()));
        let new_paths = std::mem::take(&mut *new_items.lock().unwrap());
        let deleted = std::mem::take(&mut *deleted.lock().unwrap());
        DeleteResult { outcome, new_paths, deleted }
    }
}

/// Rename through the shell: a file in use gets its "Try again" box and a taken name is asked about (#385).
/// Like `fileop`, not while ST is borrowed.
pub fn rename(h: *mut c_void, from: &PathBuf, new: &str) -> Outcome {
    unsafe {
        let run = || -> Result<IFileOperation> {
            let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            fo.SetOwnerWindow(HWND(h))?;
            fo.SetOperationFlags(FOF_ALLOWUNDO)?;
            fo.RenameItem(&item(from)?, PCWSTR(wide(&PathBuf::from(new)).as_ptr()), None)?;
            Ok(fo)
        };
        match run() {
            Ok(fo) => perform(fo),
            Err(e) => Outcome::Failed(e.message()),
        }
    }
}

/// Background thumbnail loaders: GetImage for each (era, row, path) asked for, result posted to the main window.
/// Several threads: a folder seen for the first time has its pictures made one by one by their handlers (3D models,
/// videos, folders made of their contents), and with one thread the last one waited for all the others.
pub fn start_thumbs(main: isize) {
    use super::thumbq::{Ask, THUMBS};
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(4, 8));
    for _ in 0..threads {
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            loop {
                let Ask { era, row, path, make } = THUMBS.next(|| super::GEN.load(std::sync::atomic::Ordering::Relaxed));
                let t = super::thumb();
                let Some(bmp) = picture(&path, t, make) else {
                    // not in Windows' cache: its turn comes after those on screen that are
                    if !make { THUMBS.push(Ask { era, row, path, make: true }); }
                    continue;
                };
                let padded = pad(bmp.0, t);
                windows_sys::Win32::Graphics::Gdi::DeleteObject(bmp.0 as _);
                if padded.is_null() { continue; }
                let b = Box::new((era, row, padded as isize));
                let _ = PostMessageW(Some(HWND(main as *mut c_void)), super::WM_THUMB, WPARAM(Box::into_raw(b) as usize), LPARAM(0));
            }
        });
    }
}

/// The picture of `path`, at most `t` pixels on a side. `make`: false only looks into Windows' thumbnail cache, true reads
/// the file when it is not there.
unsafe fn picture(path: &std::path::Path, t: i32, make: bool) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    unsafe {
        let norm = PathBuf::from(path.to_string_lossy().replace('/', "\\"));
        let f = SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(PCWSTR(wide(&norm).as_ptr()), None).ok()?;
        // never bigger than the cell: a folder asked at 144 px came back 256 px and pad() cut it off (#988)
        if make { return f.GetImage(SIZE { cx: t, cy: t }, SIIGBF_RESIZETOFIT).ok(); }
        let bmp = f.GetImage(SIZE { cx: t, cy: t }, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY | SIIGBF_INCACHEONLY).ok()?;
        let mut bm: windows_sys::Win32::Graphics::Gdi::BITMAP = std::mem::zeroed();
        windows_sys::Win32::Graphics::Gdi::GetObjectW(bmp.0 as _, size_of_val(&bm) as i32, &mut bm as *mut _ as _);
        if bm.bmWidth >= t || bm.bmHeight >= t { return Some(bmp); }
        windows_sys::Win32::Graphics::Gdi::DeleteObject(bmp.0 as _); // smaller than asked: kept from a smaller view, or a small picture
        None
    }
}

/// The item's picture, at most `size` on a side, as an HBITMAP the caller deletes. Blocks: for worker threads.
pub fn image(path: &PathBuf, size: i32) -> Option<isize> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let bmp = SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(PCWSTR(wide(path).as_ptr()), None)
            .and_then(|f| f.GetImage(SIZE { cx: size, cy: size }, SIIGBF_RESIZETOFIT));
        CoUninitialize();
        bmp.ok().map(|b| b.0 as isize)
    }
}

/// Centers `src` (any size up to `t`, 32-bit with alpha) on a transparent t x t bitmap: ImageList_Add needs exact sizes.
unsafe fn pad(src: *mut c_void, t: i32) -> *mut c_void {
    use windows_sys::Win32::Graphics::Gdi::*;
    unsafe {
        let mut bm: BITMAP = std::mem::zeroed();
        GetObjectW(src as _, size_of::<BITMAP>() as i32, &mut bm as *mut _ as _);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: t, biHeight: -t, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..std::mem::zeroed() };
        let mut bits = std::ptr::null_mut();
        let dst = CreateDIBSection(std::ptr::null_mut(), &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if dst.is_null() { return std::ptr::null_mut(); }
        let (dc, sdc) = (CreateCompatibleDC(std::ptr::null_mut()), CreateCompatibleDC(std::ptr::null_mut()));
        let (o1, o2) = (SelectObject(dc, dst), SelectObject(sdc, src as _));
        BitBlt(dc, (t - bm.bmWidth) / 2, (t - bm.bmHeight) / 2, bm.bmWidth, bm.bmHeight, sdc, 0, 0, SRCCOPY);
        SelectObject(dc, o1); SelectObject(sdc, o2);
        DeleteDC(dc); DeleteDC(sdc);
        dst
    }
}

/// Like `pad`, but for the grouped icon view: places the thumb() square `src` at the bottom of a thumb() x
/// (thumb() + top) bitmap, leaving `top` transparent pixels above it for the taller date heading.
pub unsafe fn pad_group(src: *mut c_void) -> *mut c_void {
    use windows_sys::Win32::Graphics::Gdi::*;
    unsafe {
        let (t, top) = (super::thumb(), super::ui::sc(super::GROUP_HEAD_PAD));
        let mut bm: BITMAP = std::mem::zeroed();
        GetObjectW(src as _, size_of::<BITMAP>() as i32, &mut bm as *mut _ as _);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: t, biHeight: -(t + top), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..std::mem::zeroed() };
        let mut bits = std::ptr::null_mut();
        let dst = CreateDIBSection(std::ptr::null_mut(), &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if dst.is_null() { return std::ptr::null_mut(); }
        let (dc, sdc) = (CreateCompatibleDC(std::ptr::null_mut()), CreateCompatibleDC(std::ptr::null_mut()));
        let (o1, o2) = (SelectObject(dc, dst), SelectObject(sdc, src as _));
        BitBlt(dc, (t - bm.bmWidth) / 2, top + (t - bm.bmHeight) / 2, bm.bmWidth, bm.bmHeight, sdc, 0, 0, SRCCOPY);
        SelectObject(dc, o1); SelectObject(sdc, o2);
        DeleteDC(dc); DeleteDC(sdc);
        dst
    }
}

/// Puts `paths` on the system clipboard like Explorer: the shell's own data object plus the "Preferred DropEffect"
/// marker (copy or cut), so Ctrl+V works in a real Explorer window and in other file managers.
pub fn clip_set(h: *mut c_void, paths: &[PathBuf], cut: bool) -> Result<()> {
    unsafe {
        let data: IDataObject = ui(HWND(h), paths)?;
        let fmt = FORMATETC { cfFormat: RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        let hg = GlobalAlloc(GMEM_MOVEABLE, 4)?;
        *(GlobalLock(hg) as *mut u32) = if cut { DROPEFFECT_MOVE.0 } else { DROPEFFECT_COPY.0 };
        let _ = GlobalUnlock(hg);
        let med = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: hg }, pUnkForRelease: std::mem::ManuallyDrop::new(None) };
        data.SetData(&fmt, &med, true)?; // the data object owns the memory from here
        when_free(|| OleSetClipboard(&data))
    }
}

/// Runs `set` again for up to 0.2 s while another program has the clipboard open (a clipboard history reads every change):
/// without that a copy was lost (#2816).
pub fn when_free(mut set: impl FnMut() -> Result<()>) -> Result<()> {
    let mut tries = 0;
    loop {
        match set() {
            Err(e) if e.code() == CLIPBRD_E_CANT_OPEN && tries < 10 => tries += 1,
            r => return r,
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Hands what this process put on the clipboard over to Windows, so it outlives our windows: the clipboard otherwise only
/// holds a pointer to the files inside this program (upstream #3019). Does nothing if the clipboard is someone else's.
pub fn clip_flush() {
    unsafe {
        let _ = when_free(|| OleFlushClipboard());
    }
}

fn has_clipboard_format(name: PCWSTR) -> bool {
    unsafe { IsClipboardFormatAvailable(RegisterClipboardFormatW(name)).is_ok() }
}

fn preferred_drop_effect(o: &IDataObject) -> Option<u32> {
    unsafe {
        let fmt = FORMATETC { cfFormat: RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        let mut m = o.GetData(&fmt).ok()?;
        let p = GlobalLock(m.u.hGlobal) as *const u32;
        let v = (!p.is_null()).then(|| *p);
        let _ = GlobalUnlock(m.u.hGlobal);
        ReleaseStgMedium(&mut m);
        v
    }
}

/// What is on the system clipboard as files: (paths, cut?). None = no files there.
/// Something Paste can take: files, shell items such as a phone's (#160), or virtual files such as RDP's (#617).
/// Without any of them it is greyed out (#438).
pub fn can_paste() -> bool {
    unsafe {
        IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok()
            || has_clipboard_format(w!("Shell IDList Array"))
            || has_clipboard_format(w!("FileGroupDescriptorW"))
            || has_clipboard_format(w!("FileGroupDescriptor"))
    }
}

/// Files or folders with paths on the clipboard: what "Paste shortcut" can point shortcuts at. Shell items and virtual
/// files (a phone's, RDP's) have no path for a `.lnk`, so they leave it greyed out.
pub fn can_paste_link() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() }
}

pub fn clip_get() -> Option<(Vec<PathBuf>, bool)> {
    unsafe {
        let o = OleGetClipboard().ok()?;
        let paths = hdrop_paths(&o).ok().filter(|p| !p.is_empty())?;
        let cut = preferred_drop_effect(&o).is_some_and(|v| v & DROPEFFECT_MOVE.0 != 0);
        Some((paths, cut))
    }
}

pub fn clip_clear() { unsafe { let _ = OleSetClipboard(None); } }

/// Plain text on the clipboard ("Copy as path").
pub fn clip_text(h: *mut c_void, text: &str) -> Result<()> {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(Some(HWND(h)))?;
        let put = (|| {
            EmptyClipboard()?;
            let hg = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            std::ptr::copy_nonoverlapping(wide.as_ptr(), GlobalLock(hg) as *mut u16, wide.len());
            let _ = GlobalUnlock(hg);
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hg.0)))?; // the clipboard owns the memory from here
            Ok(())
        })();
        let _ = CloseClipboard();
        put
    }
}

struct Pidls(Vec<*mut ITEMIDLIST>);
impl Drop for Pidls { fn drop(&mut self) { for p in &self.0 { unsafe { CoTaskMemFree(Some(*p as *const c_void)) }; } } }

/// Shell menus, clipboard and drag data all use the same item binding.
fn ui<T: Interface>(h: HWND, paths: &[PathBuf]) -> Result<T> {
    selection_ui(h, paths, super::desk())
}

pub fn data_object_for(h: *mut c_void, paths: &[PathBuf]) -> Result<IDataObject> {
    ui(HWND(h), paths)
}

fn selection_ui<T: Interface>(h: HWND, paths: &[PathBuf], desktop: bool) -> Result<T> {
    unsafe {
        let mut abs = Pidls(vec![]);
        for p in paths {
            abs.0.push(SHGetIDListFromObject(&item(p)?)?);
        }
        if desktop && paths.windows(2).any(|p| p[0].parent() != p[1].parent()) {
            // User and Public Desktop files have different filesystem parents. Binding a Public Desktop
            // child ID to the first item's folder can target another file with the same name.
            // Parse each path through the Desktop folder so its PIDL is a real Desktop child on every Windows
            // build; full file-system PIDLs from another parent crashed the shell menu on Windows 11 26200 (#1042).
            let desktop_folder: IShellFolder = SHGetDesktopFolder()?;
            let mut ids: Vec<*const ITEMIDLIST> = Vec::with_capacity(paths.len());
            for p in paths {
                let mut name = wide(p);
                let mut pidl = std::ptr::null_mut();
                desktop_folder.ParseDisplayName(h, None::<&IBindCtx>, PWSTR(name.as_mut_ptr()), None, &mut pidl, std::ptr::null_mut())?;
                abs.0.push(pidl);
                ids.push(pidl.cast_const());
            }
            return desktop_folder.GetUIObjectOf(h, &ids, None);
        }
        let parent: IShellFolder = SHBindToParent(abs.0[0], None)?;
        let kids: Vec<*const ITEMIDLIST> = abs.0.iter().map(|&p| ILFindLastID(p) as *const _).collect();
        parent.GetUIObjectOf(h, &kids, None)
    }
}

/// The folder's own background context menu (empty space), as the Shell builds it for Explorer.
fn background_ui(h: HWND, dir: &Path) -> Result<IContextMenu> {
    unsafe {
        let folder: IShellFolder = item(&dir.to_path_buf())?.BindToHandler(None, &BHID_SFObject)?;
        folder.CreateViewObject(h)
    }
}

const CMIC_MASK_ASYNCOK: u32 = 0x0010_0000;
const CMIC_MASK_NOASYNC: u32 = 0x0000_0100;
const QUERY_TIMEOUT_MS: u64 = 4_000;

#[derive(Clone)]
enum MenuMessages {
    Native(IContextMenu2),
    Themed(IContextMenu3),
}

thread_local! { static MENU_MESSAGES: RefCell<Option<MenuMessages>> = const { RefCell::new(None) }; }
static SHELL_MENU_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static MENU_HOST_REG: std::sync::Once = std::sync::Once::new();

struct MenuMessagesGuard;
impl MenuMessagesGuard {
    fn set(msg: Option<MenuMessages>) -> Self { MENU_MESSAGES.set(msg); Self }
}
impl Drop for MenuMessagesGuard {
    fn drop(&mut self) { MENU_MESSAGES.set(None); }
}

/// Forward popup initialization and drawing back to the Shell, including dynamic submenus.
/// Clones the COM interface out of TLS before invoking it so nested Shell callbacks cannot re-enter RefCell.
pub fn menu_msg(m: u32, wp: usize, lp: isize) -> Option<isize> {
    let handled = if matches!(m, super::WM_DRAWITEM | super::WM_MEASUREITEM) { 1 } else { 0 };
    let active = MENU_MESSAGES.with_borrow(|c| c.clone())?;
    unsafe {
        match active {
            MenuMessages::Themed(cm) => {
                let mut result = LRESULT(handled);
                cm.HandleMenuMsg2(m, WPARAM(wp), LPARAM(lp), Some(&mut result)).ok()?;
                Some(if handled != 0 { handled } else { result.0 })
            }
            MenuMessages::Native(cm) if m != super::WM_MENUCHAR => cm.HandleMenuMsg(m, WPARAM(wp), LPARAM(lp)).ok().map(|_| handled),
            _ => None,
        }
    }
}

/// Localized display name of Windows' "Send to > Compressed (zipped) folder", cached once to avoid per-click disk I/O.
pub(crate) fn system_zip_name() -> Option<String> {
    static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let dir = PathBuf::from(std::env::var_os("APPDATA")?).join(r"Microsoft\Windows\SendTo");
        let f = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ZFSendToTarget")))?;
        let mut fi: super::SHFILEINFOW = unsafe { std::mem::zeroed() };
        let ok = unsafe { super::SHGetFileInfoW(wide(&f).as_ptr(), 0, &mut fi, size_of::<super::SHFILEINFOW>() as u32, super::SHGFI_DISPLAYNAME) };
        if ok != 0 {
            let end = fi.szDisplayName.iter().position(|&c| c == 0).unwrap_or(fi.szDisplayName.len());
            let s = String::from_utf16_lossy(&fi.szDisplayName[..end]);
            if !s.is_empty() { return Some(s); }
        }
        f.file_stem().map(|s| s.to_string_lossy().into_owned())
    }).clone()
}

/// Strips matching Windows "Compressed (zipped) folder" rows from a single populated menu level without expanding submenus.
pub(crate) unsafe fn strip_system_zip(menu: HMENU) {
    let Some(name) = system_zip_name() else { return };
    unsafe { strip_menu_name(menu, &name); }
}

unsafe fn strip_menu_name(menu: HMENU, name: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{DeleteMenu, GetMenuItemCount, GetMenuStringW, MF_BYPOSITION};
    unsafe {
        for i in (0..GetMenuItemCount(Some(menu)).max(0)).rev() {
            let mut b = [0u16; 256];
            let n = GetMenuStringW(menu, i as u32, Some(&mut b), MF_BYPOSITION);
            if String::from_utf16_lossy(&b[..n.max(0) as usize]).replace('&', "").eq_ignore_ascii_case(name) {
                let _ = DeleteMenu(menu, i as u32, MF_BYPOSITION);
            }
        }
    }
}

fn is_plain_command(ftype: u32, has_submenu: bool, id: u32) -> bool {
    (1..=0x7FFF).contains(&id) && !has_submenu && (ftype & (MFT_SEPARATOR.0 | MFT_OWNERDRAW.0)) == 0
}

/// Replace the Shell's Home pin verbs without probing submenus, separators, or third-party owner-draw entries.
fn hide_shell_pins(cm: &IContextMenu, menu: HMENU) {
    unsafe {
        for pos in (0..GetMenuItemCount(Some(menu)).max(0)).rev() {
            let mut mi = MENUITEMINFOW { cbSize: size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_FTYPE | MIIM_ID | MIIM_SUBMENU, ..Default::default() };
            if GetMenuItemInfoW(menu, pos as u32, true, &mut mi).is_err() { continue; }
            if !is_plain_command(mi.fType.0, !mi.hSubMenu.is_invalid(), mi.wID) { continue; }
            let mut verb = [0u16; 64];
            if cm.GetCommandString((mi.wID - 1) as usize, GCS_VERBW, None, PSTR(verb.as_mut_ptr().cast()), verb.len() as u32).is_err() { continue; }
            let end = verb.iter().position(|&c| c == 0).unwrap_or(verb.len());
            let verb = String::from_utf16_lossy(&verb[..end]);
            if verb.eq_ignore_ascii_case("pintohome") || verb.eq_ignore_ascii_case("unpinfromhome") {
                let _ = DeleteMenu(menu, pos as u32, MF_BYPOSITION);
            }
        }
    }
}

unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> BOOL {
    unsafe { (*(lp.0 as *mut Vec<isize>)).push(h.0 as isize); }
    TRUE
}

pub(crate) fn top_windows() -> Vec<isize> {
    let mut v: Vec<isize> = vec![];
    unsafe { let _ = EnumWindows(Some(collect), LPARAM(&mut v as *mut _ as isize)); }
    v
}

/// Dialogs the shell opens for a command ("Open with" > choose another app, Properties) can land partly or fully off
/// screen on some setups. For a few seconds after the command, any new window that sticks out of its monitor is centered
/// back inside the monitor's work area (works on any resolution, DPI, and multi-monitor layout).
pub(crate) fn keep_on_screen(before: Vec<isize>) {
    std::thread::spawn(move || {
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(150));
            for h in top_windows().into_iter().filter(|h| !before.contains(h)) {
                let _ = winrust_common::place::reposition_dialog(h as _, false);
            }
        }
    });
}

pub enum MenuChoice { Dismissed, Shell { mutates: bool }, Delete, Rename, Paste, Custom(u32) }

fn command_verb(cm: &IContextMenu, id: i32) -> Option<String> {
    unsafe {
        let mut verb = [0u16; 128];
        cm.GetCommandString((id - 1) as usize, GCS_VERBW, None, PSTR(verb.as_mut_ptr().cast()), verb.len() as u32).ok()?;
        let end = verb.iter().position(|&c| c == 0).unwrap_or(verb.len());
        Some(String::from_utf16_lossy(&verb[..end]).to_ascii_lowercase())
    }
}

/// Shell verbs that only open, inspect, print or copy data. Unknown extension verbs are treated as possibly
/// changing files: clearing undo history is safer than later undoing an operation older than such a change.
fn shell_verb_is_read_only(verb: &str) -> bool {
    matches!(verb,
        "open" | "openas" | "openwith" | "opennew" | "opencontaining" | "explore" | "find" |
        "properties" | "copy" | "cut" | "copyaspath" | "print" | "printto" | "preview" | "share" |
        "pintohome" | "unpinfromhome" | "pintostart" | "unpinfromstart" | "pin" | "unpin" |
        "link" | "edit" | "play" | "browse" | "select" | "view" | "refresh" | "customize" | "tiles" | "window"
    )
}

unsafe extern "system" fn menu_host_proc(h: windows_sys::Win32::Foundation::HWND, m: u32, wp: windows_sys::Win32::Foundation::WPARAM, lp: windows_sys::Win32::Foundation::LPARAM) -> windows_sys::Win32::Foundation::LRESULT {
    unsafe {
        match m {
            super::WM_DRAWITEM | super::WM_MEASUREITEM if super::menu::message(h, m, lp) => 1,
            super::WM_INITMENUPOPUP => {
                let res = menu_msg(m, wp, lp);
                strip_system_zip(HMENU(wp as *mut c_void));
                if super::menu::themed_shell_active() { super::menu::init_shell_popup(wp as _); }
                res.unwrap_or_else(|| windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(h, m, wp, lp))
            }
            super::WM_MENUCHAR if super::menu::themed_shell_active() => menu_msg(m, wp, lp).filter(|&r| r != 0)
                .or_else(|| super::menu::menu_char(lp as _, wp as u16))
                .unwrap_or_else(|| windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(h, m, wp, lp)),
            super::WM_DRAWITEM | super::WM_MEASUREITEM => menu_msg(m, wp, lp)
                .unwrap_or_else(|| windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(h, m, wp, lp)),
            _ => windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(h, m, wp, lp),
        }
    }
}

/// `wait`: CMIC_MASK_ASYNCOK on a thread with a message loop, CMIC_MASK_NOASYNC on one that ends after the call.
unsafe fn invoke_shell_verb(cm: &IContextMenu, hwnd: HWND, id: i32, pt: POINT, wait: u32) -> Result<()> {
    let ci = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_PTINVOKE | wait,
        hwnd,
        lpVerb: PCSTR((id - 1) as usize as *const u8),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: pt,
        ..Default::default()
    };
    let before = top_windows();
    let res = unsafe { cm.InvokeCommand(&ci as *const _ as *const CMINVOKECOMMANDINFO) };
    if res.is_ok() { keep_on_screen(before); }
    res
}

/// Runs the shell menu synchronously on the current thread (used only for MTP portable items whose IShellItem lives in main TLS).
unsafe fn show_inline(hwnd: HWND, paths: &[PathBuf], extra: &[(u32, &str)], pt: POINT, shift: bool, themed: bool, undoable: bool) -> Result<MenuChoice> {
    unsafe {
        let cm: IContextMenu = ui(hwnd, paths)?;
        let menu = CreatePopupMenu()?;
        let mut popup = super::menu::Popup::new(menu.0);
        cm.QueryContextMenu(menu, 0, 1, 0x7FFF, if shift { CMF_NORMAL | CMF_EXTENDEDVERBS } else { CMF_NORMAL }).ok()?;
        strip_system_zip(menu);
        if extra.iter().any(|&(id, _)| id == super::MENU_PIN) { hide_shell_pins(&cm, menu); }
        if !extra.is_empty() {
            let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null());
            for (id, text) in extra.iter().rev() {
                let t: Vec<u16> = text.encode_utf16().chain([0]).collect();
                let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_STRING, *id as usize, PCWSTR(t.as_ptr()));
            }
        }
        if themed { popup.apply_shell_theme(); }
        let msg = if super::menu::themed_shell_active() { cm.cast::<IContextMenu3>().ok().map(MenuMessages::Themed) } else { None };
        let _guard = MenuMessagesGuard::set(msg.or_else(|| cm.cast::<IContextMenu2>().ok().map(MenuMessages::Native)));
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenuEx(menu, TPM_RETURNCMD.0 | TPM_RIGHTBUTTON.0, pt.x, pt.y, hwnd, None).0;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        drop(_guard);
        if id == 0 || extra.iter().any(|e| e.0 as i32 == id) {
            return Ok(if id == 0 { MenuChoice::Dismissed } else { MenuChoice::Custom(id as u32) });
        }
        if id > 0 {
            let verb = if undoable { command_verb(&cm, id) } else { None };
            if undoable {
                match verb.as_deref() {
                    Some("delete") => return Ok(MenuChoice::Delete),
                    Some("rename") => return Ok(MenuChoice::Rename),
                    Some("paste") => return Ok(MenuChoice::Paste),
                    _ => {}
                }
            }
            invoke_shell_verb(&cm, hwnd, id, pt, CMIC_MASK_ASYNCOK)?;
            let mutates = undoable && !verb.as_deref().is_some_and(shell_verb_is_read_only);
            return Ok(MenuChoice::Shell { mutates });
        }
        Ok(MenuChoice::Dismissed)
    }
}

fn wait_menu_event(done_ev: windows_sys::Win32::Foundation::HANDLE, ready: &std::sync::atomic::AtomicBool, cancelled: &std::sync::atomic::AtomicBool, timeout_ms: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let started = std::time::Instant::now();
    loop {
        let is_ready = ready.load(Relaxed);
        let wait_ms = if is_ready {
            100u32
        } else {
            let elapsed = started.elapsed().as_millis() as u64;
            if elapsed >= timeout_ms {
                cancelled.store(true, Relaxed);
                return false;
            }
            (timeout_ms - elapsed).min(50) as u32
        };
        let r = unsafe { MsgWaitForMultipleObjects(1, &done_ev, 0, wait_ms, QS_PAINT | QS_TIMER | QS_SENDMESSAGE | QS_KEY) };
        if r == 0 { return true; } // WAIT_OBJECT_0: worker finished
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // Keep the main window painting and responsive to DWM/SendMessage while QueryContextMenu runs off-thread.
            while PeekMessageW(&mut msg, std::ptr::null_mut(), WM_PAINT, WM_PAINT, PM_REMOVE) != 0 { DispatchMessageW(&msg); }
            while PeekMessageW(&mut msg, std::ptr::null_mut(), WM_TIMER, WM_TIMER, PM_REMOVE) != 0 { DispatchMessageW(&msg); }
            while PeekMessageW(&mut msg, std::ptr::null_mut(), WM_KEYDOWN, WM_KEYDOWN, PM_REMOVE) != 0 {
                if msg.wParam == 0x1B && !ready.load(Relaxed) {
                    cancelled.store(true, Relaxed);
                    return false;
                }
            }
            let _ = PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
        }
    }
}

pub fn show(h: *mut c_void, paths: &[PathBuf], extra: &[(u32, &str)], at: Option<windows_sys::Win32::Foundation::POINT>, undoable: bool) -> Result<MenuChoice> {
    show_impl(h, paths, None, extra, at, undoable)
}

/// The folder's own classic Shell menu (right click on empty space), with no selection behind it.
/// `extra` = our own items to put on top (the Shell's folder menu has no Paste or Refresh: Explorer's view owns those).
pub fn show_background(h: *mut c_void, dir: &std::path::Path, extra: &[(u32, &str)], at: Option<windows_sys::Win32::Foundation::POINT>, undoable: bool) -> Result<MenuChoice> {
    show_impl(h, &[], Some(dir), extra, at, undoable)
}

fn show_impl(h: *mut c_void, paths: &[PathBuf], background: Option<&std::path::Path>, extra: &[(u32, &str)], at: Option<windows_sys::Win32::Foundation::POINT>, undoable: bool) -> Result<MenuChoice> {
    use std::sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}, mpsc};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
    if SHELL_MENU_BUSY.swap(true, Relaxed) { return Ok(MenuChoice::Dismissed); }
    struct BusyGuard;
    impl Drop for BusyGuard { fn drop(&mut self) { SHELL_MENU_BUSY.store(false, Relaxed); } }
    let _busy = BusyGuard;

    unsafe {
        let hwnd = HWND(h);
        let pt = match at {
            Some(at) => POINT { x: at.x, y: at.y },
            None => { let mut pt = POINT::default(); GetCursorPos(&mut pt)?; pt }
        };
        let shift = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) < 0; // VK_SHIFT
        let desktop = super::desk();
        let themed = desktop && super::desktop_menu_theme().exists();
        if paths.iter().any(|p| is_portable(p)) {
            return show_inline(hwnd, paths, extra, pt, shift, themed, undoable);
        }

        struct EventHandle(usize);
        impl EventHandle {
            fn raw(&self) -> windows_sys::Win32::Foundation::HANDLE { self.0 as _ }
            fn set(&self) { unsafe { SetEvent(self.raw()); } }
        }
        impl Drop for EventHandle {
            fn drop(&mut self) { if self.0 != 0 { unsafe { windows_sys::Win32::Foundation::CloseHandle(self.raw()); } } }
        }

        let done_ev = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        if done_ev.is_null() {
            return if background.is_some() { Err(E_ABORT.into()) } else { show_inline(hwnd, paths, extra, pt, shift, themed, undoable) };
        }
        let ev = Arc::new(EventHandle(done_ev as usize));
        let ev_w = Arc::clone(&ev);
        let main_raw = h as isize;
        let dpi = (super::ui::sc(96) as u32).max(96);
        let paths_owned = paths.to_vec();
        let background_owned = background.map(std::path::Path::to_path_buf);
        let extra_owned: Vec<(u32, String)> = extra.iter().map(|&(id, s)| (id, s.to_string())).collect();
        let ready = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let (ready_w, cancel_w) = (Arc::clone(&ready), Arc::clone(&cancelled));
        let (tx, rx) = mpsc::channel::<Result<MenuChoice>>();

        let spawned = std::thread::Builder::new().name("rx-shell-menu".into()).spawn(move || {
            struct OleGuard(bool);
            impl Drop for OleGuard { fn drop(&mut self) { if self.0 { unsafe { OleUninitialize(); } } } }
            struct HostGuard(HWND);
            impl Drop for HostGuard { fn drop(&mut self) { if !self.0.0.is_null() { unsafe { let _ = DestroyWindow(self.0); } } } }

            let ole_ok = OleInitialize(None).is_ok();
            let _ole = OleGuard(ole_ok);
            super::ui::set_dpi(dpi);
            let inst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
            let cls = super::w("RxShellMenuHost");
            MENU_HOST_REG.call_once(|| {
                let wc = windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSW {
                    lpfnWndProc: Some(menu_host_proc), hInstance: inst, lpszClassName: cls.as_ptr(), ..std::mem::zeroed()
                };
                windows_sys::Win32::UI::WindowsAndMessaging::RegisterClassW(&wc);
            });
            let host_raw = windows_sys::Win32::UI::WindowsAndMessaging::CreateWindowExW(
                windows_sys::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW,
                cls.as_ptr(), std::ptr::null(), windows_sys::Win32::UI::WindowsAndMessaging::WS_POPUP,
                pt.x, pt.y, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), inst, std::ptr::null(),
            );
            let host = HWND(host_raw);
            let _host = HostGuard(host);

            let signal = |res: Result<MenuChoice>| {
                let _ = tx.send(res);
                ev_w.set();
            };

            let built = (|| -> Result<(IContextMenu, super::menu::Popup, HMENU)> {
                let cm: IContextMenu = match &background_owned {
                    Some(dir) => background_ui(host, dir)?,
                    None => selection_ui(host, &paths_owned, desktop)?,
                };
                let menu = CreatePopupMenu()?;
                let popup = super::menu::Popup::new(menu.0);
                cm.QueryContextMenu(menu, 0, 1, 0x7FFF, if shift { CMF_NORMAL | CMF_EXTENDEDVERBS } else { CMF_NORMAL }).ok()?;
                Ok((cm, popup, menu))
            })();

            let (cm, mut popup, menu) = match built {
                Ok(v) => v,
                Err(e) => { signal(Err(e)); return; }
            };
            if cancel_w.load(Relaxed) { return; }

            strip_system_zip(menu);
            if extra_owned.iter().any(|&(id, _)| id == super::MENU_PIN) { hide_shell_pins(&cm, menu); }
            if !extra_owned.is_empty() {
                let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null());
                for (id, text) in extra_owned.iter().rev() {
                    let t: Vec<u16> = text.encode_utf16().chain([0]).collect();
                    let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_STRING, *id as usize, PCWSTR(t.as_ptr()));
                }
            }
            if themed { popup.apply_shell_theme(); }
            let msg = if super::menu::themed_shell_active() { cm.cast::<IContextMenu3>().ok().map(MenuMessages::Themed) } else { None };
            let _guard = MenuMessagesGuard::set(msg.or_else(|| cm.cast::<IContextMenu2>().ok().map(MenuMessages::Native)));

            ready_w.store(true, Relaxed);
            let _ = SetForegroundWindow(host);
            let id = TrackPopupMenuEx(menu, TPM_RETURNCMD.0 | TPM_RIGHTBUTTON.0, pt.x, pt.y, host, None).0;
            let _ = PostMessageW(Some(host), WM_NULL, WPARAM(0), LPARAM(0));
            drop(_guard);

            if id == 0 || extra_owned.iter().any(|e| e.0 as i32 == id) {
                if !desktop && GetForegroundWindow() == host {
                    let _ = SetForegroundWindow(HWND(main_raw as *mut c_void));
                }
                signal(Ok(if id == 0 { MenuChoice::Dismissed } else { MenuChoice::Custom(id as u32) }));
                return;
            }
            // the bin's own "properties" verb answers "not available" when invoked from here; ShellExecuteEx opens it (#1106)
            if paths_owned.len() == 1 && super::is_bin(&paths_owned[0]) && command_verb(&cm, id).as_deref() == Some("properties") {
                signal(Ok(MenuChoice::Custom(super::MENU_PROPERTIES)));
                return;
            }
            let verb = if undoable { command_verb(&cm, id) } else { None };
            if undoable {
                let intercepted = match verb.as_deref() {
                    Some("delete") => Some(MenuChoice::Delete),
                    Some("rename") => Some(MenuChoice::Rename),
                    Some("paste") => Some(MenuChoice::Paste),
                    _ => None,
                };
                if let Some(choice) = intercepted {
                    if !desktop && GetForegroundWindow() == host {
                        let _ = SetForegroundWindow(HWND(main_raw as *mut c_void));
                    }
                    signal(Ok(choice));
                    return;
                }
            }
            let mutates = undoable && !verb.as_deref().is_some_and(shell_verb_is_read_only);
            // Release the main UI thread immediately while InvokeCommand runs off-thread.
            signal(Ok(MenuChoice::Shell { mutates }));
            let _ = invoke_shell_verb(&cm, HWND(main_raw as *mut c_void), id, pt, CMIC_MASK_NOASYNC);
            // Preserve any clipboard data (e.g. Copy / Cut / Copy as path) before OleUninitialize.
            let _ = OleFlushClipboard();
            let _ = PostMessageW(Some(HWND(main_raw as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0));
            drop(popup);
        });

        if spawned.is_err() {
            return if background.is_some() { Err(E_ABORT.into()) } else { show_inline(hwnd, paths, extra, pt, shift, themed, undoable) };
        }
        let finished = wait_menu_event(ev.raw(), &ready, &cancelled, QUERY_TIMEOUT_MS);
        if !finished { return Err(E_ABORT.into()); }
        rx.recv().unwrap_or(Ok(MenuChoice::Dismissed))
    }
}

#[test]
fn mixed_desktop_selection_keeps_same_named_files_distinct() {
    use std::fs;

    init();
    let root = std::env::temp_dir().join(format!("rx-mixed-desktop-{}", std::process::id()));
    let paths = [root.join("user").join("same.txt"), root.join("public").join("same.txt")];
    for path in &paths {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"desktop selection fixture").unwrap();
    }
    unsafe {
        let data: IDataObject = selection_ui(HWND::default(), &paths, true).unwrap();
        let selected = hdrop_paths(&data).unwrap();
        let cm: IContextMenu = selection_ui(HWND::default(), &paths, true).unwrap();
        let menu = CreatePopupMenu().unwrap();
        let loaded = cm.QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL);
        let menu_items = GetMenuItemCount(Some(menu));
        DestroyMenu(menu).unwrap();
        // the shell answers with long names, TEMP may be a short one (RUNNER~1 on CI)
        let real = |v: &[PathBuf]| { let mut v: Vec<PathBuf> = v.iter().map(|p| fs::canonicalize(p).unwrap()).collect(); v.sort(); v };
        let (got, want) = (real(&selected), real(&paths));
        fs::remove_dir_all(root).unwrap();
        assert_eq!(got, want);
        loaded.ok().unwrap();
        assert!(menu_items > 0);
    }
}

#[cfg(test)]
pub fn menu_dump(paths: &[PathBuf]) -> Vec<String> {
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuItemID, GetMenuStringW, GetSubMenu, MF_BYPOSITION};
    fn walk(cm2: Option<&IContextMenu2>, m: HMENU, depth: usize, out: &mut Vec<String>) {
        unsafe {
            strip_system_zip(m);
            for i in 0..GetMenuItemCount(Some(m)).max(0) as u32 {
                let mut b = [0u16; 256];
                let n = GetMenuStringW(m, i, Some(&mut b), MF_BYPOSITION);
                out.push(format!("{}{} (id {})", "  ".repeat(depth), String::from_utf16_lossy(&b[..n.max(0) as usize]), GetMenuItemID(m, i as i32)));
                let sub = GetSubMenu(m, i as i32);
                if !sub.is_invalid() {
                    if let Some(c2) = cm2 { let _ = c2.HandleMenuMsg(0x0117, WPARAM(sub.0 as usize), LPARAM(0)); }
                    walk(cm2, sub, depth + 1, out);
                }
            }
        }
    }
    let mut out = vec![];
    unsafe {
        let cm: IContextMenu = ui(HWND::default(), paths).unwrap();
        let menu = CreatePopupMenu().unwrap();
        cm.QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL).ok().unwrap();
        let cm2 = cm.cast::<IContextMenu2>().ok();
        walk(cm2.as_ref(), menu, 0, &mut out);
    }
    out
}

#[cfg(test)]
mod menu_hang_tests {
    use super::*;
    use std::sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}};

    #[test]
    fn plain_command_filter_skips_submenus_separators_and_owner_draw() {
        assert!(is_plain_command(MFT_STRING.0, false, 42));
        assert!(!is_plain_command(MFT_STRING.0, true, 42));
        assert!(!is_plain_command(MFT_SEPARATOR.0, false, 42));
        assert!(!is_plain_command(MFT_OWNERDRAW.0, false, 42));
        assert!(!is_plain_command(MFT_STRING.0, false, 0));
        assert!(!is_plain_command(MFT_STRING.0, false, 0x9001));
    }

    #[test]
    fn strip_menu_name_removes_matching_entry_case_insensitively() {
        unsafe {
            let m = CreatePopupMenu().unwrap();
            let a = super::super::w("蓝牙设备");
            let b = super::super::w("压缩(zipped)文件夹");
            let c = super::super::w("桌面快捷方式");
            let _ = AppendMenuW(m, MF_STRING, 1, PCWSTR(a.as_ptr()));
            let _ = AppendMenuW(m, MF_STRING, 2, PCWSTR(b.as_ptr()));
            let _ = AppendMenuW(m, MF_STRING, 3, PCWSTR(c.as_ptr()));
            strip_menu_name(m, "压缩(zipped)文件夹");
            assert_eq!(GetMenuItemCount(Some(m)), 2);
            assert_eq!(GetMenuItemID(m, 0), 1);
            assert_eq!(GetMenuItemID(m, 1), 3);
            let _ = DestroyMenu(m);
        }
    }

    #[test]
    fn wait_menu_event_times_out_and_cancels_hanging_query() {
        unsafe {
            let ev = windows_sys::Win32::System::Threading::CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            let ready = Arc::new(AtomicBool::new(false));
            let cancelled = Arc::new(AtomicBool::new(false));
            assert!(!wait_menu_event(ev, &ready, &cancelled, 60));
            assert!(cancelled.load(Relaxed));
            windows_sys::Win32::Foundation::CloseHandle(ev);
        }
    }
}

/// Starts an OLE drag of `paths` with an Explorer-style translucent drag ghost (blocks until dropped).
pub fn drag(h: *mut c_void, list: *mut c_void, paths: &[PathBuf], drag_bmp: Option<(*mut c_void, i32, i32)>) -> Result<()> {
    unsafe {
        let hwnd = HWND(h);
        let data: IDataObject = ui(hwnd, paths)?;
        if let Ok(helper) = CoCreateInstance::<_, IDragSourceHelper>(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) {
            if let Some((hbmp, bw, bh)) = drag_bmp.filter(|(b, w, h)| !b.is_null() && *w > 0 && *h > 0) {
                let shdi = SHDRAGIMAGE { sizeDragImage: SIZE { cx: bw, cy: bh }, ptOffset: POINT { x: bw / 2, y: bh / 2 }, hbmpDragImage: windows::Win32::Graphics::Gdi::HBITMAP(hbmp), crColorKey: COLORREF(0x00FF_00FF) };
                if helper.InitializeFromBitmap(&shdi, &data).is_err() { let _ = windows::Win32::Graphics::Gdi::DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(hbmp)); }
            } else if !list.is_null() {
                let _ = helper.InitializeFromWindow(Some(HWND(list)), None, &data);
            }
        } else if let Some((hbmp, ..)) = drag_bmp.filter(|(b, ..)| !b.is_null()) {
            let _ = windows::Win32::Graphics::Gdi::DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(hbmp));
        }
        SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK)?;
        Ok(())
    }
}

fn hdrop_paths(o: &IDataObject) -> Result<Vec<PathBuf>> {
    unsafe {
        let fmt = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        let mut med = o.GetData(&fmt)?;
        let hd = HDROP(med.u.hGlobal.0);
        let mut out = vec![];
        for i in 0..DragQueryFileW(hd, u32::MAX, None) {
            let mut buf = vec![0u16; DragQueryFileW(hd, i, None) as usize + 1];
            let n = DragQueryFileW(hd, i, Some(&mut buf)) as usize;
            out.push(PathBuf::from(String::from_utf16_lossy(&buf[..n])));
        }
        ReleaseStgMedium(&mut med);
        Ok(out)
    }
}

/// What lies under a drop: a folder (its folder), the Recycle Bin, or a file to run with the dropped files (#1055).
enum DropAt { Folder(PathBuf), Bin(PathBuf), File(PathBuf) }

impl DropAt {
    fn path(&self) -> &Path {
        match self { DropAt::Folder(p) | DropAt::Bin(p) | DropAt::File(p) => p }
    }
}

/// Only programs take dropped files (Explorer's rule): a slip onto a document or a script must not open it.
pub fn takes_files(p: &Path) -> bool {
    p.extension().is_some_and(|e| ["exe", "com", "bat", "cmd", "lnk"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn drop_args(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| format!("\"{}\"", p.display())).collect::<Vec<_>>().join(" ")
}

/// Runs `target` with the dropped files as its command line, like Explorer's drop on a file (#1055).
pub fn open_with_files(h: HWND, target: &Path, paths: &[PathBuf]) {
    let params = drop_args(paths);
    let target = target.to_path_buf();
    let dir = target.parent().map(|p| p.to_path_buf());
    let hw = h.0 as usize;
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let ut = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
        let (file, args) = (ut(target.as_os_str()), params.encode_utf16().chain([0]).collect::<Vec<u16>>());
        let d = dir.as_ref().map(|p| ut(p.as_os_str()));
        let dptr = d.as_ref().map_or(std::ptr::null(), |d| d.as_ptr());
        let open = ut(std::ffi::OsStr::new("open"));
        let hw = HWND(hw as *mut c_void);
        let r = ShellExecuteW(Some(hw), PCWSTR(open.as_ptr()), PCWSTR(file.as_ptr()), PCWSTR(args.as_ptr()), PCWSTR(dptr), SW_SHOWNORMAL);
        if (r.0 as isize) <= 32 {
            ShellExecuteW(Some(hw), PCWSTR::null(), PCWSTR(file.as_ptr()), PCWSTR(args.as_ptr()), PCWSTR(dptr), SW_SHOWNORMAL);
        }
    });
}

#[implement(IDropTarget)]
struct DropT { main: isize, own: isize, dragged: std::cell::RefCell<Vec<PathBuf>>, pin: std::cell::Cell<bool>, pin_ok: std::cell::Cell<bool>, lit: std::cell::Cell<isize>, helper: Option<IDropTargetHelper>, virtual_files: std::cell::Cell<bool> }

fn transfer(keys: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT, paths: &[PathBuf], to: &std::path::Path) -> DROPEFFECT {
    DROPEFFECT(super::drop_effect::choose(keys.0, allowed.0, paths, to))
}

/// What a drop onto `to` really has to do: nothing for a folder onto itself, or a move into the folder it is in.
pub(super) fn to_do(paths: Vec<PathBuf>, to: &std::path::Path, copy: bool) -> Vec<PathBuf> {
    paths.into_iter().filter(|p| !to.starts_with(p) && (copy || p.parent() != Some(to))).collect()
}

impl DropT {
    /// The folder a drop at screen point `pt` goes into, lighting what the pointer is over (#187): a folder of the
    /// left pane, a folder row (or desktop icon), else the folder shown.
    fn target(&self, pt: &POINTL) -> Option<DropAt> {
        use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::ScreenToClient};
        let mut p = POINT { x: pt.x, y: pt.y };
        let nav = super::ui::nav_window();
        if self.own == nav {
            unsafe { ScreenToClient(nav as _, &mut p) };
            // a folder dropped on an empty part of the pane is pinned to Quick access, like Explorer
            if let Some(h) = super::ui::nav_at(p.y).filter(|(_, path)| path.as_os_str() != super::ui::MAPDRIVE) {
                self.pin.set(false);
                super::ui::nav_pin_hot(false);
                super::ui::nav_hot(h.0 as i32);
                return (!super::this_pc(&h.1)).then_some(DropAt::Folder(h.1));
            }
            let pin = self.pin_ok.get() && super::ui::nav_pin_zone(p.y);
            self.pin.set(pin);
            super::ui::nav_hot(-1);
            super::ui::nav_pin_hot(pin);
            return None;
        }
        self.pin.set(false);
        let list = super::ST.with_borrow(|st| st.list);
        unsafe { ScreenToClient(list, &mut p) };
        let mut ht: super::LVHITTESTINFO = unsafe { std::mem::zeroed() };
        ht.pt = p;
        let i = super::put(list, super::LVM_HITTEST, 0, &mut ht as *mut _ as isize);
        let row = super::ST.with_borrow(|st| {
            let r = usize::try_from(i).ok().and_then(|i| st.rows.get(i)).filter(|r| !r.hdr && (r.dir || r.name == super::BIN || takes_files(Path::new(&r.name))))?;
            let p = st.dir.join(&r.name);
            Some(if r.name == super::BIN { DropAt::Bin(p) } else if r.dir { DropAt::Folder(p) } else { DropAt::File(p) })
        });
        // an item that is being dragged is no target for itself
        let row = row.filter(|d| !self.dragged.borrow().iter().any(|p| p == d.path()));
        self.light(if row.is_some() { i } else { -1 });
        if super::in_zip() { return None; } // nothing can be dropped into an archive
        row.or_else(|| {
            let dir = super::cur_dir();
            (!super::this_pc(&dir)).then_some(DropAt::Folder(dir))
        })
    }

    fn light(&self, i: isize) {
        let old = self.lit.replace(i);
        if old == i { return; }
        let list = super::ST.with_borrow(|st| st.list);
        for (row, state) in [(old, 0), (i, super::LVIS_DROPHILITED)] {
            if row < 0 { continue; }
            let mut it: super::LVITEMW = unsafe { std::mem::zeroed() };
            it.stateMask = super::LVIS_DROPHILITED;
            it.state = state;
            super::put(list, super::LVM_SETITEMSTATE, row as usize, &it as *const _ as isize);
            super::put(list, super::LVM_REDRAWITEMS, row as usize, row);
        }
        if super::desk() { unsafe { super::desk_alpha::request_render(list) }; }
    }

    fn unlight(&self) {
        if self.own == super::ui::nav_window() { super::ui::nav_hot(-1); super::ui::nav_pin_hot(false); } else { self.light(-1); }
    }

    unsafe fn offer(&self, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) {
        let to = self.target(pt);
        unsafe {
            *e = if self.pin.get() {
                DROPEFFECT_LINK
            } else {
            match to {
                None => DROPEFFECT_NONE,
                Some(DropAt::Bin(_)) => {
                    if self.dragged.borrow().is_empty() { DROPEFFECT_NONE } else { DROPEFFECT(DROPEFFECT_MOVE.0 & (*e).0) }
                }
                Some(DropAt::File(_)) => {
                    if self.dragged.borrow().is_empty() { DROPEFFECT_NONE }
                    else if (*e).0 & DROPEFFECT_LINK.0 != 0 { DROPEFFECT_LINK }
                    else { DROPEFFECT(DROPEFFECT_COPY.0 & (*e).0) }
                }
                Some(DropAt::Folder(to)) => {
                    let link = DROPEFFECT(super::drop_effect::shortcut(k.0, (*e).0));
                    if self.virtual_files.get() { DROPEFFECT(DROPEFFECT_COPY.0 & (*e).0) }
                    else if link != DROPEFFECT_NONE { link } else { transfer(k, *e, &self.dragged.borrow(), &to) }
                }
                }
            }
        };
    }
    fn notify_drop(&self, o: &Ref<'_, IDataObject>, pt: &POINTL, eff: DROPEFFECT) {
        if let (Some(h), Ok(obj)) = (&self.helper, o.ok()) {
            let p = POINT { x: pt.x, y: pt.y };
            unsafe { let _ = h.Drop(obj, &p, eff); }
        }
    }
}

impl IDropTarget_Impl for DropT_Impl {
    fn DragEnter(&self, o: Ref<'_, IDataObject>, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        let paths = o.ok().and_then(hdrop_paths).unwrap_or_default();
        self.pin_ok.set(!paths.is_empty() && paths.iter().all(|p| p.is_dir()));
        self.virtual_files.set(paths.is_empty() && o.ok().is_ok_and(has_virtual_files));
        *self.dragged.borrow_mut() = paths;
        unsafe {
            self.offer(k, pt, e);
            if let (Some(h), Ok(obj)) = (&self.helper, o.ok()) {
                let p = POINT { x: pt.x, y: pt.y };
                let _ = h.DragEnter(HWND(self.own as *mut c_void), obj, &p, *e);
            }
        }
        Ok(())
    }
    fn DragOver(&self, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            self.offer(k, pt, e);
            if let Some(h) = &self.helper { let p = POINT { x: pt.x, y: pt.y }; let _ = h.DragOver(&p, *e); }
        }
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        self.unlight();
        if let Some(h) = &self.helper { unsafe { let _ = h.DragLeave(); } }
        Ok(())
    }
    fn Drop(&self, o: Ref<'_, IDataObject>, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        let allowed = unsafe { *e };
        unsafe { *e = DROPEFFECT_NONE };
        let to = self.target(pt);
        let pin = self.pin.get();
        self.unlight();
        if pin {
            // dropped on the pane's empty part: pin the folders to Quick access, nothing is moved or copied
            let paths = hdrop_paths(o.ok()?)?;
            let hwnd = self.main as *mut c_void;
            for p in paths.iter().filter(|p| p.is_dir()) {
                super::menus::edit_pin(hwnd, p, super::pins::Action::Pin);
            }
            unsafe { *e = DROPEFFECT_LINK };
            self.notify_drop(&o, pt, DROPEFFECT_LINK);
            return Ok(());
        }
        if super::desk::dragging() {
            // desktop icons dropped back on the desktop: a move of the icons, not of the files (the dragger finishes it)
            super::desk::dropped_here((pt.x, pt.y));
            unsafe { *e = DROPEFFECT_NONE };
            self.notify_drop(&o, pt, DROPEFFECT_NONE);
            return Ok(());
        }
        let Some(to) = to else {
            unsafe { *e = DROPEFFECT_NONE };
            self.notify_drop(&o, pt, DROPEFFECT_NONE);
            return Ok(());
        };
        if self.virtual_files.get() {
            // no files on disk (a mail attachment): the folder's own drop target writes them
            if let DropAt::Folder(dir) = &to {
                let done = paste_data_object(HWND(self.main as *mut c_void), o.ok()?, dir)?;
                let eff = if done { DROPEFFECT(DROPEFFECT_COPY.0 & allowed.0) } else { DROPEFFECT_NONE };
                unsafe { *e = eff };
                self.notify_drop(&o, pt, eff);
                if done { super::undo::record_unsupported(); }
                unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0)); }
                return Ok(());
            }
        }
        let paths = hdrop_paths(o.ok()?)?;
        let (to, bin) = match to {
            DropAt::File(target) => {
                if paths.is_empty() {
                    self.notify_drop(&o, pt, DROPEFFECT_NONE);
                } else {
                    open_with_files(HWND(self.main as *mut c_void), &target, &paths);
                    let eff = DROPEFFECT(DROPEFFECT_LINK.0 & allowed.0);
                    unsafe { *e = eff };
                    self.notify_drop(&o, pt, eff);
                }
                return Ok(());
            }
            DropAt::Bin(p) => (p, true),
            DropAt::Folder(p) => (p, false),
        };
        if bin {
            // onto the Recycle Bin icon: into the bin, undoable, like Explorer
            if paths.is_empty() || allowed.0 & DROPEFFECT_MOVE.0 == 0 {
                self.notify_drop(&o, pt, DROPEFFECT_NONE);
                return Ok(());
            }
            self.notify_drop(&o, pt, DROPEFFECT_MOVE);
            if super::undo::delete_to_bin(self.main as *mut c_void, &paths, &to) {
                unsafe { *e = DROPEFFECT_MOVE }; // the source hears "moved" only when it was
            }
            unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0)); }
            return Ok(());
        }
        if paths.iter().all(|p| super::recycle::bin_item(p).is_some()) {
            unsafe { *e = DROPEFFECT_NONE }; // done here: the source must not delete anything
            self.notify_drop(&o, pt, DROPEFFECT_NONE);
            let failed = paths.iter().filter(|p| super::recycle::restore_into(p, &to).is_err()).count();
            unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0)); }
            return if failed == 0 { Ok(()) } else { Err(E_FAIL.into()) };
        }
        if super::drop_effect::shortcut(k.0, allowed.0) == DROPEFFECT_LINK.0 {
            if paths.is_empty() {
                self.notify_drop(&o, pt, DROPEFFECT_NONE);
                return Ok(());
            }
            let mut made = false;
            for p in &paths {
                match create_shortcut(p, &to) {
                    Ok(_) => made = true,
                    Err(e) => super::warn(self.main as *mut c_void, &e),
                }
            }
            if made {
                unsafe { *e = DROPEFFECT_LINK };
                self.notify_drop(&o, pt, DROPEFFECT_LINK);
                unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0)); }
            } else {
                self.notify_drop(&o, pt, DROPEFFECT_NONE);
            }
            return Ok(());
        }
        let eff = transfer(k, allowed, &paths, &to);
        let copy = eff == DROPEFFECT_COPY;
        let paths = to_do(paths, &to, copy);
        if paths.is_empty() || eff == DROPEFFECT_NONE {
            unsafe { *e = DROPEFFECT_NONE };
            self.notify_drop(&o, pt, DROPEFFECT_NONE);
            return Ok(());
        }
        self.notify_drop(&o, pt, eff);
        if super::undo::shell_paste(self.main as *mut c_void, !copy, &paths, &to) {
            unsafe { *e = eff }; // the source hears what was done only when it was
        }
        unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0)); }
        Ok(())
    }
}

/// Creates a `.lnk` shortcut to `src` in folder `dest` and returns the file it made (#1017).
pub fn create_shortcut(src: &Path, dest: &Path) -> std::result::Result<PathBuf, String> {
    let name = src.file_name().ok_or_else(|| "no file name".to_string())?.to_string_lossy();
    let lnk = super::jobs::free_name(dest, &format!("{name} - Shortcut.lnk"), false);
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let src_w = wide(src);
    let dir_w = src.parent().map(wide);
    let lnk_w = wide(&lnk);
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        link.SetPath(PCWSTR(src_w.as_ptr())).map_err(|e| e.message())?;
        if let Some(d) = dir_w.as_ref() {
            let _ = link.SetWorkingDirectory(PCWSTR(d.as_ptr()));
        }
        link.cast::<IPersistFile>().map_err(|e| e.message())?.Save(PCWSTR(lnk_w.as_ptr()), true).map_err(|e| e.message())?;
    }
    Ok(lnk)
}

pub fn register_drop(list: *mut c_void, main: isize) -> Result<()> {
    let helper = unsafe { CoCreateInstance::<_, IDropTargetHelper>(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok() };
    let t: IDropTarget = DropT { main, own: list as isize, dragged: Default::default(), pin: Default::default(), pin_ok: Default::default(), lit: std::cell::Cell::new(-1), helper, virtual_files: Default::default() }.into();
    unsafe { RegisterDragDrop(HWND(list), &t) }
}

/// Files dropped onto a tab go into that tab's folder; held over another tab for a moment, that tab opens, so they
/// can be dropped into its list (or a second window's) instead.
#[implement(IDropTarget)]
struct TabDrop { main: isize, chrome: isize, dragged: RefCell<Vec<PathBuf>> }

thread_local! { static OVER: std::cell::Cell<Option<(usize, std::time::Instant)>> = const { std::cell::Cell::new(None) }; }

impl TabDrop {
    /// The tab under the drag and its folder, when something can be dropped there (not into an open archive).
    fn target(&self, pt: &POINTL) -> Option<(usize, PathBuf)> {
        let mut p = windows_sys::Win32::Foundation::POINT { x: pt.x, y: pt.y };
        let i = unsafe {
            windows_sys::Win32::Graphics::Gdi::ScreenToClient(self.chrome as _, &mut p);
            super::ui::tab_at(self.chrome as _, p.x, p.y)?
        };
        let dir = super::ST.with(|c| c.try_borrow().ok().and_then(|s| s.tabs.get(i).map(|t| t.dir.clone())))?;
        dir.is_dir().then_some((i, dir))
    }

    fn over(&self, k: MODIFIERKEYS_FLAGS, pt: &POINTL, allowed: DROPEFFECT) -> DROPEFFECT {
        let Some((i, to)) = self.target(pt) else {
            OVER.set(None);
            return DROPEFFECT_NONE;
        };
        let active = super::ST.with(|c| c.try_borrow().map_or(i, |s| s.active));
        match OVER.get() {
            Some((j, since)) if j == i => {
                if i != active && since.elapsed().as_millis() > 700 {
                    // the tab opens under the pointer, like a browser's
                    unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::ui::WM_UI, WPARAM(1), LPARAM(i as isize)); }
                    OVER.set(None);
                }
            }
            _ => OVER.set(Some((i, std::time::Instant::now()))),
        }
        let link = DROPEFFECT(super::drop_effect::shortcut(k.0, allowed.0));
        if link != DROPEFFECT_NONE { link } else { transfer(k, allowed, &self.dragged.borrow(), &to) }
    }
}

impl IDropTarget_Impl for TabDrop_Impl {
    fn DragEnter(&self, o: Ref<'_, IDataObject>, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        *self.dragged.borrow_mut() = o.ok().and_then(hdrop_paths).unwrap_or_default();
        unsafe { *e = self.over(k, pt, *e) };
        Ok(())
    }
    fn DragOver(&self, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> { unsafe { *e = self.over(k, pt, *e) }; Ok(()) }
    fn DragLeave(&self) -> Result<()> { OVER.set(None); Ok(()) }
    fn Drop(&self, o: Ref<'_, IDataObject>, k: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        OVER.set(None);
        let allowed = unsafe { *e };
        unsafe { *e = DROPEFFECT_NONE };
        let Some((_, to)) = self.target(pt) else { return Ok(()) };
        let paths = hdrop_paths(o.ok()?)?;
        if super::drop_effect::shortcut(k.0, allowed.0) == DROPEFFECT_LINK.0 {
            let mut made = false;
            for p in &paths {
                match create_shortcut(p, &to) {
                    Ok(_) => made = true,
                    Err(e) => super::warn(self.main as *mut c_void, &e),
                }
            }
            if made {
                unsafe { *e = DROPEFFECT_LINK };
                unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), super::WM_APP, WPARAM(0), LPARAM(0)); }
            }
            return Ok(());
        }
        // a folder never goes into itself
        let eff = transfer(k, allowed, &paths, &to);
        let copy = eff == DROPEFFECT_COPY;
        let paths: Vec<PathBuf> = to_do(paths, &to, copy).into_iter().filter(|p| !to.starts_with(p)).collect();
        if paths.is_empty() || eff == DROPEFFECT_NONE { return Ok(()); }
        if super::undo::shell_paste(self.main as *mut c_void, !copy, &paths, &to) {
            unsafe { *e = eff };
        }
        unsafe { let _ = PostMessageW(Some(HWND(self.main as *mut c_void)), WM_APP, WPARAM(0), LPARAM(0)); }
        Ok(())
    }
}

pub fn register_tab_drop(chrome: *mut c_void, main: isize) -> Result<()> {
    let t: IDropTarget = TabDrop { main, chrome: chrome as isize, dragged: Default::default() }.into();
    unsafe { RegisterDragDrop(HWND(chrome), &t) }
}

#[cfg(test)]
mod drop_tests {
    use std::path::PathBuf;

    #[test]
    fn only_programs_take_dropped_files() {
        assert!(super::takes_files(&PathBuf::from(r"C:\a\tool.EXE")));
        for name in ["notes.txt", "page.hta", "run.vbs", "setup.msi", "noext"] {
            assert!(!super::takes_files(&PathBuf::from(name)), "{name}");
        }
    }

    #[test]
    fn dropped_files_become_quoted_arguments() {
        let paths = [PathBuf::from(r"C:\a b\one.txt"), PathBuf::from(r"D:\two.txt")];
        assert_eq!(super::drop_args(&paths), r#""C:\a b\one.txt" "D:\two.txt""#);
    }

    #[test]
    fn alt_drop_creates_a_shortcut_with_a_free_name() {
        use windows::{core::{PCWSTR, Interface}, Win32::{System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoInitializeEx, IPersistFile, COINIT_APARTMENTTHREADED, STGM_READ}, UI::Shell::{IShellLinkW, ShellLink}}};
        use std::ptr;
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let base = std::env::temp_dir().join(format!("rx-shortcut-{}", std::process::id()));
        let (dest, src) = (base.join("dest"), base.join("src dir"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        let file = src.join("a file.txt");
        std::fs::write(&file, "x").unwrap();
        let a = super::create_shortcut(&file, &dest).unwrap();
        assert_eq!(a.file_name().unwrap(), "a file.txt - Shortcut.lnk");
        let b = super::create_shortcut(&file, &dest).unwrap();
        assert_eq!(b.file_name().unwrap(), "a file.txt - Shortcut (2).lnk");
        unsafe {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            l.cast::<IPersistFile>().unwrap().Load(PCWSTR(super::wide(&a).as_ptr()), STGM_READ).unwrap();
            let mut buf = [0u16; 1024];
            l.GetPath(&mut buf, ptr::null_mut(), 0).unwrap();
            let n = buf.iter().position(|&c| c == 0).unwrap();
            // GetPath can return the 8.3 short form (RUNNER~1), so compare resolved paths.
            let got = std::fs::canonicalize(String::from_utf16_lossy(&buf[..n])).unwrap();
            let want = std::fs::canonicalize(&file).unwrap();
            assert_eq!(got, want);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_drop_that_changes_nothing_is_skipped() {
        let p = |s: &str| PathBuf::from(s);
        let to = p(r"C:\a");
        assert!(super::to_do(vec![p(r"C:\a")], &p(r"C:\a\child"), true).is_empty());
        let list = || vec![p(r"C:\a"), p(r"C:\a\x.txt"), p(r"C:\b\y.txt")];
        assert_eq!(super::to_do(list(), &to, false), [p(r"C:\b\y.txt")]);
        assert_eq!(super::to_do(list(), &to, true), [p(r"C:\a\x.txt"), p(r"C:\b\y.txt")]); // Ctrl: a copy next to it
    }

    #[test]
    fn ctrl_copies_and_shift_moves_like_explorer() {
        let (c, d) = (PathBuf::from(r"C:\a\x.txt"), PathBuf::from(r"D:\b"));
        let any = super::DROPEFFECT(super::DROPEFFECT_COPY.0 | super::DROPEFFECT_MOVE.0);
        let effect = |keys, to: &PathBuf| super::transfer(super::MODIFIERKEYS_FLAGS(keys), any, std::slice::from_ref(&c), to);
        let copies = |keys, to: &PathBuf| effect(keys, to) == super::DROPEFFECT_COPY;
        assert!(copies(0, &d)); // another drive copies
        assert!(!copies(0, &PathBuf::from(r"C:\b"))); // the same drive moves
        assert!(copies(8, &PathBuf::from(r"C:\b"))); // Ctrl
        assert!(!copies(4, &d)); // Shift
        assert!(effect(12, &d) == super::DROPEFFECT_NONE); // both ask for a shortcut: never a transfer
    }

    #[test]
    fn paste_data_object_transfers_virtual_rdp_files() {
        use windows::{core::*, Win32::{Foundation::*, System::{Com::*, DataExchange::RegisterClipboardFormatW, Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock}, Ole::*}, UI::Shell::*}};

        #[implement(IDataObject)]
        struct VirtualFiles {
            cf_desc: u16,
            cf_contents: u16,
            cf_effect: u16,
            items: Vec<(String, bool, Vec<u8>)>,
        }

        impl IDataObject_Impl for VirtualFiles_Impl {
            fn GetData(&self, f: *const FORMATETC) -> Result<STGMEDIUM> {
                unsafe {
                    let f = &*f;
                    if f.cfFormat == self.cf_desc && (f.tymed & TYMED_HGLOBAL.0 as u32) != 0 {
                        let header = size_of::<u32>();
                        let elem = size_of::<FILEDESCRIPTORW>();
                        let hg = GlobalAlloc(GMEM_MOVEABLE, header + elem * self.items.len())?;
                        let base = GlobalLock(hg) as *mut u8;
                        std::ptr::write_unaligned(base as *mut u32, self.items.len() as u32);
                        for (i, (name, is_dir, data)) in self.items.iter().enumerate() {
                            let mut fd: FILEDESCRIPTORW = std::mem::zeroed();
                            fd.dwFlags = (FD_ATTRIBUTES.0 | FD_FILESIZE.0) as u32;
                            fd.dwFileAttributes = if *is_dir { 0x10 } else { 0x80 };
                            fd.nFileSizeLow = data.len() as u32;
                            let mut buf = [0u16; 260];
                            for (dst, src) in buf.iter_mut().zip(name.encode_utf16()) {
                                *dst = src;
                            }
                            fd.cFileName = buf;
                            std::ptr::write_unaligned(base.add(header + i * elem) as *mut FILEDESCRIPTORW, fd);
                        }
                        let _ = GlobalUnlock(hg);
                        return Ok(STGMEDIUM {
                            tymed: TYMED_HGLOBAL.0 as u32,
                            u: STGMEDIUM_0 { hGlobal: hg },
                            pUnkForRelease: std::mem::ManuallyDrop::new(None),
                        });
                    }
                    if f.cfFormat == self.cf_contents && (f.tymed & TYMED_ISTREAM.0 as u32) != 0 {
                        let idx = usize::try_from(f.lindex).map_err(|_| Error::from(DV_E_LINDEX))?;
                        let (_, _, data) = self.items.get(idx).ok_or_else(|| Error::from(DV_E_LINDEX))?;
                        let stm = SHCreateMemStream(Some(data)).ok_or_else(|| Error::from(E_OUTOFMEMORY))?;
                        return Ok(STGMEDIUM {
                            tymed: TYMED_ISTREAM.0 as u32,
                            u: STGMEDIUM_0 { pstm: std::mem::ManuallyDrop::new(Some(stm)) },
                            pUnkForRelease: std::mem::ManuallyDrop::new(None),
                        });
                    }
                    if f.cfFormat == self.cf_effect && (f.tymed & TYMED_HGLOBAL.0 as u32) != 0 {
                        let hg = GlobalAlloc(GMEM_MOVEABLE, 4)?;
                        *(GlobalLock(hg) as *mut u32) = DROPEFFECT_COPY.0;
                        let _ = GlobalUnlock(hg);
                        return Ok(STGMEDIUM {
                            tymed: TYMED_HGLOBAL.0 as u32,
                            u: STGMEDIUM_0 { hGlobal: hg },
                            pUnkForRelease: std::mem::ManuallyDrop::new(None),
                        });
                    }
                    Err(DV_E_FORMATETC.into())
                }
            }
            fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> { Err(E_NOTIMPL.into()) }
            fn QueryGetData(&self, f: *const FORMATETC) -> HRESULT {
                unsafe {
                    let f = &*f;
                    let ok = (f.cfFormat == self.cf_desc && (f.tymed & TYMED_HGLOBAL.0 as u32) != 0)
                        || (f.cfFormat == self.cf_contents && (f.tymed & TYMED_ISTREAM.0 as u32) != 0 && (f.lindex == -1 || (f.lindex >= 0 && (f.lindex as usize) < self.items.len())))
                        || (f.cfFormat == self.cf_effect && (f.tymed & TYMED_HGLOBAL.0 as u32) != 0);
                    if ok { S_OK } else { DV_E_FORMATETC }
                }
            }
            fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
                unsafe { if !out.is_null() { (*out).ptd = std::ptr::null_mut(); } }
                DATA_S_SAMEFORMATETC
            }
            fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> { Ok(()) }
            fn EnumFormatEtc(&self, dir: u32) -> Result<IEnumFORMATETC> {
                if dir != DATADIR_GET.0 as u32 {
                    return Err(E_NOTIMPL.into());
                }
                let fmts = [
                    FORMATETC { cfFormat: self.cf_desc, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 },
                    FORMATETC { cfFormat: self.cf_contents, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_ISTREAM.0 as u32 },
                    FORMATETC { cfFormat: self.cf_effect, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 },
                ];
                unsafe { SHCreateStdEnumFmtEtc(&fmts) }
            }
            fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<'_, IAdviseSink>) -> Result<u32> { Err(OLE_E_ADVISENOTSUPPORTED.into()) }
            fn DUnadvise(&self, _: u32) -> Result<()> { Err(OLE_E_ADVISENOTSUPPORTED.into()) }
            fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> { Err(OLE_E_ADVISENOTSUPPORTED.into()) }
        }

        unsafe { let _ = OleInitialize(None); }
        let dir = std::env::temp_dir().join(format!("rust-explorer-rdp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let data: IDataObject = unsafe {
            VirtualFiles {
                cf_desc: RegisterClipboardFormatW(w!("FileGroupDescriptorW")) as u16,
                cf_contents: RegisterClipboardFormatW(w!("FileContents")) as u16,
                cf_effect: RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16,
                items: vec![
                    ("hello.txt".into(), false, b"from rdp".to_vec()),
                    ("sub".into(), true, vec![]),
                    (r"sub\nested.txt".into(), false, b"nested payload".to_vec()),
                ],
            }.into()
        };

        // Verify IFileOperation::CopyItems alone rejects virtual FileGroupDescriptorW data (reproduces #617)
        let copy_items_hr = unsafe {
            let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).unwrap();
            let dest = super::item(&dir).unwrap();
            fo.CopyItems(&data, &dest)
        };
        assert!(copy_items_hr.is_err(), "expected IFileOperation::CopyItems to reject virtual FileGroupDescriptorW data");

        // Verify paste_data_object succeeds and materializes both files and subdirectories
        super::paste_data_object(HWND::default(), &data, &dir).expect("paste_data_object should transfer virtual files");
        assert_eq!(std::fs::read(dir.join("hello.txt")).unwrap(), b"from rdp");
        assert_eq!(std::fs::read(dir.join("sub").join("nested.txt")).unwrap(), b"nested payload");

        // Verify non-file virtual data objects (e.g. plain text / URLs) are not pasted as files
        let empty_data: IDataObject = VirtualFiles {
            cf_desc: 0,
            cf_contents: 0,
            cf_effect: 0,
            items: vec![],
        }.into();
        assert!(!super::has_virtual_files(&empty_data));
        assert!(super::paste_data_object(HWND::default(), &empty_data, &dir).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
