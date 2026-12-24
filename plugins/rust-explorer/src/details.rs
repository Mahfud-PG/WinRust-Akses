//! The details pane on the right of the file list: the selected item's icon, name and details (type, size, location and
//! date modified), with a Properties button at the bottom, like Windows Explorer's details pane. Pictures and icons show
//! their own image fitted into a wide preview area (its width follows the pane) and their pixel size instead of the type
//! icon. The name wraps to its full length and the fields follow it; the location wraps to as many lines as the path
//! needs; folders have no size field. Text can be selected with the mouse and copied (Ctrl+C / Ctrl+A), captions
//! excluded; overflowing content
//! scrolls with the wheel. Toggled from the toolbar (ui.rs `SIDE`); its state is remembered in
//! %APPDATA%\rust-explorer\details-pane. The left edge is a drag grip that resizes the pane like the navigation pane's
//! splitter.
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;
use super::ui::{pal, sc, ui_face};
use std::{cell::Cell, path::Path, sync::{Mutex, OnceLock, atomic::{AtomicU64, Ordering as Ord}, mpsc}};
use windows_sys::Win32::{Graphics::Gdi::*, UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_A, VK_CONTROL, VK_ESCAPE}};

const PROP_KEY: i32 = 7100; // hover / press easing key of the Properties button
const GRIP_KEY: i32 = 7200; // hover easing key of the left-edge drag grip (its own window's hover map)
const WM_MOUSELEAVE: u32 = 0x02A3; // not exported under the enabled features
const TIMER_DRAG: usize = 1; // coalesces pointer moves into 8 ms layout steps while the grip is dragged
const WM_PREVIEW: u32 = WM_APP + 42; // preview worker -> the pane: a picture or icon preview is waiting in PREVIEW_DONE

const W_DIP: i32 = 300; // default pane width
const MIN_W_DIP: i32 = 220; // narrowest the pane gets before the window is too narrow to show it
const MAX_W_DIP: i32 = 480; // widest a drag can make it (same as the navigation pane)
const LIST_MIN_DIP: i32 = 220; // the file list keeps at least this much width
const GRIP_DIP: i32 = 6; // left-edge drag zone in DIP
const BTN_W_DIP: i32 = 120; // the Properties button keeps this width whatever the pane width is
const ICON_DIP: i32 = 48; // square of a type icon
const PIC_H_DIP: i32 = 168; // tallest the picture preview area gets (its width follows the pane)
const PIC_STEP_DIP: i32 = 32; // the preview width snaps to this so dragging the pane does not re-decode every pixel
const NAME_LINE_DIP: i32 = 20; // one wrapped line of the file name
const VALUE_LINE_DIP: i32 = 18; // one wrapped line of a field value
const CAPTION_DIP: i32 = 15; // one field caption
const MAX_VALUE_LINES: usize = 2; // a long non-path value wraps to at most two lines

/// One decoded preview: the picture fitted into `px`, and the picture's own pixel size (None if it could not be read).
struct Preview { seq: u64, path: PathBuf, px: i32, bmp: isize, dims: Option<(u32, u32)> }
/// What the picture area draws right now.
#[derive(Clone, Copy)]
enum Shown { Pending, Failed, Image(isize) }
struct PreviewReq { seq: u64, hwnd: isize, path: PathBuf, px: i32 }

/// A text selection in the pane: offsets into the flattened selectable text, plus that text so a repaint with another
/// item drops the stale selection.
#[derive(Clone)]
struct Selection { anchor: usize, focus: usize, text: Vec<char> }

fn sel_range(s: &Selection) -> (usize, usize) {
    if s.anchor <= s.focus { (s.anchor, s.focus) } else { (s.focus, s.anchor) }
}

static PREVIEW_GEN: AtomicU64 = AtomicU64::new(0);
static PREVIEW_TX: OnceLock<mpsc::Sender<PreviewReq>> = OnceLock::new();
static PREVIEW_DONE: Mutex<Option<Preview>> = Mutex::new(None);

thread_local! {
    static WND: Cell<isize> = const { Cell::new(0) };
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static HOVER: Cell<bool> = const { Cell::new(false) }; // the pointer rests on the Properties button
    static GRIP_HOT: Cell<bool> = const { Cell::new(false) }; // the pointer rests on the left-edge grip
    static W_CUR: Cell<i32> = const { Cell::new(-1) }; // remembered width in DIP
    static DRAG: Cell<Option<(i32, i32)>> = const { Cell::new(None) }; // (screen x at drag start, pane width px at drag start)
    static PENDING: Cell<Option<i32>> = const { Cell::new(None) }; // DIP width asked for by the latest pointer move, laid out on the next tick
    static ICON: RefCell<Option<(i32, i32, isize)>> = const { RefCell::new(None) }; // (image index, px, HBITMAP) of the icon shown
    static PREVIEW: RefCell<Option<Preview>> = const { RefCell::new(None) }; // the picture preview on screen
    static PREVIEW_ASKED: RefCell<Option<(PathBuf, i32)>> = const { RefCell::new(None) }; // the (path, px) last requested
    static SELECTION: RefCell<Option<Selection>> = const { RefCell::new(None) }; // selected text in the pane (None: none)
    static SEL_DRAG: Cell<bool> = const { Cell::new(false) }; // the pointer is dragging out a selection
    static TEXT_HOT: Cell<bool> = const { Cell::new(false) }; // the pointer rests on selectable text
    static SCROLL: Cell<i32> = const { Cell::new(0) }; // pixels the text area is scrolled down (when the name / fields overflow)
    static MAX_SCROLL: Cell<i32> = const { Cell::new(0) }; // largest useful SCROLL of the current layout
    static CONTENT_KEY: RefCell<Option<String>> = const { RefCell::new(None) }; // the item the pane shows, to reset SCROLL on change
}

fn marker() -> PathBuf { place_file().with_file_name("details-pane") }
fn width_file() -> PathBuf { place_file().with_file_name("details-pane-w") }

fn drop_bitmap(bmp: isize) { if bmp != 0 { unsafe { DeleteObject(bmp as HGDIOBJ); } } }

/// Pictures and .ico files show their own image in the pane instead of their type icon.
fn is_picture(p: &Path) -> bool {
    is_pic(p) || p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ico"))
}

/// Width and height of the largest image in an ICO header; an entry stores 0 for 256.
fn ico_dims(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 6 || data[0] != 0 || data[1] != 0 || data[2] != 1 || data[3] != 0 { return None; }
    let n = usize::from(u16::from_le_bytes([data[4], data[5]]));
    let mut best: Option<(u32, u32)> = None;
    for i in 0..n {
        let o = 6 + i * 16;
        let Some(e) = data.get(o..o + 16) else { break };
        let (w, h) = (if e[0] == 0 { 256 } else { u32::from(e[0]) }, if e[1] == 0 { 256 } else { u32::from(e[1]) });
        if best.is_none_or(|(bw, bh)| w * h > bw * bh) { best = Some((w, h)); }
    }
    best
}

fn ico_file_dims(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut head = [0u8; 6];
    let mut f = fs::File::open(path).ok()?;
    f.read_exact(&mut head).ok()?;
    let n = usize::from(u16::from_le_bytes([head[4], head[5]])).min(256);
    let mut buf = vec![0u8; 6 + n * 16];
    buf[..6].copy_from_slice(&head);
    let mut got = 6;
    while got < buf.len() {
        let k = f.read(&mut buf[got..]).ok()?;
        if k == 0 { break; }
        got += k;
    }
    buf.truncate(got);
    ico_dims(&buf)
}

/// The picture's own pixel size, from WIC (any picture Windows has a codec for).
fn wic_dims(path: &Path) -> Option<(u32, u32)> {
    use windows::core::HSTRING;
    use windows::Win32::{Foundation::GENERIC_READ, Graphics::Imaging::*, System::Com::*};
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let dec = f.CreateDecoderFromFilename(&HSTRING::from(path.to_string_lossy().as_ref()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        (w > 0 && h > 0).then_some((w, h))
    }
}

fn picture_dims(path: &Path) -> Option<(u32, u32)> {
    if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ico")) {
        if let Some(d) = ico_file_dims(path) { return Some(d); }
    }
    wic_dims(path)
}

/// One background worker: shell image of the picture (its content, fitted to `px`) and its pixel size. Keeps the pane's
/// paint off any decoding, and skips requests a newer selection has already replaced.
fn preview_worker() -> &'static mpsc::Sender<PreviewReq> {
    PREVIEW_TX.get_or_init(|| {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        let (tx, rx) = mpsc::channel::<PreviewReq>();
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            for req in rx {
                if req.seq != PREVIEW_GEN.load(Ord::Relaxed) { continue; }
                let bmp = sh::image(&req.path, req.px).unwrap_or(0);
                if req.seq != PREVIEW_GEN.load(Ord::Relaxed) { drop_bitmap(bmp); continue; }
                let dims = picture_dims(&req.path);
                let res = Preview { seq: req.seq, path: req.path, px: req.px, bmp, dims };
                match PREVIEW_DONE.lock() {
                    Ok(mut done) => { if let Some(old) = done.replace(res) { drop_bitmap(old.bmp); } }
                    Err(_) => { drop_bitmap(res.bmp); continue; }
                }
                if unsafe { PostMessageW(req.hwnd as HWND, WM_PREVIEW, req.seq as usize, 0) } == 0 {
                    if let Ok(mut done) = PREVIEW_DONE.lock() {
                        if let Some(old) = done.take() { drop_bitmap(old.bmp); }
                    }
                }
            }
        });
        tx
    })
}

/// The preview of `path` at `px`: the bitmap on screen, a fresh request on its way, or a decode that failed. While a
/// request for another `px` is on its way, the picture already decoded is shown scaled until the new one arrives.
fn shown_preview(h: HWND, path: &PathBuf, px: i32) -> Shown {
    let cached = PREVIEW.with_borrow(|p| p.as_ref().filter(|p| &p.path == path && p.px == px).map(|p| p.bmp));
    if let Some(bmp) = cached { return if bmp != 0 { Shown::Image(bmp) } else { Shown::Failed }; }
    let asked = PREVIEW_ASKED.with_borrow(|a| a.as_ref().is_some_and(|(p, q)| p == path && *q == px));
    if !asked {
        PREVIEW_ASKED.with_borrow_mut(|a| *a = Some((path.clone(), px)));
        let seq = PREVIEW_GEN.fetch_add(1, Ord::Relaxed) + 1;
        let _ = preview_worker().send(PreviewReq { seq, hwnd: h as isize, path: path.clone(), px });
    }
    let old = PREVIEW.with_borrow(|p| p.as_ref().filter(|p| &p.path == path && p.bmp != 0).map(|p| p.bmp));
    match old {
        Some(bmp) => Shown::Image(bmp),
        None => Shown::Pending,
    }
}

/// The pixel size of the picture on screen, when its preview already arrived.
fn preview_dims(path: &Path) -> Option<(u32, u32)> {
    PREVIEW.with_borrow(|p| p.as_ref().filter(|p| p.path.as_path() == path).and_then(|p| p.dims))
}

/// The pane width in DIP, as loaded from the saved file or set by a drag.
fn w_cur() -> i32 {
    let w = W_CUR.get();
    if w >= 0 { return w; }
    let loaded = fs::read_to_string(width_file()).ok().and_then(|s| s.trim().parse::<i32>().ok()).unwrap_or(W_DIP).clamp(MIN_W_DIP, MAX_W_DIP);
    W_CUR.set(loaded);
    loaded
}

fn save_w() {
    let f = width_file();
    let _ = fs::create_dir_all(f.parent().unwrap_or(&f));
    let _ = fs::write(f, w_cur().to_string());
}

/// Whether the left edge is being dragged (the layout freezes the list while it is).
pub(super) fn dragging() -> bool { DRAG.with(|d| d.get().is_some()) }

/// `w` clamped to [min_px, max_px] and to what leaves the file list `list_min_px` of `avail` pixels.
fn clamp_pane_px(want_px: i32, avail_px: i32, min_px: i32, max_px: i32, list_min_px: i32) -> i32 {
    want_px.clamp(min_px, max_px.min(avail_px - list_min_px).max(min_px))
}

/// Whether the details pane is switched on (the toolbar button's state).
pub(super) fn enabled() -> bool { ENABLED.with(|e| e.get()) }
/// The pane's window (null in the desktop process and unit tests).
pub(super) fn window() -> HWND { WND.with(|w| w.get() as HWND) }

/// `avail` pixels for the file list and the pane: the pane's width, or 0 while there is no room for both.
fn fit_width(avail: i32, want: i32, min: i32, list_min: i32) -> i32 {
    if avail < list_min + min { 0 } else { want.min(avail - list_min).max(min) }
}

/// Width the details pane takes from the client area, given the left navigation pane's width.
pub(super) fn pane_w(cw: i32, nw: i32) -> i32 {
    if !enabled() || desk() || WND.with(|w| w.get()) == 0 { return 0; }
    fit_width(cw - nw, sc(w_cur()), sc(MIN_W_DIP), sc(LIST_MIN_DIP))
}

/// `x` (pane client) is on its left-edge drag grip.
fn on_grip(cr: &RECT, x: i32) -> bool { cr.right > 0 && x >= 0 && x < sc(GRIP_DIP) }

pub(super) unsafe fn init(parent: HWND) {
    ENABLED.set(marker().exists());
    let inst = GetModuleHandleW(ptr::null());
    let h = CreateWindowExW(0, w("RxDetails").as_ptr(), ptr::null(), WS_CHILD | WS_VISIBLE, 0, 0, 0, 0, parent, 0 as _, inst, ptr::null());
    WND.with(|w| w.set(h as isize));
}

/// Shows or hides the pane, remembers the choice, and lays the window's children out again.
pub(super) unsafe fn toggle(h: HWND) {
    let on = !enabled();
    ENABLED.set(on);
    let m = marker();
    if on {
        if let Some(d) = m.parent() { let _ = fs::create_dir_all(d); }
        let _ = fs::write(&m, "");
    } else {
        let _ = fs::remove_file(&m);
    }
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    ui::layout_children(cr.right, cr.bottom);
    let chrome = ST.with_borrow(|st| st.tab);
    if !chrome.is_null() { InvalidateRect(chrome, ptr::null(), 0); } // the toolbar button lights up / goes dark
    refresh();
}

/// The selection, the listing or a folder size changed: repaint the details.
pub(super) fn refresh() {
    let h = window();
    if !h.is_null() && !desk() { unsafe { InvalidateRect(h, ptr::null(), 0); } }
}

/// A text field of the pane: (caption, value).
struct Field { cap: &'static str, val: String }

/// What the pane shows right now.
struct Info {
    path: PathBuf, // for the Properties button
    name: String,
    fields: Vec<Field>,
    icon: i32, // system image-list index; -1 = no icon
    can_props: bool,
    pic: bool, // a picture or icon file: show its own image (and resolution) instead of the type icon
}

fn type_label() -> &'static str { t!("Тип", "Type", ja: "種類", pt: "Tipo", zh: "类型", es: "Tipo", de: "Typ", fr: "Type", tr: "Tür", tw: "類型", ko: "유형") }
fn size_label() -> &'static str { t!("Размер", "Size", ja: "サイズ", pt: "Tamanho", zh: "大小", es: "Tamaño", de: "Größe", fr: "Taille", tr: "Boyut", tw: "大小", ko: "크기") }
fn resolution_label() -> &'static str { t!("Разрешение", "Resolution", ja: "解像度", pt: "Resolução", zh: "分辨率", es: "Resolución", de: "Auflösung", fr: "Résolution", tr: "Çözünürlük", tw: "解析度", ko: "해상도") }
fn location_label() -> &'static str { t!("Расположение", "Location", ja: "場所", pt: "Local", zh: "位置", es: "Ubicación", de: "Speicherort", fr: "Emplacement", tr: "Konum", tw: "位置", ko: "위치") }
fn modified_label() -> &'static str { t!("Дата изменения", "Date modified", ja: "更新日時", pt: "Data de modificação", zh: "修改日期", es: "Fecha de modificación", de: "Änderungsdatum", fr: "Date de modification", tr: "Değiştirilme tarihi", tw: "修改日期", ko: "수정한 날짜") }

/// "3 items selected" title when more than one row is selected.
fn selected_title(n: usize) -> String {
    tf!("Выбрано: {}", "{} items selected", ja: "{} 個の項目を選択", pt: "{} itens selecionados", zh: "已选择 {} 项", es: "{} elementos seleccionados", de: "{} Elemente ausgewählt", fr: "{} éléments sélectionnés", tr: "{} öğe seçildi", tw: "已選取 {} 個項目", ko: "{}개 항목 선택됨", n)
}

/// The folder that holds `path`, or "This PC" for a drive root (there is no parent folder above it).
fn location_of(path: &Path) -> String {
    path.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| pc_label().to_string(), |p| p.to_string_lossy().into_owned())
}

/// System image-list index of `path`; an item inside a .zip takes the archive's icon.
fn info_icon(path: &PathBuf, is_dir: bool) -> i32 {
    let idx = icon_of(path, is_dir);
    if idx >= 0 { idx } else { zipx::split_zip(path).map_or(-1, |(arc, _)| icon_of(&arc, false)) }
}

/// Reads the selection and the current folder into what the pane paints. Never call with ST borrowed.
fn snapshot() -> Info {
    let (list, dir, drive_view) = ST.with_borrow(|st| (st.list, st.dir.clone(), this_pc(&st.dir) && !ui::searching()));
    let mut sel: Vec<(String, bool, u64, u64, i32)> = vec![];
    let mut i = -1isize;
    loop {
        i = put(list, LVM_GETNEXTITEM, i as usize, LVNI_SELECTED as isize);
        if i < 0 { break; }
        let row = ST.with_borrow(|st| usize::try_from(i).ok().and_then(|k| st.rows.get(k)).filter(|r| !r.hdr).map(|r| (r.name.clone(), r.dir, r.size, r.time, r.icon)));
        if let Some(r) = row { sel.push(r); }
    }
    if drive_view {
        if sel.len() == 1 {
            let root = &sel[0].0;
            let (title, kind, cap) = ui::drive_info(root).unwrap_or_else(|| (root.clone(), "", None));
            let mut fields = vec![];
            if !kind.is_empty() { fields.push(Field { cap: type_label(), val: kind.to_string() }); }
            if let Some((_, total)) = cap { fields.push(Field { cap: size_label(), val: size_text(total) }); }
            fields.push(Field { cap: location_label(), val: pc_label().to_string() });
            return Info { path: PathBuf::from(root), name: title, fields, icon: if sel[0].4 >= 0 { sel[0].4 } else { info_icon(&PathBuf::from(root), true) }, can_props: true, pic: false };
        }
        let name = if sel.is_empty() { pc_label().to_string() } else { selected_title(sel.len()) };
        return Info { path: PathBuf::from(THIS_PC), name, fields: vec![], icon: ui::stock_icon(SIID_DESKTOPPC), can_props: false, pic: false };
    }
    if sel.len() == 1 {
        let (name, is_dir, size, time, icon) = &sel[0];
        let path = dir.join(name);
        let display = shown_name(name, false);
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(display);
        // pictures and icons show their own image; never decode virtual (zip / portable) entries
        let pic = !*is_dir && !in_zip() && !sh::is_portable(&dir) && is_picture(&path);
        let mut fields = vec![Field { cap: type_label(), val: type_text(name, *is_dir) }];
        if pic {
            if let Some((w, h)) = preview_dims(&path) { fields.push(Field { cap: resolution_label(), val: format!("{w} × {h}") }); }
        }
        if (!*is_dir || *size > 0) && *size != SIZE_UNKNOWN { fields.push(Field { cap: size_label(), val: size_text(*size) }); }
        fields.push(Field { cap: location_label(), val: location_of(&path) });
        let date = date_text(*time);
        if !date.is_empty() { fields.push(Field { cap: modified_label(), val: date }); }
        return Info {
            path: path.clone(),
            name: file,
            fields,
            icon: if *icon >= 0 { *icon } else { info_icon(&path, *is_dir) },
            can_props: name != BIN && !in_zip() && !sh::is_portable(&dir),
            pic,
        };
    }
    if sel.len() > 1 {
        let total: u64 = sel.iter().filter(|r| !r.1).map(|r| r.2).sum();
        let first = dir.join(&sel[0].0);
        let mut fields = vec![];
        if total > 0 { fields.push(Field { cap: size_label(), val: size_text(total) }); }
        return Info {
            path: dir,
            name: selected_title(sel.len()),
            fields,
            icon: if sel[0].4 >= 0 { sel[0].4 } else { info_icon(&first, sel[0].1) },
            can_props: false,
            pic: false,
        };
    }
    // nothing selected: the current folder itself
    if this_pc(&dir) {
        return Info { path: dir, name: pc_label().to_string(), fields: vec![], icon: ui::stock_icon(SIID_DESKTOPPC), can_props: false, pic: false };
    }
    let name = label(&dir);
    let zip_or_portable = in_zip() || sh::is_portable(&dir);
    let mut fields = vec![Field { cap: type_label(), val: type_text(&dir.to_string_lossy(), true) }];
    fields.push(Field { cap: location_label(), val: location_of(&dir) });
    if !zip_or_portable && !dir.to_string_lossy().starts_with(r"\\") {
        let date = fs::metadata(&dir).map(|m| date_text(m.last_write_time())).unwrap_or_default();
        if !date.is_empty() { fields.push(Field { cap: modified_label(), val: date }); }
    }
    Info { path: dir.clone(), name, fields, icon: info_icon(&dir, true), can_props: !zip_or_portable, pic: false }
}

/// The Properties button: a fixed-width button at the bottom left, whatever the pane width.
fn btn_rect(cr: RECT) -> RECT {
    let pad = sc(16);
    let bh = sc(32);
    let top = (cr.bottom - pad - bh).max(pad);
    let right = (pad + sc(BTN_W_DIP)).min(cr.right - pad);
    RECT { left: pad, top, right, bottom: top + bh }
}

/// The built-in HBITMAP of image-list icon `icon` at `px` pixels (cached for the one shown, uncached in desk_icons).
unsafe fn icon_bmp(icon: i32, px: i32) -> HBITMAP {
    if icon < 0 { return ptr::null_mut(); }
    let hit = ICON.with_borrow(|c| c.as_ref().filter(|c| c.0 == icon && c.1 == px).map(|c| c.2));
    if let Some(b) = hit { return b as HBITMAP; }
    let b = desk_icons::icon_hbitmap(icon, px) as isize;
    ICON.with_borrow_mut(|c| {
        if let Some((_, _, old)) = c.take() { if old != 0 { DeleteObject(old as HGDIOBJ); } }
        *c = Some((icon, px, b));
    });
    b as HBITMAP
}

/// Draws the item's type icon into the `px` square at (x, y).
unsafe fn paint_icon(dc: HDC, icon: i32, x: i32, y: i32, px: i32) {
    let ib = icon_bmp(icon, px);
    if ib.is_null() { return; }
    let src = CreateCompatibleDC(dc);
    let o = SelectObject(src, ib as _);
    AlphaBlend(dc, x, y, px, px, src, 0, 0, px, px, BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 });
    SelectObject(src, o);
    DeleteDC(src);
}

/// Draws a preview bitmap (the picture's content) fitted and centered in the `bw` × `bh` box at (x, y), scaled down
/// if needed.
unsafe fn paint_image(dc: HDC, bmp: HBITMAP, x: i32, y: i32, bw: i32, bh: i32) {
    let mut bm: BITMAP = std::mem::zeroed();
    if GetObjectW(bmp as _, size_of::<BITMAP>() as i32, &mut bm as *mut _ as _) == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 { return; }
    let (w, h) = (bm.bmWidth, bm.bmHeight);
    let s = (bw as f32 / w as f32).min(bh as f32 / h as f32).min(1.0);
    let (dw, dh) = (((w as f32 * s).round() as i32).max(1), ((h as f32 * s).round() as i32).max(1));
    let src = CreateCompatibleDC(dc);
    let o = SelectObject(src, bmp as _);
    AlphaBlend(dc, x + (bw - dw) / 2, y + (bh - dh) / 2, dw, dh, src, 0, 0, w, h, BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 });
    SelectObject(src, o);
    DeleteDC(src);
}

fn inside(r: &RECT, x: i32, y: i32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }

// ---------- text layout, selection and painting ----------

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextKind { Name, Caption, Value }

fn line_h(kind: TextKind) -> i32 {
    match kind {
        TextKind::Name => sc(NAME_LINE_DIP),
        TextKind::Caption => sc(CAPTION_DIP),
        TextKind::Value => sc(VALUE_LINE_DIP),
    }
}

/// One drawn line of a text block: the character range (within the block) and where it sits.
struct TLine { start: usize, end: usize, y: i32, w: i32, ellipsis: bool }

struct TextBlock {
    kind: TextKind,
    chars: Vec<char>,
    selectable: bool,
    flat_start: usize, // offset in PaneLayout::flat (selectable blocks only)
    x: i32,
    lines: Vec<TLine>,
}

/// What the pane paints and hit-tests: the fonts, the text blocks in top-to-bottom order and the flattened selectable
/// text the selection offsets point into.
struct PaneLayout {
    fonts: [HFONT; 3], // Name, Caption, Value
    blocks: Vec<TextBlock>,
    flat: Vec<char>,
    right: i32,
    clip_top: i32, // the text area between the preview / icon and the Properties button
    clip_bottom: i32,
    total_h: i32, // height of all text content (for scrolling)
    scroll: i32,
}

impl Drop for PaneLayout {
    fn drop(&mut self) {
        unsafe { for f in self.fonts { DeleteObject(f); } }
    }
}

struct Geo { pad: i32, right: i32, btn: RECT, content_top: i32, content_bottom: i32, icon_px: i32, pic_w: i32, pic_h: i32, shown: Shown, scroll: i32 }

fn content_key(info: &Info) -> String {
    let mut k = info.path.to_string_lossy().into_owned();
    k.push('\0');
    k.push_str(&info.name);
    for f in &info.fields {
        k.push('\0');
        k.push_str(f.cap);
        k.push('\0');
        k.push_str(&f.val);
    }
    k
}

/// Resets the scroll when the pane shows another item; the same item keeps its scroll position across repaints.
fn sync_scroll(info: &Info) {
    let key = content_key(info);
    let changed = CONTENT_KEY.with_borrow_mut(|k| {
        if k.as_deref() == Some(key.as_str()) { false } else { *k = Some(key); true }
    });
    if changed { SCROLL.set(0); }
}

unsafe fn geo_for(h: HWND, cr: RECT, info: &Info) -> Geo {
    sync_scroll(info);
    let pad = sc(16);
    let right = (cr.right - pad).max(pad + 1);
    let btn = btn_rect(cr);
    let icon_px = sc(ICON_DIP);
    let avail = (cr.right - pad * 2).max(1);
    let step = sc(PIC_STEP_DIP).max(1);
    let pic_w = ((avail / step).max(1) * step).min(avail);
    let pic_h = (pic_w * 3 / 4).min(sc(PIC_H_DIP));
    let shown = if info.pic { shown_preview(h, &info.path, pic_w.max(pic_h)) } else { Shown::Failed };
    let area_h = if info.pic { match shown { Shown::Failed => icon_px, _ => pic_h } } else { icon_px };
    let content_top = pad + area_h + sc(10);
    let content_bottom = btn.top - sc(8);
    Geo { pad, right, btn, content_top, content_bottom, icon_px, pic_w, pic_h, shown, scroll: SCROLL.get() }
}

/// Width in pixels of `chars` in `font` (the DC font is restored afterwards).
unsafe fn measure_chars(dc: HDC, font: HFONT, chars: &[char]) -> i32 {
    if chars.is_empty() { return 0; }
    let s: String = chars.iter().collect();
    let wide = w(&s);
    let mut sz: SIZE = std::mem::zeroed();
    let old = SelectObject(dc, font);
    GetTextExtentPoint32W(dc, wide.as_ptr(), wide.len() as i32 - 1, &mut sz);
    SelectObject(dc, old);
    sz.cx
}

/// A place where a wrapped line may break after the character: spaces, path separators and dashes.
fn break_after(c: char) -> bool { c.is_whitespace() || matches!(c, '\\' | '/' | '-') }

/// Greedy line wrapping for `chars` in `font` within `max_w` pixels: breaks at a space / path separator when possible,
/// otherwise anywhere (CJK names and long paths without spaces still wrap).
unsafe fn wrap_text(dc: HDC, font: HFONT, chars: &[char], max_w: i32) -> Vec<(usize, usize)> {
    let n = chars.len();
    let mut out = Vec::new();
    let mut start = 0;
    while start < n {
        if chars[start] == '\n' { out.push((start, start)); start += 1; continue; }
        let mut i = start + 1; // always at least one character per line
        let mut last_break = break_after(chars[start]).then_some(start + 1);
        while i < n && chars[i] != '\n' {
            if measure_chars(dc, font, &chars[start..=i]) > max_w { break; }
            i += 1;
            if break_after(chars[i - 1]) { last_break = Some(i); }
        }
        if i >= n || chars[i] == '\n' {
            out.push((start, i));
            start = if i < n { i + 1 } else { n };
        } else {
            let end = last_break.filter(|&b| b > start && b <= i).unwrap_or(i);
            out.push((start, end));
            start = end;
        }
    }
    out
}

/// Wraps `chars` into at most `max_lines` lines; when more text remains, the last line ends with an ellipsis.
unsafe fn wrap_limited(dc: HDC, font: HFONT, chars: &[char], max_w: i32, max_lines: usize) -> Vec<(usize, usize, bool)> {
    if max_lines == 0 { return vec![]; }
    let mut lines = wrap_text(dc, font, chars, max_w);
    if lines.len() <= max_lines { return lines.into_iter().map(|(s, e)| (s, e, false)).collect(); }
    lines.truncate(max_lines);
    let s = lines.last().map_or(0, |l| l.0);
    let ell_w = measure_chars(dc, font, &['…']);
    let mut end = s;
    while end < chars.len() {
        if measure_chars(dc, font, &chars[s..=end]) + ell_w > max_w { break; }
        end += 1;
    }
    lines[..max_lines - 1].iter().map(|&(a, b)| (a, b, false)).chain([(s, end, true)]).collect()
}

unsafe fn build_layout(dc: HDC, info: &Info, geo: &Geo) -> PaneLayout {
    let fonts = [ui::font(15, 600, ui_face()) as HFONT, ui::font(11, 400, ui_face()) as HFONT, ui::font(13, 400, ui_face()) as HFONT];
    let max_w = (geo.right - geo.pad).max(1);
    let mut blocks: Vec<TextBlock> = Vec::new();
    let mut flat: Vec<char> = Vec::new();
    let start_y = geo.content_top - geo.scroll;
    let mut y = start_y;
    // the name wraps to as many lines as it needs; the fields below move down with it
    let name_h = line_h(TextKind::Name);
    let name_chars: Vec<char> = info.name.chars().collect();
    let mut name_lines = Vec::new();
    for (s, e) in wrap_text(dc, fonts[0], &name_chars, max_w) {
        let w = measure_chars(dc, fonts[0], &name_chars[s..e]);
        name_lines.push(TLine { start: s, end: e, y, w, ellipsis: false });
        y += name_h;
    }
    if !name_lines.is_empty() {
        if !flat.is_empty() { flat.push('\n'); }
        let flat_start = flat.len();
        flat.extend_from_slice(&name_chars);
        blocks.push(TextBlock { kind: TextKind::Name, chars: name_chars, selectable: true, flat_start, x: geo.pad, lines: name_lines });
        y += sc(10);
    }
    let cap_h = line_h(TextKind::Caption);
    let val_h = line_h(TextKind::Value);
    for f in &info.fields {
        let cap_chars: Vec<char> = f.cap.chars().collect();
        let cap_w = measure_chars(dc, fonts[1], &cap_chars);
        blocks.push(TextBlock { kind: TextKind::Caption, chars: cap_chars.clone(), selectable: false, flat_start: 0, x: geo.pad, lines: vec![TLine { start: 0, end: cap_chars.len(), y, w: cap_w, ellipsis: false }] });
        y += cap_h;
        let val_chars: Vec<char> = f.val.chars().collect();
        // the location is a path: it wraps to as many lines as it needs so the whole path is shown; other values
        // stop after two lines with an ellipsis
        let wraps: Vec<(usize, usize, bool)> = if f.cap == location_label() {
            wrap_text(dc, fonts[2], &val_chars, max_w).into_iter().map(|(s, e)| (s, e, false)).collect()
        } else {
            wrap_limited(dc, fonts[2], &val_chars, max_w, MAX_VALUE_LINES)
        };
        if !flat.is_empty() { flat.push('\n'); }
        let flat_start = flat.len();
        flat.extend_from_slice(&val_chars);
        let mut lines = Vec::new();
        for (s, e, ell) in wraps {
            let mut w = measure_chars(dc, fonts[2], &val_chars[s..e]);
            if ell { w += measure_chars(dc, fonts[2], &['…']); }
            lines.push(TLine { start: s, end: e, y, w, ellipsis: ell });
            y += val_h;
        }
        blocks.push(TextBlock { kind: TextKind::Value, chars: val_chars, selectable: true, flat_start, x: geo.pad, lines });
        y += sc(6);
    }
    let total_h = (y - start_y - sc(6)).max(0);
    PaneLayout { fonts, blocks, flat, right: geo.right, clip_top: geo.content_top, clip_bottom: geo.content_bottom, total_h, scroll: geo.scroll }
}

/// Character boundary in `line` nearest to client `x`.
unsafe fn char_at_x(dc: HDC, font: HFONT, b: &TextBlock, line: &TLine, x: i32) -> usize {
    if x <= b.x { return line.start; }
    let dx = x - b.x;
    let chars = &b.chars[line.start..line.end];
    let mut prev = 0;
    for i in 1..=chars.len() {
        let w = measure_chars(dc, font, &chars[..i]);
        if w >= dx {
            return line.start + if dx - prev <= w - dx { i - 1 } else { i };
        }
        prev = w;
    }
    line.end
}

/// Selectable text offset under (x, y). `must_inside` requires the point to be on a text line (to start a selection);
/// otherwise the nearest line is used (dragging past the text clamps to its start / end).
unsafe fn hit_text(dc: HDC, l: &PaneLayout, x: i32, y: i32, must_inside: bool) -> Option<usize> {
    let mut best: Option<(i32, usize)> = None;
    for b in &l.blocks {
        if !b.selectable { continue; }
        let font = l.fonts[b.kind as usize];
        let lh = line_h(b.kind);
        for line in &b.lines {
            let (top, bottom) = (line.y, line.y + lh);
            if bottom <= l.clip_top || top >= l.clip_bottom { continue; }
            if must_inside {
                if y >= top && y < bottom && x >= b.x && x <= b.x + line.w {
                    return Some(b.flat_start + char_at_x(dc, font, b, line, x));
                }
            } else {
                let dy = (y - (top + bottom) / 2).abs();
                if best.is_none_or(|(bd, _)| dy < bd) {
                    best = Some((dy, b.flat_start + char_at_x(dc, font, b, line, x)));
                }
            }
        }
    }
    if must_inside { None } else { best.map(|(_, off)| off) }
}

unsafe fn layout_at(h: HWND, dc: HDC, cr: RECT) -> PaneLayout {
    let info = snapshot();
    let geo = geo_for(h, cr, &info);
    build_layout(dc, &info, &geo)
}

/// Hit-tests the current pane content; also returns the flattened selectable text to snapshot into the selection.
unsafe fn hit_at(h: HWND, cr: RECT, x: i32, y: i32, must_inside: bool) -> Option<(usize, Vec<char>)> {
    let dc = GetDC(h);
    let res = {
        let l = layout_at(h, dc, cr);
        hit_text(dc, &l, x, y, must_inside).map(|off| (off, l.flat.clone()))
    };
    ReleaseDC(h, dc);
    res
}

/// The active selection when it still belongs to this layout (text unchanged); a stale one is dropped.
fn current_selection(l: &PaneLayout) -> Option<(usize, usize)> {
    let cur = SELECTION.with_borrow(|s| s.as_ref().map(|s| (s.text == l.flat, sel_range(s))));
    match cur {
        Some((true, (a, b))) => {
            let n = l.flat.len();
            let (a, b) = (a.min(n), b.min(n));
            (a < b).then_some((a, b))
        }
        Some((false, _)) => { SELECTION.with_borrow_mut(|s| *s = None); None }
        None => None,
    }
}

fn clear_selection() -> bool { SELECTION.with_borrow_mut(|s| s.take().is_some()) }

unsafe fn copy_selection(h: HWND) -> bool {
    let text = SELECTION.with_borrow(|s| s.as_ref().and_then(|s| {
        let (a, b) = sel_range(s);
        let (a, b) = (a.min(s.text.len()), b.min(s.text.len()));
        (a < b).then(|| s.text[a..b].iter().collect::<String>())
    }));
    if let Some(t) = text {
        if !t.is_empty() {
            let _ = sh::clip_text(h as _, &t);
            return true;
        }
    }
    false
}

unsafe fn select_all(h: HWND) -> bool {
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let dc = GetDC(h);
    let res = {
        let l = layout_at(h, dc, cr);
        if l.flat.is_empty() { false } else {
            SELECTION.with_borrow_mut(|s| *s = Some(Selection { anchor: 0, focus: l.flat.len(), text: l.flat.clone() }));
            true
        }
    };
    ReleaseDC(h, dc);
    res
}

/// Text colour on the accent selection highlight: white on a dark accent, black on a light one.
fn sel_fg() -> u32 {
    let a = pal().accent;
    let lum = ((a & 0xFF) * 299 + ((a >> 8) & 0xFF) * 587 + ((a >> 16) & 0xFF) * 114) / 1000;
    if lum > 150 { 0x0000_0000 } else { 0x00FF_FFFF }
}

unsafe fn draw_chars(dc: HDC, font: HFONT, chars: &[char], x: i32, y: i32, lh: i32, color: u32) {
    if chars.is_empty() { return; }
    let s: String = chars.iter().collect();
    let wide = w(&s);
    let mut r = RECT { left: x, top: y, right: x + sc(4000), bottom: y + lh };
    SelectObject(dc, font);
    SetTextColor(dc, color);
    DrawTextW(dc, wide.as_ptr(), -1, &mut r, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
}

unsafe fn paint(h: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(h, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    if cr.right <= 0 || cr.bottom <= 0 { EndPaint(h, &ps); return; }
    ui::frame_begin();
    let (dc, bmp) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, cr.right, cr.bottom));
    let old = SelectObject(dc, bmp);
    let bg = CreateSolidBrush(pal().bg);
    FillRect(dc, &cr, bg);
    DeleteObject(bg);
    winrust_common::style::backdrop(dc, cr, sc(100) as f32 / 100.0);
    SetBkMode(dc, TRANSPARENT as i32);
    // hairline between list and pane: thicker and lit in the accent while the grip is hovered or dragged (like the nav splitter)
    let grip = ui::hover_amt(GRIP_KEY, GRIP_HOT.get() || dragging());
    let gw = if grip > 0.05 { sc(2).max(2) } else { 1 };
    ui::fill(dc, RECT { left: 0, top: 0, right: gw, bottom: cr.bottom }, ui::mix(pal().line, pal().accent, grip), 0);

    let info = snapshot();
    let mut geo = geo_for(h, cr, &info);
    // pictures and .ico files fill a wide preview area: its width follows the pane in 32 DIP steps, its height is
    // capped and narrows with it; other files show their 48 DIP type icon
    if info.pic {
        match geo.shown {
            Shown::Image(b) => paint_image(dc, b as HBITMAP, geo.pad, geo.pad, geo.pic_w, geo.pic_h),
            Shown::Failed => paint_icon(dc, info.icon, geo.pad, geo.pad, geo.icon_px),
            Shown::Pending => {}
        }
    } else {
        paint_icon(dc, info.icon, geo.pad, geo.pad, geo.icon_px);
    }

    let mut layout = build_layout(dc, &info, &geo);
    let view_h = (layout.clip_bottom - layout.clip_top).max(1);
    let max_scroll = (layout.total_h - view_h).max(0);
    MAX_SCROLL.set(max_scroll);
    if layout.scroll > max_scroll {
        SCROLL.set(max_scroll);
        geo.scroll = max_scroll;
        drop(layout);
        layout = build_layout(dc, &info, &geo);
    }
    let sel = current_selection(&layout);
    let sel_fg = sel_fg();
    let save = SaveDC(dc);
    IntersectClipRect(dc, 0, layout.clip_top, cr.right, layout.clip_bottom);
    for b in &layout.blocks {
        match b.kind {
            TextKind::Caption => {
                if let Some(line) = b.lines.first() {
                    let text: String = b.chars.iter().collect();
                    ui::text(dc, &text, RECT { left: b.x, top: line.y, right: layout.right, bottom: line.y + line_h(TextKind::Caption) }, pal().dim, DT_LEFT);
                }
            }
            TextKind::Name | TextKind::Value => {
                let font = layout.fonts[b.kind as usize];
                let lh = line_h(b.kind);
                let local = sel.filter(|_| b.selectable)
                    .map(|(s, e)| (s.saturating_sub(b.flat_start).min(b.chars.len()), e.saturating_sub(b.flat_start).min(b.chars.len())))
                    .filter(|(s, e)| s < e);
                for line in &b.lines {
                    let (ls, le) = match local { Some((s, e)) => (s.max(line.start), e.min(line.end)), None => (line.end, line.end) };
                    let color = pal().text;
                    let mut cx = b.x;
                    if ls < le {
                        let pre_w = measure_chars(dc, font, &b.chars[line.start..ls]);
                        let sel_w = measure_chars(dc, font, &b.chars[ls..le]);
                        let hl = RECT { left: b.x + pre_w, top: line.y + sc(1), right: b.x + pre_w + sel_w, bottom: line.y + lh - sc(1) };
                        let br = CreateSolidBrush(pal().accent);
                        FillRect(dc, &hl, br);
                        DeleteObject(br);
                        for (seg, c) in [(&b.chars[line.start..ls], color), (&b.chars[ls..le], sel_fg), (&b.chars[le..line.end], color)] {
                            if seg.is_empty() { continue; }
                            draw_chars(dc, font, seg, cx, line.y, lh, c);
                            cx += measure_chars(dc, font, seg);
                        }
                    } else {
                        let seg = &b.chars[line.start..line.end];
                        if !seg.is_empty() {
                            draw_chars(dc, font, seg, cx, line.y, lh, color);
                            cx += measure_chars(dc, font, seg);
                        }
                    }
                    if line.ellipsis { draw_chars(dc, font, &['…'], cx, line.y, lh, color); }
                }
            }
        }
    }
    RestoreDC(dc, save);
    // a slim indicator on the right when the name and fields are taller than the pane
    if max_scroll > 0 {
        let track_h = view_h;
        let thumb_h = ((track_h as f32 * view_h as f32 / layout.total_h.max(1) as f32).round() as i32).clamp(sc(24), track_h);
        let thumb_y = layout.clip_top + (((track_h - thumb_h) as f32 * layout.scroll as f32 / max_scroll as f32).round() as i32);
        let r = RECT { left: cr.right - sc(7), top: thumb_y, right: cr.right - sc(3), bottom: thumb_y + thumb_h };
        ui::fill(dc, r, ui::mix(pal().line, pal().text, 0.3), sc(2));
    }

    // the Properties button at the bottom: a bordered button, filled on hover, lit in the accent on click
    let btn = geo.btn;
    SelectObject(dc, layout.fonts[2]);
    let on = HOVER.get() && info.can_props;
    let (t, p) = if info.can_props { (ui::hover_amt(PROP_KEY, on), ui::press_amt(PROP_KEY)) } else { (0.0, 0.0) };
    let edge = if info.can_props { pal().line } else { ui::mix(pal().line, pal().bg, 0.4) };
    ui::fill(dc, btn, ui::mix(edge, pal().text, 0.18 * t), sc(8));
    let inner = RECT { left: btn.left + 1, top: btn.top + 1, right: btn.right - 1, bottom: btn.bottom - 1 };
    let base = if info.can_props { ui::mix(ui::mix(ui::pill(), pal().hover, t), pal().accent, 0.35 * p) } else { ui::mix(ui::pill(), pal().bg, 0.3) };
    ui::fill(dc, inner, base, sc(7));
    ui::text(dc, properties_label(), btn, if info.can_props { pal().text } else { ui::off() }, DT_CENTER);
    drop(layout);

    BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    ui::frame_end(h);
    EndPaint(h, &ps);
}

/// The width (DIP) a drag of the left edge to cursor `cur_x` asks for: it starts from the pane width `start_w` at the
/// press, grows as the pointer moves left, and stays inside the pane's limits and the file list's minimum width.
unsafe fn dragged_width(h: HWND, start_w: i32, start_x: i32, cur_x: i32) -> i32 {
    let mut pr: RECT = std::mem::zeroed();
    GetClientRect(GetParent(h), &mut pr);
    let nav = ui::nav_window() as HWND;
    let mut nw = 0;
    if !nav.is_null() {
        let mut nr: RECT = std::mem::zeroed();
        GetWindowRect(nav, &mut nr);
        nw = (nr.right - nr.left).max(0);
    }
    let want_px = start_w + (start_x - cur_x);
    let avail = (pr.right - nw - ui::list_margin()).max(0);
    let px = clamp_pane_px(want_px, avail, sc(MIN_W_DIP), sc(MAX_W_DIP), sc(LIST_MIN_DIP));
    ((px as f32 / ui::scale().max(0.01)).round() as i32).clamp(MIN_W_DIP, MAX_W_DIP)
}

/// Ends a drag: stops the clock, lays the pane out at the final width under the pointer and saves it.
unsafe fn finish_drag(h: HWND, start_x: i32, start_w: i32) {
    KillTimer(h, TIMER_DRAG);
    ui::timer_precise(false);
    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    let dip = dragged_width(h, start_w, start_x, pt.x);
    PENDING.set(None);
    if W_CUR.replace(dip) != dip { ui::relayout_pane(h); }
    save_w();
    InvalidateRect(h, ptr::null(), 0);
}

pub(super) unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    match m {
        WM_PAINT => { paint(h); 0 }
        WM_ERASEBKGND => 1,
        WM_SIZE => { InvalidateRect(h, ptr::null(), 0); 0 }
        WM_TIMER if wp == TIMER_DRAG => {
            if let Some(dip) = PENDING.take() {
                if W_CUR.get() != dip { W_CUR.set(dip); ui::relayout_pane(h); }
            }
            0
        }
        WM_TIMER if wp == 4 => { InvalidateRect(h, ptr::null(), 0); 0 }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            let max = MAX_SCROLL.get();
            if max > 0 && delta != 0 {
                let cur = SCROLL.get();
                let next = (cur - delta / 120 * sc(36)).clamp(0, max);
                if next != cur {
                    SCROLL.set(next);
                    InvalidateRect(h, ptr::null(), 0);
                }
            }
            0
        }
        // the preview worker finished: keep it when its (path, px) is still the one on screen
        WM_PREVIEW => {
            let res = PREVIEW_DONE.lock().ok().and_then(|mut d| d.take());
            if let Some(res) = res {
                if res.seq == PREVIEW_GEN.load(Ord::Relaxed) {
                    let old = PREVIEW.with_borrow_mut(|p| p.replace(res));
                    if let Some(old) = old { drop_bitmap(old.bmp); }
                    InvalidateRect(h, ptr::null(), 0);
                } else {
                    drop_bitmap(res.bmp);
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            if let Some((start_x, start_w)) = DRAG.get() {
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                let dip = dragged_width(h, start_w, start_x, pt.x);
                // only remember the width: the 8 ms timer lays out and repaints the list and the pane together, so a flood of
                // pointer messages cannot starve the paint of the pane on the right
                if W_CUR.get() != dip { PENDING.set(Some(dip)); }
                return 0;
            }
            let mut cr: RECT = std::mem::zeroed();
            GetClientRect(h, &mut cr);
            if SEL_DRAG.get() {
                if let Some((off, _)) = hit_at(h, cr, x, y, false) {
                    let changed = SELECTION.with_borrow_mut(|s| match s.as_mut() {
                        Some(s) if s.focus != off => { s.focus = off; true }
                        _ => false,
                    });
                    if changed { InvalidateRect(h, ptr::null(), 0); }
                }
                return 0;
            }
            let over = inside(&btn_rect(cr), x, y);
            let grip = on_grip(&cr, x);
            TEXT_HOT.set(hit_at(h, cr, x, y, true).is_some());
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            TrackMouseEvent(&mut tme);
            if HOVER.replace(over) != over || GRIP_HOT.replace(grip) != grip { InvalidateRect(h, ptr::null(), 0); }
            0
        }
        WM_MOUSELEAVE => {
            TEXT_HOT.set(false);
            if HOVER.replace(false) | GRIP_HOT.replace(false) { InvalidateRect(h, ptr::null(), 0); }
            0
        }
        WM_SETCURSOR => {
            if (lp & 0xFFFF) as u32 == HTCLIENT {
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                ScreenToClient(h, &mut pt);
                let mut cr: RECT = std::mem::zeroed();
                GetClientRect(h, &mut cr);
                if DRAG.get().is_some() || on_grip(&cr, pt.x) {
                    SetCursor(LoadCursorW(ptr::null_mut(), IDC_SIZEWE));
                    return 1;
                }
                if SEL_DRAG.get() || TEXT_HOT.get() {
                    SetCursor(LoadCursorW(ptr::null_mut(), IDC_IBEAM));
                    return 1;
                }
            }
            DefWindowProcW(h, m, wp, lp)
        }
        WM_LBUTTONDOWN => {
            let mut cr: RECT = std::mem::zeroed();
            GetClientRect(h, &mut cr);
            if on_grip(&cr, x) {
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                DRAG.set(Some((pt.x, cr.right)));
                PENDING.set(None);
                ui::timer_precise(true);
                SetTimer(h, TIMER_DRAG, 8, None);
                SetCapture(h);
                SetCursor(LoadCursorW(ptr::null_mut(), IDC_SIZEWE));
                InvalidateRect(h, ptr::null(), 0);
            } else if inside(&btn_rect(cr), x, y) {
                let info = snapshot();
                if info.can_props {
                    ui::press(PROP_KEY);
                    InvalidateRect(h, ptr::null(), 0);
                    UpdateWindow(h);
                    properties(&info.path);
                }
            } else {
                SetFocus(h);
                if let Some((off, text)) = hit_at(h, cr, x, y, true) {
                    SELECTION.with_borrow_mut(|s| *s = Some(Selection { anchor: off, focus: off, text }));
                    SEL_DRAG.set(true);
                    SetCapture(h);
                    InvalidateRect(h, ptr::null(), 0);
                } else if clear_selection() {
                    InvalidateRect(h, ptr::null(), 0);
                }
            }
            0
        }
        WM_LBUTTONUP => {
            if let Some((start_x, start_w)) = DRAG.take() {
                ReleaseCapture();
                finish_drag(h, start_x, start_w);
            }
            if SEL_DRAG.take() {
                ReleaseCapture();
                let mut cr: RECT = std::mem::zeroed();
                GetClientRect(h, &mut cr);
                if let Some((off, _)) = hit_at(h, cr, x, y, false) {
                    SELECTION.with_borrow_mut(|s| { if let Some(s) = s.as_mut() { s.focus = off; } });
                }
                let empty = SELECTION.with_borrow(|s| s.as_ref().is_none_or(|s| s.anchor == s.focus));
                if empty { SELECTION.with_borrow_mut(|s| *s = None); }
                InvalidateRect(h, ptr::null(), 0);
            }
            0
        }
        // the capture went elsewhere (Alt+Tab, a popup): the drag ends at the last width
        WM_CAPTURECHANGED => {
            if let Some((start_x, start_w)) = DRAG.take() {
                finish_drag(h, start_x, start_w);
            }
            if SEL_DRAG.take() {
                let empty = SELECTION.with_borrow(|s| s.as_ref().is_none_or(|s| s.anchor == s.focus));
                if empty { SELECTION.with_borrow_mut(|s| *s = None); }
                InvalidateRect(h, ptr::null(), 0);
            }
            0
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
            let vk = wp as u16;
            if ctrl && vk == VK_A {
                if select_all(h) { InvalidateRect(h, ptr::null(), 0); }
                return 0;
            }
            if ctrl && vk == 0x43 /* C */ {
                if copy_selection(h) { return 0; }
            }
            if vk == VK_ESCAPE {
                if clear_selection() { InvalidateRect(h, ptr::null(), 0); }
                return 0;
            }
            DefWindowProcW(h, m, wp, lp)
        }
        WM_COPY => { copy_selection(h); 0 }
        WM_DESTROY => {
            if DRAG.take().is_some() {
                KillTimer(h, TIMER_DRAG);
                ui::timer_precise(false);
            }
            SEL_DRAG.set(false);
            TEXT_HOT.set(false);
            SELECTION.with_borrow_mut(|s| *s = None);
            SCROLL.set(0);
            MAX_SCROLL.set(0);
            CONTENT_KEY.with_borrow_mut(|k| *k = None);
            PENDING.set(None);
            PREVIEW_GEN.fetch_add(1, Ord::Relaxed); // a decode still on its way is stale now
            PREVIEW_ASKED.with_borrow_mut(|a| *a = None);
            if let Some(old) = PREVIEW.with_borrow_mut(|p| p.take()) { drop_bitmap(old.bmp); }
            if let Ok(mut d) = PREVIEW_DONE.lock() { if let Some(old) = d.take() { drop_bitmap(old.bmp); } }
            ICON.with_borrow_mut(|c| { if let Some((_, _, old)) = c.take() { if old != 0 { DeleteObject(old as HGDIOBJ); } } });
            0
        }
        _ => DefWindowProcW(h, m, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn pane_width_never_squeezes_the_list_below_its_minimum() {
        assert_eq!(fit_width(900, 300, 220, 220), 300); // room for the full pane
        assert_eq!(fit_width(600, 300, 220, 220), 300);
        assert_eq!(fit_width(500, 300, 220, 220), 280); // shrinks to leave the list 220
        assert_eq!(fit_width(440, 300, 220, 220), 220); // narrowest pane
        assert_eq!(fit_width(439, 300, 220, 220), 0); // no room for both: hidden
    }

    #[test]
    fn dragged_width_stays_between_the_limits_and_leaves_the_list_its_minimum() {
        assert_eq!(clamp_pane_px(300, 1200, 220, 480, 220), 300); // within limits
        assert_eq!(clamp_pane_px(50, 1200, 220, 480, 220), 220); // never below the minimum
        assert_eq!(clamp_pane_px(900, 1200, 220, 480, 220), 480); // never above the maximum
        assert_eq!(clamp_pane_px(480, 650, 220, 480, 220), 430); // the file list keeps 220
        assert_eq!(clamp_pane_px(300, 440, 220, 480, 220), 220); // narrowest pane
        assert_eq!(clamp_pane_px(300, 430, 220, 480, 220), 220); // no room: still the minimum, fit_width hides it
    }

    #[test]
    fn location_is_the_parent_folder_or_this_pc() {
        assert_eq!(location_of(Path::new(r"C:\Users\me\notes.txt")), r"C:\Users\me");
        assert_eq!(location_of(Path::new(r"C:\Windows")), r"C:\");
        assert_eq!(location_of(Path::new(r"C:\")), "Этот компьютер"); // unit tests read Russian
    }

    #[test]
    fn icons_and_pictures_are_the_ones_with_their_own_image() {
        assert!(is_picture(Path::new("photo.JPG")) && is_picture(Path::new("a.png")) && is_picture(Path::new("app.ico")));
        assert!(!is_picture(Path::new("notes.txt")) && !is_picture(Path::new("folder")));
    }

    #[test]
    fn icon_resolution_is_the_largest_entry() {
        // ICONDIR (type 1, 2 entries): 16x16, then 0x0 stored for 256x256
        let mut d = vec![0u8, 0, 1, 0, 2, 0];
        d.extend([16, 16, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        d.extend([0, 0, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(ico_dims(&d), Some((256, 256)));
        assert_eq!(ico_dims(&d[..22]), Some((16, 16))); // only the first entry is there
        assert_eq!(ico_dims(&d[..10]), None); // header cut before its first entry
        assert_eq!(ico_dims(&[0, 0, 2, 0, 1, 0]), None); // not an icon
    }

    #[test]
    fn properties_button_keeps_a_fixed_width() {
        let wide = btn_rect(RECT { left: 0, top: 0, right: sc(400), bottom: sc(600) });
        let narrow = btn_rect(RECT { left: 0, top: 0, right: sc(220), bottom: sc(600) });
        assert_eq!((wide.right - wide.left, narrow.right - narrow.left), (sc(BTN_W_DIP), sc(BTN_W_DIP)));
    }
}
