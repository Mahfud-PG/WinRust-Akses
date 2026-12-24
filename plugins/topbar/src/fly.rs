// Own flyouts instead of the stock Windows ones: Start (search + all apps + power), Wi-Fi, volume, battery
// (+ brightness), calendar. One popup window; what it shows depends on `Kind`.
mod appicons;
mod start;
mod start_pins_ui;
mod radio;
mod bt;
mod calendar;
mod tiles;
pub(crate) mod menus; // the bar's right-click menu; its labels are shown in the settings' Bar menu page too
mod admin;
pub(super) use admin::{Launcher, start_admin_key};
mod draw;
mod a11y;
mod ime;
mod reads;
use reads::ReadSlot;
pub(crate) use appicons::*;
pub(crate) use start::*;
use radio::*;
use bt::*;
pub(crate) use radio::brightness_fast; // the island reads it for its readout
use start_pins_ui::*;
use calendar::*;
use tiles::*;
pub(crate) use menus::*;
use menus::app_menu; // ours, not the bar's of the same name
use draw::paint; // ours, not the bar's of the same name
use super::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{
    Condvar, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering::{Acquire, Relaxed, Release}},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Quick,
    Wifi,
    Bt,
    Cal,
    Start,
    Menu, // right-click menu of the bar
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    VolSlide,
    Outputs,
    Mixer, // the button after the volume slider: Windows' volume mixer, one slider per app
    BrightSlide,
    Mute,
    WifiSwitch,
    WifiScan, // look for networks again
    Tile(u8),
    WifiMore,
    NightMenu, // the night light tile's arrow: a menu of the filter's strengths
    VpnApp,  // the VPN tile's corner button: Mullvad's window, else Windows' VPN page
    VpnQuit, // the VPN tile's cross: closes Mullvad and its service while the VPN is off
    BtMore,
    BtSwitch,
    BtScan,
    BtDev(usize),
    BtOff(usize),
    Net(usize),
    NetOff, // the connected network's Disconnect button (shown on hover)
    Ctx(u8), // an item of the Wi-Fi panel's right-click menu
    Settings(&'static str),
    Menu(u8),
    MenuClose(u8), // the × of a closable menu row
    MenuHead, // the menu's header when the caller gave it an action (#713)
    CalPrev,
    CalNext,
    CalToday,
    CalDay(i32), // a day of the shown month: the reminders below are for it
    RemAdd,
    RemDel(usize), // the picked day's reminder, by row
    Note(u32), // dismiss this notification
    NoteOpen(u32), // read it in full (#339)
    NoteClear,
    App(usize), // index into the filtered list
    PinItem(usize), // top-level Pinned Start App or Pinned Group index
    PinGroupBackdrop, // dimmed area behind an open Pinned Group card
    PinGroupCard, // empty area inside an open Pinned Group card
    PinGroupTitle, // editable group title inside an open Pinned Group card
    PinGroupMember(usize), // member tile inside an open Pinned Group card
    Power(u8),  // 0 lock, 1 sleep, 2 restart, 3 shut down, 4 hibernate
    PowerGo(u8), // the question that follows a power button: yes
    PowerNo,     // ...and no
    Media(u8),  // quick settings' player: 0 previous, 1 play / pause, 2 next
    Keyboard,   // the on-screen keyboard button in the Start search field
    Store,      // the mod store banner, always at the top of Start
    Fav(usize), // a favourite of Start's quick access row (macOS style): index into APPS
    Link(u8),   // a place or a tool at the right of Start (macOS style): index into START_LINKS
}

struct Net {
    ssid: String,
    q: i32,
    secure: bool,
    profile: Option<String>,
    connected: bool,
    auth: i32,
    g: windows_sys::core::GUID, // the adapter that sees it
}

struct Conn {
    ssid: String,
    auth: i32,
    q: i32,
    rx: u32, // Mbps
    tx: u32,
    phy: &'static str,
}

pub static PREVIEW: AtomicBool = AtomicBool::new(false); // `--preview`: stays open without focus
const READS_READY: u32 = WM_APP + 1;
const WIFI_CHANGED: u32 = WM_APP + 2;
const BRIGHTNESS_CHANGED: u32 = WM_APP + 3;
const RADIOS_CHANGED: u32 = WM_APP + 4;
const BT_CHANGED: u32 = WM_APP + 5;
static BT_NOTE: Mutex<Option<String>> = Mutex::new(None);
static READ_TARGET: AtomicIsize = AtomicIsize::new(0);
const ROWS: usize = 10;
const WM_APP_ICON: u32 = WM_APP + 20;
const ICON_TIMER: usize = 7; // icons that finished loading are shown together, not with a repaint each
const WM_APP_APPS: u32 = WM_APP + 21;

/// Start's height below its app list: the gap and the power buttons.
const START_FOOT: i32 = 112;
const GRID_COLS: usize = 6;
const GRID_H: i32 = 82;

thread_local! {
    // real px a panel next to a bar of another monitor can take (`move_to_bar`); 0 = next to the main bar (`pop_room`)
    pub(super) static BAR_ROOM: Cell<i32> = const { Cell::new(0) };
    static FLY: Cell<Option<Kind>> = const { Cell::new(None) };
    static FH: Cell<HWND> = const { Cell::new(null_mut()) };
    static DEACT: Cell<(Option<Kind>, u64)> = const { Cell::new((None, 0)) }; // panel closed by losing focus, and when
    static RECLAIM_TRIES: Cell<u8> = const { Cell::new(0) };
    static CAL: Cell<(i32, i32)> = const { Cell::new((2026, 1)) };
    static SELDAY: Cell<(i32, i32, i32)> = const { Cell::new((0, 0, 0)) }; // the day clicked in the month; 0 = today
    static REM_TEXT: RefCell<String> = const { RefCell::new(String::new()) }; // the reminder being typed
    static REM_PAST: Cell<bool> = const { Cell::new(false) }; // the last Add was refused: that time has passed
    static NETS: RefCell<Vec<Net>> = const { RefCell::new(Vec::new()) };
    static CONN: RefCell<Option<Conn>> = const { RefCell::new(None) };
    static NO_ACCESS: Cell<bool> = const { Cell::new(false) };
    static NET_READY: Cell<bool> = const { Cell::new(false) };
    static BRIGHT: Cell<i32> = const { Cell::new(-1) }; // -1 = no controllable display
    static PASS: RefCell<Option<(usize, String)>> = const { RefCell::new(None) };
    static NOTE: RefCell<String> = const { RefCell::new(String::new()) };
    static CONNECTING: RefCell<Option<(String, u64)>> = const { RefCell::new(None) }; // the network being joined and since when: its row animates
    static CTX: RefCell<Option<(String, i32, i32, u64)>> = const { RefCell::new(None) }; // Wi-Fi right-click menu: network (by name: the list reorders), x, y (px), opened at
    static QUERY: RefCell<String> = const { RefCell::new(String::new()) };
    static QUERY_GEN: Cell<u64> = const { Cell::new(0) };
    static PINNED_GEN: Cell<u64> = const { Cell::new(0) };
    static OPEN_GROUP_GEN: Cell<u64> = const { Cell::new(0) };
    static FILTER_CACHE: RefCell<Option<((u64, u64, u64, u64, u64), Vec<usize>, Seg)>> = const { RefCell::new(None) };
    static SEG: Cell<Seg> = const { Cell::new(Seg { at: 0, n: 0, new: 0 }) }; // the recent apps in the list as it is shown
    static SCROLL: Cell<usize> = const { Cell::new(0) };
    static SELALL: Cell<bool> = const { Cell::new(false) }; // Ctrl+A in the search: the next key replaces the query
    static ICONS: RefCell<HashMap<Vec<u16>, HICON>> = RefCell::new(HashMap::new()); // by path: the app list is reloaded and reordered
    static ICON_RETRY: RefCell<HashSet<Vec<u16>>> = RefCell::new(HashSet::new()); // paths whose icon failed once: retried once
    static SEL: Cell<usize> = const { Cell::new(0) }; // Start: the row Enter opens (arrow keys move it)
    static CHOSEN: Cell<bool> = const { Cell::new(false) }; // Start: an arrow explicitly chose SEL; otherwise favourites lead
    static OVER: Cell<Option<Act>> = const { Cell::new(None) };
    static DRAG: Cell<u8> = const { Cell::new(0) }; // 0 none, 1 volume slider, 2 brightness slider
    static MENU_X: Cell<i32> = const { Cell::new(0) };
    static CAL_MINI: Cell<bool> = const { Cell::new(false) }; // the calendar shows the month alone (opened from the island's date)
    static CONFIRM: Cell<i32> = const { Cell::new(-1) }; // 0..4 (the power index) while Start asks "really?", else -1
    static FIN: Cell<(i32, i32)> = const { Cell::new((0, 0)) }; // where the open flyout rests
    static FIN_TOP: Cell<bool> = const { Cell::new(false) }; // fixed top rather than fixed bottom on resize
    static ICON_WAIT: Cell<bool> = const { Cell::new(false) }; // ICON_TIMER runs on the open panel
    static T0: Cell<u64> = const { Cell::new(0) }; // when it started opening
    static JUST: RefCell<(String, u64)> = const { RefCell::new((String::new(), 0)) }; // the app pinned last and when: its row pulses
    static GHOST: Cell<(HWND, u64, (i32, i32))> = const { Cell::new((null_mut(), 0, (0, 0))) }; // the closing flyout: window, start, position
    static READ_GENERATION: Cell<u64> = const { Cell::new(0) };
    static SCAN_NETWORKS: Cell<bool> = const { Cell::new(false) };
    static SCAN_SPIN: Cell<u64> = const { Cell::new(0) }; // when the refresh button was pressed
    static NET_READ: RefCell<ReadSlot<NetworkSnapshot>> = const { RefCell::new(ReadSlot::new()) };
    static QUICK_READ: RefCell<ReadSlot<QuickState>> = const { RefCell::new(ReadSlot::new()) };
    static BRIGHT_READ: RefCell<ReadSlot<i32>> = const { RefCell::new(ReadSlot::new()) };
    static QUICK_CACHE: Cell<QuickState> = const { Cell::new(QuickState { access: false, saver: false, night_light: None, night_k: 0 }) };
    static BT_DEVS: RefCell<Vec<BtDev>> = const { RefCell::new(Vec::new()) };
    static BT_ON: Cell<Option<bool>> = const { Cell::new(None) };
    static BT_READY: Cell<bool> = const { Cell::new(false) };
    static BT_BUSY: RefCell<Option<(String, bool, u64)>> = const { RefCell::new(None) };
    static BT_SCAN_SPIN: Cell<u64> = const { Cell::new(0) };
    static BT_READ: RefCell<ReadSlot<BtSnapshot>> = const { RefCell::new(ReadSlot::new()) };
}

fn wake_reads(msg: u32) {
    let hw = READ_TARGET.load(Relaxed) as HWND;
    if !hw.is_null() {
        unsafe { PostMessageW(hw, msg, 0, 0); }
    }
}

fn quick_changed() {
    QUICK_READ.with_borrow_mut(ReadSlot::refresh);
    wake_reads(READS_READY);
}

fn networks_changed() {
    NET_READ.with_borrow_mut(ReadSlot::refresh);
    wake_reads(READS_READY);
}

fn bt_devices_changed() {
    BT_READ.with_borrow_mut(ReadSlot::refresh);
    wake_reads(READS_READY);
}

/// A radio operation has finished. Ask the current panel for a fresh list, never publish old data.
pub(crate) fn wifi_changed() { wake_reads(WIFI_CHANGED); }

/// A Bluetooth connect/disconnect finished. Ask the current panel for a fresh list.
pub(crate) fn bt_changed() { wake_reads(BT_CHANGED); }

/// Radio presence or state finished refreshing in `quick`: resize and repaint Quick Settings if open.
pub(crate) fn radios_changed() { wake_reads(RADIOS_CHANGED); }

unsafe fn deliver_reads(hw: HWND, k: Kind) {
    let generation = READ_GENERATION.get();
    let quick = QUICK_READ.with_borrow_mut(|slot| slot.take(generation));
    let network = NET_READ.with_borrow_mut(|slot| slot.take(generation));
    let bright = BRIGHT_READ.with_borrow_mut(|slot| slot.take(generation));
    let bt_snap = BT_READ.with_borrow_mut(|slot| slot.take(generation));
    let mut redraw = false;
    if k == Kind::Quick {
        if let Some(s) = quick {
            QUICK_CACHE.set(s);
            redraw = true;
        }
        if let Some(v) = bright.filter(|_| DRAG.get() != 2) {
            BRIGHT.set(v);
            redraw = true;
        }
    }
    if matches!(k, Kind::Quick | Kind::Wifi) && PASS.with_borrow(|p| p.is_none()) {
        if let Some(n) = network {
            apply_networks(n);
            redraw = true;
        }
    }
    if k == Kind::Bt {
        if let Ok(mut n) = BT_NOTE.lock() && let Some(msg) = n.take() {
            NOTE.set(msg);
            BT_BUSY.set(None);
            redraw = true;
        }
        if let Some(snap) = bt_snap {
            let now = unsafe { now_ms() };
            if snap.on != Some(true) {
                BT_BUSY.set(None);
            } else {
                BT_BUSY.with_borrow_mut(|busy| {
                    if let Some((id, want, started)) = busy.as_ref() {
                        let settled = snap.devs.iter().find(|d| d.id == *id).is_some_and(|d| d.connected == *want);
                        if settled || now.saturating_sub(*started) > 15_000 {
                            *busy = None;
                        }
                    }
                });
            }
            BT_ON.set(snap.on);
            BT_DEVS.set(snap.devs);
            BT_READY.set(true);
            redraw = true;
        }
    }
    if redraw {
        resize_state_panel(hw, k);
        InvalidateRect(hw, null(), 0);
    }

    let wake = || wake_reads(READS_READY);
    if k == Kind::Quick {
        QUICK_READ.with_borrow_mut(|slot| slot.start(generation, QuickState::read, wake));
        if DRAG.get() != 2 {
            BRIGHT_READ.with_borrow_mut(|slot| slot.start(generation, read_brightness, wake));
        }
    }
    if matches!(k, Kind::Quick | Kind::Wifi) && PASS.with_borrow(|p| p.is_none()) {
        let scan = SCAN_NETWORKS.get();
        if NET_READ.with_borrow_mut(|slot| slot.start(generation, move || unsafe { read_nets(scan) }, wake)) {
            SCAN_NETWORKS.set(false);
        }
    }
    if k == Kind::Bt {
        BT_READ.with_borrow_mut(|slot| slot.start(generation, read_bt, wake));
    }
}

// ---------- data ----------

const GROUP: &str = "group:";
static OPEN_GROUP: Mutex<String> = Mutex::new(String::new());

const EN_CHARS: [char; 33] = [
    'q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p', '[', ']', 'a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l', ';', '\'', 'z', 'x', 'c', 'v', 'b', 'n', 'm', ',', '.', '`',
];
const RU_CHARS: [char; 33] = [
    'й', 'ц', 'у', 'к', 'е', 'н', 'г', 'ш', 'щ', 'з', 'х', 'ъ', 'ф', 'ы', 'в', 'а', 'п', 'р', 'о', 'л', 'д', 'ж', 'э', 'я', 'ч', 'с', 'м', 'и', 'т', 'ь', 'б', 'ю', 'ё',
];

/// The same keys typed in the other layout: "сркщьу" -> "chrome", "ntktuhfv" -> "телеграм".
fn flip_layout(q: &str) -> String {
    q.chars()
        .map(|c| EN_CHARS.iter().position(|&x| x == c).map(|i| RU_CHARS[i]).or_else(|| RU_CHARS.iter().position(|&x| x == c).map(|i| EN_CHARS[i])).unwrap_or(c))
        .collect()
}

// ---------- apps pinned to the Start panel (empty at first; added from right-click menus) ----------

static PIN_LAYOUT: Mutex<crate::start_pins::PinLayout> = Mutex::new(crate::start_pins::PinLayout { items: Vec::new() });

fn wstr(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())])
}

pub fn is_open(k: Kind) -> bool {
    FLY.get() == Some(k)
}

/// The calendar is open as the month alone, the island's: the bar's clock does not light up for it.
pub fn month_only() -> bool {
    FLY.get() == Some(Kind::Cal) && CAL_MINI.get()
}

pub fn has_text_input() -> bool {
    matches!(FLY.get(), Some(Kind::Start)) || FLY.get() == Some(Kind::Wifi) && PASS.with_borrow(|pass| pass.is_some())
}

pub fn any_open() -> bool {
    FLY.get().is_some()
}

pub(crate) fn current_hwnd() -> Option<HWND> {
    let h = FH.get();
    (!h.is_null() && FLY.get().is_some()).then_some(h)
}

pub(super) unsafe fn invalidate() {
    let h = FH.get();
    if !h.is_null() { InvalidateRect(h, null(), 0); }
}

pub(crate) fn clear_windows_recent() { start::clear_windows_recent(); }

/// Update Start without clearing its session history when switching between enabled layouts.
pub(crate) fn set_windows_recent_layout(layout: crate::StartRecentLayout) {
    crate::set_opt(crate::Opt::StartRecent, layout as u32);
    if is_open(Kind::Start) && !crate::mac() {
        clamp_start_scroll(size(Kind::Start).0);
        unsafe { invalidate() };
    }
}

/// Keeps Start's selection and any open pin interaction in sync with the pinned-page setting.
pub(crate) unsafe fn pinned_page_option_changed() {
    if !is_open(Kind::Start) || crate::mac() {
        return;
    }
    close_pin_group(FH.get(), false);
    cancel_pin_drag(true);
    clamp_start_scroll(size(Kind::Start).0);
    invalidate();
}

/// Short status line shown at the bottom of the open panel (Start: "Added to Start: ...").
pub fn note(s: &str) {
    NOTE.set(s.to_string());
}

static EXE_GEN: AtomicU64 = AtomicU64::new(0);
static LOOSE_WORK: OnceLock<(Mutex<Option<(u64, String, isize)>>, Condvar)> = OnceLock::new();

struct NetworkSnapshot {
    nets: Vec<Net>,
    conn: Option<Conn>,
    denied: bool,
}

// ---------- geometry ----------

const CAL_W: i32 = 330; // the calendar panel, which the month's layout is made for
const CAL_H: i32 = 340; // the month
const MONTH_PCT: i32 = 115; // the island's month alone is a little larger than the bar's calendar

/// A length of the month, logical px: larger in the island's month alone, as it is in the bar's calendar otherwise.
fn mz(v: i32) -> i32 {
    if CAL_MINI.get() { v * MONTH_PCT / 100 } else { v }
}

/// r() for the month's layout (made for CAL_W), zoomed by mz().
fn rm(l: i32, t: i32, rr: i32, b: i32) -> RECT {
    r(mz(l), mz(t), mz(rr), mz(b))
}
const REM_ROWS: usize = 3; // the reminders of the picked day that fit under the month
const REM_H: i32 = 76 + 30 * REM_ROWS as i32 + 8; // the reminders: title, input, rows
const NOTE_Y: i32 = CAL_H + REM_H; // the notifications start below the reminders
const NOTES_H: i32 = 40 + 56 * crate::notif::ROWS as i32 + 8; // the notifications below it (#126)

/// Wi-Fi panel rows in logical px: (top, bottom) per network (the connected one is a taller card),
/// y of the "Other networks" label, and the panel height.
/// How long the refresh arrow turns: a scan has reported its networks by then.
const SCAN_MS: u64 = 4000;

/// Quick settings: how many slider rows (volume, plus brightness on a laptop).
const TILES: u8 = 10; // a grid 3 wide

// the tiles can be dragged into another order (#166)
thread_local! {
    static ORDER: Cell<Option<[u8; TILES as usize]>> = const { Cell::new(None) }; // tile ids by place, read on first use
    // the tile the button went down on, where it went down and where the pointer is now (client px)
    static TILE_GRAB: Cell<Option<(u8, (i32, i32), (i32, i32))>> = const { Cell::new(None) };
    static TILE_POS: Cell<[(f32, f32); TILES as usize]> = const { Cell::new([(0.0, 0.0); TILES as usize]) }; // where each is drawn, unscaled
    static TILE_T: Cell<u64> = const { Cell::new(0) }; // when they were last drawn
}

// One quick-settings tile: 104 x 84, and the 8 px gap between tiles.
const TILE_W: i32 = 104;
const TILE_H: i32 = 84;
const TILE_DX: i32 = TILE_W + 8;
const TILE_DY: i32 = TILE_H + 8;

const SL_PCT_W: i32 = 46; // room at the right end of a slider row for its percentage label
const OUTPUT_H: i32 = 36;
const MEDIA_H: i32 = 68; // the player card (and its gap) under the sliders

const CTX_W: i32 = 196; // right-click menu width, logical px
const CTX_ROW: i32 = 34;

/// Start's foot shows the question that follows a power button instead of the buttons (the macOS style arms them instead).
fn asks_power() -> bool {
    CONFIRM.get() >= 0 && !crate::mac()
}

/// The buttons at the right end of Start's foot. Apart from `rects`, which locks the app list: the foot is drawn with that
/// list already locked.
fn power_rects(w: i32, h: i32) -> Vec<(RECT, Act)> {
    if asks_power() {
        // every power action asks first: the icons make room for the question's two buttons
        return vec![
            (r(w - 16 - 100, h - 52, w - 16, h - 12), Act::PowerNo),
            (r(w - 16 - 100 - 8 - 130, h - 52, w - 16 - 100 - 8, h - 12), Act::PowerGo(CONFIRM.get() as u8)),
        ];
    }
    let pw = power_order();
    let n = pw.len() as i32;
    pw.iter().enumerate().map(|(i, &p)| (r(w - 16 - n * 44 + 44 * i as i32, h - 52, w - 16 - n * 44 + 44 * (i as i32 + 1) - 4, h - 12), Act::Power(p))).collect()
}

fn rects(k: Kind) -> Vec<(RECT, Act)> {
    let (w, h) = size(k);
    match k {
        Kind::Quick => {
            // 3-column grid of supported tiles; Wi-Fi, Bluetooth and the hotspot have a round "more" button in the corner (found first: act_at searches backwards)
            let mut v = vec![];
            for i in visible_tiles() {
                if let Some(rc) = tile_rect(i) {
                    v.push((rc, Act::Tile(i)));
                }
                v.extend(more_rect(i));
                v.extend(vpn_quit_rect(i));
            }
            let mc = media_card(w);
            let glass = crate::mac();
            for j in 0..3u8 {
                let x = mc.right - sc(if glass { 12 } else { 16 } + 40 * (3 - j as i32));
                let inset = sc(if glass { 12 } else { 10 }); // round buttons on the glass
                v.push((RECT { left: x, top: mc.top + inset, right: x + sc(36), bottom: mc.bottom - inset }, Act::Media(j)));
            }
            let mut y = sl_top();
            if glass {
                // a slider is a capsule 30 high from QM + 38 to the right margin; its knob's centre runs from 15 inside
                // one end to 15 inside the other, and slide() reads a row 8 inside its rectangle: so 7 in at each end
                let row = |y: i32| r(QM + 38 + 7, y, w - QM - 7, y + 40);
                if BRIGHT.get() >= 0 {
                    v.push((row(y), Act::BrightSlide));
                    y += 44;
                }
                v.push((r(QM, y + 4, QM + 32, y + 36), Act::Mute));
                v.push((row(y), Act::VolSlide));
                v.push((out_row(w, y + 44), Act::Outputs));
                v.push((r(w - QM - 36, h - QM - 36, w - QM, h - QM), Act::Settings("ms-settings:")));
                return v;
            }
            let mut y = sl_top();
            if BRIGHT.get() >= 0 {
                v.push((r(64, y, w - 24, y + 40), Act::BrightSlide));
                y += 44;
            }
            v.push((r(24, y, 60, y + 40), Act::Mute));
            v.push((r(64, y, w - 64, y + 40), Act::VolSlide));
            v.push((r(w - 60, y, w - 24, y + 40), Act::Mixer));
            v.push((r(24, y + 44, w - 24, y + 44 + OUTPUT_H), Act::Outputs));
            v.push((r(w - 54, h - 50, w - 14, h - 10), Act::Settings("ms-settings:")));
            v
        }
        Kind::Cal => {
            let mut v = vec![(rm(CAL_W - 84, 10, CAL_W - 52, 42), Act::CalPrev), (rm(CAL_W - 48, 10, CAL_W - 16, 42), Act::CalNext), (rm(16, 10, CAL_W - 100, 42), Act::CalToday)];
            let (y, m) = CAL.get();
            let (first, dim) = cal_grid(y, m);
            v.extend((1..=dim).map(|d| {
                let (col, row) = ((first + d - 1) % 7, (first + d - 1) / 7);
                (rm(18 + 42 * col, 84 + 40 * row, 60 + 42 * col, 120 + 40 * row), Act::CalDay(d))
            }));
            if CAL_MINI.get() {
                return v; // the month alone: no reminders, no notifications under it
            }
            v.push((rem_add(w), Act::RemAdd));
            v.extend((0..crate::rem::on_day(pick_day()).len().min(REM_ROWS)).map(|i| (rem_del(w, i as i32), Act::RemDel(i))));
            if let Some(list) = crate::notif::LIST.lock().unwrap().as_ref().filter(|l| !l.is_empty()) {
                v.push((r(w - 110, NOTE_Y + 6, w - 16, NOTE_Y + 34), Act::NoteClear));
                v.extend(list.iter().take(crate::notif::ROWS).enumerate().flat_map(|(i, n)| {
                    let top = NOTE_Y + 40 + 56 * i as i32;
                    [(r(14, top, w - 14, top + 50), Act::NoteOpen(n.id)), (note_x(w, i as i32), Act::Note(n.id))]
                }));
            }
            v
        }
        Kind::Wifi => {
            let rows = wifi_rows().0;
            let mut v: Vec<_> = rows.iter().enumerate().map(|(i, &(t, b))| (r(12, t, w - 12, b), Act::Net(i))).collect();
            if let Some(i) = NETS.with_borrow(|n| n.iter().position(|n| n.connected)) {
                let (t, b) = rows[i];
                v.push((r(w - 12 - 108, t + 14, w - 24, b - 14), Act::NetOff));
            }
            v.push((r(w - 58, 18, w - 16, 42), Act::WifiSwitch));
            if NETS.with_borrow(|n| !n.is_empty()) || WIFI.get() >= 0 {
                v.push((r(w - 96, 14, w - 64, 46), Act::WifiScan));
            }
            v.push((r(12, h - 44, w - 84, h - 8), Act::Settings("ms-settings:network-wifi")));
            v.push((r(w - 80, h - 44, w - 12, h - 8), Act::Settings("ms-settings:network-vpn"))); // #340
            v.extend(ctx_rects()); // last: on top of the rows
            v
        }
        Kind::Bt => {
            let rows = bt_rows().0;
            let mut v = Vec::with_capacity(rows.len() + 4);
            BT_DEVS.with_borrow(|devs| {
                for (i, &(t, b)) in rows.iter().enumerate() {
                    v.push((r(12, t, w - 12, b), Act::BtDev(i)));
                    if devs.get(i).is_some_and(|d| d.connected) {
                        v.push((r(w - 12 - 108, t + 14, w - 24, b - 14), Act::BtOff(i)));
                    }
                }
            });
            v.push((r(w - 58, 18, w - 16, 42), Act::BtSwitch));
            if BT_ON.get() == Some(true) {
                v.push((r(w - 96, 14, w - 64, 46), Act::BtScan));
            }
            v.push((r(12, h - 44, w - 12, h - 8), Act::Settings("ms-settings:bluetooth")));
            v
        }
        Kind::Menu => {
            let rows = menu_rows().0;
            let mut v = Vec::with_capacity(rows.len() + 1);
            if MHEAD.with_borrow(|h| h.is_some()) && MHEAD_ACT.with_borrow(|a| a.is_some()) {
                v.push((menu_head_rect(w), Act::MenuHead));
            }
            // a section caption has no rect: it cannot be clicked or lit
            MITEMS.with_borrow(|m| v.extend(rows.iter().enumerate().filter(|(i, _)| !m.get(*i).is_some_and(|it| it.head)).map(|(i, &(t, b))| (r(6, t, w - 6, b), Act::Menu(i as u8)))));
            // after the rows: the × wins over the row it sits on
            MITEMS.with_borrow(|m| {
                let closable = rows.iter().enumerate().filter(|(i, _)| m.get(*i).is_some_and(|it| it.close));
                v.extend(closable.map(|(i, &(t, b))| (close_box(w, t, b), Act::MenuClose(i as u8))));
            });
            v
        }
        Kind::Start => {
            let mut v = if crate::mac() {
                let f = filtered();
                let s = SCROLL.get();
                let indent = if grid() { 0 } else { sc(FOLDER_HALF_ICON) };
                let rows_n = (s + start_rows()).min(f.len()).saturating_sub(s);
                // worked out before app_rect(): it reaches favourites(), which takes APPS again (a second lock would deadlock)
                let mut indented = vec![false; rows_n];
                if indent > 0 {
                    let open = lock_open_group().clone();
                    if !open.is_empty() {
                        let apps = lock_apps();
                        for (row, flag) in indented.iter_mut().enumerate() {
                            *flag = f.get(s + row).and_then(|&ai| apps.get(ai)).is_some_and(|a| is_open_folder_child(a, &open));
                        }
                    }
                }
                (0..rows_n)
                    .map(|i| {
                        let mut rc = app_rect(w, i);
                        // a row under an expanded folder sits half an icon to the right of the folder row
                        if indented[i] {
                            rc.left += indent;
                        }
                        (rc, Act::App(s + i))
                    })
                    .collect()
            } else {
                let layout = start_layout(w);
                let sy = SCROLL_Y.get();
                let mut nodes_v = Vec::new();
                for node in &layout.nodes {
                    match *node {
                        StartNode::PinTile { idx, left, top, right, bottom } => {
                            if let Some(rc) = clip_to_vp(start_node_rect(left, top, right, bottom, sy)) {
                                nodes_v.push((rc, Act::PinItem(idx)));
                            }
                        }
                        StartNode::AppRow { idx, left, top, right, bottom, .. } => {
                            if let Some(rc) = clip_to_vp(start_node_rect(left, top, right, bottom, sy)) {
                                nodes_v.push((rc, Act::App(idx)));
                            }
                        }
                        StartNode::SectionHeader { .. } | StartNode::LetterHeader { .. } => {}
                    }
                }
                nodes_v
            };
            if store_on() {
                v.push((r(20, 66, w - 20, 118), Act::Store));
            }
            if crate::mac() {
                v.push((r(12, h - 54, (w - 16 - power_order().len() as i32 * 44 - 12).min(12 + 220), h - 10), Act::Settings("ms-settings:yourinfo"))); // who is signed in
            }
            if links_on() {
                let top = fav_y() + fav_h() + LINK_PAD;
                v.extend(links().into_iter().enumerate().map(|(j, i)| (r(w - SIDE_W, top + LINK_H * j as i32, w - 12, top + LINK_H * (j as i32 + 1)), Act::Link(i as u8))));
            }
            v.extend(power_rects(w, h));
            v.push((r(w - 58, 24, w - 26, 52), Act::Keyboard)); // inside the search field, at its right end
            if fav_on() {
                let tw = (w - 32) / FAV_N as i32;
                v.extend(favorites().into_iter().enumerate().map(|(j, ai)| {
                    let (c, top) = ((j % FAV_N) as i32, fav_y() + FAV_ROW * (j / FAV_N) as i32);
                    (r(16 + tw * c, top + 2, 16 + tw * (c + 1), top + FAV_H - 8), Act::Fav(ai))
                }));
            }
            if !crate::mac() && QUERY.with_borrow(|q| q.is_empty()) {
                if let Some((og, _, members)) = open_group_snapshot() {
                    let vis_rows = group_visible_rows(h, members.len());
                    let card = group_card_rect(w, h, members.len());
                    v.push((r(0, 0, w, h), Act::PinGroupBackdrop));
                    v.push((card, Act::PinGroupCard));
                    v.push((group_title_rect(card), Act::PinGroupTitle));
                    for j in 0..members.len() {
                        if let Some(mrc) = group_member_rect(card, j, og.scroll_row, vis_rows) {
                            v.push((mrc, Act::PinGroupMember(j)));
                        }
                    }
                }
            }
            v
        }
    }
}

fn act_at(k: Kind, x: i32, y: i32) -> Option<(RECT, Act)> {
    rects(k).into_iter().rev().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
}

// ---------- open / close ----------

pub fn init(hi: HINSTANCE) {
    pinned_load();
    unsafe {
        let class = wide("topbar_fly");
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: hi, hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: class.as_ptr(), ..zeroed() };
        RegisterClassW(&wc);
    }
}

/// One row of a menu flyout: a label (with a window's icon when it stands for a window), a dim keyboard hint on the right,
/// a dot when it is the current choice, red when it destroys something, a separator line above it when `sep`.
pub struct MItem {
    pub icon: HICON,
    pub label: String,
    pub hint: std::borrow::Cow<'static, str>,
    pub on: bool,
    pub danger: bool,
    pub sep: bool,
    pub close: bool, // a window's row: a × on hover (and a middle click) closes that window only (#401)
    pub head: bool,  // a section caption (a jump list's "Tasks"): small dim text, not clickable
}

impl MItem {
    pub fn new(label: impl Into<String>) -> Self {
        MItem { icon: null_mut(), label: label.into(), hint: "".into(), on: false, danger: false, sep: false, close: false, head: false }
    }
    pub fn head(label: impl Into<String>) -> Self {
        MItem { head: true, ..MItem::new(label) }
    }
    pub fn closable(mut self) -> Self {
        self.close = true;
        self
    }
    pub fn hint(mut self, h: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.hint = h.into();
        self
    }
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn sep(mut self) -> Self {
        self.sep = true;
        self
    }
}

type Pick = Box<dyn FnOnce(usize)>;
type Action = Box<dyn FnOnce()>;
thread_local! {
    static MITEMS: RefCell<Vec<MItem>> = const { RefCell::new(Vec::new()) };
    static MHEAD: RefCell<Option<(HICON, &'static str, String, String)>> = const { RefCell::new(None) }; // icon (or a glyph when null), title, subtitle
    static MHEAD_ACT: RefCell<Option<Action>> = const { RefCell::new(None) }; // runs when the menu's header is clicked (#713)
    static MPICK: RefCell<Option<Pick>> = const { RefCell::new(None) };
    static MCLOSE: RefCell<Option<Pick>> = const { RefCell::new(None) }; // gets the index of a closable row whose × was clicked
    static MKEYS: RefCell<(String, Vec<&'static str>)> = const { RefCell::new((String::new(), Vec::new())) };
}
const MW: i32 = 272; // menu width
const MROW: i32 = 38;
const MHEAD_H: i32 = 58;

thread_local! {
    // a menu of long names (the sound outputs) asks for more width: taken by the next menu() and kept while it is open
    static MENU_ADD: Cell<(i32, i32)> = const { Cell::new((0, 0)) }; // (for the next menu, of the open one)
}
/// The menu's width and row height without the open menu's own adjustments: the settings' Bar menu editor draws
/// its picture of the menu at the same size (the Mac's menus are narrower and denser).
pub(crate) fn menu_width() -> i32 { if crate::mac() { 252 } else { MW } }
pub(crate) fn menu_row_h() -> i32 { if crate::mac() { 30 } else { MROW } }

/// The menu's width, row height and header height: the Mac's menus are narrower and denser.
fn mw() -> i32 {
    menu_width() + MENU_ADD.get().1
}
fn mrow() -> i32 { menu_row_h() }
fn mhead_h() -> i32 { if crate::mac() { 50 } else { MHEAD_H } }

/// Starts the fade-out of the open flyout (it stays as a ghost window until the fade ends).
pub fn close() {
    let h = FH.replace(null_mut());
    a11y::detach();
    unsafe {
        close_pin_group(h, true);
        cancel_pin_drag(true);
    }
    match FLY.replace(None) {
        Some(Kind::Start) => start_changed(),
        Some(Kind::Menu) => { MPICK.take(); } // release a pin's shell context menu even on dismissal
        _ => {}
    }
    START_HW.store(0, Relaxed);
    READ_TARGET.store(0, Relaxed);
    if h.is_null() {
        return;
    }
    unsafe {
        // closed mid-drag (it lost the focus with the button held): the release never comes here, so the slider
        // would stay grabbed and the next click in a later flyout would end it (with the volume sound)
        if DRAG.replace(0) != 0 && GetCapture() == h {
            ReleaseCapture();
        }
        repaint_bar(); // the search pill drops the typed text
        kill_ghost();
        if winrust_common::motion::enabled() {
            GHOST.set((h, now_ms(), FIN.get()));
            KillTimer(h, 1);
            KillTimer(h, 2);
            SetTimer(h, 3, 15, None);
        } else {
            DestroyWindow(h); // with Windows' animation effects off there is no fade-out
        }
    }
}

/// Closes without the fade (another flyout replaces it, or a fullscreen app needs the screen).
pub fn close_now() {
    close();
    unsafe { kill_ghost() };
}

unsafe fn kill_ghost() {
    let (g, _, _) = GHOST.replace((null_mut(), 0, (0, 0)));
    if !g.is_null() {
        DestroyWindow(g);
    }
}

fn opening_opacity(now: u64) -> f32 {
    if !winrust_common::motion::enabled() {
        return 1.0; // there at once with Windows' animation effects off
    }
    let t = (now.saturating_sub(T0.get()) as f32 / 220.0).min(1.0);
    1.0 - (1.0 - t).powi(3)
}

/// One frame of a flyout fade: opening rises up from the bar while fading in, closing fades out while sinking back down.
unsafe fn anim_step(hw: HWND) {
    let now = now_ms();
    let (g, gt0, gpos) = GHOST.get();
    if crate::mac() {
        if hw == g {
            kill_ghost();
        } else {
            if hw == FH.get() {
                let (x, y) = FIN.get();
                SetWindowPos(hw, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            KillTimer(hw, 3);
        }
        return;
    }
    if !winrust_common::motion::enabled() {
        // Windows' animation effects off: no fade or rise, a flyout is at its place opaque at once
        if hw == g {
            kill_ghost();
        } else if hw == FH.get() {
            let (x, y) = FIN.get();
            SetLayeredWindowAttributes(hw, 0, 255, LWA_ALPHA);
            SetWindowPos(hw, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            KillTimer(hw, 3);
        } else {
            KillTimer(hw, 3);
        }
        return;
    }
    if hw == g {
        let t = (now.saturating_sub(gt0) as f32 / 150.0).min(1.0);
        let q = t * t;
        SetLayeredWindowAttributes(hw, 0, ((1.0 - q) * 255.0) as u8, LWA_ALPHA);
        SetWindowPos(hw, null_mut(), gpos.0, gpos.1 + (q * sc(10) as f32) as i32, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        if t >= 1.0 {
            kill_ghost();
        }
    } else if hw == FH.get() {
        let p = opening_opacity(now);
        SetLayeredWindowAttributes(hw, 0, (p * 255.0) as u8, LWA_ALPHA);
        let (x, y) = FIN.get();
        SetWindowPos(hw, null_mut(), x, y + ((1.0 - p) * sc(14) as f32) as i32, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        if now.saturating_sub(T0.get()) >= 220 {
            KillTimer(hw, 3);
        }
    } else {
        KillTimer(hw, 3);
    }
}

/// toggle() for a click on the panel's own bar button. The click can deactivate the panel first (closing it), and a
/// plain toggle then opened it again with its animation (#140): a panel of this kind closed that way just now stays closed.
pub fn toggle_click(k: Kind) {
    let (dk, t) = DEACT.replace((None, 0));
    // the island's month closed by this click is not this button's panel: the bar's clock opens the whole calendar
    let island_month = k == Kind::Cal && CAL_MINI.get();
    if dk == Some(k) && !island_month && unsafe { now_ms() }.saturating_sub(t) < 400 {
        return;
    }
    toggle(k);
}

/// What is typed into Start's search while it is open: the bar's search pill shows it (#228).
pub(crate) fn typed() -> Option<String> {
    (FLY.get() == Some(Kind::Start)).then(|| QUERY.with_borrow(|q| q.clone()))
}

/// Puts the just opened Start panel over the bar's search pill, its left edge at screen `x` (#228).
pub(crate) fn move_over_pill(x: i32) {
    unsafe {
        at_main_bar(|mon, sys_mon| {
            let x = map_coord(x, sys_mon[0], sys_mon[2], mon[0], mon[2]);
            let x = x.min(mon[2] - sc(size(Kind::Start).0) - sc(8)).max(mon[0] + sc(8));
            let y = FIN.get().1;
            FIN.set((x, y));
            let rise = if crate::mac() || !winrust_common::motion::enabled() { 0 } else { sc(14) };
            SetWindowPos(FH.get(), null_mut(), x, y + rise, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        });
    }
}

// Re-evaluate visibility after the flyout transition, even if the fullscreen poll is asleep.
/// `--preview start` with OXID_PREVIEW_TYPE: Start as it is with `q` typed.
pub(crate) unsafe fn preview_type(q: &str) {
    QUERY.set(q.to_string());
    ime::reset_query_caret();
    QUERY_GEN.set(QUERY_GEN.get().wrapping_add(1));
    InvalidateRect(FH.get(), null(), 0);
}

fn start_changed() {
    let bar = BAR.load(Relaxed) as HWND;
    if !bar.is_null() {
        unsafe { PostMessageW(bar, START_CHANGED, 0, 0) };
    }
}

unsafe fn repaint_bar() {
    InvalidateRect(crate::BAR.load(Relaxed) as HWND, null(), 0);
}

/// Moves the just opened panel next to `bar`, a per-monitor aware bar of another monitor. It is drawn at that monitor's own
/// scale: it used to keep the primary monitor's and Windows stretched it there, soft on a monitor at 175 %.
pub(crate) fn move_to_bar(k: Kind, bar: HWND, top: bool) {
    if is_open(k) {
        unsafe { at_bar(bar, |b| place_at_bar(k, b, top)) };
    }
}

/// Maps a coordinate from `[from_lo, from_hi)` onto `[to_lo, to_hi)`.
/// Translates system-DPI coordinates from the main bar into per-monitor-V2 physical pixels after a display-scale change.
fn map_coord(v: i32, from_lo: i32, from_hi: i32, to_lo: i32, to_hi: i32) -> i32 {
    let from_span = from_hi - from_lo;
    let to_span = to_hi - to_lo;
    if from_span <= 0 || to_span <= 0 || (from_lo == to_lo && from_hi == to_hi) {
        return v;
    }
    to_lo + ((v - from_lo) as f32 * to_span as f32 / from_span as f32).round() as i32
}

/// Runs `f` in PER_MONITOR_AWARE_V2 at the main bar monitor's live DPI, passing its real physical rect and `barmon::rect()`.
unsafe fn at_main_bar<R>(f: impl FnOnce([i32; 4], [i32; 4]) -> R) -> R {
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, MonitorFromWindow};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext};
    let sys_mon = crate::barmon::rect();
    let bar_hw = crate::BAR.load(Relaxed) as HWND;
    let ctx = SetThreadDpiAwarenessContext(-4isize as _); // PER_MONITOR_AWARE_V2
    let hmon = if !bar_hw.is_null() && IsWindow(bar_hw) != 0 {
        MonitorFromWindow(bar_hw, MONITOR_DEFAULTTONEAREST)
    } else {
        MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
    };
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    let mon = if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
        [mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right, mi.rcMonitor.bottom]
    } else {
        sys_mon
    };
    let (mut dx, mut dy) = (0u32, 0u32);
    let live_scale = if !hmon.is_null() && GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 && dx > 0 {
        dx as f32 / 96.0
    } else {
        SCALE.get()
    };
    let prev_scale = SCALE.replace(live_scale);
    let out = f(mon, sys_mon);
    SCALE.set(prev_scale);
    SetThreadDpiAwarenessContext(ctx);
    out
}

/// Runs `f` with the rectangle of `bar` in real pixels (what the panel's window uses) and at its monitor's scale.
unsafe fn at_bar(bar: HWND, f: impl FnOnce(RECT)) {
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, SetThreadDpiAwarenessContext};
    let ctx = SetThreadDpiAwarenessContext(-4isize as _); // PER_MONITOR_AWARE_V2
    let mut b: RECT = zeroed();
    GetWindowRect(bar, &mut b);
    let dpi = GetDpiForWindow(bar);
    let scale = SCALE.replace(if dpi == 0 { SCALE.get() } else { dpi as f32 / 96.0 });
    f(b);
    SCALE.set(scale);
    SetThreadDpiAwarenessContext(ctx);
}

unsafe fn place_at_bar(k: Kind, bar: RECT, top: bool) {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    let known = GetMonitorInfoW(MonitorFromRect(&bar, MONITOR_DEFAULTTONEAREST), &mut mi) != 0;
    // Start's height comes from the room on this monitor, not on the main one (a taller monitor showed fewer rows)
    BAR_ROOM.set(if !known { 0 } else if top { mi.rcMonitor.bottom - bar.bottom - sc(16) } else { bar.top - mi.rcMonitor.top - sc(16) }.max(1));
    let (w, h) = (sc(size(k).0), sc(size(k).1));
    let x = if k == Kind::Start { (bar.left + bar.right - w) / 2 } else { bar.right - w - sc(8) };
    let y = if top { bar.bottom + sc(8) } else { bar.top - sc(8) - h };
    // a shorter monitor than the main one: keep the top (Start's search field) on it, the bar may cover the bottom (#474)
    let y = if known { y.max(mi.rcMonitor.top + sc(8)) } else { y };
    FIN.set((x, y));
    FIN_TOP.set(top);
    settle(x, y, w, h);
}

/// The open panel's window at its place (x, y) on another monitor, in that monitor's size.
unsafe fn settle(x: i32, y: i32, w: i32, h: i32) {
    let hw = FH.get();
    let glass = crate::mac(); // no slide-in, and the glass has its own corners
    let rise = if glass { 0 } else { ((1.0 - opening_opacity(now_ms())) * sc(14) as f32) as i32 }; // where the slide-in is now
    SetWindowPos(hw, null_mut(), x, y + rise, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    if !glass {
        SetWindowRgn(hw, CreateRoundRectRgn(0, 0, w + 1, h + 1, rr(16), rr(16)), 1);
    }
    InvalidateRect(hw, null(), 0);
}

/// Moves the just opened menu next to another monitor's bar and centres it on screen x `cx` (in that monitor's real
/// pixels): a right click on that bar opens its menu over the click, the way a right click on the primary bar does.
pub(crate) fn move_menu(cx: i32, bar: HWND, top: bool) {
    if is_open(Kind::Menu) {
        unsafe { at_bar(bar, |b| place_menu(cx, b, top)) };
    }
}

unsafe fn place_menu(cx: i32, bar: RECT, top: bool) {
    let (w, h) = (sc(size(Kind::Menu).0), sc(size(Kind::Menu).1));
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    let (lo, hi, mtop) = if GetMonitorInfoW(MonitorFromRect(&bar, MONITOR_DEFAULTTONEAREST), &mut mi) != 0 {
        (mi.rcMonitor.left, mi.rcMonitor.right, mi.rcMonitor.top)
    } else {
        (bar.left, bar.right, bar.top)
    };
    let x = (cx - w / 2).min(hi - w - sc(8)).max(lo + sc(8));
    let y = if top { bar.bottom + sc(8) } else { bar.top - sc(8) - h }.max(mtop + sc(8));
    FIN.set((x, y));
    FIN_TOP.set(top);
    settle(x, y, w, h);
}

/// Preserve the monitor and the edge the flyout was attached to, including during its slide-in.
unsafe fn resize_state_panel(hw: HWND, k: Kind) {
    let (w, h) = (sc(size(k).0), sc(size(k).1));
    let mut r: RECT = zeroed();
    if GetClientRect(hw, &mut r) == 0 || (r.right, r.bottom) == (w, h) { return; }
    let (x, y) = FIN.get();
    let y = if FIN_TOP.get() { y } else { y + r.bottom - h };
    FIN.set((x, y));
    // the glass does not rise as it fades in, and cuts its own corners (liquid.rs)
    let offset = if crate::mac() || !winrust_common::motion::enabled() { 0 } else { ((1.0 - opening_opacity(now_ms())) * sc(14) as f32) as i32 };
    SetWindowPos(hw, null_mut(), x, y + offset, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    if !crate::mac() {
        SetWindowRgn(hw, CreateRoundRectRgn(0, 0, w + 1, h + 1, rr(16), rr(16)), 1);
    }
}

unsafe fn begin_state_reads(hw: HWND, k: Kind) {
    if !matches!(k, Kind::Quick | Kind::Wifi | Kind::Bt) {
        return;
    }
    READ_GENERATION.set(READ_GENERATION.get() + 1);
    READ_TARGET.store(hw as isize, Relaxed);
    SCAN_NETWORKS.set(k == Kind::Wifi);
    NET_READ.with_borrow_mut(|slot| slot.set_requested(matches!(k, Kind::Quick | Kind::Wifi)));
    QUICK_READ.with_borrow_mut(|slot| slot.set_requested(k == Kind::Quick));
    BRIGHT_READ.with_borrow_mut(|slot| slot.set_requested(k == Kind::Quick));
    BT_READ.with_borrow_mut(|slot| slot.set_requested(k == Kind::Bt));
    deliver_reads(hw, k);
}

pub fn toggle(k: Kind) {
    if k == Kind::Cal && CAL_MINI.replace(false) && FLY.get() == Some(Kind::Cal) {
        close(); // the island's month is open: the bar's clock asks for the whole calendar instead
    }
    open_panel(k, None);
}

/// The calendar as the month alone (no reminders, no notifications), centred under screen x `cx` with its top at screen
/// y `top`: a click on the island's date opens it, and a second one closes it.
pub(crate) fn toggle_month(cx: i32, top: i32) {
    if month_only() && unsafe { IsWindow(FH.get()) } != 0 {
        return close();
    }
    if is_open(Kind::Cal) {
        close(); // the whole calendar, from the bar's clock: the month takes its place
    }
    CAL_MINI.set(true);
    open_panel(Kind::Cal, None);
    if !is_open(Kind::Cal) {
        CAL_MINI.set(false);
        return;
    }
    unsafe {
        at_main_bar(|mon, sys_mon| {
            let cx = map_coord(cx, sys_mon[0], sys_mon[2], mon[0], mon[2]);
            let top = map_coord(top, sys_mon[1], sys_mon[3], mon[1], mon[3]);
            let w = sc(size(Kind::Cal).0);
            let x = (cx - w / 2).min(mon[2] - w - sc(8)).max(mon[0] + sc(8));
            FIN.set((x, top));
            FIN_TOP.set(true);
            let rise = if crate::mac() || !winrust_common::motion::enabled() { 0 } else { sc(14) };
            SetWindowPos(FH.get(), null_mut(), x, top + rise, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        });
    }
}

/// A standalone preview has no sign-in scan. Prepare the hidden flyout in
/// parallel with that scan, but always finish loading before its first paint.
pub fn preview_start(mut catalog: Option<std::thread::JoinHandle<()>>) {
    if catalog.is_none() { load_apps(); }
    if crate::mac() {
        // Glass sizes the window by its favorites, which need the catalog.
        if let Some(job) = catalog.take() { job.join().unwrap(); }
    }
    open_panel(Kind::Start, catalog);
}

/// Screen x of a horizontal flyout (`w` px wide) anchored to a bar at `[bar_x, bar_x + bar_w)` on a screen `sw` px wide.
/// Right-side flyouts (Quick, Wi-Fi, Calendar) align to the bar's right edge, left-aligned Start aligns to its left edge,
/// and centered Start aligns to the bar's center — covering full-width bars, floating docks, Oxid, and content-fitted bars.
fn flyout_x(k: Kind, w: i32, sw: i32, bar_x: i32, bar_w: i32, start_left: bool, menu_x: i32, margin: i32) -> i32 {
    let hi = sw - w - margin;
    let raw = match k {
        Kind::Start if start_left => bar_x,
        Kind::Start => bar_x + (bar_w - w) / 2,
        Kind::Menu => menu_x,
        Kind::Quick | Kind::Wifi | Kind::Bt | Kind::Cal => bar_x + bar_w - w,
    };
    raw.min(hi).max(margin)
}

fn open_panel(k: Kind, catalog: Option<std::thread::JoinHandle<()>>) {
    // The panel counts as open only while its window is alive: Alt+F4 (or anything else destroying the window behind our
    // back) leaves the state saying "open", and then every Win press would only "close" a dead window and never open a new
    // one — the button looks dead until the bar restarts.
    if FLY.get() == Some(k) && unsafe { IsWindow(FH.get()) } != 0 {
        return close();
    }
    // No debounce here: a Win press right after the panel closed (or while it is still fading out) must open it. The bar is
    // WS_EX_NOACTIVATE, so the click that closes the panel never comes back as a second toggle of its own.
    close();
    crate::liquid::note("open: start");
    unsafe {
        HV.with_borrow_mut(|m| m.retain(|k, _| *k < 1_000_000)); // flyout keys are >= 1_000_000: no stale glow from the last panel
        CTX.set(None);
        ime::reset();
        QUERY.set(String::new());
        QUERY_GEN.set(QUERY_GEN.get().wrapping_add(1));
        SELALL.set(false);
        SCROLL.set(0);
        SCROLL_Y.set(0);
        SEL.set(0);
        CHOSEN.set(false);
        PASS.set(None);
        NOTE.set(String::new());
        CONFIRM.set(-1);
        OVER.set(None);
        if k == Kind::Cal {
            let t = display_now();
            CAL.set((t.wYear as i32, t.wMonth as i32));
        }
        SELDAY.set((0, 0, 0)); // each opening starts on today
        REM_TEXT.set(String::new());
        REM_PAST.set(false);
        match k {
            Kind::Wifi => {
                // Until the first reply, do not offer an adapter/network from a previous opening.
                NETS.set(Vec::new());
                CONN.set(None);
                NO_ACCESS.set(false);
                NET_READY.set(false);
            }
            Kind::Bt => {
                BT_DEVS.set(Vec::new());
                BT_READY.set(false);
                BT_BUSY.set(None);
                BT_ON.set(crate::quick::bluetooth());
                if let Ok(mut n) = BT_NOTE.lock() {
                    *n = None;
                }
            }
            Kind::Quick => {
                read_volume();
                // a refusal that came back after the last panel closed is old news: do not open Settings for it now
                crate::quick::take_radio_denied();
                crate::quick::refresh();
            }
            Kind::Cal => crate::notif::refresh(),
            Kind::Start => {
                pinned_load(); // the search card (rs-launcher) can add to this list from another process
                close_pin_group(null_mut(), false);
                cancel_pin_drag(false);
                let empty = lock_apps().is_empty();
                let stale = now_ms().saturating_sub(LAST_APPS_LOAD.load(Relaxed)) >= 60_000;
                if catalog.is_none() && (empty || stale) {
                    // refresh at most once a minute, never blocking Start open and not while it slides in
                    std::thread::spawn(move || {
                        if !empty {
                            std::thread::sleep(std::time::Duration::from_millis(400));
                        }
                        load_apps();
                    });
                }
            }
            _ => {}
        }
        crate::liquid::note("open: state read");
        let (sys_bx, sys_bw) = crate::bar_x_w();
        let quiet = PREVIEW.load(Relaxed) && crate::liquid::PICTURE.get().is_some(); // drawn into a picture, not shown
        let class = wide("topbar_fly");
        // the macOS style: glass, so not layered (DWM blurs only behind plain windows), and no fade: it is there at once
        let glass = crate::mac();
        // with Windows' animation effects off the flyout is there opaque at its place at once
        let animate = !glass && winrust_common::motion::enabled();
        // Compute geometry and create the flyout in PER_MONITOR_AWARE_V2 at the main bar monitor's live DPI:
        // topbar is system-DPI-aware, so after a live display-scale change barmon::rect() is virtualized while
        // the flyout window itself runs in physical pixels at the new DPI.
        let hw = at_main_bar(|mon, sys_mon| {
            let [ml, mt, mr, mb] = mon;
            let (sw, sh) = (mr - ml, mb - mt);
            let bh = bar_h();
            let bar_top_y = if at_top() { mt } else { mb - bh - dock_gap() };
            let room = if vert() { sh - sc(16) } else if at_top() { sh - bh - sc(16) } else { bar_top_y - mt - sc(16) };
            BAR_ROOM.set(room.max(1));
            let (w, h) = size(k);
            let (w, h) = (sc(w), sc(h));
            let x = if vert() {
                if i18n::style::side() == i18n::style::Side::Left { ml + bh + sc(8) } else { mr - bh - sc(8) - w }
            } else {
                let bx = map_coord(sys_bx, sys_mon[0], sys_mon[2], ml, mr);
                let br = map_coord(sys_bx + sys_bw, sys_mon[0], sys_mon[2], ml, mr);
                let bw = (br - bx).max(1);
                let menu_x = map_coord(MENU_X.get(), sys_mon[0], sys_mon[2], ml, mr) - w / 2;
                ml + flyout_x(k, w, sw, bx - ml, bw, i18n::style::start_left() || i18n::style::align_left(), menu_x - ml, sc(8))
            };
            // min/max, not clamp: a page taller than the screen (the bar page at 150 %) made clamp panic and the menu never
            // showed on a side bar (#271)
            let fy = if vert() && k == Kind::Menu {
                let menu_y = map_coord(MENU_X.get(), sys_mon[1], sys_mon[3], mt, mb);
                (menu_y - h / 2).min(mb - h - sc(8)).max(mt + sc(8))
            } else if vert() {
                (mb - sc(8) - h).max(mt + sc(8))
            } else if at_top() {
                mt + bh + sc(8)
            } else {
                (bar_top_y - sc(8) - h).max(mt + sc(8))
            };
            let hw = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | if glass { 0 } else { WS_EX_LAYERED }, class.as_ptr(), null(), WS_POPUP, x, if animate { fy + sc(14) } else { fy }, w, h, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            if hw.is_null() { return null_mut(); }
            if quiet {
                // nothing of it is on screen: the pointer and its wheel go to what is under it
                SetWindowLongPtrW(hw, GWL_EXSTYLE, GetWindowLongPtrW(hw, GWL_EXSTYLE) | (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize);
            }
            if glass {
                crate::mac_glass(hw); // also tells Windows not to round the window: the glass has its own corners
            } else {
                SetLayeredWindowAttributes(hw, 0, if animate { 0 } else { 255 }, LWA_ALPHA); // starts invisible, anim_step fades it in
            }
            if k == Kind::Start {
                // accept file drops (an app dragged onto the panel is added to Start); the bar may be elevated, so lift UIPI for them
                DragAcceptFiles(hw, 1);
                for m in [WM_DROPFILES, 0x49 /* WM_COPYGLOBALDATA */, WM_COPYDATA] {
                    ChangeWindowMessageFilterEx(hw, m, MSGFLT_ALLOW, null_mut());
                }
                START_HW.store(hw as isize, Relaxed);
                if catalog.is_none() {
                    drain_ready_icons(); // absorb icons pre-warmed at startup before the first paint
                    enqueue_missing_icons();
                }
            }
            FIN.set((x, fy));
            FIN_TOP.set(at_top());
            T0.set(now_ms());
            ICON_WAIT.set(false);
            if !glass {
                SetWindowRgn(hw, CreateRoundRectRgn(0, 0, w + 1, h + 1, rr(16), rr(16)), 1);
            }
            FH.set(hw);
            FLY.set(Some(k));
            a11y::init(hw);
            if k == Kind::Start {
                start_changed();
            }
            begin_state_reads(hw, k);
            hw
        });
        if hw.is_null() { return; }
        crate::liquid::note("open: window made");
        ShowWindow(hw, SW_SHOW);
        crate::liquid::note("open: shown");
        if let Some(job) = catalog {
            job.join().unwrap();
            drain_ready_icons();
            enqueue_missing_icons();
            T0.set(now_ms()); // start the fade with the complete list
        }
        if k == Kind::Start || glass {
            // The fade changes only opacity and position. Draw Start before it begins.
            // Glass: a layered window gets no paint message for being shown, so every panel but Start stayed empty
            // until its once-a-second refresh came round: up to a second of nothing after the click.
            RedrawWindow(hw, null(), null_mut(), RDW_INVALIDATE | RDW_UPDATENOW);
        }
        if !quiet {
            force_fg(hw);
        }
        crate::liquid::note("open: focused");
        if matches!(k, Kind::Quick | Kind::Wifi | Kind::Bt | Kind::Cal) {
            SetTimer(hw, 1, 1000, None);
        }
        if animate || glass {
            SetTimer(hw, 3, 15, None);
        }
    }
}

// ---------- actions ----------

unsafe fn slide(a: Act, x: i32, rect: RECT) -> bool {
    let (left, len) = (rect.left + sc(8), rect.right - rect.left - sc(16 + SL_PCT_W));
    if a == Act::VolSlide {
        let (_, write) = crate::slider::volume_at(VOL.get().0, x, left, len);
        if let Some(v) = write {
            set_volume(v);
            return true;
        }
        false
    } else {
        // the screen follows the drag, not only the release: write each level the pointer passes (#558)
        let (v, write) = crate::slider::brightness_at(BRIGHT.get(), x, left, len);
        BRIGHT.set(v);
        if let Some(v) = write {
            set_brightness(v);
            return true;
        }
        false
    }
}

// Keep plain and elevated Enter on the same result, including the initial favourites view.
fn enter_target(hw: HWND) -> Act {
    // Plain and elevated Enter share the same live hover / keyboard / default target.
    let (pointer_inside, act) = unsafe { pointer_target(hw) };
    let first_favorite = if QUERY.with_borrow(|q| q.is_empty()) && fav_on() {
        favorites().first().copied()
    } else {
        None
    };
    let hover = act.and_then(|act| match act {
        Act::App(i) => Some(EnterHover::App(i)),
        Act::Fav(i) => Some(EnterHover::Favorite(i)),
        _ => None,
    });
    match enter_choice(pointer_inside, hover, CHOSEN.get(), SEL.get(), first_favorite) {
        EnterTarget::Row(i) => Act::App(i),
        EnterTarget::Favorite(i) => Act::Fav(i),
    }
}

/// Resolve the live pointer against Start, not the last WM_MOUSEMOVE (the window may not have received one).
unsafe fn pointer_target(hw: HWND) -> (bool, Option<Act>) {
    let mut pt: POINT = zeroed();
    if GetCursorPos(&mut pt) == 0 || WindowFromPoint(pt) != hw {
        return (false, None);
    }
    if ScreenToClient(hw, &mut pt) == 0 {
        return (false, None);
    }
    (true, act_at(Kind::Start, pt.x, pt.y).map(|(_, act)| act))
}

/// Starts the i-th app of the filtered Start list and counts the launch (search ranks by it). false = no such row.
unsafe fn launch(i: usize) -> bool {
    let Some(app) = filtered().get(i).and_then(|&ai| lock_apps().get(ai).cloned()) else { return false };
    if let Some(g) = app.path_str.strip_prefix(GROUP) {
        let mut open = lock_open_group();
        *open = if *open == g { String::new() } else { g.to_string() };
        drop(open);
        OPEN_GROUP_GEN.set(OPEN_GROUP_GEN.get().wrapping_add(1));
        if !crate::mac() {
            clamp_start_scroll(size(Kind::Start).0);
        }
        InvalidateRect(FH.get(), null(), 0);
        return false; // the panel stays
    }
    note_windows_recent_launch(&app);
    if app.is_store {
        bump_name(&app.name); // open() counts only .lnk files
    }
    open(&app.path);
    true
}

unsafe fn run_act(a: Act, rect: RECT, x: i32) {

    match a {
        Act::VolSlide | Act::BrightSlide => {
            if a == Act::BrightSlide {
                BRIGHT_READ.with_borrow_mut(ReadSlot::invalidate);
            } else {
                read_volume();
            }
            DRAG.set(if a == Act::VolSlide { 1 } else { 2 });
            SetCapture(FH.get());
            slide(a, x, rect);
        }
        Act::WifiMore => toggle(Kind::Wifi),
        Act::BtMore => toggle(Kind::Bt),
        Act::BtSwitch => match BT_ON.get().or_else(crate::quick::bluetooth) {
            Some(on) => {
                let next = !on;
                BT_ON.set(Some(next));
                NOTE.set(String::new());
                if next {
                    BT_READY.set(false);
                } else {
                    BT_DEVS.set(Vec::new());
                    BT_BUSY.set(None);
                }
                crate::quick::set(false, next);
                resize_state_panel(FH.get(), Kind::Bt);
                InvalidateRect(FH.get(), null(), 0);
            }
            None => {
                crate::quick::refresh();
                open(&wide("ms-settings:bluetooth"));
                close();
            }
        },
        Act::BtScan => {
            BT_SCAN_SPIN.set(now_ms());
            bt_devices_changed();
            InvalidateRect(FH.get(), null(), 0);
        }
        Act::BtDev(i) => {
            let dev = BT_DEVS.with_borrow(|d| d.get(i).cloned());
            if let Some(d) = dev.filter(|d| !d.connected) && BT_BUSY.with_borrow(|b| b.as_ref().is_none_or(|(id, _, _)| *id != d.id)) {
                bt_toggle_conn(d, true);
                InvalidateRect(FH.get(), null(), 0);
            }
        }
        Act::BtOff(i) => {
            let dev = BT_DEVS.with_borrow(|d| d.get(i).cloned());
            if let Some(d) = dev.filter(|d| d.connected) && BT_BUSY.with_borrow(|b| b.as_ref().is_none_or(|(id, _, _)| *id != d.id)) {
                bt_toggle_conn(d, false);
                InvalidateRect(FH.get(), null(), 0);
            }
        }
        Act::WifiScan => {
            SCAN_SPIN.set(now_ms());
            SCAN_NETWORKS.set(true);
            NET_READ.with_borrow_mut(ReadSlot::request);
            deliver_reads(FH.get(), Kind::Wifi); // the 1 s timer then shows what the scan finds
            InvalidateRect(FH.get(), null(), 0);
        }
        Act::WifiSwitch => wifi_radio(WIFI.get() < 0 && NETS.with_borrow(|n| n.is_empty())),
        Act::Tile(i) => match i {
            0 => wifi_radio(WIFI.get() < 0),
            5 => {
                close();
                keys(&[VK_LWIN, VK_CONTROL, b'L' as u16]); // live captions
            }
            1 => match crate::quick::bluetooth() {
                Some(on) => crate::quick::set(false, !on),
                None => {
                    // no answer from the radio list (still reading, or Windows hides it from us): do not sit silent, show Windows' page
                    crate::quick::refresh();
                    NOTE.set(t!("Нет данных о Bluetooth, открываю параметры", "No Bluetooth state, opening Settings", ja: "Bluetooth の状態を取得できません。設定を開きます", pt: "Sem estado do Bluetooth, abrindo as Configurações", zh: "无法获取蓝牙状态，正在打开设置", es: "Sin estado de Bluetooth; abriendo Configuración", de: "Kein Bluetooth-Status, Einstellungen werden geöffnet", fr: "État Bluetooth indisponible, ouverture des Paramètres", tr: "Bluetooth durumu alınamadı, Ayarlar açılıyor", tw: "無法取得藍牙狀態，正在開啟設定").into());
                    open(&wide("ms-settings:bluetooth"));
                    close();
                }
            },
            2 => {
                NET_READ.with_borrow_mut(ReadSlot::invalidate);
                crate::quick::set(true, !crate::quick::airplane().unwrap_or(false));
            }
            3 => {
                let mut pt: POINT = zeroed();
                GetCursorPos(&mut pt);
                let (nar, mag) = (crate::quick::running("Narrator.exe"), crate::quick::running("Magnify.exe"));
                let (sticky, filter) = (crate::quick::sticky_keys(), crate::quick::filter_keys());
                let items = vec![
                    MItem::new(t!("Экранный диктор", "Narrator", ja: "ナレーター", pt: "Narrador", zh: "讲述人", es: "Narrador", de: "Sprachausgabe", fr: "Narrateur", tr: "Ekran Okuyucusu", tw: "朗讀程式")).hint("Win+Ctrl+Enter").on(nar),
                    MItem::new(t!("Экранная лупа", "Magnifier", ja: "拡大鏡", pt: "Lupa", zh: "放大镜", es: "Lupa", de: "Bildschirmlupe", fr: "Loupe", tr: "Büyüteç", tw: "放大鏡")).hint("Win +/Esc").on(mag),
                    MItem::new(t!("Залипание клавиш", "Sticky keys", ja: "固定キー機能", pt: "Teclas de Aderência", zh: "粘滞键", es: "Teclas especiales", de: "Einrastfunktion", fr: "Touches rémanentes", tr: "Yapışkan Tuşlar", tw: "相黏鍵")).on(sticky).sep(),
                    MItem::new(t!("Фильтрация ввода", "Filter keys", ja: "フィルター キー機能", pt: "Teclas de Filtro", zh: "筛选键", es: "Teclas filtro", de: "Anschlagverzögerung", fr: "Touches filtres", tr: "Filtre Tuşları", tw: "篩選鍵")).on(filter),
                ];
                menu(pt.x, None, items, move |i| match i {
                    0 => keys(&[VK_LWIN, VK_CONTROL, VK_RETURN]),
                    1 => keys(if mag { &[VK_LWIN, VK_ESCAPE] } else { &[VK_LWIN, VK_OEM_PLUS] }),
                    2 => crate::quick::set_keys(false, !sticky),
                    _ => crate::quick::set_keys(true, !filter),
                });
            }
            4 => {
                crate::quick::set_energy_saver(!crate::quick::energy_saver());
                quick_changed();
            }
            6 => match crate::quick::hotspot() {
                Some(on) => crate::quick::set_hotspot(!on),
                None => {
                    NOTE.set(t!("Нет подключения к интернету для раздачи, открываю параметры", "No internet connection to share, opening Settings", ja: "共有できるインターネット接続がありません。設定を開きます", pt: "Sem conexão com a internet para compartilhar, abrindo as Configurações", zh: "没有可共享的互联网连接，正在打开设置", es: "No hay conexión a internet para compartir, abriendo Configuración", de: "Keine Internetverbindung zum Teilen, Einstellungen werden geöffnet", fr: "Aucune connexion Internet à partager, ouverture des Paramètres", tr: "Paylaşılacak internet bağlantısı yok, Ayarlar açılıyor", tw: "沒有可分享的網際網路連線，正在開啟設定").into());
                    open(&wide("ms-settings:network-mobilehotspot"));
                    close();
                }
            },
            7 => {
                if !crate::quick::set_night_light(!crate::quick::night_light().unwrap_or(false)) {
                    open(&wide("ms-settings:nightlight")); // no state of its own yet (never set up) or an unknown layout
                    close();
                } else {
                    quick_changed();
                }
            }
            8 => {
                close();
                let _ = std::process::Command::new("DisplaySwitch.exe").spawn(); // Win+P's own panel; it needs no Explorer
            }
            9 => {
                if !crate::quick::toggle_vpn() {
                    NOTE.set(t!("VPN не настроен, открываю параметры", "No VPN set up, opening Settings", ja: "VPN が設定されていません。設定を開きます", pt: "Nenhuma VPN configurada, abrindo Configurações", zh: "未设置 VPN，正在打开设置", es: "No hay ninguna VPN configurada, abriendo Configuración", de: "Kein VPN eingerichtet, Einstellungen werden geöffnet", fr: "Aucun VPN configuré, ouverture des Paramètres", tr: "VPN ayarlanmamış, Ayarlar açılıyor", tw: "未設定 VPN，正在開啟設定").into());
                    open(&wide("ms-settings:network-vpn"));
                    close();
                }
            }
            _ => {}
        },
        Act::NightMenu => {
            let mut pt: POINT = zeroed();
            GetCursorPos(&mut pt);
            let now = if crate::quick::night_light() == Some(true) { crate::quick::night_kelvin() } else { 0 };
            let mut items = vec![MItem::new(t!("Выкл.", "Off", ja: "オフ", pt: "Desligado", zh: "关", es: "Desactivado", de: "Aus", fr: "Désactivé", tr: "Kapalı", tw: "關閉")).on(now == 0)];
            items.extend(crate::quick::NIGHT_STEPS.iter().map(|&k| MItem::new(night_step_label(k)).on(now == k)));
            items[1].sep = true;
            // WinRust Settings takes a moment to switch it: not on the panel's thread
            menu(pt.x, None, items, |i| {
                let k = i.checked_sub(1).and_then(|i| crate::quick::NIGHT_STEPS.get(i).copied()).unwrap_or(0);
                std::thread::spawn(move || crate::quick::set_night_kelvin(k));
            });
        }
        Act::VpnQuit => crate::quick::quit_vpn(),
        Act::VpnApp => {
            match crate::quick::vpn_app() {
                Some(p) => {
                    open(&wide(&p.to_string_lossy()));
                    focus_when_shown("Mullvad VPN");
                }
                None => open(&wide("ms-settings:network-vpn")),
            }
            close();
        }
        Act::Media(j) => {
            if crate::quick::MEDIA.lock().unwrap().is_some() {
                crate::quick::media(j);
            }
        }
        Act::Mute => toggle_mute(),
        Act::Mixer => {
            close();
            // Windows' own mixer (SndVol.exe): it opens at once, needs no Explorer, and the bar keeps nothing running for it;
            // Settings' Volume mixer page takes seconds
            let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()));
            let _ = Command::new(windows.join(r"System32\SndVol.exe")).creation_flags(NO_WINDOW).spawn();
        }
        Act::Outputs => output_menu(true),
        Act::Menu(i) => pick_menu(i as usize),
        Act::MenuClose(i) => {
            close();
            MHEAD_ACT.take();
            if let Some(shut) = MCLOSE.take() {
                shut(i as usize);
            }
        }
        Act::MenuHead => {
            close_now(); // drop the menu at once so its fade does not sit over what the header opens (#713)
            MCLOSE.take();
            if let Some(act) = MHEAD_ACT.take() {
                act();
            }
        }
        Act::Settings(u) => {
            open(&wide(u));
            close();
        }
        Act::Keyboard => touch_keyboard(), // the panel stays open: the keys go to its search field
        Act::Link(i) => {
            link_go(i as usize);
            close();
        }
        Act::Store => {
            if open_store() {
                close();
            } else {
                note(t!("Магазин модов работает вместе с поиском rust-search: установите его в WinRust", "The mod store comes with rust-search: install it from WinRust", ja: "MOD ストアは rust-search と一緒に動作します: WinRust でインストールしてください", pt: "A loja de mods vem com o rust-search: instale-o pela WinRust", zh: "模组商店需要 rust-search：请在 WinRust 中安装", es: "La tienda de mods viene con rust-search: instálalo desde WinRust", de: "Der Mod-Store gehört zu rust-search: Installieren Sie es über WinRust", fr: "La boutique de mods est fournie avec rust-search : installez-le depuis WinRust", tr: "Mod mağazası rust-search ile gelir; WinRust üzerinden yükle", tw: "模組商店隨附於 rust-search：請從 WinRust 安裝"));
            }
        }
        Act::CalPrev | Act::CalNext => {
            let (mut y, mut m) = CAL.get();
            m += if a == Act::CalNext { 1 } else { -1 };
            (y, m) = if m < 1 { (y - 1, 12) } else if m > 12 { (y + 1, 1) } else { (y, m) };
            CAL.set((y, m));
        }
        Act::Note(id) => crate::notif::dismiss(id),
        Act::NoteOpen(id) => crate::notif::open(id),
        Act::NoteClear => crate::notif::clear(),
        Act::CalToday => {
            let t = display_now();
            CAL.set((t.wYear as i32, t.wMonth as i32));
            SELDAY.set((0, 0, 0));
        }
        Act::CalDay(d) => {
            let (y, m) = CAL.get();
            SELDAY.set((y, m, d));
        }
        Act::RemAdd => {
            REM_PAST.set(false);
            rem_commit();
        }
        Act::RemDel(i) => {
            if let Some(r) = crate::rem::on_day(pick_day()).get(i) {
                crate::rem::remove(r);
            }
        }
        Act::Net(i) => {
            let n = NETS.with_borrow(|n| n.get(i).map(|n| (n.connected, n.profile.clone(), n.auth, n.secure, n.ssid.clone(), n.g)));
            let Some((connected, profile, auth, secure, ssid, iface)) = n else { return };
            if connected {
                // the card is information; its Disconnect button is the action
            } else if let Some(p) = profile {
                wifi_connect(&p, &iface);
                start_connecting(&ssid);
            } else if !secure {
                NETS.with_borrow(|l| wifi_join(&l[i], ""));
            } else if matches!(auth, 4 | 7 | 8 | 9) {
                PASS.set(Some((i, String::new())));
            } else {
                open(&wide("ms-settings:network-wifi"));
                close();
            }
        }
        Act::NetOff => {
            for_each_wlan(|h, g| _ = WlanDisconnect(h, g, null()));
            CONNECTING.set(None);
            NOTE.set(t!("Отключено", "Disconnected", ja: "切断", pt: "Desconectado", zh: "已断开", es: "Desconectado", de: "Getrennt", fr: "Déconnecté", tr: "Bağlı değil", tw: "已中斷連線").into());
            networks_changed();
        }
        Act::Ctx(j) => {
            let Some((ssid, ..)) = CTX.take() else { return };
            match ctx_items(&ssid).get(j as usize).map(|i| i.1) {
                Some(0) => {
                    if let Some(i) = NETS.with_borrow(|n| n.iter().position(|n| n.ssid == ssid)) {
                        run_act(Act::Net(i), rect, x);
                    }
                }
                Some(1) => run_act(Act::NetOff, rect, x),
                Some(2) => forget(&ssid),
                Some(3) => {
                    open(&wide("ms-settings:network-wifisettings"));
                    close();
                }
                _ => {}
            }
        }
        Act::App(i) => {
            if launch(i) {
                close();
            }
        }
        Act::Fav(ai) => {
            let Some(app) = APPS.lock().unwrap().get(ai).cloned() else { return };
            if app.is_store {
                bump_name(&app.name);
            }
            open(&app.path);
            close();
        }
        Act::PinGroupBackdrop | Act::PinGroupCard => {
            close_pin_group(FH.get(), true);
        }
        Act::PinGroupTitle => {
            start_group_rename(FH.get(), rect, x);
        }
        Act::PinItem(_) | Act::PinGroupMember(_) => {}
        // lock, sleep, hibernate, restart and shut down ask first (two buttons in place of the icons); nothing happens
        // before the red one is pressed
        Act::Power(p) if !crate::mac() => {
            CONFIRM.set(p as i32);
            OVER.set(None); // the question's buttons now sit where the icons were: no stale hover (and name hint) of the icon
            a11y::focus_confirm();
        }
        Act::PowerNo => {
            CONFIRM.set(-1);
            OVER.set(None);
            a11y::focus_input();
        }
        Act::Power(p) | Act::PowerGo(p) => {
            if a == Act::Power(p) && matches!(p, 2 | 3) && CONFIRM.get() != p as i32 {
                CONFIRM.set(p as i32); // the macOS style: the first click only arms it
                return;
            }
            close();
            match p {
                0 => {
                    let _ = Command::new("rundll32.exe").args(["user32.dll,LockWorkStation"]).creation_flags(NO_WINDOW).spawn();
                }
                1 => {
                    // on its own thread: the call returns only after wake-up
                    std::thread::spawn(sleep_now);
                }
                // the macOS style with a Windows update waiting: the buttons say "Update and ...", and do that
                2 if update_at_power() && crate::mac::power_with_update(true) => {}
                3 if update_at_power() && crate::mac::power_with_update(false) => {}
                2 => {
                    let args = winrust_common::power::Action::Restart.shutdown_args().unwrap_or(&["/r", "/t", "0"]);
                    let _ = Command::new("shutdown").args(args).creation_flags(NO_WINDOW).spawn();
                }
                4 => {
                    let _ = Command::new("shutdown").arg("/h").creation_flags(NO_WINDOW).spawn();
                }
                _ => {
                    let args = winrust_common::power::Action::ShutDown.shutdown_args().unwrap_or(&["/s", "/t", "0"]);
                    let _ = Command::new("shutdown").args(args).creation_flags(NO_WINDOW).spawn();
                }
            }
        }
    }
}

pub use winrust_common::power::sleep_now;

/// Start's restart and shut down buttons finish a waiting Windows update on the way (the macOS style).
fn update_at_power() -> bool {
    crate::mac() && crate::mac::update_waits()
}

#[derive(Clone, Copy)]
struct QuickState {
    access: bool,
    saver: bool,
    night_light: Option<bool>,
    night_k: u32, // the own filter's strength, 0 when off
}

impl QuickState {
    fn read() -> Self {
        use crate::quick;
        Self {
            access: quick::accessibility_on(),
            saver: quick::energy_saver(),
            night_light: quick::night_light(),
            night_k: quick::night_kelvin(),
        }
    }
}

// ---------- window proc ----------

unsafe fn query_changed(hw: HWND) {
    close_pin_group(hw, false);
    cancel_pin_drag(true);
    QUERY_GEN.set(QUERY_GEN.get().wrapping_add(1));
    SCROLL.set(0);
    SCROLL_Y.set(0);
    SEL.set(0);
    a11y::focus_input(); // typing: the screen reader's focus is the search field
    find_loose_exes(hw);
}

/// The panel's messages run at the scale of the monitor it is on (it is per-monitor aware, see `open`).
unsafe extern "system" fn proc(hw: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hw);
    let scale = SCALE.replace(if dpi == 0 { SCALE.get() } else { dpi as f32 / 96.0 });
    let r = proc_at(hw, msg, wp, lp);
    SCALE.set(scale);
    r
}

unsafe fn proc_at(hw: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TIMER && wp == 3 {
        anim_step(hw); // also for the fading-out ghost window
        return 0;
    }
    if hw != FH.get() {
        return DefWindowProcW(hw, msg, wp, lp); // ghost or a window still being created
    }
    let Some(k) = FLY.get() else { return DefWindowProcW(hw, msg, wp, lp) };
    if k == Kind::Start && GROUP_RENAME.with_borrow(|r| r.is_none())
        && let Some(result) = ime::message(hw, msg, wp, lp)
    {
        return result;
    }
    let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16 & 0xffff) as i16 as i32);
    match msg {
        msg if msg == winrust_common::fg::WM_FORCE => {
            winrust_common::fg::take_foreground(hw);
            return 0;
        }
        READS_READY => deliver_reads(hw, k),
        WIFI_CHANGED if matches!(k, Kind::Quick | Kind::Wifi) => networks_changed(),
        BT_CHANGED if k == Kind::Bt => bt_devices_changed(),
        BRIGHTNESS_CHANGED if k == Kind::Quick => {
            BRIGHT_READ.with_borrow_mut(ReadSlot::refresh);
            deliver_reads(hw, k);
        }
        RADIOS_CHANGED if matches!(k, Kind::Quick | Kind::Bt) => {
            if crate::quick::take_radio_denied() {
                // the radio refused the switch, it was not lost: say so and show the page that holds the setting
                NOTE.set(t!("Windows не разрешает приложениям управлять радио, открываю параметры", "Windows does not let apps control radios, opening Settings", ja: "Windows がアプリによる無線の操作を許可していません。設定を開きます", pt: "O Windows não permite que aplicativos controlem os rádios, abrindo as Configurações", zh: "Windows 不允许应用控制无线电，正在打开设置", es: "Windows no permite que las aplicaciones controlen las radios; abriendo Configuración", de: "Windows lässt Apps die Funkgeräte nicht steuern, Einstellungen werden geöffnet", fr: "Windows n’autorise pas les applications à contrôler les radios, ouverture des Paramètres", tr: "Windows uygulamaların telsizleri denetlemesine izin vermiyor, Ayarlar açılıyor", tw: "Windows 不允許應用程式控制無線電，正在開啟設定").into());
                open(&wide("ms-settings:privacy-radios"));
                close();
                return 0;
            }
            if k == Kind::Bt {
                bt_devices_changed();
            }
            resize_state_panel(hw, k);
            InvalidateRect(hw, null(), 0);
        }
        WM_PAINT => paint(hw, k),
        WM_GETOBJECT => {
            if let Some(r) = a11y::get_object(wp, lp) {
                return r;
            }
            DefWindowProcW(hw, msg, wp, lp);
        }
        a11y::WM_A11Y => {
            a11y::on_a11y(hw, wp, lp);
        }
        WM_SETFOCUS => {
            a11y::window_focus(true);
            DefWindowProcW(hw, msg, wp, lp);
        }
        WM_KILLFOCUS => {
            a11y::window_focus(false);
            DefWindowProcW(hw, msg, wp, lp);
        }
        WM_ERASEBKGND => return 1,
        WM_APP_ICON => {
            if !ICON_WAIT.replace(true) {
                SetTimer(hw, ICON_TIMER, 60, None);
            }
        }
        WM_TIMER if wp == ICON_TIMER => {
            KillTimer(hw, ICON_TIMER);
            ICON_WAIT.set(false);
            if drain_ready_icons() {
                InvalidateRect(hw, null(), 0);
            }
        }
        WM_APP_APPS => {
            InvalidateRect(hw, null(), 0);
        }
        WM_ACTIVATE if wp & 0xffff == 0 && !PREVIEW.load(Relaxed) => {
            // A file drag that began elsewhere (desktop icon, folder window) deactivates this panel with the button still
            // down: keep Start open so the drop can land on it, and close once the button is up (timer 6).
            if k == Kind::Start && OPEN_PIN_GROUP.get().is_none() && GetAsyncKeyState(VK_LBUTTON as i32) < 0 {
                SetTimer(hw, 6, 150, None);
            } else if crate::run::suppressing_stock_start()
                && (crate::run::is_stock_start(GetForegroundWindow()) || now_ms().saturating_sub(T0.get()) < 200)
            {
                RECLAIM_TRIES.set(8);
                SetTimer(hw, 7, 15, None);
            } else {
                DEACT.set((Some(k), now_ms()));
                close();
            }
        }
        WM_TIMER if wp == 6 => {
            if GetAsyncKeyState(VK_LBUTTON as i32) >= 0 {
                KillTimer(hw, 6);
                if GetForegroundWindow() != hw {
                    close();
                }
            }
        }
        WM_TIMER if wp == 7 => {
            if FLY.get() != Some(k) || FH.get() != hw {
                KillTimer(hw, 7);
                RECLAIM_TRIES.set(0);
                return 0;
            }
            let fg = GetForegroundWindow();
            if fg == hw {
                KillTimer(hw, 7);
                RECLAIM_TRIES.set(0);
            } else if (crate::run::is_stock_start(fg) || now_ms().saturating_sub(T0.get()) < 200) && RECLAIM_TRIES.get() > 0 {
                RECLAIM_TRIES.set(RECLAIM_TRIES.get() - 1);
                force_fg(hw);
            } else {
                KillTimer(hw, 7);
                RECLAIM_TRIES.set(0);
                DEACT.set((Some(k), now_ms()));
                close();
            }
        }
        WM_DROPFILES => on_files(hw, wp as HDROP),
        WM_TIMER if wp == 2 => {
            InvalidateRect(hw, null(), 0);
        }
        WM_TIMER if wp == CARET_TIMER_ID => {
            CARET_ON.set(!CARET_ON.get());
            InvalidateRect(hw, null(), 0);
        }
        WM_TIMER => {
            if k == Kind::Cal {
                crate::notif::refresh();
            }
            if k == Kind::Quick {
                QUICK_READ.with_borrow_mut(ReadSlot::request);
            }
            if k == Kind::Wifi && PASS.with_borrow(|p| p.is_none()) {
                NET_READ.with_borrow_mut(ReadSlot::request);
            }
            if k == Kind::Bt {
                BT_READ.with_borrow_mut(ReadSlot::request);
            }
            if matches!(k, Kind::Quick | Kind::Wifi | Kind::Bt) {
                deliver_reads(hw, k);
            }
            InvalidateRect(hw, null(), 0);
        }
        WM_CAPTURECHANGED => {
            end_group_rename_drag();
            cancel_pin_drag(false);
            TILE_GRAB.set(None); // the button came up elsewhere: the tile must not stay stuck to the pointer
            InvalidateRect(hw, null(), 0);
        }
        WM_MOUSEMOVE => {
            handle_group_rename_move(hw, wp, x);
            if let Some((t, down, _)) = TILE_GRAB.get() {
                TILE_GRAB.set(Some((t, down, (x, y))));
                InvalidateRect(hw, null(), 0);
            }
            if let Some(mut d) = PIN_DRAG.get() {
                if (wp & 1) == 0 /* MK_LBUTTON */ {
                    PIN_DRAG.set(None);
                    if d.active {
                        finish_pin_drag(hw, d, x, y);
                    }
                } else {
                    d.cur = (x, y);
                    let started = !d.active && drag_crossed(d.down, d.cur);
                    if started {
                        d.active = true;
                    }
                    if d.active {
                        live_pin_drag(&mut d);
                    }
                    PIN_DRAG.set(Some(d));
                    if started {
                        SetCapture(hw); // after PIN_DRAG.set so synchronous WM_CAPTURECHANGED is never overwritten
                    }
                    if d.active {
                        InvalidateRect(hw, null(), 0);
                    }
                }
            }
            if DRAG.get() != 0 {
                let want = if DRAG.get() == 1 { Act::VolSlide } else { Act::BrightSlide };
                let changed = rects(k).into_iter().find(|(_, a)| *a == want).is_some_and(|(rc, a)| slide(a, x, rc));
                if changed {
                    InvalidateRect(hw, null(), 0);
                }
            } else if !PIN_DRAG.get().is_some_and(|d| d.active) && now_ms().saturating_sub(T0.get()) >= 220 {
                let o = act_at(k, x, y).map(|a| a.1);
                if OVER.replace(o) != o {
                    InvalidateRect(hw, null(), 0);
                }
            }
        }
        WM_LBUTTONDOWN => {
            let hit = act_at(k, x, y);
            if CTX.with_borrow(|c| c.is_some()) && !matches!(hit, Some((_, Act::Ctx(_)))) {
                CTX.set(None); // a click beside the open menu only closes it
            } else if let Some((rc, a)) = hit {
                // a tile acts when the button comes up: until then it may be a drag
                if let Act::Tile(i) = a {
                    TILE_GRAB.set(Some((i, (x, y), (x, y))));
                    SetCapture(hw);
                } else if let Act::PinItem(idx) = a {
                    PIN_DRAG.set(Some(PinDrag { src: PinDragSrc::Top(idx), down: (x, y), cur: (x, y), active: false, dirty: false }));
                } else if let Act::PinGroupMember(member) = a {
                    commit_group_rename(hw);
                    if let Some(og) = OPEN_PIN_GROUP.get() {
                        PIN_DRAG.set(Some(PinDrag { src: PinDragSrc::Member { group: og.idx, member }, down: (x, y), cur: (x, y), active: false, dirty: false }));
                    }
                } else {
                    run_act(a, rc, x);
                }
            }
            if FLY.get().is_some() {
                InvalidateRect(hw, null(), 0);
            }
        }
        WM_RBUTTONUP => {
            match (k, act_at(k, x, y)) {
                (Kind::Start, Some((_, Act::App(i)))) => app_menu(hw, i, x, y),
                (Kind::Start, Some((_, Act::Fav(ai)))) => app_menu_of(hw, ai, x, y), // a tile has the menu of its app
                (Kind::Start, Some((_, Act::PinItem(idx)))) => {
                    let path = lock_pins().items.get(idx).and_then(|it| match it {
                        crate::start_pins::StartItem::App(p) => Some(p.clone()),
                        crate::start_pins::StartItem::Group { .. } => None,
                    });
                    if let Some(path) = path {
                        app_menu_path(hw, &path, x, y);
                    }
                }
                (Kind::Start, Some((_, Act::PinGroupBackdrop))) => {
                    close_pin_group(hw, true);
                }
                (Kind::Start, Some((_, Act::PinGroupMember(m)))) => {
                    commit_group_rename(hw);
                    let path = OPEN_PIN_GROUP.get().and_then(|og| {
                        lock_pins().items.get(og.idx).and_then(|it| match it {
                            crate::start_pins::StartItem::Group { apps, .. } => apps.get(m).cloned(),
                            _ => None,
                        })
                    });
                    if let Some(path) = path {
                        app_menu_path(hw, &path, x, y);
                    }
                }
                (Kind::Start, Some((_, Act::Power(1)))) => {
                    let mut at = POINT { x, y };
                    ClientToScreen(hw, &mut at);
                    crate::sleep_menu(if vert() { at.y } else { at.x });
                    return 0;
                }
                (Kind::Start, Some((_, Act::Power(2)))) => {
                    let mut at = POINT { x, y };
                    ClientToScreen(hw, &mut at);
                    crate::restart_menu(if vert() { at.y } else { at.x });
                    return 0;
                }
                (Kind::Wifi, Some((_, Act::Net(_) | Act::NetOff))) if PASS.with_borrow(|p| p.is_none()) => {
                    let i = if let Some((_, Act::Net(i))) = act_at(k, x, y) { i } else { NETS.with_borrow(|n| n.iter().position(|n| n.connected)).unwrap_or(0) };
                    if let Some(ssid) = NETS.with_borrow(|n| n.get(i).map(|n| n.ssid.clone())) {
                        // keep the menu inside the panel
                        let (pw, ph) = (sc(size(k).0), sc(size(k).1));
                        let mh = sc(12 + CTX_ROW * ctx_items(&ssid).len() as i32);
                        CTX.set(Some((ssid, x.min(pw - sc(CTX_W) - sc(8)).max(sc(8)), y.min(ph - mh - sc(8)).max(sc(8)), now_ms())));
                    }
                }
                _ => {}
            }
            InvalidateRect(hw, null(), 0);
        }
        // a middle click on a window's row closes that window, as on a bar button (#401)
        WM_MBUTTONUP if k == Kind::Menu => {
            if let Some((rc, Act::Menu(i) | Act::MenuClose(i))) = act_at(k, x, y) {
                if MITEMS.with_borrow(|m| m.get(i as usize).is_some_and(|it| it.close)) {
                    run_act(Act::MenuClose(i), rc, x);
                }
            }
        }
        WM_LBUTTONUP => {
            end_group_rename_drag();
            if let Some(d) = PIN_DRAG.take() {
                finish_pin_drag(hw, d, x, y);
            }
            if let Some(g) = TILE_GRAB.take() {
                ReleaseCapture();
                match tile_under(x, y) {
                    // not moved: a click (a drag that came back to its own place does nothing)
                    Some(i) if i == g.0 && !dragging((g.0, g.1, (x, y))) => {
                        if let Some(rc) = tile_rect(i) {
                            run_act(Act::Tile(i), rc, x);
                        }
                    }
                    Some(i) if i != g.0 => set_order(moved(order(), g.0, i)),
                    _ => {}
                }
                if FLY.get().is_some() {
                    InvalidateRect(hw, null(), 0);
                }
            }
            let d = DRAG.replace(0);
            if d != 0 {
                ReleaseCapture();
                if d == 2 {
                    set_brightness(BRIGHT.get());
                } else if d == 1 {
                    read_volume();
                }
                // the volume slider let go: a short sound at the new level, so it can be heard (the Default Beep of the
                // sound scheme, at the system sounds level; none when muted or at 0, or with the "No Sounds" scheme)
                if d == 1 && VOL.get().0 > 0 && !VOL.get().1 {
                    use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT, SND_SYSTEM};
                    let name: Vec<u16> = ".Default\0".encode_utf16().collect();
                    let _ = PlaySoundW(windows::core::PCWSTR(name.as_ptr()), None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT | SND_SYSTEM);
                }
            }
        }
        WM_MOUSEWHEEL => {
            if k == Kind::Start {
                let up = (wp >> 16) as i16 > 0;
                if crate::mac() {
                    let st = if grid() { GRID_COLS } else { 2 };
                    SCROLL.set(if up { SCROLL.get().saturating_sub(st) } else { (SCROLL.get() + st).min(scroll_max()) });
                    InvalidateRect(hw, null(), 0);
                } else if OPEN_PIN_GROUP.get().is_some() {
                    if scroll_pin_group(up) {
                        InvalidateRect(hw, null(), 0);
                    }
                } else {
                    let max_y = max_scroll_y(start_layout(size(Kind::Start).0).content_h);
                    let cur = SCROLL_Y.get();
                    SCROLL_Y.set(if up { (cur - WHEEL_STEP).max(0) } else { (cur + WHEEL_STEP).min(max_y) });
                    clear_tile_glide();
                    InvalidateRect(hw, null(), 0);
                }
            }
        }
        winrust_common::touch::WM_GESTURENOTIFY if k == Kind::Start => {
            winrust_common::touch::allow_vertical_pan(hw);
            return DefWindowProcW(hw, msg, wp, lp);
        }
        winrust_common::touch::WM_GESTURE if k == Kind::Start => {
            let step = crate::sc(28).max(1);
            if crate::mac() {
                if let Some(steps) = winrust_common::touch::vertical_pan_steps(hw, lp, step) {
                    if steps != 0 {
                        let st = if grid() { GRID_COLS } else { 2 };
                        let cur = SCROLL.get();
                        let next = if steps < 0 {
                            cur.saturating_sub(steps.unsigned_abs() as usize * st)
                        } else {
                            (cur + steps as usize * st).min(scroll_max())
                        };
                        SCROLL.set(next);
                        InvalidateRect(hw, null(), 0);
                    }
                    return 0;
                }
            } else if OPEN_PIN_GROUP.get().is_some() {
                if let Some(steps) = winrust_common::touch::vertical_pan_steps(hw, lp, step) {
                    let mut changed = false;
                    for _ in 0..steps.unsigned_abs().min(32) {
                        changed |= scroll_pin_group(steps < 0);
                    }
                    if changed { InvalidateRect(hw, null(), 0); }
                    return 0;
                }
            } else if let Some(dy) = winrust_common::touch::vertical_pan_logical(hw, lp, crate::sc(96).max(96) as u32) {
                if dy != 0 {
                    let max_y = max_scroll_y(start_layout(size(Kind::Start).0).content_h);
                    SCROLL_Y.set(SCROLL_Y.get().saturating_add(dy).clamp(0, max_y));
                    clear_tile_glide();
                    InvalidateRect(hw, null(), 0);
                }
                return 0;
            }
            return DefWindowProcW(hw, msg, wp, lp);
        }
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => {
            if k == Kind::Start && asks_power() {
                CONFIRM.set(-1); // the power question: Esc backs out of it, the panel stays open
                OVER.set(None);
                a11y::focus_input();
                InvalidateRect(hw, null(), 0);
                return 0;
            }
            if k == Kind::Cal && REM_TEXT.with_borrow(|t| !t.is_empty()) {
                REM_TEXT.set(String::new()); // Esc clears the field first, the next one closes
            } else if k == Kind::Start && OPEN_PIN_GROUP.get().is_some() {
                close_pin_group(hw, false); // Esc closes the group pop-up (and cancels any rename)
            } else if CTX.with_borrow(|c| c.is_some()) {
                CTX.set(None);
            } else if PASS.with_borrow(|p| p.is_some()) {
                PASS.set(None);
            } else if k == Kind::Start && QUERY.with_borrow(|q| !q.is_empty()) {
                QUERY.set(String::new()); // Esc clears the search first, the next one closes
                ime::reset_query_caret();
                QUERY_GEN.set(QUERY_GEN.get().wrapping_add(1));
                SCROLL.set(0);
                SCROLL_Y.set(0);
                SEL.set(0);
                CHOSEN.set(false);
                a11y::focus_input();
            } else {
                close();
                return 0;
            }
            InvalidateRect(hw, null(), 0);
            repaint_bar();
        }
        WM_KEYDOWN if matches!(k, Kind::Wifi | Kind::Bt | Kind::Cal) && a11y::panel_key(hw, k, wp as u16, GetKeyState(VK_SHIFT as i32) < 0) => {
            // handled: the highlight moved (or the calendar's day selection)
        }
        WM_KEYDOWN if k == Kind::Menu && a11y::menu_key(hw, wp as u16) => {
            // handled: the menu's highlight moved
        }
        WM_KEYDOWN if k == Kind::Quick && a11y::quick_key(hw, wp as u16, GetKeyState(VK_SHIFT as i32) < 0) => {
            // handled: the highlight and the sliders changed
        }
        WM_KEYDOWN if k == Kind::Start && asks_power() && matches!(wp as u16, VK_LEFT | VK_RIGHT | VK_TAB) => {
            a11y::confirm_toggle(); // between Cancel and the action
            InvalidateRect(hw, null(), 0);
        }
        WM_KEYDOWN if k == Kind::Start && GROUP_RENAME.with_borrow(|r| r.is_some()) => {
            if handle_group_rename_key(hw, wp) {
                InvalidateRect(hw, null(), 0);
            }
        }
        WM_KEYDOWN if k == Kind::Start && !crate::mac() && OPEN_PIN_GROUP.get().is_some() && matches!(wp as u16, VK_DOWN | VK_UP | VK_LEFT | VK_RIGHT) => {
            if move_pin_group_sel(wp) {
                if let Some((og, _, _)) = open_group_snapshot() {
                    a11y::focus_group(og.sel);
                }
                InvalidateRect(hw, null(), 0);
            }
        }
        WM_KEYDOWN if k == Kind::Start && OPEN_PIN_GROUP.get().is_none() && QUERY.with_borrow(|q| !q.is_empty())
            && matches!(wp as u16, VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_DELETE) => {
            if ime::composing() {
                return DefWindowProcW(hw, msg, wp, lp);
            }
            if ime::query_key(wp as u16) {
                CHOSEN.set(false);
                query_changed(hw);
            }
            InvalidateRect(hw, null(), 0);
        }
        WM_KEYDOWN if k == Kind::Start && !crate::mac() && matches!(wp as u16, VK_DOWN | VK_UP | VK_LEFT | VK_RIGHT) => {
            if move_start_sel(size(Kind::Start).0, wp) {
                a11y::focus_sel(SEL.get());
                InvalidateRect(hw, null(), 0);
            }
        }
        WM_KEYDOWN if k == Kind::Start && crate::mac() && (wp == VK_DOWN as usize || wp == VK_UP as usize || grid() && (wp == VK_LEFT as usize || wp == VK_RIGHT as usize)) => {
            // arrows move the row (the tile) Enter opens; the list scrolls to keep it in view
            let n = filtered().len();
            if n > 0 {
                let st = if wp == VK_DOWN as usize || wp == VK_UP as usize { start_step() } else { 1 };
                let down = wp == VK_DOWN as usize || wp == VK_RIGHT as usize;
                let chosen = CHOSEN.get().then_some(SEL.get());
                let s = if grid() && (wp == VK_LEFT as usize || wp == VK_RIGHT as usize) {
                    arrow_row(Some(SEL.get()), down, st, n)
                } else {
                    arrow_row(chosen, down, st, n)
                };
                CHOSEN.set(true);
                SEL.set(s);
                a11y::focus_sel(s);
                let row = s - s % start_step(); // the grid scrolls by whole rows
                SCROLL.set(SCROLL.get().min(row).max((row + start_step()).saturating_sub(start_rows())));
                InvalidateRect(hw, null(), 0);
            }
        }
        WM_CHAR => {
            let c = wp as u32;
            if c == 27 {
                return 0; // handled in WM_KEYDOWN(VK_ESCAPE)
            } else if k == Kind::Cal && !CAL_MINI.get() {
                // typing in the calendar goes to the reminder field (the month alone has none)
                if c == 13 && a11y::panel_char(hw, Kind::Cal, c) {
                    return 0; // Enter pressed the focused day or button
                }
                REM_PAST.set(false);
                match c {
                    13 => rem_commit(),
                    8 => _ = REM_TEXT.with_borrow_mut(|t| t.pop()),
                    _ => if let Some(ch) = char::from_u32(c).filter(|_| c >= 32) { REM_TEXT.with_borrow_mut(|t| if t.chars().count() < 80 { t.push(ch) }) },
                }
            } else if k == Kind::Quick {
                a11y::quick_char(hw, c);
            } else if k == Kind::Start && GROUP_RENAME.with_borrow(|r| r.is_some()) {
                handle_group_rename_char(hw, c);
            } else if k == Kind::Wifi && PASS.with_borrow(|p| p.is_some()) {
                if c == 13 {
                    if let Some((i, p)) = PASS.take() {
                        NETS.with_borrow(|n| wifi_join(&n[i], &p));
                    }
                } else if let Some(p) = PASS.with_borrow_mut(|p| p.as_mut().map(|p| &mut p.1 as *mut String)) {
                    let p = &mut *p;
                    if c == 8 {
                        p.pop();
                    } else if let Some(ch) = char::from_u32(c).filter(|_| c >= 32) {
                        p.push(ch);
                    }
                }
            } else if matches!(k, Kind::Wifi | Kind::Bt) && a11y::panel_char(hw, k, c) {
                // Enter/Space pressed the focused control
            } else if k == Kind::Menu && a11y::menu_char(hw, c) {
                // Enter picked the highlighted row
            } else if k == Kind::Menu {
                let ch: String = char::from_u32(c).into_iter().flat_map(char::to_lowercase).collect();
                let hit = MKEYS.with_borrow_mut(|(typed, keys)| {
                    typed.push_str(&if ch.is_ascii() { ch } else { flip_layout(&ch) });
                    let hit = keys.iter().position(|k| *k == typed.as_str());
                    if !keys.iter().any(|k| k.starts_with(typed.as_str())) {
                        typed.clear();
                    }
                    hit
                });
                if let Some(i) = hit {
                    pick_menu(i);
                    return 0;
                }
            } else if k == Kind::Start {
                if c == 13 {
                    if !crate::mac() && asks_power() {
                        let p = CONFIRM.get().clamp(0, 4) as u8;
                        let a = if a11y::confirm_go() { Act::PowerGo(p) } else { Act::PowerNo };
                        run_act(a, zeroed(), 0);
                        return 0;
                    }
                    if !crate::mac() && OPEN_PIN_GROUP.get().is_some() {
                        if activate_pin_group_sel() {
                            close();
                            return 0;
                        }
                    } else if !crate::mac() {
                        if activate_start_sel(size(Kind::Start).0) {
                            close();
                            return 0;
                        }
                    } else {
                        run_act(enter_target(hw), zeroed(), 0);
                        return 0;
                    }
                } else {
                    if ime::query_char(c) {
                        CHOSEN.set(false);
                        query_changed(hw);
                    }
                }
            }
            InvalidateRect(hw, null(), 0);
            repaint_bar();
        }
        _ => return DefWindowProcW(hw, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tile_glide_tests {
    #[test]
    fn glides_reach_their_place() {
        let mut x = 0.0;
        for _ in 0..10 {
            x = super::glide(x, 100.0, 16.0);
        }
        assert!(x > 85.0 && x < 100.0, "{x}");
        assert_eq!(super::glide(0.0, 100.0, 500.0), 100.0); // the panel just opened: no glide
    }
}

#[cfg(test)]
mod group_tests {
    #[test]
    fn folders_keep_their_apps_until_opened() {
        let p = |s: &str| format!(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\{s}");
        assert_eq!(super::group_of(&p(r"Git\Git Bash.lnk")), Some("Git"));
        assert_eq!(super::group_of(&p("Paint.lnk")), None);
        let paths = ["group:Git".to_string(), p(r"Git\Git Bash.lnk"), p(r"Git\Git GUI.lnk"), p("Paint.lnk"), p(r"Solo\Solo.lnk")];
        let keys: Vec<(Option<&str>, Option<&str>)> = paths.iter().map(|p| (super::group_of(p), p.strip_prefix(super::GROUP))).collect();
        assert_eq!(super::grouped(&keys, vec![], ""), [0, 3, 4]); // a folder with one app has no row: the app is listed
        assert_eq!(super::grouped(&keys, vec![], "Git"), [0, 1, 2, 3, 4]);
        assert_eq!(super::grouped(&keys, vec![3], ""), [3, 0, 4]);
        // an entry listed under another folder than its own (a Windows tool): it opens with that folder's row
        let keys = [(None, Some("Windows Tools")), (Some("Windows Tools"), None), (Some("Windows Tools"), None), (None, None)];
        assert_eq!(super::grouped(&keys, vec![], ""), [0, 3]);
        assert_eq!(super::grouped(&keys, vec![], "Windows Tools"), [0, 1, 2, 3]);
    }

    #[test]
    fn the_list_leaves_out_what_windows_start_leaves_out() {
        use super::Shown::*;
        let w = r"c:\windows";
        let lnk = |f, n, t| super::shown_like_windows(f, n, t, w, true); // a shortcut of the Start menu folders
        let item = |f, n, t| super::shown_like_windows(f, n, t, w, false); // an Apps folder item or one of our own entries
        // apps stay, wherever they sit
        assert_eq!(lnk(None, "Bitwarden", r"c:\users\a\appdata\local\programs\bitwarden\bitwarden.exe"), App);
        assert_eq!(lnk(Some("VideoLAN"), "VLC media player", r"c:\program files\videolan\vlc\vlc.exe"), App);
        assert_eq!(item(None, "Calculator", "microsoft.windowscalculator_8wekyb3d8bbwe!app"), App);
        assert_eq!(lnk(None, "Office", ""), App); // an advertised shortcut names no file
        // ... also when they start a program of the Windows folder
        assert_eq!(lnk(Some("Accessibility"), "Magnifier", r"c:\windows\system32\magnify.exe"), App);
        assert_eq!(lnk(Some("Visual Studio 2026"), "Developer Command Prompt for VS", r"c:\windows\system32\cmd.exe"), App);
        assert_eq!(lnk(None, "WSL", r"c:\windows\system32\wsl.exe"), App);
        // manuals, web links, installers and uninstallers go
        assert_eq!(lnk(Some("PuTTY (64-bit)"), "PuTTY Manual", r"c:\program files\putty\putty.chm"), No);
        assert_eq!(lnk(Some("Python 3.12"), "Python 3.12 Manuals (64-bit)", r"c:\python312\doc\html\index.html"), No);
        assert_eq!(item(Some("VideoLAN"), "Release Notes", r"{6d809377-6af0-444b-8957-a3773f02200e}\videolan\vlc\news.txt"), No);
        assert_eq!(item(None, "Node.js website", "https://nodejs.org/"), No);
        assert_eq!(item(None, "Nsight Redistributable", r"c:\programdata\nvidia\nsight.msi"), No);
        assert_eq!(lnk(Some("ONLYOFFICE"), "Uninstall", r"c:\program files\onlyoffice\unins000.exe"), No);
        assert_eq!(lnk(Some("Startup"), "Steam", r"c:\program files\steam\steam.exe"), No);
        assert_eq!(lnk(None, "Administrative Tools", ""), No);
        assert_eq!(item(None, "Windows Tools", "microsoft.windows.administrativetools"), No); // the folder row stands for it
        // Windows' own tools: in Windows Tools
        assert_eq!(lnk(Some("Administrative Tools"), "Services", r"c:\windows\system32\services.msc"), Tool);
        assert_eq!(lnk(Some("System Tools"), "Command Prompt", r"c:\windows\system32\cmd.exe"), Tool);
        assert_eq!(lnk(Some("Windows PowerShell"), "Windows PowerShell", r"c:\windows\system32\windowspowershell\v1.0\powershell.exe"), Tool);
        assert_eq!(item(None, "Component Services", r"{1ac14e77-02e7-4e5d-b744-2eb1ae5198b7}\comexp.msc"), Tool);
        assert_eq!(item(None, "Programs and Features", r"c:\windows\system32\appwiz.cpl"), Tool);
        assert_eq!(item(None, "Windows App", r"c:\windowsapps\app.exe"), App); // "c:\windows" is not a prefix of "c:\windowsapps"
    }

    #[test]
    fn apps_folder_ids_name_their_file() {
        assert_eq!(super::apps_folder_target(r"C:\Tools\x.EXE").as_deref(), Some(r"c:\tools\x.exe"));
        assert_eq!(super::apps_folder_target("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), None);
        assert_eq!(super::apps_folder_target("electron.app.Bitwarden"), None);
        let win = std::env::var("SystemRoot").unwrap().to_lowercase();
        assert_eq!(super::apps_folder_target(r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\cmd.exe"), Some(format!(r"{win}\system32\cmd.exe")));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_exe_suffix_handles_unicode_paths() {
        for path in ["", "exe", "微", "微信", "游戏库", "文件.gz", "工具.exe备份", "🙂中文"] {
            assert!(!super::has_exe_suffix(path));
        }
        assert!(super::has_exe_suffix(r"C:\程序\微信.ExE"));
        assert!(super::has_exe_suffix("tool.exe"));
    }

    use super::{flip_layout, score, init, is_open, toggle, close_now, Kind, FLY, FH, GetModuleHandleW, GetUpdateRect, SetProcessDPIAware, null, null_mut, DestroyWindow, IsWindow};

    #[test]
    fn outputs_mark_the_default_and_distinguish_identical_names() {
        use winrust_common::audio::Dev;
        let devices = ["LG", "USB", "LG"].map(|name| name.to_string());
        let devices: Vec<_> = devices.into_iter().enumerate().map(|(i, name)| Dev { name, id: i.to_string(), default: i == 2 }).collect();
        let items = super::output_items(&devices);
        assert_eq!(items.iter().map(|it| (it.label.as_str(), it.on)).collect::<Vec<_>>(), [("1. LG", false), ("USB", false), ("2. LG", true)]);
    }

    #[test]
    fn recent_apps_are_the_new_ones_then_the_last_used() {
        use super::pick_recent;
        let (day, now) = (24 * 3600, 1_000 * 24 * 3600);
        // (index, installed, last used, launches)
        let apps = [
            (0, now - day, 0, 0),        // installed yesterday, never opened: new
            (1, now - 3 * day, 0, 0),    // three days ago: new, after the newer one
            (2, now - 30 * day, 0, 0),   // a month ago and never opened: neither new nor used
            (3, now - day, now - 60, 1), // installed yesterday and opened since: used, not new
            (4, 0, now - 3600, 9),       // used an hour ago
            (5, 0, 0, 4),                // counted before use was timed: after the timed ones, by its count
            (6, 0, 0, 7),
        ];
        assert_eq!(pick_recent(&apps, now, 6), (vec![0, 1, 3, 4, 6, 5], 2));
        // the new ones take half the rows at most while used ones wait for the rest
        assert_eq!(pick_recent(&apps, now, 2), (vec![0, 3], 1));
        // nothing used yet (a new PC): the new ones fill the rows
        assert_eq!(pick_recent(&apps[..3], now, 4), (vec![0, 1], 2));
        assert_eq!(pick_recent(&apps, now, 0), (vec![], 0));
        // a suite's shortcuts, made by one installer a minute and a half apart: two stand for all of them
        let suite: Vec<_> = (0..9).map(|i| (i, now - day - 90 * i as u64, 0, 0)).chain([(9, now - 2 * day, 0, 0)]).collect();
        assert_eq!(pick_recent(&suite, now, 6), (vec![0, 1, 9], 3));
    }

    #[test]
    fn start_keeps_its_rows_on_a_short_screen() {
        use super::{rows_in, ROWS};
        if crate::mac() {
            // this machine's own style is the macOS one: lower rows and a lower foot, eight rows under the caption
            assert_eq!(rows_in(66 + 26 + 8 * 36 + 72, 66 + 26), 8);
            assert_eq!(rows_in(66 + 8 * 36 + 26 + 72, 66), 8, "a search: the rows the caption's room does not make nine");
            return;
        }
        assert_eq!(rows_in(640, 128), ROWS); // the usual panel: ten rows under the store banner
        assert_eq!(rows_in(640, 66), ROWS, "no banner: still ten, the panel keeps its size");
        assert_eq!(rows_in(480, 128), 6); // 1600x1200 at 200 %: a shorter panel, the search field stays on screen
        assert_eq!(rows_in(128 + 112 + 3 * 40, 128), 3);
        assert_eq!(rows_in(100, 128), 0, "nonsense in, nothing out");
    }

    /// A window's row in an app's menu has a × of its own, inside the row and on top of it; other rows have none (#401).
    #[test]
    fn a_window_row_has_its_own_close_box() {
        use super::{act_at, rects, Act, MItem, MHEAD, MITEMS};
        MHEAD.set(None);
        MITEMS.set(vec![MItem::new("Edge – a").closable(), MItem::new("Edge – b").closable(), MItem::new("New window").sep()]);
        let rs = rects(Kind::Menu);
        let at = |a: Act| rs.iter().find(|(_, b)| *b == a).map(|(r, _)| *r);
        for i in 0..2u8 {
            let (row, x) = (at(Act::Menu(i)).unwrap(), at(Act::MenuClose(i)).unwrap());
            assert!(x.left > row.left && x.right <= row.right && x.top >= row.top && x.bottom <= row.bottom, "inside its row");
            let hit = act_at(Kind::Menu, (x.left + x.right) / 2, (x.top + x.bottom) / 2).map(|a| a.1);
            assert!(hit == Some(Act::MenuClose(i)), "a click on the × closes, it does not activate");
            let hit = act_at(Kind::Menu, row.left + 4, (row.top + row.bottom) / 2).map(|a| a.1);
            assert!(hit == Some(Act::Menu(i)), "the rest of the row still activates the window");
        }
        assert!(at(Act::MenuClose(2)).is_none(), "only window rows");
        MITEMS.set(Vec::new());
    }

    #[test]
    fn dismissing_a_menu_drops_its_launcher_and_picking_runs_once() {
        use super::{close, pick_menu, MPICK};
        use std::rc::Rc;
        let seen = Rc::new(std::cell::Cell::new(0));
        for choose in [false, true] {
            let value = seen.clone();
            FLY.set(Some(Kind::Menu));
            MPICK.set(Some(Box::new(move |i| value.set(i))));
            if choose { pick_menu(1); } else { close(); }
            assert_eq!(Rc::strong_count(&seen), 1);
            assert_eq!(seen.get(), usize::from(choose));
            assert!(MPICK.take().is_none());
        }
    }

    #[test]
    fn menu_header_is_only_clickable_with_an_action() {
        use super::{act_at, rects, Act, MItem, MHEAD, MHEAD_ACT, MITEMS};
        use std::ptr::null_mut;
        MITEMS.set(vec![MItem::new("New window")]);
        MHEAD.set(Some((null_mut(), "", "App".into(), "Running".into())));
        MHEAD_ACT.set(None);
        assert!(rects(Kind::Menu).iter().all(|(_, a)| *a != Act::MenuHead), "plain header is not a hit target");
        MHEAD_ACT.set(Some(Box::new(|| {})));
        let rs = rects(Kind::Menu);
        let head = rs.iter().find(|(_, a)| *a == Act::MenuHead).unwrap().0;
        let row = rs.iter().find(|(_, a)| *a == Act::Menu(0)).unwrap().0;
        assert!(head.bottom < row.top, "header stays above the first item");
        assert!(act_at(Kind::Menu, (head.left + head.right) / 2, (head.top + head.bottom) / 2).map(|a| a.1) == Some(Act::MenuHead));
        MHEAD.set(None);
        assert!(rects(Kind::Menu).iter().all(|(_, a)| *a != Act::MenuHead), "no header, no target");
        MHEAD_ACT.set(None);
        MITEMS.set(Vec::new());
    }

    #[test]
    fn layout_flip_both_ways() {
        assert_eq!(flip_layout("сркщьу"), "chrome");
        assert_eq!(flip_layout("ntktuhfv"), "телеграм");
        assert_eq!(flip_layout("vs code"), "мы сщву");
    }

    #[test]
    fn wheel_only_scrolls_the_start_flyout() {
        use super::*;
        if crate::mac() {
            return; // this PC runs the Oxid style, whose Start scrolls by rows
        }
        unsafe {
            let hwnd = CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(), WS_POPUP | WS_VISIBLE, -32000, -32000, 100, 100, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            assert!(!hwnd.is_null());
            FH.set(hwnd);
            FLY.set(Some(Kind::Quick));
            SCROLL_Y.set(80);
            ValidateRect(hwnd, null());
            proc(hwnd, WM_MOUSEWHEEL, 120 << 16, 0);
            assert_eq!(SCROLL_Y.get(), 80);
            assert_eq!(GetUpdateRect(hwnd, null_mut(), 0), 0);

            FLY.set(Some(Kind::Start));
            proc(hwnd, WM_MOUSEWHEEL, 120 << 16, 0);
            assert_eq!(SCROLL_Y.get(), 0);
            assert_ne!(GetUpdateRect(hwnd, null_mut(), 0), 0);
            FH.set(null_mut());
            FLY.set(None);
            DestroyWindow(hwnd);
        }
    }

    /// The Win button always opens Start: a press right after a close is not dropped, and a state left saying "open" with no
    /// window behind it (CreateWindowExW failed) does not turn the button into a close-only no-op.
    #[test]
    fn win_button_always_opens_start() {
        unsafe {
            SetProcessDPIAware();
            init(GetModuleHandleW(null()));
            toggle(Kind::Start);
            assert!(is_open(Kind::Start), "the first press opens Start");
            assert_eq!(GetUpdateRect(FH.get(), null_mut(), 0), 0, "Start paints before returning to the message loop");
            toggle(Kind::Start);
            assert!(!is_open(Kind::Start), "the second press closes it");
            toggle(Kind::Start);
            assert!(is_open(Kind::Start), "a press right after the close opens it again");
            let live = FH.get();
            assert!(!live.is_null() && IsWindow(live) != 0);
            DestroyWindow(live);
            close_now();
            // the window is gone but the state still says "open" (what a failed creation or a kill behind our back leaves)
            FLY.set(Some(Kind::Start));
            FH.set(null_mut());
            toggle(Kind::Start);
            assert!(is_open(Kind::Start) && IsWindow(FH.get()) != 0, "the press opens a real panel");
            close_now();
        }
    }

    #[test]
    fn ranking() {
        assert_eq!(score("visual studio code", "vis"), Some(0));
        assert_eq!(score("visual studio code", "cod"), Some(1));
        assert_eq!(score("visual studio code", "vsc"), Some(2));
        assert_eq!(score("calculator", "cul"), Some(3));
        assert_eq!(score("calculator", "xyz"), None);
        assert_eq!(score("calculator", ""), None);
        assert_eq!(score("v", "v"), Some(0)); // one-letter initials do not count, the prefix does
    }
}

/// A row of the night light tile's menu, named as on WinRust Settings' Display page.
fn night_step_label(k: u32) -> String {
    match k {
        5500 => tf!("Слабый · {} K", "Low · {} K", ja: "弱 · {} K", pt: "Fraco · {} K", zh: "弱 · {} K", es: "Baja · {} K", de: "Schwach · {} K", fr: "Faible · {} K", tr: "Düşük · {} K", tw: "低 · {} K", k),
        4800 => tf!("Средний · {} K", "Medium · {} K", ja: "中 · {} K", pt: "Médio · {} K", zh: "中 · {} K", es: "Media · {} K", de: "Mittel · {} K", fr: "Moyen · {} K", tr: "Orta · {} K", tw: "中 · {} K", k),
        4200 => tf!("Сильный · {} K", "Strong · {} K", ja: "強 · {} K", pt: "Forte · {} K", zh: "强 · {} K", es: "Fuerte · {} K", de: "Stark · {} K", fr: "Fort · {} K", tr: "Güçlü · {} K", tw: "強 · {} K", k),
        3600 => tf!("Очень сильный · {} K", "Very strong · {} K", ja: "とても強 · {} K", pt: "Muito forte · {} K", zh: "很强 · {} K", es: "Muy fuerte · {} K", de: "Sehr stark · {} K", fr: "Très fort · {} K", tr: "Çok güçlü · {} K", tw: "很強 · {} K", k),
        _ => tf!("Максимальный · {} K", "Maximum · {} K", ja: "最大 · {} K", pt: "Máximo · {} K", zh: "最高 · {} K", es: "Máxima · {} K", de: "Maximal · {} K", fr: "Maximal · {} K", tr: "En yüksek · {} K", tw: "最高 · {} K", k),
    }
}

/// Mullvad's window hides itself when it loses the focus, and it has no taskbar button. Started from the tile it came up
/// without the focus, so it never lost it and stayed on screen with no way to close it: once its window shows, the bar
/// brings it to the front, and a click anywhere else then hides it as from its own tray icon.
fn focus_when_shown(title: &'static str) {
    std::thread::spawn(move || unsafe {
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let w = FindWindowW(wide("Chrome_WidgetWin_1").as_ptr(), wide(title).as_ptr());
            if !w.is_null() && IsWindowVisible(w) != 0 {
                PostMessageW(crate::BAR.load(Relaxed) as HWND, crate::FOCUS_WIN, w as WPARAM, 0);
                return;
            }
        }
    });
}

#[cfg(test)]
mod tile_tests {
    use super::*;

    #[test]
    fn night_menu_lists_every_strength_light_to_strong() {
        let k = crate::quick::NIGHT_STEPS;
        assert!(k.windows(2).all(|w| w[0] > w[1]), "warmer down the list");
        let labels: Vec<String> = k.iter().map(|&k| night_step_label(k)).collect();
        assert!(labels.iter().zip(k).all(|(l, k)| l.ends_with(&format!("{k} K"))));
        assert_eq!(labels.iter().collect::<std::collections::HashSet<_>>().len(), k.len(), "no two rows alike");
    }

    #[test]
    fn saved_order_survives_junk_and_moves() {
        assert_eq!(parse_order(""), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(parse_order("2 2 99 x 0"), [2, 0, 1, 3, 4, 5, 6, 7, 8, 9]);
        // an order saved before the VPN tile came keeps its places, the VPN tile last
        assert_eq!(parse_order("8 7 6 5 4 3 2 1 0"), [8, 7, 6, 5, 4, 3, 2, 1, 0, 9]);
        let o = parse_order("");
        assert_eq!(moved(o, 0, 2), [1, 2, 0, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(moved(o, 8, 0), [8, 0, 1, 2, 3, 4, 5, 6, 7, 9]);
        assert_eq!(moved(o, 4, 4), o);
    }

    #[test]
    fn each_start_power_icon_offers_cancel_and_returns_to_the_row() {
        use super::{Act, CONFIRM, power_order, rects, run_act};
        if crate::mac() {
            return; // that style arms the button instead of asking
        }
        CONFIRM.set(-1);
        for &p in power_order() {
            let at = |a| rects(Kind::Start).into_iter().find(|&(_, v)| v == a).unwrap().0;
            let icon = at(Act::Power(p));
            // Only dispatch the icon and Cancel. Never execute the action under test.
            unsafe { run_act(Act::Power(p), icon, icon.left) };
            assert_eq!(CONFIRM.get(), p as i32);
            assert!(!rects(Kind::Start).iter().any(|(_, a)| matches!(a, Act::Power(_))));
            let cancel = at(Act::PowerNo);
            assert!(at(Act::PowerGo(p)).right < cancel.left);
            unsafe { run_act(Act::PowerNo, cancel, cancel.left) };
            assert_eq!(CONFIRM.get(), -1);
            assert_eq!(rects(Kind::Start).iter().filter(|(_, a)| matches!(a, Act::Power(_))).count(), power_order().len());
        }
    }

    #[test]
    fn visible_order_hides_missing_radios_and_preserves_saved_order() {
        let base = parse_order("");
        let none = TileCaps { wifi: false, bluetooth: false, airplane: false, hotspot: false, vpn: false };
        let vis = visible_order(base, none);
        assert_eq!(vis, vec![3, 4, 5, 7, 8]);
        assert_eq!(tile_rows_for(vis.len()), 2);
        // Reordering visible tiles preserves hidden IDs so plugging in a USB adapter restores them.
        let reordered = moved(base, 8, 3);
        assert_eq!(visible_order(reordered, none), vec![8, 3, 4, 5, 7]);
        assert_eq!(visible_order(reordered, TileCaps { wifi: true, bluetooth: false, airplane: true, hotspot: true, vpn: false }), vec![0, 2, 8, 3, 4, 5, 6, 7]);
        // the VPN tile shows only where there is a VPN to switch
        assert_eq!(visible_order(base, TileCaps { wifi: true, bluetooth: true, airplane: true, hotspot: true, vpn: true }), (0..10).collect::<Vec<u8>>());
        assert_eq!(tile_rows_for(10), 4);
        assert_eq!(tile_rows_for(9), 3);
    }
}

#[cfg(test)]
mod flyout_pos_tests {
    use super::{Kind, flyout_x};

    #[test]
    fn flyouts_align_with_full_width_dock_and_fitted_bars() {
        // Full-width bar [0, 1920): keeps the 8 px margin from screen edges
        assert_eq!(flyout_x(Kind::Quick, 360, 1920, 0, 1920, false, 0, 8), 1552);
        assert_eq!(flyout_x(Kind::Wifi, 360, 1920, 0, 1920, false, 0, 8), 1552);
        assert_eq!(flyout_x(Kind::Cal, 360, 1920, 0, 1920, false, 0, 8), 1552);
        assert_eq!(flyout_x(Kind::Start, 520, 1920, 0, 1920, true, 0, 8), 8);
        assert_eq!(flyout_x(Kind::Start, 520, 1920, 0, 1920, false, 0, 8), 700);
        assert_eq!(flyout_x(Kind::Menu, 240, 1920, 0, 1920, false, 400, 8), 400);

        // Floating Dock (60% width: [384, 1536))
        assert_eq!(flyout_x(Kind::Quick, 360, 1920, 384, 1152, false, 0, 8), 1176); // right edge = 1536
        assert_eq!(flyout_x(Kind::Wifi, 360, 1920, 384, 1152, false, 0, 8), 1176);
        assert_eq!(flyout_x(Kind::Cal, 360, 1920, 384, 1152, false, 0, 8), 1176);
        assert_eq!(flyout_x(Kind::Start, 520, 1920, 384, 1152, true, 0, 8), 384); // left edge = 384
        assert_eq!(flyout_x(Kind::Start, 520, 1920, 384, 1152, false, 0, 8), 700);

        // "Length fits the contents" bar ([640, 1280))
        assert_eq!(flyout_x(Kind::Quick, 360, 1920, 640, 640, false, 0, 8), 920); // right edge = 1280
        assert_eq!(flyout_x(Kind::Cal, 360, 1920, 640, 640, false, 0, 8), 920);
        assert_eq!(flyout_x(Kind::Start, 520, 1920, 640, 640, true, 0, 8), 640); // left edge = 640
        assert_eq!(flyout_x(Kind::Start, 520, 1920, 640, 640, false, 0, 8), 700);

        // Nearly full-width fitted bar ([3, 1917)): respects screen margins
        assert_eq!(flyout_x(Kind::Quick, 360, 1920, 3, 1914, false, 0, 8), 1552);
        assert_eq!(flyout_x(Kind::Start, 520, 1920, 3, 1914, true, 0, 8), 8);

        // Narrow bar (240 px) and screen narrower than flyout: stays on screen without panicking
        assert_eq!(flyout_x(Kind::Quick, 360, 1920, 840, 240, false, 0, 8), 720);
        assert_eq!(flyout_x(Kind::Start, 520, 400, 0, 400, false, 0, 8), 8);
    }

    #[test]
    fn map_coord_translates_virtualized_coords_after_scale_change() {
        use super::map_coord;
        // Scale unchanged: identity
        assert_eq!(map_coord(640, 0, 1920, 0, 1920), 640);
        // Scale increased 100% -> 150%: 1920x1080 virtualized to 1280x720
        assert_eq!(map_coord(0, 0, 1280, 0, 1920), 0);
        assert_eq!(map_coord(640, 0, 1280, 0, 1920), 960);
        assert_eq!(map_coord(1280, 0, 1280, 0, 1920), 1920);
        // Scale decreased 150% -> 100%: 1920x1080 virtualized to 2880x1620
        assert_eq!(map_coord(1440, 0, 2880, 0, 1920), 960);
        // Non-zero origin monitor
        assert_eq!(map_coord(2560, 1920, 3200, 1920, 3840), 2880);
        // Degenerate span: safe fallback
        assert_eq!(map_coord(100, 0, 0, 0, 1920), 100);
    }
}

