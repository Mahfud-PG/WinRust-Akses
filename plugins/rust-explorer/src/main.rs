// rust-explorer [path] [--new-window] — file manager window (Explorer replacement).
// Virtual list (LVS_OWNERDATA, only visible rows are asked for text/icon), system icons, tabs,
// IFileOperation (recycle bin / undo / elevation prompts), real shell context menu with submenus, OLE drag and drop.
// Keys: Enter open, Backspace up, F2 rename, Del / Ctrl+D recycle, Ctrl+Z undo, Ctrl+Y redo, Ctrl+C/X/V copy/cut/paste,
// Ctrl+N new folder, Ctrl+T new tab, Ctrl+W close tab/window, Ctrl+Tab switch tabs, Ctrl+M thumbnails, Ctrl+L/F4 address bar,
// Ctrl+F or "? terms" in the bar = instant search through the rs service, right click / Menu key = shell context menu.
// Look: topbar's palette, painted tabs / toolbar / address pill and status line (src/ui.rs), dark title bar and list.
// Clipboard is the system one (Ctrl+C/X/V interoperate with Explorer). Also: Alt+Left/Right back/forward, Alt+Up up,
// Alt+Enter properties, F5 refresh, Ctrl+H hidden files, click a column header to sort, right click on empty space = folder menu,
// middle click on a folder = open it in a new tab. Like Explorer: Ctrl+wheel steps the thumbnail size (below the smallest:
// details), Ctrl+Shift+1..4 / 6 pick a thumbnail size / details (on the desktop: Ctrl+wheel and Ctrl+Shift+2..4 set the icon size).
// F3 search, Alt+D address bar, Shift+drag moves. Drag a tab along the bar to reorder tabs, drag it out of the bar to open that folder in a new window.
// shortcuts: std::fs listing (not FindFirstFileEx large fetch), icons are extension-based (exe/lnk/ico/url/scr
// per file) and synchronous (thumbnails: four background threads, 96px, no disk cache), internal copy/cut clipboard, silent rename errors,
// search blocks the UI while it waits for the service (no async), the service pipe is admin-only so run as admin,
// drops always land in the current folder (not on a folder row), tabs remember only the folder (no selection/scroll).
// upgrade: each of those one at a time; then register as the folder-open handler.
// rust-explorer --desktop  - the desktop for rs-shell: borderless bottom-most color-keyed window with the Desktop folders
//   (user + public) as big icons over the wallpaper it paints itself (without explorer nothing else does): reads the BMP
//   that rs-shell converts into %LOCALAPPDATA%\rs-shell\wallpaper.bmp, "fill" style, scaled once at start.
//   shortcuts: wallpaper is loaded once (changing it needs a restart), icon labels are always white, no background menu /
//   drag-to-position / auto-arrange, items from the public desktop can't be renamed.
#![windows_subsystem = "windows"]
use std::{cell::RefCell, env, fs, os::windows::fs::MetadataExt, path::{Path, PathBuf}, ptr, sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}};
use winrust_common::{t, tf, THIS_PC, is_this_pc_address};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::{ClientToScreen, GetStockObject, InvalidateRect, ScreenToClient}, System::LibraryLoader::GetModuleHandleW, UI::{Controls::*, HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::{GetCapture, GetFocus, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus}, Shell::*, WindowsAndMessaging::*}};

mod a11y;
mod handlers;
use handlers::*;
mod zipx; // our own ZIP engine (deflate, inflate, container)
mod jobs; // our own copier, ZIP packer, ZIP/7z unpacker (background, progress in the status line)
mod progress; // the Windows 11 style file-operation dialog: percentage, speed, remaining time, Pause / Resume and Cancel
mod shellwin; // registers the window as a shell window: "Show in folder" from other apps selects the file
mod classic; // the desktop hands Explorer's own folder windows (explorer.exe /select) over to us (#342)
mod menu; // the folder's own menu, painted in our colours
mod preview; // the picture next to the pointer over pictures and videos
mod power; // the desktop's Alt+F4: shut down, restart, sleep, sign out
mod ui; // the look: palette, painted tabs / toolbar / address pill / status line, dark theme
mod pins;
mod explorer_pins; // Windows Explorer's pinned Quick access folders, imported on first run (#1109)
mod recycle; // rust-explorer --bin: the Recycle Bin window (restore, delete, empty) without Explorer
mod desk_icons; // high-DPI shell icons (SHIL_EXTRALARGE / SHIL_JUMBO) and drag ghost bitmaps
mod desk_alpha; // unified 32-bit ARGB dirty-rect desktop compositor (live wallpapers + static)
mod desk_thumbs; // desktop file thumbnails loaded in the background (#1109)
mod desk_metrics; // icon / cell / label numbers for the desktop size presets (pure, tested without Windows)
mod places;
mod desktop;
mod newfile; // "New" submenu: registry ShellNew file types with their icons, plus "New file type…"
mod layouts; // desktop icon history, manual checkpoints and undo restore
mod listing;
mod actions;
mod undo; // Ctrl+Z / Ctrl+Y: undo and redo file operations made through this window
mod menus;
mod openwith; // "Open with…": Windows' picker, else our own list of the file type's programs (#667)
mod appchooser; // the "Choose an app" window of "Open with…": every app that can open the file, a search field, "Browse…" last
mod drop_effect;
mod startup;
mod navigate;
mod rowicons; // the icons of the file list, read in the background
mod details; // the details pane on the right of the list (icon, name, type / size / location / date, Properties)
mod finding;
mod edits;
mod clipcue; // the cue on files waiting on the clipboard: cut = dimmed icon, copy = outline (#681)
mod share;
mod thumbq; // which picture is made next: the rows on screen first
mod viewmode;
use places::*;
use desktop::*;
use listing::*;
use actions::*;
use undo::*;
use menus::*;
use startup::*;
pub(crate) use navigate::*;
use rowicons::*;
use finding::*;
use edits::*;

static DESKTOP: AtomicBool = AtomicBool::new(false);
fn desk() -> bool { DESKTOP.load(Relaxed) }
const CLR_NONE: isize = 0xFFFF_FFFF; // list background / text background: let the parent's wallpaper show through
thread_local! { static WALL: std::cell::Cell<(isize, i32, i32)> = const { std::cell::Cell::new((0, 0, 0)) }; } // (HBITMAP, w, h)
/// The virtual screen (every monitor): x, y, width, height. The desktop window covers it so each monitor gets its wallpaper.
fn virt() -> (i32, i32, i32, i32) {
    unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) }
}

/// Thumbnail edge in physical pixels; Ctrl+wheel steps it through THUMB_SIZES.
static THUMB_PX: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(96);
fn thumb() -> i32 { THUMB_PX.load(Relaxed) }
/// Ctrl+wheel steps of the icon view in logical pixels, smallest first (Explorer: small 16, medium 48, large 96, extra large 256).
const THUMB_SIZES: [i32; 9] = [viewmode::SMALL, 48, 64, 80, 96, 128, 160, 192, 256];
fn thumb_size_file() -> PathBuf { icons_marker().with_file_name("folder-thumb-size.txt") }
/// Present: folder windows open in the thumbnail view, as last picked (#849).
fn thumbs_marker() -> PathBuf { icons_marker().with_file_name("folder-thumbs") }
/// The size last picked, in logical pixels; 64 by default (the fixed 96 px of before on a 150% screen).
fn saved_thumb_size() -> i32 {
    fs::read_to_string(thumb_size_file()).ok().and_then(|s| s.trim().parse().ok()).filter(|v| THUMB_SIZES.contains(v)).unwrap_or(64)
}
const GROUP_HEAD_PAD: i32 = 20; // top padding of the grouped icon view's pictures, so its 36 px date heading clears them
thread_local! {
    /// Thumbnail view: the file-type icon shown until an item's picture arrives, per system icon -> its thumbnail-list index.
    static THUMB_ICONS: RefCell<std::collections::HashMap<i32, i32>> = RefCell::new(std::collections::HashMap::new());
}

/// The thumbnail list's copy of system icon `sys` (made once per listing and size), shown while the item's picture
/// loads, as Explorer does. Not under an ST borrow: making the icon can pump messages (#722).
fn thumb_icon(himl: isize, sys: i32) -> Option<i32> {
    if sys < 0 || himl == 0 { return None; }
    if let Some(i) = THUMB_ICONS.with_borrow(|m| m.get(&sys).copied()) { return Some(i); }
    let i = unsafe {
        let bmp = desk_icons::icon_hbitmap(sys, thumb());
        if bmp.is_null() { return None; }
        let i = ImageList_Add(himl as _, bmp as _, ptr::null_mut());
        windows_sys::Win32::Graphics::Gdi::DeleteObject(bmp as _);
        i
    };
    (i >= 0).then(|| { THUMB_ICONS.with_borrow_mut(|m| { m.insert(sys, i); }); i })
}
const WM_THUMB: u32 = WM_APP + 2; // worker -> UI: wp = Box<(era, row, HBITMAP)>
static GEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0); // bumped on every new listing; stale thumbnails are dropped
const WM_GO: u32 = WM_APP + 1; // address bar: Enter (wp 13) / Esc (wp 27)
static EDIT_OLD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static LABEL_OLD: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0); // the rename box (only one exists at a time)

/// The Recycle Bin's shell address: the name of its row on the desktop.
const BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";
/// Whether the bin holds anything: 0 not known yet, 1 empty, 2 full. Asked off the UI thread (a big bin is slow to count).
static BIN_FULL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
thread_local! { static BIN_SHOWN: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }
const SIZE_UNKNOWN: u64 = u64::MAX; // a folder whose size the background walk has not found yet
struct Row { name: String, dir: bool, size: u64, time: u64, icon: i32, thumb: i32, hdr: bool, grp: i8 } // size: SIZE_UNKNOWN = folder size not known yet; time: FILETIME ticks; thumb: -2 not asked, -1 asked, >=0 image-list index; grp: date group 0..7

/// Back / forward trail of visited folders (one for the whole window, not per tab).
#[derive(Default)]
struct Hist { v: Vec<PathBuf>, pos: usize }
impl Hist {
    fn visit(&mut self, p: PathBuf) {
        if self.v.get(self.pos) == Some(&p) { return; }
        self.v.truncate(self.pos + usize::from(!self.v.is_empty())); // a new visit drops the forward trail
        self.v.push(p);
        self.pos = self.v.len() - 1;
    }
    fn can_back(&self) -> bool { self.pos > 0 }
    fn back(&mut self) -> Option<PathBuf> { if self.pos > 0 { self.pos -= 1; Some(self.v[self.pos].clone()) } else { None } }
    fn forward(&mut self) -> Option<PathBuf> { if self.pos + 1 < self.v.len() { self.pos += 1; Some(self.v[self.pos].clone()) } else { None } }
}

// list: the active list (details / plain icon view, or glist when grouped icons are on); main_list: the virtual list;
// glist: the grouped icon view (non-virtual, so the system list view can draw and fold its date groups)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabScroll { DetailsTop(i32), IconY(i32) }

struct Tab { dir: PathBuf, scroll: Option<TabScroll> }
impl Tab {
    fn new(dir: PathBuf) -> Self { Self { dir, scroll: None } }

    fn set_dir(&mut self, dir: PathBuf) {
        if self.dir != dir { self.scroll = None; }
        self.dir = dir;
    }
}

struct State { list: HWND, main_list: HWND, glist: HWND, grouped_icons: bool, collapsed: u8, hidden: [Vec<Row>; 8], tab: HWND, edit: HWND, dir: PathBuf, rows: Vec<Row>, labels: Vec<String>, thumbs: bool, himl: isize, ghiml: isize, tabs: Vec<Tab>, active: usize, hist: Hist }
thread_local! {
    static ST: RefCell<State> = const { RefCell::new(State { list: 0 as _, main_list: 0 as _, glist: 0 as _, grouped_icons: false, collapsed: 0, hidden: [const { Vec::new() }; 8], tab: 0 as _, edit: 0 as _, dir: PathBuf::new(), rows: vec![], labels: vec![], thumbs: false, himl: 0, ghiml: 0, tabs: vec![], active: 0, hist: Hist { v: vec![], pos: 0 } }) };
}
static SORT_COL: AtomicUsize = AtomicUsize::new(0); // 0 name, 1 size, 2 modified
static SORT_ASC: AtomicBool = AtomicBool::new(true);
static SHOW_HIDDEN: AtomicBool = AtomicBool::new(false); // Ctrl+H
static NAV: AtomicBool = AtomicBool::new(false); // loading from the back / forward trail: do not record it again
const WM_NAV: u32 = WM_APP + 3; // wp: 1 back, 2 forward, 3 properties, 4 up, 5 address bar (sent from the message loop for Alt+key)
const WM_DESKCHANGED: u32 = WM_APP + 9; // something appeared or vanished on the desktop
const WM_DIRSIZE: u32 = WM_APP + 7; // folder-size worker -> UI: wp = Box<(era, folder name, time, bytes)> (#147)
const WM_SELECT: u32 = WM_APP + 8; // wp = Box<String>: the row to select once the window is up (started with /select)
const WM_TAB: u32 = WM_APP + 10; // wp = Box<String>: "folder\0file to select" from another rust-explorer that gave way to this window
const WM_RETRY: u32 = WM_APP + 11; // a rename refused for bad characters: explain and reopen its editor (#683)
const WM_RENAMED: u32 = WM_APP + 13; // rename finished: wp = Box<(row, name)>: show the new name where the row stands
const WM_SEARCH: u32 = WM_APP + 14; // background local/network search worker -> UI: wp = Box<finding::SearchStep>
const TAB_MAGIC: usize = 0x5258_5441; // WM_COPYDATA's dwData for it
const WM_JOB: u32 = WM_APP + 5; // jobs.rs worker finished: wp = Box<jobs::JobDone> (the error and optional undo record)
const WM_KB_TO_DESKTOP: u32 = WM_APP + 62; // topbar's keyboard focus walked off its end: focus the desktop list again
const WM_LABEL_FULL: u32 = WM_APP + 40; // rename box in the thumbnail view: lp = Box<(Vec<u16>, usize)> whole name + stem length
const WM_NET: u32 = WM_APP + 41; // network share login worker -> UI: wp = Box<(path, reached)> (#23)
const WM_LOOK: u32 = WM_APP + 46; // pictures are missing on screen: tell thumbq.rs which rows those are (wp: one of them)
const WM_DESTHUMB: u32 = WM_APP + 42; // desktop thumbnail worker -> UI: wp = Box<desk_thumbs::ThumbResult> (#1109)
const WM_TAB_DRAG: u32 = WM_APP + 43; // a tab dragged from another explorer is over this window: wp = screen x, lp = screen y; result = insert slot + 1, or 0
const WM_TAB_DRAG_LEAVE: u32 = WM_APP + 44; // that drag left this window
const WM_TAB_MOVE: u32 = WM_APP + 45; // wp = Box<(slot, folder)>: the tab dropped here becomes a tab of this window
const TAB_MOVE_MAGIC: usize = 0x5258_544D; // WM_COPYDATA's dwData for the folder of a moved tab: "slot\0folder"

fn row(name: String, m: Option<&fs::Metadata>) -> Row {
    let dir = m.is_some_and(|m| m.is_dir());
    Row { name, dir, size: if dir && !desk() { SIZE_UNKNOWN } else { m.map_or(0, |m| m.len()) }, time: m.map_or(0, |m| m.last_write_time()), icon: -1, thumb: -2, hdr: false, grp: -1 }
}

// ---------- grouping by date ("Group by date" in the folder's menu): Today, Yesterday, Earlier this week, ... ----------

const DAY: i64 = 864_000_000_000; // FILETIME ticks per day


static THUMBS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false); // thumbnail view: big icons instead of the details columns

const MENU_ZIP: u32 = 0x9001;
const MENU_EXTRACT: u32 = 0x9002;
const MENU_PIN: u32 = 0x9003;
const MENU_RENAME: u32 = 0x9004;
const MENU_CMD: u32 = 0x9005;
const MENU_TERM: u32 = 0x9006;
const MENU_CODE: u32 = 0x9007;
const MENU_CMD_ADMIN: u32 = 0x9008;
const MENU_PS_ADMIN: u32 = 0x9009;
const MENU_HIDE_ONEDRIVE: u32 = 0x900A;
const MENU_SHOW_ONEDRIVE: u32 = 0x900B;
const MENU_OPEN: u32 = 0x9010;
const MENU_OPEN_WITH: u32 = 0x9011;
const MENU_CUT: u32 = 0x9012;
const MENU_COPY: u32 = 0x9013;
const MENU_COPY_PATH: u32 = 0x9014;
const MENU_DELETE: u32 = 0x9015;
const MENU_PROPERTIES: u32 = 0x9016;
const MENU_MORE: u32 = 0x9017;
const MENU_WALLPAPER: u32 = 0x9018;
const MENU_LOCATION: u32 = 0x9019;
const MENU_OPEN_TAB: u32 = 0x901A;
const MENU_BG_PASTE: u32 = 0x901B;
const MENU_BG_REFRESH: u32 = 0x901C;



#[cfg(test)]
#[test]
fn this_pc_addresses_and_navigation_stay_in_the_supported_drive_view() {
    for alias in [THIS_PC, "SHELL:mycomputerfolder", "::{20d04fe0-3aea-1069-a2d8-08002b30309d}", "shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"] {
        assert!(is_this_pc_address(alias));
    }
    for other in ["shell:ControlPanelFolder", "shell:RecycleBinFolder", "shell:MyComputerFolder\\", r"C:\"] {
        assert!(!is_this_pc_address(other));
    }
    assert_eq!(up_target(Path::new(r"C:\")), Some(THIS_PC.into()));
    assert_eq!(up_target(Path::new(THIS_PC)), None);
    // a phone row in This PC: joining it with This PC's own address keeps the rooted device path,
    // so opening, selection and Up all see the same portable path
    let phone = PathBuf::from(THIS_PC).join(ui::portable_path("A25 milik Kurnia"));
    assert_eq!(phone, PathBuf::from(r"\Portable devices\A25 milik Kurnia"));
    assert!(sh::is_portable(&phone));
    assert_eq!(up_target(&phone), Some(THIS_PC.into()));
    assert_eq!(up_target(Path::new(sh::PORTABLE)), Some(THIS_PC.into()));
}

thread_local!(static SEEN_CHANGE: std::cell::Cell<Option<std::time::SystemTime>> = const { std::cell::Cell::new(None) });
thread_local!(static ABSORB_POLLS: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }); // rename's folder-time update settling: absorb without reload
static RENAMING: AtomicBool = AtomicBool::new(false); // sh::rename pumps messages; the polling refresh waits

/// Wallpaper for the desktop window.
mod wall {
    use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*, UI::WindowsAndMessaging::{IMAGE_BITMAP, LR_LOADFROMFILE, LoadImageW}};

    /// The part of a bw x bh picture that "fill" shows on a cw x ch screen: centered, cropped to the screen's aspect.
    /// (x, y, w, h) in the picture.
    pub fn fill_src(bw: i32, bh: i32, cw: i32, ch: i32) -> (i32, i32, i32, i32) {
        let (sw, sh) = if bw as i64 * ch as i64 > bh as i64 * cw as i64 { (bh * cw / ch.max(1), bh) } else { (bw, bw * ch / cw.max(1)) };
        ((bw - sw) / 2, (bh - sh) / 2, sw, sh)
    }

    /// Every monitor's rectangle, relative to the virtual screen's top-left (vx, vy).
    pub fn monitors(vx: i32, vy: i32) -> Vec<RECT> {
        unsafe extern "system" fn each(_: HMONITOR, _: HDC, r: *mut RECT, lp: isize) -> i32 {
            unsafe { (*(lp as *mut Vec<RECT>)).push(*r) };
            1
        }
        let mut v: Vec<RECT> = Vec::new();
        unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut v as *mut _ as isize) };
        v.iter().map(|r| RECT { left: r.left - vx, top: r.top - vy, right: r.right - vx, bottom: r.bottom - vy }).collect()
    }

    /// The BMP for the whole virtual screen (vx, vy, cw x ch): scaled with "fill" onto each monitor on its own, so a second
    /// monitor of another size or aspect gets a whole picture too. 0 = no wallpaper file.
    pub fn load(vx: i32, vy: i32, cw: i32, ch: i32) -> isize {
        let Ok(base) = std::env::var("LOCALAPPDATA") else { return 0 };
        let path: Vec<u16> = format!(r"{base}\rs-shell\wallpaper.bmp").encode_utf16().chain([0]).collect();
        unsafe {
            let src = LoadImageW(std::ptr::null_mut(), path.as_ptr(), IMAGE_BITMAP, 0, 0, LR_LOADFROMFILE);
            if src.is_null() { return 0; }
            let mut bm: BITMAP = std::mem::zeroed();
            GetObjectW(src, size_of::<BITMAP>() as i32, &mut bm as *mut _ as _);
            let screen = GetDC(std::ptr::null_mut());
            let dst = CreateCompatibleBitmap(screen, cw, ch);
            let (sdc, ddc) = (CreateCompatibleDC(screen), CreateCompatibleDC(screen));
            let (o1, o2) = (SelectObject(sdc, src), SelectObject(ddc, dst));
            PatBlt(ddc, 0, 0, cw, ch, BLACKNESS); // the gaps between monitors of different heights
            SetStretchBltMode(ddc, HALFTONE);
            let mut mons = monitors(vx, vy);
            if mons.is_empty() { mons.push(RECT { left: 0, top: 0, right: cw, bottom: ch }); }
            for m in mons {
                let (mw, mh) = (m.right - m.left, m.bottom - m.top);
                let (sx, sy, sw, sh) = fill_src(bm.bmWidth, bm.bmHeight, mw, mh);
                StretchBlt(ddc, m.left, m.top, mw, mh, sdc, sx, sy, sw, sh, SRCCOPY);
            }
            SelectObject(sdc, o1); SelectObject(ddc, o2);
            DeleteDC(sdc); DeleteDC(ddc); ReleaseDC(std::ptr::null_mut(), screen); DeleteObject(src);
            dst as isize
        }
    }

    pub fn paint(dc: HDC, bmp: isize, cw: i32, ch: i32) {
        unsafe {
            let m = CreateCompatibleDC(dc);
            let old = SelectObject(m, bmp as _);
            BitBlt(dc, 0, 0, cw, ch, m, 0, 0, SRCCOPY);
            SelectObject(m, old);
            DeleteDC(m);
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn fill_crops_to_the_screen_aspect() {
            assert_eq!(super::fill_src(1920, 1080, 1920, 1080), (0, 0, 1920, 1080));
            assert_eq!(super::fill_src(1920, 1080, 1080, 1080), (420, 0, 1080, 1080)); // square screen: the sides go
            assert_eq!(super::fill_src(1920, 1080, 2560, 1080), (0, 135, 1920, 810)); // ultrawide: top and bottom go
            assert_eq!(super::fill_src(100, 100, 0, 0).2, 100); // no division by zero
        }
    }
}

/// Shell integration through COM (windows crate): file operations, context menu, drag and drop.
mod sh;

/// The desktop's own logic: icons stay where the user puts them (positions saved per name), dropping one onto a folder
/// icon moves it into the folder, and a host window for Wallpaper Engine (it draws behind the icons).
mod desk;

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m == WM_KB_TO_DESKTOP && desk() {
            // the bar walked past its last control (Tab): the keyboard focus comes back to the desktop's icon list
            let list = ST.with_borrow(|st| st.list);
            if !list.is_null() {
                SetForegroundWindow(h);
                SetFocus(list);
            }
            return 0;
        }
        if !desk() && m != WM_NULL && m == pins::changed_msg() {
            if wp != h as usize { ui::nav_refresh_pins(); }
            return 0;
        }
        if !desk() && m == WM_ACTIVATE {
            if (wp & 0xffff) != WA_INACTIVE as usize { ui::nav_refresh_pins(); } else { ui::dismiss_tip(); }
        }
        // Explorer can run without topbar. Desktop labels have a separate Windows font.
        let style_changed = m == winrust_common::style::msg()
            || (m == WM_SETTINGCHANGE && (wp == SPI_SETNONCLIENTMETRICS as usize || (desk() && wp == SPI_SETICONTITLELOGFONT as usize)));
        let windows_changed = (m == WM_THEMECHANGED || (m == WM_SETTINGCHANGE && wp == 0))
            && winrust_common::style::refresh_windows_look();
        if style_changed || windows_changed {
            // the topbar switched the WinRust style or UI font: take it now (the desktop's list keeps its see-through colours)
            if style_changed { winrust_common::style::reload(); }
            if desk() {
                desk_alpha::clear_label_cache();
                let list = ST.with_borrow(|st| st.list);
                if !list.is_null() {
                    InvalidateRect(list, ptr::null(), 1);
                }
                InvalidateRect(h, ptr::null(), 1);
            } else {
                ui::restyle(h);
                winrust_common::icons::apply(h, 1);
            }
            return 0;
        }
        if m == winrust_common::shortcuts::msg() {
            winrust_common::shortcuts::reload();
            return 0;
        }
        match m {
            WM_CREATE => on_create(h),
            WM_DPICHANGED => {
                let old = ui::sc(96) as isize;
                let dpi = (wp & 0xFFFF) as isize;
                if dpi == 0 || dpi == old { return 0; }
                let list = ST.with_borrow(|st| st.list);
                ui::set_dpi(dpi as u32);
                if desk() {
                    // The desktop spans the virtual screen, independently of the suggested window rectangle.
                    apply_icon_size(list);
                    place_desk_list(list);
                    InvalidateRect(list, ptr::null(), 1);
                } else {
                    ui::restyle(h); // re-measures the columns at the new DPI
                    let r = &*(lp as *const RECT);
                    SetWindowPos(h, ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                    let mut client = RECT::default();
                    GetClientRect(h, &mut client);
                    ui::layout_children(client.right, client.bottom);
                }
                0
            }
            // the bar came, went or changed size (it sets the work area), or the screen changed: the icon list follows
            WM_SETTINGCHANGE | WM_DISPLAYCHANGE if desk() => {
                if m == WM_DISPLAYCHANGE {
                    reload_wall(); // monitors came, went or changed resolution: each one gets its picture again
                    let (vx, vy, vw, vh) = virt();
                    SetWindowPos(h, HWND_BOTTOM, vx, vy, vw, vh, SWP_NOACTIVATE); // WM_SIZE lays out
                    desk_alpha::invalidate_wallpaper(ST.with_borrow(|st| st.list));
                    InvalidateRect(h, ptr::null(), 1);
                } else if wp == SPI_SETDESKWALLPAPER as usize {
                    follow_wallpaper(h);
                } else if wp == SPI_SETWORKAREA as usize {
                    place_desk_list(ST.with_borrow(|st| st.list));
                }
                0
            }
            // mouse buttons 4 / 5 (and keyboard media keys) arrive as APPCOMMAND_BROWSER_BACKWARD / _FORWARD
            0x0319 if !desk() && matches!((lp >> 16) & 0x7FF, 1 | 2) => { nav(h, (lp >> 16) & 0x7FF == 1); 1 }
            // the list reports its button downs here: middle click on a folder row opens it in a new tab
            WM_PARENTNOTIFY if !desk() && (wp & 0xFFFF) as u32 == WM_MBUTTONDOWN => {
                let list = ST.with_borrow(|st| st.list);
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                if WindowFromPoint(pt) == list {
                    ScreenToClient(list, &mut pt);
                    let mut ht: LVHITTESTINFO = std::mem::zeroed();
                    ht.pt = pt;
                    let i = put(list, LVM_SUBITEMHITTEST, 0, &mut ht as *mut _ as isize);
                    let dir = ST.with_borrow(|st| usize::try_from(i).ok().and_then(|i| st.rows.get(i)).filter(|r| r.dir && !r.hdr).map(|r| st.dir.join(&r.name)));
                    if let Some(d) = dir { tab_open(d); }
                }
                0
            }
            WM_SIZE => {
                let list = ST.with_borrow(|st| st.list);
                let (cw, ch) = ((lp & 0xFFFF) as i32, ((lp >> 16) & 0xFFFF) as i32);
                if desk() {
                    place_desk_list(list);
                    desk::size_workerw(cw, ch);
                    desk::check_live(h, list);
                } else {
                    static WAS_MINIMIZED: AtomicBool = AtomicBool::new(false);
                    ui::layout_children(cw, ch);
                    InvalidateRect(h, ptr::null(), 0);
                    if wp == SIZE_MINIMIZED as usize {
                        WAS_MINIMIZED.store(true, Relaxed);
                    } else if WAS_MINIMIZED.swap(false, Relaxed) && ST.with_borrow(|st| !st.dir.as_os_str().is_empty()) {
                        let dir = cur_dir();
                        maybe_auto_calc_folder_sizes(h, &dir);
                    }
                }
                0
            }
            WM_PAINT if !desk() => { ui::paint_status(h); 0 }
            WM_COPYDATA if !desk() => {
                let c = &*(lp as *const windows_sys::Win32::System::DataExchange::COPYDATASTRUCT);
                if (c.dwData != TAB_MAGIC && c.dwData != TAB_MOVE_MAGIC) || c.lpData.is_null() { return 0; }
                let s: Vec<u16> = std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize).as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                let s = String::from_utf16_lossy(&s);
                if c.dwData == TAB_MOVE_MAGIC {
                    let Some((slot, dir)) = parse_tab_move(&s) else { return 0 };
                    // later: a slow folder must not hold up the sender
                    PostMessageW(h, WM_TAB_MOVE, Box::into_raw(Box::new((slot, dir))) as usize, 0);
                    return 1;
                }
                // later: a slow folder must not hold up the sender
                PostMessageW(h, WM_TAB, Box::into_raw(Box::new(s)) as usize, 0);
                1
            }
            WM_TAB_DRAG if !desk() => {
                let (sx, sy) = (wp as isize as i32, lp as i32);
                ui::remote_tab_drag(h, sx, sy).map_or(0, |slot| slot as isize + 1)
            }
            WM_TAB_DRAG_LEAVE if !desk() => { ui::clear_remote_tab_drag(h); 0 }
            WM_TAB_MOVE => {
                let (slot, dir) = *Box::from_raw(wp as *mut (usize, PathBuf));
                ui::clear_remote_tab_drag(h);
                tab_insert(h, slot, dir, true);
                if IsIconic(h) != 0 { ShowWindow(h, SW_RESTORE); }
                winrust_common::fg::force(h);
                0
            }
            WM_TAB => {
                let s = Box::from_raw(wp as *mut String);
                if let Some((dir, name)) = parse_tab(s.strip_suffix('\0').unwrap_or(&s)) {
                    tab_new();
                    load(h, dir);
                    if let Some(n) = name { select_row(&n); }
                    if IsIconic(h) != 0 { ShowWindow(h, SW_RESTORE); }
                    winrust_common::fg::force(h); // a plain SetForegroundWindow is refused when the asking app is not in front (#272)
                }
                0
            }
            ui::WM_UI => on_ui(h, wp, lp),
            // WM_DEVICECHANGE: a drive came or went (device tree changed, arrival, removal): debounce so bus resets don't stall (#186)
            0x0219 if !desk() && matches!(wp, 0x0007 | 0x8000 | 0x8004) => { SetTimer(h, 9, 400, None); 1 }
            WM_ERASEBKGND if desk() && desk::erase(wp as _, h) => 1,
            WM_WINDOWPOSCHANGING if desk() => { // the desktop never rises above other windows
                let wp = &mut *(lp as *mut WINDOWPOS);
                wp.hwndInsertAfter = HWND_BOTTOM;
                wp.flags |= SWP_NOACTIVATE;
                0
            }
            WM_DRAWITEM | WM_MEASUREITEM if menu::message(h, m, lp) => 1,
            WM_INITMENUPOPUP => {
                let result = sh::menu_msg(m, wp, lp);
                sh::strip_system_zip(windows::Win32::UI::WindowsAndMessaging::HMENU(wp as _));
                if menu::themed_shell_active() { menu::init_shell_popup(wp as HMENU); }
                result.unwrap_or_else(|| DefWindowProcW(h, m, wp, lp))
            }
            WM_MENUCHAR if menu::themed_shell_active() => sh::menu_msg(m, wp, lp).filter(|&r| r != 0)
                .or_else(|| menu::menu_char(lp as HMENU, wp as u16))
                .unwrap_or_else(|| DefWindowProcW(h, m, wp, lp)),
            WM_DRAWITEM | WM_MEASUREITEM => sh::menu_msg(m, wp, lp)
                .unwrap_or_else(|| DefWindowProcW(h, m, wp, lp)),
            WM_NOTIFY => on_notify(h, lp),
            WM_SETFOCUS => { SetFocus(ST.with_borrow(|st| st.list)); 0 }
            WM_APP => { reload(h); 0 }
            WM_RETRY => { retry_rename(h); 0 }
            WM_RENAMED => { show_renamed(*Box::from_raw(wp as *mut (usize, String))); 0 }
            WM_SELECT => { select_row(&Box::from_raw(wp as *mut String)); 0 }
            WM_NET => {
                let (p, ok) = *Box::from_raw(wp as *mut (PathBuf, bool));
                if ok { load(h, p); } else {
                    warn(h, &tf!("Не удалось открыть «{}»", "Couldn't open \u{201C}{}\u{201D}", ja: "「{}」を開けませんでした", pt: "Não foi possível abrir \u{201C}{}\u{201D}", zh: "无法打开「{}」", es: "No se pudo abrir «{}»", de: "„{}“ konnte nicht geöffnet werden", fr: "Impossible d’ouvrir « {} »", tr: "\u{201C}{}\u{201D} açılamadı", tw: "無法開啟「{}」", p.to_string_lossy()));
                }
                0
            }
            shellwin::WM_SHELL_SELECT => { shell_select(h as isize, *Box::from_raw(lp as *mut PathBuf)); 0 }
            WM_JOB => {
                let done = *Box::from_raw(wp as *mut jobs::JobDone);
                if done.invalidate_undo { record_unsupported(); }
                else if let Some(undo) = done.undo { record(undo); }
                reload(h);
                ui::status_dirty(h);
                if let Some(e) = done.err { MessageBoxW(h, w(&e).as_ptr(), w("WinRust Explorer").as_ptr(), MB_ICONWARNING); }
                if let Some(seq) = done.cut { actions::cut_arrived(seq); }
                actions::drain_queued(h); // a paste that waited for this job
                0
            }
            WM_NAV => {
                match wp {
                    1 => nav(h, true),
                    2 => nav(h, false),
                    3 if showing_drives() => {
                        let list = ST.with_borrow(|s| s.list);
                        if let Some(drive) = drive_at(put(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize)) { properties(&drive); }
                    }
                    3 => { let (_, dir, sel) = selected(); properties(&sel.first().cloned().unwrap_or(dir)); }
                    5 => address_focus(),
                    _ => if let Some(p) = up_target(&cur_dir()) { load(h, p) },
                }
                0
            }
            WM_DIRSIZE => {
                let (era, name, walked_time, n) = *Box::from_raw(wp as *mut (u32, String, u64, u64));
                if !ui::searching() && era == dir_size_era() {
                    let (list, main, row, known) = ST.with_borrow_mut(|st| {
                        let dir = st.dir.clone();
                        let mut row = None;
                        let mut time = None;
                        for (i, r) in st.rows.iter_mut().enumerate() {
                            if r.dir && r.name == name {
                                if r.time == walked_time {
                                    r.size = n;
                                    row = Some(i);
                                    time = Some(r.time);
                                }
                                break;
                            }
                        }
                        if row.is_none() && time.is_none() { // a folder of a collapsed date group is not in the list right now
                            for r in st.hidden.iter_mut().flatten() {
                                if r.dir && r.name == name {
                                    if r.time == walked_time {
                                        r.size = n;
                                        time = Some(r.time);
                                    }
                                    break;
                                }
                            }
                        }
                        (st.list, st.main_list, row, time.map(|t| (dir.join(&name), t)))
                    });
                    if let Some((path, time)) = known {
                        remember_size(&path, time, n); // the next listing shows it at once
                        if let Some(i) = row { put(list, LVM_REDRAWITEMS, i, i as isize); }
                        if !desk() && !ui::searching() {
                            ui::folder_size_fits(main, n);
                            // sorted by Size: sort again once the burst of sizes settles, with the same items selected
                            if SORT_COL.load(Relaxed) == 3 { SetTimer(h, 12, 120, None); }
                        }
                        details::refresh();
                    }
                }
                0
            }
            WM_ICON => { on_found(wp); 0 }
            WM_SEARCH => {
                on_search_step(h, *Box::from_raw(wp as *mut SearchStep));
                0
            }
            WM_LOOK => { look(wp); 0 }
            WM_THUMB => {
                let (era, row, bmp) = *Box::from_raw(wp as *mut (u32, usize, isize));
                let (list, himl, ghiml, grouped) = ST.with_borrow(|st| (st.list, st.himl, st.ghiml, st.grouped_icons));
                // a picture made for the size before a Ctrl+wheel step does not fit the new image list
                let mut bm: windows_sys::Win32::Graphics::Gdi::BITMAP = std::mem::zeroed();
                windows_sys::Win32::Graphics::Gdi::GetObjectW(bmp as _, size_of::<windows_sys::Win32::Graphics::Gdi::BITMAP>() as i32, &mut bm as *mut _ as _);
                if era == GEN.load(std::sync::atomic::Ordering::Relaxed) && bm.bmWidth == thumb() {
                    // the grouped icon view has its own taller image list, which leaves room above the picture for the heading
                    let idx = if grouped {
                        let gb = sh::pad_group(bmp as _);
                        let i = if gb.is_null() { -1 } else { ImageList_Add(ghiml as _, gb as _, ptr::null_mut()) };
                        if !gb.is_null() { windows_sys::Win32::Graphics::Gdi::DeleteObject(gb as _); }
                        i
                    } else {
                        ImageList_Add(himl as _, bmp as _, ptr::null_mut())
                    };
                    let ok = idx >= 0 && ST.with_borrow_mut(|st| st.rows.get_mut(row).map(|r| r.thumb = idx).is_some());
                    if ok { put(list, LVM_REDRAWITEMS, row, row as isize); }
                }
                windows_sys::Win32::Graphics::Gdi::DeleteObject(bmp as _);
                0
            }
            WM_DESTHUMB => {
                let res = *Box::from_raw(wp as *mut desk_thumbs::ThumbResult);
                let list = ST.with_borrow(|st| st.list);
                desk_thumbs::on_result(list, res);
                0
            }
            WM_GO => {
                let (edit, list) = ST.with_borrow(|st| (st.edit, st.list));
                if wp == 13 {
                    let mut buf = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
                    let n = GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32) as usize;
                    let text = String::from_utf16_lossy(&buf[..n]);
                    let text = text.trim().trim_matches('"');
                    let query = if ui::asking() { Some(text.trim_start_matches('?')) } else { text.strip_prefix('?') };
                    if let Some(q) = query {
                        if !q.trim().is_empty() { search(h, q.trim()); SetFocus(list); return 0; } // keep the query in the bar
                    } else if is_this_pc_address(text) || text.eq_ignore_ascii_case(pc_label()) {
                        load(h, THIS_PC.into());
                    } else {
                        open_path(h, PathBuf::from(text));
                    }
                }
                SetWindowTextW(edit, w(&address_text(&cur_dir())).as_ptr()); // also undoes a bad path / Esc
                SetFocus(list);
                0
            }
            WM_CONTEXTMENU if desk() => {
                desk::context_menu(h, ST.with_borrow(|st| st.list), lp);
                0
            }
            winrust_common::touch::WM_GESTURENOTIFY if !desk() => {
                winrust_common::touch::allow_vertical_pan(h);
                DefWindowProcW(h, m, wp, lp)
            }
            winrust_common::touch::WM_GESTURE if !desk() => {
                if let Some(steps) = winrust_common::touch::vertical_pan_steps(h, lp, 24) {
                    if steps != 0 {
                        let list = ST.with_borrow(|st| st.list);
                        if !list.is_null() {
                            let delta = (-steps).saturating_mul(40).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                            SendMessageW(list, WM_MOUSEWHEEL, (delta as u16 as usize) << 16, 0);
                        }
                    }
                    0
                } else {
                    DefWindowProcW(h, m, wp, lp)
                }
            }
            // a left press in the list margins starts the drag in the list, like a drag inside the list
            WM_LBUTTONDOWN if !desk() => {
                if ui::forward_margin_press(h, wp, lp) { 0 } else { DefWindowProcW(h, m, wp, lp) }
            }
            // the list margins belong to the window, not the list: right-clicking them opens the folder's own menu
            WM_RBUTTONUP if !desk() => {
                let mut at = POINT { x: lp as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
                ClientToScreen(h, &mut at);
                bg_menu(h, Some(at));
                0
            }
            WM_TIMER if !desk() && wp == 9 => {
                KillTimer(h, 9);
                jobs::clear_seek_cache();
                ui::nav_refresh();
                if showing_drives() { reload(h); }
                0
            }
            WM_DESKCHANGED => { SetTimer(h, 8, 300, None); 0 } // debounce
            WM_CLIPBOARDUPDATE => { PostMessageW(h, clipcue::WM_CLIPCUE, 0, 0); 0 }
            clipcue::WM_CLIPCUE => { clipcue::refresh(); 0 }
            WM_TIMER if wp == MOVE_TIMER => { finish_move(h); 0 }
            WM_TIMER if !desk() && wp == 11 => { refresh_if_changed(h); 0 }
            WM_TIMER if !desk() && wp == 12 => {
                KillTimer(h, 12);
                // a name box was open: try again shortly
                if SORT_COL.load(Relaxed) == 3 && !resort_by_size(ST.with_borrow(|st| st.list)) { SetTimer(h, 12, 300, None); }
                0
            }
            // waits out a drag or an open name box
            WM_TIMER if desk() && wp == 8 => {
                if !desk::dragging() && put(ST.with_borrow(|st| st.list), LVM_GETEDITCONTROL, 0, 0) == 0 {
                    KillTimer(h, 8);
                    if listing::desk_rows_changed() { reload(h); }
                }
                0
            }
            desk::SPAWN_WORKERW if desk() => { desk::spawn_workerw(h); 0 }
            WM_TIMER if desk() && wp == 9 => { KillTimer(h, 9); desk::check_live(h, ST.with_borrow(|st| st.list)); 0 }
            WM_TIMER if desk() && wp == classic::TIMER => {
                if !classic::tick() {
                    KillTimer(h, classic::TIMER);
                }
                0
            }
            WM_TIMER if desk() && wp == 7 => {
                follow_wallpaper(h);
                let list = ST.with_borrow(|st| st.list);
                if set_desktop_spacing(list) { reload(h); }
                desk::check_live(h, list);
                follow_bin(list);
                0
            }
            // Alt+F4 on the desktop or its icon list (Windows passes it up to us) ends up here. Like Explorer's desktop it
            // offers to shut down; DefWindowProcW would destroy the desktop, wallpaper and icons included (#189)
            WM_CLOSE if desk() => { power::ask(); 0 }
            WM_CLOSE if defer_move_close() => 0,
            WM_DESTROY => { GEN.fetch_add(1, Relaxed); cancel_dir_sizes(); if !desk() && GetWindowLongW(h, GWL_STYLE) as u32 & WS_OVERLAPPEDWINDOW != 0 { save_place(h); } clipcue::leave(h); shellwin::revoke(); PostQuitMessage(0); 0 }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

/// Named shell locations arrive as `::{GUID}` or `shell:...`, not file-system paths.
fn namespace_target() -> Option<String> {
    env::args().skip(1).find_map(|a| {
        let t = a.trim_matches('"').rsplit(',').next().unwrap_or("").to_string(); // `/e,::{...}`
        let l = t.to_lowercase();
        (l.starts_with("::{") || l.starts_with("shell:")).then_some(t)
    })
}

/// `--bin`, or the Recycle Bin's own address (`::{645FF040-...}`, `shell:RecycleBinFolder`) from Start, search or a shortcut.
fn bin_wanted() -> bool {
    env::args().any(|a| a == "--bin") || namespace_target().is_some_and(|t| { let l = t.to_lowercase(); l.contains("645ff040-5081-101b-9f08-00aa002f954e") || l.ends_with("recyclebinfolder") })
}

fn focus_is_text_input(root: HWND) -> bool {
    unsafe {
        let focus = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus();
        if focus.is_null() || (focus != root && IsChild(root, focus) == 0) { return false; }
        let mut class = [0u16; 64];
        let n = GetClassNameW(focus, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        let cls = String::from_utf16_lossy(&class[..n.min(class.len())]).to_ascii_lowercase();
        cls == "edit" || cls.starts_with("richedit") || cls == "scintilla"
    }
}

/// The window over its whole monitor without caption and border; again = back where it was.
unsafe fn toggle_fullscreen(h: HWND) { unsafe {
    thread_local! { static WAS: std::cell::Cell<Option<WINDOWPLACEMENT>> = const { std::cell::Cell::new(None) }; }
    let style = GetWindowLongW(h, GWL_STYLE) as u32;
    if style & WS_OVERLAPPEDWINDOW != 0 {
        let mut place: WINDOWPLACEMENT = std::mem::zeroed();
        place.length = size_of::<WINDOWPLACEMENT>() as u32;
        let mut mi: windows_sys::Win32::Graphics::Gdi::MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of_val(&mi) as u32;
        use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
        if GetWindowPlacement(h, &mut place) == 0 || GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 {
            return;
        }
        WAS.set(Some(place));
        SetWindowLongW(h, GWL_STYLE, (style & !WS_OVERLAPPEDWINDOW) as i32);
        let r = mi.rcMonitor;
        SetWindowPos(h, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
    } else if let Some(place) = WAS.take() {
        SetWindowLongW(h, GWL_STYLE, (style | WS_OVERLAPPEDWINDOW) as i32);
        SetWindowPlacement(h, &place);
        SetWindowPos(h, ptr::null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
    }
}}

fn main() {
    if env::args().nth(1).as_deref() == Some("--settings") {
        return winrust_common::settings::open_and_wait(&env::args().nth(2).unwrap_or_default());
    }
    let bin = bin_wanted();
    if let Some(t) = namespace_target().filter(|t| !bin && !is_this_pc_address(t)) {
        // control.exe opens its own window; explorer.exe given a namespace address opens it directly (no folder verb involved)
        // Only the "open" verb of folders is ours: control.exe and explorer.exe <address> both come back here through it
        // (an endless control.exe <-> rust-explorer loop, flickering cursor). The "explore" verb still has Explorer's own
        // handler, so it shows the panel / Recycle Bin in a real Explorer window. The hop mark stops any loop that remains.
        if env::var_os("RX_NS_HOP").is_none() {
            let addr = if t.starts_with("::") { format!("shell:{t}") } else { t };
            unsafe { env::set_var("RX_NS_HOP", "1") }; // inherited by whatever the shell starts from here
            let (f, v) = (w(&addr), w("explore"));
            let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
            sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
            sei.fMask = 0x0000_0100 | 0x0000_0400; // SEE_MASK_NOASYNC (we exit right after) | SEE_MASK_FLAG_NO_UI
            sei.lpVerb = v.as_ptr();
            sei.lpFile = f.as_ptr();
            sei.nShow = SW_SHOWNORMAL;
            unsafe { ShellExecuteExW(&mut sei) };
        }
        return;
    }
    let desktop = env::args().nth(1).as_deref() == Some("--desktop");
    let _desktop_guard = if desktop {
        match claim_desktop_instance() {
            Some(g) => Some(g),
            None => return,
        }
    } else {
        None
    };
    let new_window = env::args().skip(1).any(|arg| arg == "--new-window");
    if !bin && !new_window && !desktop && single_marker().exists() && give_to_open_window() { return; }
    sh::init();
    if !bin { pins::import_explorer_once(&pins::known_folders()); }
    unsafe {
        // DPI awareness is declared in the manifest. The screen DPI is just the startup default.
        ui::init_scale();
        ui::gdiplus_start();
        ui::dark_mode();
        InitCommonControlsEx(&INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES });
        if bin { sh::init(); return recycle::run(); } // OLE: for dragging out
        let inst = GetModuleHandleW(ptr::null());
        let cls = w("RustExplorer");
        if desktop {
            // a Progman window of ours up before Explorer's kept a sign-in Explorer from becoming the shell (no Settings, no Win+I)
            winrust_common::settings::wait_for_explorer(std::time::Duration::from_secs(45));
        }
        // desktop without a wallpaper file shows black, not window white
        // desktop: COLOR_BACKGROUND, the user's solid colour when there is no picture, never black (#108, #111)
        let bg = if desktop { windows_sys::Win32::Graphics::Gdi::GetSysColorBrush(1) as _ } else { windows_sys::Win32::Graphics::Gdi::CreateSolidBrush(ui::pal().bg) };
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(ui::proc), hInstance: inst, lpszClassName: w("RxChrome").as_ptr(), hCursor: LoadCursorW(0 as _, IDC_ARROW), ..std::mem::zeroed() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(ui::nav_proc), hInstance: inst, lpszClassName: w("RxNav").as_ptr(), hCursor: LoadCursorW(0 as _, IDC_ARROW), ..std::mem::zeroed() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(details::proc), hInstance: inst, lpszClassName: w("RxDetails").as_ptr(), hCursor: LoadCursorW(0 as _, IDC_ARROW), ..std::mem::zeroed() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: cls.as_ptr(), hCursor: LoadCursorW(0 as _, IDC_ARROW), hIcon: LoadIconW(inst, 1 as _), hbrBackground: bg, ..std::mem::zeroed() });
        let browser = if desktop {
            DESKTOP.store(true, Relaxed);
            // the whole screen: it paints the wallpaper too; the icon list sits above the bar (desk_top / desk_bottom)
            // class "Progman" like explorer's desktop, so Wallpaper Engine & co. find it; title "rs-desktop" tells it apart
            // from explorer's ("Program Manager") for rs-shell
            let pm = w("Progman");
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: pm.as_ptr(), hCursor: LoadCursorW(0 as _, IDC_ARROW), hIcon: LoadIconW(inst, 1 as _), hbrBackground: bg, ..std::mem::zeroed() });
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(desk::workerw_proc), hInstance: inst, lpszClassName: w("WorkerW").as_ptr(), ..std::mem::zeroed() });
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: inst, lpszClassName: w("SHELLDLL_DefView").as_ptr(), ..std::mem::zeroed() });
            let (vx, vy, vw, vh) = virt(); // every monitor: the wallpaper reaches the secondary ones too (#67)
            let d = CreateWindowExW(WS_EX_TOOLWINDOW, pm.as_ptr(), w("rs-desktop").as_ptr(), WS_POPUP, vx, vy, vw, vh, 0 as _, 0 as _, inst, ptr::null());
            SetWindowPos(d, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            ptr::null_mut()
        } else {
            if let Some((c, a)) = fs::read_to_string(sort_file()).ok().as_deref().and_then(parse_sort) {
                SORT_COL.store(c, Relaxed); // the order the last window had (#218)
                SORT_ASC.store(a, Relaxed);
            }
            // where it was last closed, maximized again if it was (#71); a first start gets the default size
            let p = winrust_common::place::centered(ui::sc(1000), ui::sc(660));
            let win = CreateWindowExW(0, cls.as_ptr(), ptr::null(), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, p.x, p.y, p.w, p.h, 0 as _, 0 as _, inst, ptr::null());
            winrust_common::icons::apply(win, 1);
            match saved_place() {
                // the same API that saved it: rcNormalPosition is in work-area coordinates, which CreateWindow does not use
                Some((max, r)) => {
                    let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
                    wp.length = size_of::<WINDOWPLACEMENT>() as u32;
                    wp.showCmd = if max { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL } as u32;
                    wp.rcNormalPosition = r;
                    SetWindowPlacement(win, &wp);
                }
                None => { ShowWindow(win, SW_SHOWNORMAL); }
            }
            // a folder opened from another app came up behind the window in front: Windows refused it the foreground (#272)
            if IsIconic(win) == 0 && GetForegroundWindow() != win { winrust_common::fg::force(win); }
            win
        };
        let mut msg = std::mem::zeroed();
        while GetMessageW(&mut msg, 0 as _, 0, 0) > 0 {
            let list = ST.with_borrow(|st| st.list);
            // F6 cycles the keyboard focus between the navigation pane, the file list and the toolbar (as in Explorer)
            if (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN) && msg.wParam == 0x75 /* VK_F6 */
                && !browser.is_null() && GetAncestor(msg.hwnd, GA_ROOT) == browser && IsWindowEnabled(browser) != 0
            {
                if msg.lParam & (1 << 30) == 0 { ui::cycle_focus(browser); }
                continue;
            }
            // Before translating or dispatching to the focused child: the list, address/search
            // edit and navigation all share the close-tab shortcut, but owned dialogs have their own root
            // and bare/Shift-only bindings must not steal typing in text boxes.
            if (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN)
                && !browser.is_null() && GetAncestor(msg.hwnd, GA_ROOT) == browser && IsWindowEnabled(browser) != 0
            {
                let mods = winrust_common::shortcuts::current_mods();
                if handlers::allow_close_tab_globally(msg.hwnd == list, mods)
                    && winrust_common::shortcuts::get(winrust_common::shortcuts::Action::ExplorerCloseTab).matches(mods, msg.wParam as u32)
                {
                    if msg.lParam & (1 << 30) == 0 { tab_close(browser); }
                    continue;
                }
            }
            // F11 (configurable): the whole screen and back, as in Explorer (#779)
            if (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN)
                && !browser.is_null() && GetAncestor(msg.hwnd, GA_ROOT) == browser
            {
                let mods = winrust_common::shortcuts::current_mods();
                let vk = msg.wParam as u32;
                if winrust_common::shortcuts::get(winrust_common::shortcuts::Action::ExplorerFullscreen).matches(mods, vk)
                    && handlers::allow_fullscreen_key(focus_is_text_input(browser), mods, vk)
                {
                    if msg.lParam & (1 << 30) == 0 {
                        toggle_fullscreen(browser);
                    }
                    continue;
                }
            }
            // ` opens Terminal in the folder shown; WM_CHAR already accounts for Shift and the layout, edit boxes are left alone
            if msg.message == WM_CHAR && msg.wParam == b'`' as usize && !msg.hwnd.is_null() {
                let list = ST.with_borrow(|st| st.list);
                let root = GetAncestor(list, GA_ROOT);
                let dir = cur_dir();
                if (msg.hwnd == list || desk() && msg.hwnd == root) && dir.is_absolute() && !this_pc(&dir) && !sh::is_portable(&dir) {
                    if msg.lParam & (1 << 30) == 0 { open_term(root, &dir); } // once per press
                    continue;
                }
            }
            // Ctrl+wheel over the folder area (items, empty space and margins): bigger or smaller, as in Explorer
            if msg.message == WM_MOUSEWHEEL && msg.wParam & 0x0008 != 0 { // 8 = MK_CONTROL
                let list = ST.with_borrow(|st| st.list);
                if msg.hwnd == list || ui::over_list_area(list, msg.lParam) {
                    zoom(GetAncestor(msg.hwnd, GA_ROOT), (msg.wParam >> 16) as u16 as i16 as i32);
                    continue;
                }
            }
            if msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN {
                let mods = winrust_common::shortcuts::current_mods();
                let is_undo = winrust_common::shortcuts::get(winrust_common::shortcuts::Action::ExplorerUndo).matches(mods, msg.wParam as u32);
                let is_redo = winrust_common::shortcuts::get(winrust_common::shortcuts::Action::ExplorerRedo).matches(mods, msg.wParam as u32);
                if is_undo || is_redo {
                    let root = GetAncestor(msg.hwnd, GA_ROOT);
                    let target = if !browser.is_null() { browser } else if desk() { FindWindowW(w("Progman").as_ptr(), w("rs-desktop").as_ptr()) } else { ptr::null_mut() };
                    if !target.is_null() && root == target && IsWindowEnabled(target) != 0 && !focus_is_text_input(target) {
                        if msg.lParam & (1 << 30) == 0 {
                            if is_undo { undo_last(target); } else { redo_last(target); }
                        } // first key-down only; edit boxes keep native text undo/redo
                        continue;
                    }
                }
            }
            if desk() && desk::context_key(&msg) { continue; }
            // Shift+F10 arrives as WM_SYSKEYDOWN, which the list never reports as LVN_KEYDOWN: open the same menu as VK_APPS.
            // Only the list or the window itself: while an edit has focus its own menu must stay untouched (#670).
            if !desk() && (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN) && msg.wParam == 0x79 /* VK_F10 */
                && msg.lParam & (1 << 30) == 0
            {
                let mods = winrust_common::shortcuts::current_mods();
                let shift_f10_free = !winrust_common::shortcuts::ALL.iter().any(|&a| {
                    a.tool() == winrust_common::shortcuts::Tool::Explorer
                        && winrust_common::shortcuts::get(a).matches(winrust_common::shortcuts::MOD_SHIFT, 0x79)
                });
                let root = GetAncestor(msg.hwnd, GA_ROOT);
                if mods == winrust_common::shortcuts::MOD_SHIFT && shift_f10_free && (msg.hwnd == list || msg.hwnd == root) {
                    keyboard_menu(root, list);
                    continue;
                }
            }
            if (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN) && msg.hwnd == list {
                let mods = winrust_common::shortcuts::current_mods();
                if handlers::handle_list_key(GetAncestor(msg.hwnd, GA_ROOT), msg.wParam as u32, mods) {
                    continue;
                }
                if msg.message == WM_SYSKEYDOWN && !desk() && msg.wParam == 0x26 {
                    use winrust_common::shortcuts::{ALL, get, Action, Tool, MOD_ALT};
                    let alt_up_free = !ALL.iter().any(|&a| a.tool() == Tool::Explorer && get(a).matches(MOD_ALT, 0x26));
                    if !get(Action::ExplorerParent).is_none() && mods == MOD_ALT && alt_up_free {
                        PostMessageW(GetAncestor(msg.hwnd, GA_ROOT), WM_NAV, 4, 0);
                        continue;
                    }
                }
            } else if msg.message == WM_SYSKEYDOWN && !desk() {
                // Alt+Left / Right / Up / Enter / D arrive as WM_SYSKEYDOWN at the list, which never reports them: handle them here
                use winrust_common::shortcuts::{ALL, current_mods, get, Action, Tool, MOD_ALT};
                let (vk, mods) = (msg.wParam as u32, current_mods());
                let alt_d_free = !ALL.iter().any(|&a| a.tool() == Tool::Explorer && get(a).matches(MOD_ALT, 0x44));
                let alt_up_free = !ALL.iter().any(|&a| a.tool() == Tool::Explorer && get(a).matches(MOD_ALT, 0x26));
                let act = if get(Action::ExplorerBack).matches(mods, vk) {
                    1
                } else if get(Action::ExplorerForward).matches(mods, vk) {
                    2
                } else if get(Action::ExplorerProperties).matches(mods, vk) {
                    3
                } else if vk == 0x26 && mods == MOD_ALT && !get(Action::ExplorerParent).is_none() && alt_up_free {
                    4
                } else if vk == 0x44 && mods == MOD_ALT && alt_d_free {
                    5
                } else {
                    0
                };
                if act != 0 { PostMessageW(GetAncestor(msg.hwnd, GA_ROOT), WM_NAV, act, 0); continue; }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    undo::wait_for_deletes();
}
#[cfg(test)]
mod tests {
    #[test]
    fn copy_as_path_quotes_each_on_its_own_line() {
        assert_eq!(super::path_text(&[r"C:\a b\x.txt".into(), r"C:\y".into()]), "\"C:\\a b\\x.txt\"\r\n\"C:\\y\"");
    }

    #[test]
    fn start_args_selects_files_and_folders_from_any_explorer_syntax() {
        let parse = |items: &[&str]| super::parse_start_target(items.iter().map(|s| s.to_string()));
        assert_eq!(
            parse(&["/select,C:\\Users\\Alice\\file.txt"]),
            (PathBuf::from("C:\\Users\\Alice"), Some("file.txt".into()))
        );
        assert_eq!(
            parse(&["/select", "C:\\Users\\Alice\\My Folder"]),
            (PathBuf::from("C:\\Users\\Alice"), Some("My Folder".into()))
        );
        assert_eq!(
            parse(&["/n", "/select,\"D:\\Media\\clip.mp4\""]),
            (PathBuf::from("D:\\Media"), Some("clip.mp4".into()))
        );
        assert_eq!(
            parse(&["/e,/select,D:\\Projects\\WinRust\\"]),
            (PathBuf::from("D:\\Projects"), Some("WinRust".into()))
        );
        assert_eq!(
            parse(&["--select=C:\\Program", "Files\\App\\app.exe"]),
            (PathBuf::from("C:\\Program Files\\App"), Some("app.exe".into()))
        );
        assert_eq!(parse(&["D:\\Folder\\"]), (PathBuf::from("D:\\Folder"), None));
        assert_eq!(parse(&["C:\\"]), (PathBuf::from("C:\\"), None));
    }

    #[test]
    fn new_window_keeps_the_default_folder_and_file_selection() {
        use std::path::PathBuf;
        let parse = |args: &[&str]| super::parse_start_target(args.iter().map(|a| (*a).to_string()));
        assert_eq!(parse(&["--new-window"]), (PathBuf::from(THIS_PC), None));
        assert_eq!(parse(&[r"D:\my folder", "--new-window"]), (PathBuf::from(r"D:\my folder"), None));
        assert_eq!(parse(&["--select", "Cargo.toml", "--new-window"]),
            (PathBuf::new(), Some("Cargo.toml".into())));
    }
    #[test]
    fn a_tab_request_names_the_folder_and_the_file() {
        assert_eq!(super::parse_tab("C:\\a\0b.txt"), Some(("C:\\a".into(), Some("b.txt".into()))));
        assert_eq!(super::parse_tab("C:\\a\0"), Some(("C:\\a".into(), None)));
        assert_eq!(super::parse_tab("\0b"), None);
        assert_eq!(super::parse_tab("junk"), None);
    }

    #[test]
    fn desktop_grid_reaches_the_bottom_row() {
        let cy = super::desktop_row_spacing(1038, 82);
        assert_eq!(cy, 79);
        assert_eq!(1038 / cy, 13);
        assert_eq!(super::desktop_row_spacing(120, 96), 96); // do not squeeze short views excessively
    }

    #[test]
    fn ctrl_wheel_steps_through_the_desktop_sizes() {
        use super::desktop_size_step as step;
        assert_eq!(step(100, true), 125);
        assert_eq!(step(125, true), 125); // stays at the ends
        assert_eq!(step(85, false), 75);
        assert_eq!(step(75, false), 75);
        assert_eq!(step(42, true), 125); // an unknown size counts as 100
    }

    #[test]
    fn a_wheel_step_needs_a_whole_notch() {
        use super::wheel_steps as steps;
        assert_eq!(steps(0, 120), (1, 0));
        assert_eq!(steps(0, -240), (-2, 0));
        assert_eq!(steps(0, 40), (0, 40)); // touchpad: a third of a notch
        assert_eq!(steps(80, 40), (1, 0));
        assert_eq!(steps(80, -40), (0, -40)); // the other way starts again
    }

    #[test]
    fn desktop_icons_render_in_a_custom_size_list() {
        unsafe {
            let _ = super::InitCommonControlsEx(&super::INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<super::INITCOMMONCONTROLSEX>() as u32,
                dwICC: super::ICC_LISTVIEW_CLASSES,
            });
            let list = super::ImageList_Create(27, 27, super::ILC_COLOR32 | super::ILC_MASK, 1, 1);
            assert_ne!(list, 0);
            super::DESK_IL.set(list as isize);
            let index = super::desktop_icon(0);
            assert!(index >= 0);
            let icon = super::ImageList_GetIcon(list, index, super::ILD_NORMAL);
            assert!(!icon.is_null());
            super::DestroyIcon(icon);
            super::ImageList_Destroy(list);
            super::DESK_IL.set(0);
        }
    }

    #[test]
    fn desktop_follows_the_bars_current_edge() {
        use winrust_common::style::{Side, Style};
        let top = super::RECT { left: 0, top: 0, right: 1920, bottom: 34 };
        let bottom = super::RECT { left: 0, top: 1046, right: 1920, bottom: 1080 };
        assert_eq!(super::bar_strips(Side::Top, Style::Normal, false, top, 1080), (34, 0));
        assert_eq!(super::bar_strips(Side::Bottom, Style::Normal, false, bottom, 1080), (0, 34));
        assert_eq!(super::bar_strips(Side::Bottom, Style::Tiling, false, top, 1080), (34, 0));
        assert_eq!(super::bar_strips(Side::Top, Style::Normal, true, top, 1080), (0, 0));
    }

    #[test]
    fn typing_a_name_finds_the_row_not_the_first_one() {
        let rows = [None, Some("Apps"), Some("Documentos"), Some("docs.txt"), None, Some("Música"), Some("zip")];
        let at = |i: usize| rows[i].map(str::to_string);
        let find = |start, typed| super::find_row(rows.len(), start, typed, at);
        assert_eq!(find(0, "z"), Some(6)); // used to land on row 0
        assert_eq!(find(0, "DOC"), Some(2)); // case is ignored
        assert_eq!(find(3, "doc"), Some(3)); // the search starts at the given row ...
        assert_eq!(find(4, "doc"), Some(2)); // ... and wraps round to the top
        assert_eq!(find(0, "mú"), Some(5)); // accents are plain characters
        assert_eq!(find(0, "x"), None); // no match: the selection stays
        assert_eq!(find(0, ""), None);
        assert_eq!(find(99, "a"), Some(1)); // a stale start row is clamped
        assert_eq!(super::find_row(0, 0, "a", |_| None), None);
    }

    #[test]
    fn window_place_parses_and_rejects_junk() {
        let (max, r) = super::parse_place("max 10 20 1010 680").unwrap();
        assert!(max);
        assert_eq!((r.left, r.top, r.right, r.bottom), (10, 20, 1010, 680));
        assert!(!super::parse_place("normal -1900 5 -900 700").unwrap().0); // a monitor left of the primary
        assert!(super::parse_place("max 0 0 50 50").is_none()); // collapsed
        assert!(super::parse_place("max 0 0 800").is_none());
        assert!(super::parse_place("big 0 0 800 600").is_none());
        assert!(super::parse_place("").is_none());
        assert_eq!(super::parse_sort("1 0\n"), Some((1, false)));
        assert_eq!(super::parse_sort("3 1"), Some((3, true)));
        assert!(super::parse_sort("9 1").is_none() && super::parse_sort("").is_none());
    }

    #[test]
    fn a_zip_opens_like_a_folder_and_gives_real_files() {
        let d = std::env::temp_dir().join(format!("rx-zipview-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("f.txt"), "hello").unwrap();
        let z = d.join("a.zip");
        let mut w = zipx::Writer::new(fs::File::create(&z).unwrap());
        w.add_prepared(zipx::prepare("inner/f.txt".into(), &d.join("f.txt")).unwrap()).unwrap();
        w.add_prepared(zipx::prepare("top.txt".into(), &d.join("f.txt")).unwrap()).unwrap();
        w.finish().unwrap();
        let names = |dir: &PathBuf| rows_of(dir).unwrap().into_iter().map(|r| format!("{}{}", r.name, if r.dir { "/" } else { "" })).collect::<Vec<_>>();
        assert_eq!(names(&z), ["inner/", "top.txt"]); // folders first
        assert_eq!(names(&z.join("inner")), ["f.txt"]);
        assert!(rows_of(&d.join("nothing.zip")).is_none());
        let paths = [z.join("inner").join("f.txt"), z.join("top.txt")];
        let real = real_paths(&paths).unwrap();
        assert!(real.iter().all(|p| p.is_file() && fs::read_to_string(p).unwrap() == "hello"), "{real:?}");
        assert_eq!(real_paths(&[d.join("f.txt")]).unwrap(), [d.join("f.txt")], "ordinary files stay as they are");
        assert!(zip_names(&[z.join("top.txt"), d.join("f.txt")]).is_none(), "mixed selections are not archive selections");
        let _ = fs::remove_dir_all(&d);
        let _ = fs::remove_dir_all(real[0].parent().unwrap());
    }

    /// By hand (needs the real shell): `cargo test -p rust-explorer system_zip -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn system_zip_is_not_in_the_menu() {
        sh::init();
        let f = std::env::temp_dir().join("rx-menu-dump.txt");
        std::fs::write(&f, "x").unwrap();
        let menu = sh::menu_dump(std::slice::from_ref(&f));
        let _ = std::fs::remove_file(f);
        println!("{}", menu.join("
"));
        assert!(menu.iter().any(|l| l.contains("Se&nd to") || l.contains("Send to") || l.contains("&Delete") || l.contains("Delete")), "the menu is there");
        if let Some(n) = sh::system_zip_name() { assert!(!menu.iter().any(|l| l.trim().starts_with(&n)), "{n} should be gone"); }
    }

    use super::*;

    fn r(name: &str, dir: bool, size: u64, time: u64) -> Row { Row { name: name.into(), dir, size, time, icon: -1, thumb: -2 , hdr: false, grp: -1 } }
    fn names(v: &[Row]) -> Vec<&str> { v.iter().map(|r| r.name.as_str()).collect() }

    /// A folder name full of what cmd and PowerShell treat as code: both consoles must land in it and run nothing else.
    #[test]
    fn admin_consoles_take_any_folder_name_literally() {
        use std::os::windows::process::CommandExt;
        assert_eq!(ps_cd("a’b'c"), "Set-Location -LiteralPath 'a’’b''c'"); // the console output below is ASCII only
        // the long form: CI's temp folder is a short name (RUNNER~1), which PowerShell prints expanded
        let tmp = fs::canonicalize(env::temp_dir()).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string();
        let d = PathBuf::from(tmp).join(format!("rx {} a&b'c;d%PATH%e (f)^g!h$i`j", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let sys = PathBuf::from(env::var_os("SystemRoot").unwrap()).join("System32");
        let ds = d.to_string_lossy().into_owned();
        let out = std::process::Command::new(sys.join("cmd.exe")).creation_flags(0x0800_0000).raw_arg(format!("{} && cd", cmd_args(&ds))).stdin(std::process::Stdio::null()).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).lines().find(|l| !l.trim().is_empty()).map(str::trim), Some(ds.as_str()));
        let out = std::process::Command::new(sys.join(r"WindowsPowerShell\v1.0\powershell.exe")).creation_flags(0x0800_0000)
            .raw_arg(format!("-NoProfile -Command \"{}; (Get-Location).Path\"", ps_cd(&ds)))
            .stdin(std::process::Stdio::null()).output().unwrap();
        let _ = fs::remove_dir(&d);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), ds);
        assert!(!console_dir(Path::new(r"Portable devices\Phone")) && !console_dir(&d.join(super::BIN)));
    }

    #[test]
    fn copy_as_path_quotes_every_selection_and_joins_with_crlf() {
        assert_eq!(path_text(&[]), "");
        assert_eq!(path_text(&[PathBuf::from(r"C:\Users\me\note.txt")]), r#""C:\Users\me\note.txt""#);
        assert_eq!(
            path_text(&[
                PathBuf::from(r"C:\Program Files\WinRust\topbar.exe"),
                PathBuf::from(r"D:\日本語\doc 1.pdf"),
            ]),
            "\"C:\\Program Files\\WinRust\\topbar.exe\"\r\n\"D:\\日本語\\doc 1.pdf\"",
        );
    }

    #[test]
    fn rows_hide_shortcut_extensions_everywhere_and_desktop_trims_paths() {
        assert_eq!(shown_name(r"C:\Users\Public\Desktop\Steam.lnk", true), "Steam");
        assert_eq!(shown_name("Notes.txt", true), "Notes.txt");
        assert_eq!(shown_name(super::BIN, true), "Корзина");
        assert_eq!(shown_name(r"C:\x\Game.URL", true), "Game");
        assert_eq!(shown_name("Steam.lnk", false), "Steam");
        assert_eq!(shown_name("Game.URL", false), "Game");
        assert_eq!(shown_name("Legacy.pif", false), "Legacy");
        assert_eq!(shown_name("Notes.txt", false), "Notes.txt");
        assert_eq!(shown_name(r"C:\x\Steam.lnk", false), r"C:\x\Steam");
        assert_eq!(shown_name(".lnk", false), ".lnk");
        assert_eq!(shown_name(r"C:\x\.lnk", false), r"C:\x\.lnk");
        assert_eq!(shown_name("日本語.lnk", false), "日本語");
        assert_eq!(shown_name("日本語", false), "日本語");
    }

    #[test]
    fn folders_first_then_by_the_chosen_column() {
        let mut v = vec![r("b.txt", false, 5, 1), r("A", true, 0, 2), r("a.txt", false, 9, 3)];
        sort_rows(&mut v, 0, true, false);
        assert_eq!(names(&v), ["A", "a.txt", "b.txt"]);
        sort_rows(&mut v, 3, false, false); // biggest first, the folder still on top
        assert_eq!(names(&v), ["A", "a.txt", "b.txt"]);
        sort_rows(&mut v, 1, true, false); // oldest first
        assert_eq!(names(&v), ["A", "b.txt", "a.txt"]);
    }

    #[test]
    fn search_hit_paths_sort_by_file_name() {
        let mut v = vec![r("C:\\z\\b.txt", false, 1, 1), r("D:\\a\\a.txt", false, 1, 1)];
        sort_rows(&mut v, 0, true, false);
        assert_eq!(names(&v), ["D:\\a\\a.txt", "C:\\z\\b.txt"]);
    }

    #[test]
    fn numbers_in_names_sort_by_value_like_explorer() {
        let mut v: Vec<Row> = ["10", "2", "1", "100", "11", "01", "1-10", "1-2", "a10", "a2", "a1", "b", "A", "img10", "img2", "file 10", "file 2", "x.txt", "x (1).txt"].iter().map(|n| r(n, false, 0, 0)).collect();
        sort_rows(&mut v, 0, true, false);
        assert_eq!(names(&v), ["01", "1", "1-2", "1-10", "2", "10", "11", "100", "A", "a1", "a2", "a10", "b", "file 2", "file 10", "img2", "img10", "x (1).txt", "x.txt"]);
        sort_rows(&mut v, 0, false, false); // newest first: the same order reversed
        assert_eq!(names(&v), ["x.txt", "x (1).txt", "img10", "img2", "file 10", "file 2", "b", "a10", "a2", "a1", "A", "100", "11", "10", "2", "1-10", "1-2", "1", "01"]);
    }

    /// `StrCmpLogicalW` answers in a circle for these ("11" < "²" < "9" < "11"): the order depended on where the rows started, or the sort panicked.
    #[test]
    fn names_with_superscript_digits_have_one_order() {
        let all: Vec<String> = (0..40).flat_map(|i| [format!("{i}.txt"), format!("{i} m².txt"), format!("²{i}.txt"), format!("{i}²{}.txt", 40 - i)]).collect();
        let sorted = |by: usize| {
            let mut v: Vec<Row> = (0..all.len()).map(|i| r(&all[(i * by + by) % all.len()], false, 0, 0)).collect();
            sort_rows(&mut v, 0, true, false);
            v.into_iter().map(|r| r.name).collect::<Vec<_>>()
        };
        let one = sorted(1);
        assert_eq!(one.len(), 160);
        for by in [3, 7, 11, 13, 17, 19, 23, 159] { assert_eq!(sorted(by), one); } // none shares a factor with 160: every name once
        let mut v: Vec<Row> = ["zoo", "\u{e9}t\u{e9} 10", "eta", "\u{e9}t\u{e9} 2", ""].iter().map(|n| r(n, false, 0, 0)).collect();
        sort_rows(&mut v, 0, true, false);
        assert_eq!(names(&v), ["", "eta", "\u{e9}t\u{e9} 2", "\u{e9}t\u{e9} 10", "zoo"]);
        let (a, b) = ("a".repeat(5000) + "2", "a".repeat(5000) + "10"); // longer than the first buffer
        assert!(name_key(&a) < name_key(&b) && !name_key(&a).is_empty());
    }

    #[test]
    fn date_groups_follow_the_calendar() {
        // a Wednesday: the week starts on Monday the 14th, the month on the 1st, last month on the 1st before it, the year on Jan 1st
        let c = BucketCtx { today: 1000, off: 0, week_start: 998, last_week_start: 991, month_start: 990, prev_month_start: 965, year_start: 900 };
        assert_eq!([1001, 1000, 999, 998, 995, 997, 991, 990, 989, 965, 964, 900, 899].map(|d| bucket_of_day(d, &c)), [0, 0, 1, 2, 3, 3, 3, 4, 5, 5, 6, 6, 7]);
        // the same bucket on a Monday: Sunday the 6th is already last week, Saturday the 5th and earlier this month
        let monday = BucketCtx { today: 1000, week_start: 1000, last_week_start: 993, ..c };
        assert_eq!(bucket_of_day(998, &monday), 3);
        assert_eq!(bucket_of_day(993, &monday), 3);
        assert_eq!(bucket_of_day(992, &monday), 4);
    }

    #[test]
    fn date_headings_gather_rows_into_their_groups_and_fold_away() {
        bucket_refresh();
        let c = BCTX.get();
        let at = |day: i64| (day * DAY - c.off) as u64; // local midnight of that day, as FILETIME ticks
        let mut v = vec![r("today", false, 0, at(c.today)), r("yesterday", false, 0, at(c.today - 1)), r("old", false, 0, at(c.today - 400))];
        let hidden = insert_headers(&mut v, 0);
        assert_eq!(names(&v), ["?Сегодня", "today", "?Вчера", "yesterday", "?Давно", "old"]);
        assert!(hidden.iter().all(|h| h.is_empty()));
        let mut v = vec![r("a", false, 0, at(c.today)), r("b", false, 0, at(c.today)), r("c", false, 0, at(c.today - 1))];
        let hidden = insert_headers(&mut v, 1); // the Today group starts folded
        assert_eq!(names(&v), ["?Сегодня", "?Вчера", "c"]);
        assert_eq!(names(&hidden[0]), ["a", "b"]);
    }

    #[test]
    fn history_goes_back_and_forward_and_a_new_visit_drops_the_forward_trail() {
        let mut h = Hist::default();
        for p in ["a", "b", "c"] { h.visit(p.into()); }
        assert_eq!(h.back(), Some("b".into()));
        assert_eq!(h.back(), Some("a".into()));
        assert_eq!(h.back(), None);
        assert_eq!(h.forward(), Some("b".into()));
        h.visit("x".into()); // from b: c is no longer ahead
        assert_eq!(h.forward(), None);
        assert_eq!(h.back(), Some("b".into()));
        h.visit("x".into()); h.visit("x".into()); // same folder twice is one step
        assert_eq!(h.v.len(), 3);
    }

    #[test]
    fn type_and_size_read_like_explorers() {
        // the tests run in Russian (lang!() in a test build), like Explorer's own Type column
        assert_eq!(type_text("x", true), "Папка с файлами");
        assert_eq!(type_text("a.txt", false), "Файл TXT");
        assert_eq!(type_text("C:\\d\\b.tar.gz", false), "Файл GZ");
        assert_eq!(type_text(".gitignore", false), "Файл"); // a dot file has no extension
        assert_eq!(type_text("Makefile", false), "Файл");
        assert_eq!(size_text(1), "1 KB");
        assert_eq!(size_text(2048), "2 KB");
        assert_eq!(size_text(5 << 20), "5.0 MB");
        assert_eq!(size_text(3 << 30), "3.00 GB");
    }

    #[test]
    fn dates_are_formatted_and_zero_is_blank() {
        assert_eq!(date_text(0), "");
        let t = date_text(132_000_000_000_000_000); // some day in 2019, local time zone
        assert!(t.len() == 16 && t.starts_with("20"), "{t}");
    }
}

#[cfg(test)]
mod search_tests {
    #[test]
    fn local_search_finds_names_below_the_folder() {
        let d = std::env::temp_dir().join(format!("rx-search-test-{}", std::process::id()));
        std::fs::create_dir_all(d.join(r"sub\deep")).unwrap();
        for f in [r"Report.txt", r"sub\notes.md", r"sub\deep\REPORT-2.pdf"] { std::fs::write(d.join(f), "x").unwrap(); }
        let (rows, cut, flipped) = super::local_search(&d, "report");
        let (wrong, _, was_flipped) = super::local_search(&d, "кузщке"); // "report" typed in the Russian layout
        let mut names: Vec<String> = rows.iter().map(|r| std::path::Path::new(&r.name).file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(names, ["REPORT-2.pdf", "Report.txt"]); // any case, any depth, absolute paths
        assert!(!cut && !flipped);
        assert!(was_flipped && wrong.len() == 2);
    }

    #[test]
    fn layout_flip_both_ways() {
        assert_eq!(super::flip_layout("сфкпщ"), "cargo");
        assert_eq!(super::flip_layout("ljrevtyns"), "документы");
        assert_eq!(super::flip_layout("Ыфму"), "Save");
    }
}

#[cfg(test)]
mod folder_change_tests {
    #[test]
    fn a_new_file_moves_the_folders_time() {
        let d = std::env::temp_dir().join(format!("winrust-changed-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let before = super::changed_at(&d);
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::fs::write(d.join("new.txt"), "x").unwrap();
        let after = super::changed_at(&d);
        let _ = std::fs::remove_dir_all(&d);
        assert_ne!(before, after);
    }
}
