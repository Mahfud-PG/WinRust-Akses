// topbar: replaces the Windows taskbar with a panel on the chosen screen edge,
// drawn in the Windows 11 taskbar palette: Start, pinned apps and open windows in the center; tray apps, language, wifi,
// volume, battery and date/time on the right. `--restore` brings the normal taskbar back (used by uninstall).
#![windows_subsystem = "windows"]
#![allow(unsafe_op_in_unsafe_fn)]
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Command,
    ptr::{null, null_mut},
    thread,
    sync::Mutex,
    collections::HashMap,
    sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed},
};
#[macro_use]
extern crate winrust_common;
use winrust_common as i18n;
use winrust_common::style::{Style, card, on_accent, pal, rgb, style, ui_face};
mod app_icon; // the app-icon size rule, pure so it can be tested on any host
mod clip;
mod rec; // screen recording into an MP4 file
mod icon_contrast;
mod widgets; // the mods' widgets on the bar
mod emoji;
mod hist;
mod fly;
mod alt_order; // Alt+Tab order: normal windows before always-on-top overlays
mod slider; // the sliders' arithmetic, kept pure so it can be tested without Windows
mod file_manager;
mod kb; // keyboard focus on the bar (Tab from the desktop) and its UI Automation tree
mod mac; // the macOS style's dock
mod liquid; // its Liquid Glass, drawn by rust-glass
mod fade; // the glass going over from one look to the next, pure
mod quick;
mod tray;
mod tray_icon; // the NIF_ICON rule, testable without Windows
mod link; // the network icon's state: which connection is in use (pure, tested on the host)
mod status;
mod devbat; // the battery of connected mice, headsets and controllers
mod run;
mod snip; // which capture hotkey the bar owns (pure: host-tested)
mod shotcfg; // screenshot settings, names, upload arguments (pure: host-tested)
mod shot;
mod lang;
mod settings;
mod shared; // the look files other programs may write
mod second; // a bar on every other monitor
mod drop_target; // files dropped on the bar as an OLE drop target: a file opens with the app under the button
mod workarea; // the strip a monitor's bar reserves: pure geometry, testable on the host
mod barmon; // which monitor hosts the main bar (topbar-bar-monitor.txt)
mod pinmatch; // which pin a window belongs to: pure, testable on the host
mod start_pins; // Start menu Pinned Start Apps and Pinned Groups: pure, testable on the host
mod loose; // which loose .exe files rust-search finds become Start rows: pure, testable on the host
mod dropopen; // what a drop on an app's button does: pure, testable on the host
mod notif; // notifications under the calendar
mod rem; // reminders of the calendar
mod shelf; // the notch a dock that got out of the way leaves at the bottom edge
mod argus; // Argus's taskbar readings, hosted on the bar when its own taskbar is hidden
mod barmenu; // the bar's right-click menu: which items it has, in what order
mod arrange; // the Windows 10 arrangements of the menu: cascade, stacked, side by side, and their undo
mod island; // the Dynamic Island: a collapsible pill / notch at the top of the screen
mod thumbs;
mod fit;
mod preview_material;
mod wmi;
mod grouping; // which windows share one taskbar button
mod discord; // Discord's unread count from its window title
mod geometry;
mod options;
mod popups;
mod switcher;
mod sw_a11y; // UI Automation for the Alt+Tab grid: NVDA reads the selected card while Alt is held
mod taskbar;
mod placement;
mod apps;
mod pins;
mod buttons;
mod power;
mod anim;
mod fullscreen;
mod activate;
mod paint;
mod events;
mod clock;
mod appmenu;
mod launch;
mod snap;
mod snap_group;
mod snapview; // the drag-to-edge snap's rule and its preview while dragging
mod winkeys; // Win+arrow keys without Explorer: the snap table and its geometry, pure (host-tested)
mod jump; // the apps' own jump lists in the right-click menu
mod gesture; // three-finger touchpad swipes: the rule, pure (host-tested)
mod touchpad; // the touchpad's contacts through Raw Input, for those swipes
use geometry::*;
pub(crate) use options::*;
use popups::*;
use switcher::*;
use taskbar::*;
use placement::*;
use apps::*;
use pins::*;
pub(crate) use buttons::*;
pub(crate) use power::*;
use anim::*;
pub(crate) use fullscreen::*;
pub(crate) use activate::*;
pub(crate) use paint::*;
use events::*;
pub(crate) use clock::*;
use appmenu::*;
pub(crate) use launch::*;
pub(crate) use snap::*;
use {tray::*, link::*, status::*, run::*, shot::*, lang::*, settings::*};
use grouping::{group_key, is_host};
use windows::{
    Win32::{
        Media::Audio::{Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender},
        System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, STGM},
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{Interface, PCWSTR},
};
use windows_sys::Win32::{
    Foundation::*,
    Globalization::{GetDateFormatW, GetLocaleInfoW, GetTimeFormatW},
    Graphics::{
        Dwm::{DwmGetWindowAttribute, DwmSetWindowAttribute},
        Gdi::*,
        GdiPlus::{
            FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath, GdipFillPath, GdipSetPixelOffsetMode,
            GdipSetSmoothingMode, GdiplusStartup, GdiplusStartupInput, GpBrush, GpGraphics, GpPath, GpSolidFill, PixelOffsetModeHalf, SmoothingModeAntiAlias,
            GdipCreatePen1, GdipDeletePen, GdipDrawArc, GdipDrawLine, GdipFillEllipse, GdipSetPenEndCap, GdipSetPenStartCap, GpPen, LineCapRound, UnitPixel,
        },
    },
    NetworkManagement::WiFi::*,
    System::{
        LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
        Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
        SystemInformation::{GetLocalTime, GetSystemTime, GetTickCount64},
        Threading::{OpenProcess, QueryFullProcessImageNameW, TerminateProcess},
        Time::{FileTimeToSystemTime, SystemTimeToFileTime},
    },
    UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};

#[cfg(test)]
mod floating_bar_tests {
    use super::{i18n::style::Side, Style};

    #[test]
    fn floating_bar_is_gated_by_autohide_and_bottom_edge() {
        assert!(super::floats(Style::Dock, Side::Bottom, false, false, false));
        assert!(super::floats(Style::Mac, Side::Bottom, false, false, false));
        assert!(!super::floats(Style::Dock, Side::Top, true, true, false));
        assert!(!super::floats(Style::Normal, Side::Bottom, false, true, false));
        assert!(!super::floats(Style::Normal, Side::Bottom, true, false, false));
        assert!(super::floats(Style::Normal, Side::Bottom, true, true, false));
        assert!(super::floats(Style::Tiling, Side::Bottom, true, true, false));
        assert!(!super::floats(Style::Normal, Side::Top, true, true, false));
        assert!(!super::floats(Style::Normal, Side::Left, true, true, false));
        assert!(!super::floats(Style::Normal, Side::Right, true, true, false));
    }

    #[test]
    fn the_floating_dock_option_floats_over_full_screen_windows() {
        // the separate option floats the bar without auto-hide: windows keep the whole screen, the bar lies over them
        assert!(super::floats(Style::Normal, Side::Bottom, false, false, true));
        assert!(super::floats(Style::Tiling, Side::Bottom, true, false, true));
        // sides other than the bottom edge never float, with or without the option
        assert!(!super::floats(Style::Normal, Side::Top, false, false, true));
        assert!(!super::floats(Style::Normal, Side::Left, false, false, true));
        assert!(!super::floats(Style::Normal, Side::Right, false, false, true));
    }
}

const GOOD: u32 = winrust_common::style::GOOD;
const BAD: u32 = winrust_common::style::BAD;
const WARN: u32 = winrust_common::style::WARN;
const CALLBACK: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3; // not exported under the enabled features
const NO_WINDOW: u32 = 0x0800_0000;
const BAR_H: i32 = 48; // Windows 11's taskbar is 48 px at 100%; a button is the icon plus 8 px of air on each side
// hit-test results. Buttons (Start, pins, windows) are >= 0 in left-to-right order; tray apps are TAPP + index.
const NONE: i32 = -1;
const SEARCH: i32 = -10;
const TRASH: i32 = -40; // Recycle Bin button, right of Task View (#956)
const TASKVIEW: i32 = -14; // Task View button (virtual desktops), right of search (#83)
const CLOCK: i32 = -4;
const LANG: i32 = -6;
const WIFI_I: i32 = -7;
const VOL_I: i32 = -8;
const BAT_I: i32 = -9;
const TAPP: i32 = -1000;
const SHOWDESK: i32 = -13; // the thin strip right of the clock: show desktop (#87)
const GEAR: i32 = -12; // the gear at the left end: the bar's settings window
pub(crate) fn winrust_settings() -> Option<PathBuf> {
    std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join(r"rust-settings\rust-settings.exe")).filter(|p| p.is_file())
}
const GEAR_X: (i32, i32) = (6, 36); // its left edge and width, before scaling (sc() is applied where used)
const POW_R: i32 = -15; // Restart button next to the clock (#173)
const POW_S: i32 = -16; // Shut down button
const POW_H: i32 = -19; // Hibernate button, next to them where the PC can hibernate
const CPU_METER: i32 = -18;
const KEYB: i32 = -17; // touch keyboard button, in the same pill (#195)
const DEV_I: i32 = -31; // the connected devices' batteries, at the end of the system pill
const BELL: i32 = -30; // the macOS style's notification bell, left of the clock (clear of WinRust's own ids, which grow downwards)
// The right group: the language label, then one pill with the wifi, the volume and (on a laptop) the battery with its
// percentage. layout() adds these up and paint() draws them at the same offsets, so the group is as wide as it draws.
const SYS_LANG: i32 = 42; // the language label's slot
const SYS_WIFI: i32 = 32; // the wifi icon's slot
const SYS_VOL: i32 = 22; // the volume glyph
const SYS_BAT_W: i32 = 22; // the battery itself
const SYS_BAT_PCT: i32 = 40; // the percentage next to it
const SYS_BAT: i32 = SYS_BAT_W + 8 + SYS_BAT_PCT; // 70: the battery and the percentage
const SYS_DEV: i32 = 58; // one connected device: its glyph and percentage
const SYS_END: i32 = 2; // air after the last icon, inside the pill
const CLOCK_PAD: i32 = 6; // air on each side of the clock block
const CLOCK_MIN: i32 = 72; // a short date ("1/1/2026") must not make the block hug its edges
const SYS_GRP: i32 = -11; // hover key of the one pill around wifi + volume + battery (they open the same panel)
const START_CHANGED: u32 = WM_APP + 22;
const WIN_START: u32 = WM_APP + 10; // posted by the keyboard hook: Win key pressed alone
const ALT_TAB: u32 = WM_APP + 11; // posted by the keyboard hook: Alt+Tab (wp 1 = Shift held: backwards)
const ALT_UP: u32 = WM_APP + 12; // posted by the keyboard hook: Alt released while switching (wp 1 = Esc: cancel)
static SWITCHING: AtomicBool = AtomicBool::new(false); // Alt+Tab switcher open (the hook thread reads it)
static FULLSCREEN: AtomicBool = AtomicBool::new(false);
static DESK_HIDE: AtomicBool = AtomicBool::new(false); // the desktop in front and the pointer away from the bar for 2 s
static BAR: AtomicIsize = AtomicIsize::new(0); // the bar window, for the hook thread
static HOST_HWND: AtomicIsize = AtomicIsize::new(0); // our Shell_TrayWnd host, readable from any thread
static CLOSING: AtomicBool = AtomicBool::new(false); // close_bar handoff to Explorer is in progress
const WIN_NUM: u32 = WM_APP + 15; // posted by the keyboard hook: Win+1..9 (wp 0..8) = the n-th button of the bar
const WIN_X: u32 = WM_APP + 17; // posted by the keyboard hook: Win+X = our power-user menu (start_menu)
pub(crate) const FOCUS_WIN: u32 = WM_APP + 44; // posted by fly::focus_when_shown: bring window wp to the front
const TOAST: u32 = WM_APP + 20; // posted by notif::poll: new notifications wait in notif::FRESH
const NEXT_LANG: u32 = WM_APP + 16; // posted by the keyboard hook: Win+Space with no explorer (wp 1 = Shift held: previous layout)
const FLASH_TIMER: usize = 47; // the blink of a window asking for attention
const LANG_TIMER: usize = 10; // 9 is the charging animation
const LANG_READY: u32 = WM_APP + 21; // a lang worker has a new label
const TILE_WINDOWS: u32 = WM_APP + 19; // posted by the keyboard hook: Ctrl+Alt+T
const VOLKEY: u32 = WM_APP + 14; // posted by the keyboard hook: a volume key (wp 0 up, 1 down, 2 mute)
const WIN_V: u32 = WM_APP + 18; // posted by the keyboard hook: Win+V with no explorer (our clipboard history, #171)
const WIN_ARROW: u32 = WM_APP + 26; // posted by the keyboard hook: Win+arrow with no explorer (wp 0 left, 1 right, 2 up, 3 down; lp 1 = Shift)
const WIN_MIN: u32 = WM_APP + 25; // posted by the keyboard hook with no explorer: wp 0 Win+M, 1 Win+Shift+M, 2 Win+Home
const WIN_EMOJI: u32 = WM_APP + 23; // not 22: that is START_CHANGED // posted by the keyboard hook: Win+. / Win+; with no explorer (#581)
const EXPLORER_GONE: u32 = WM_APP + 24; // posted by watch_explorer: the process of explorer's taskbar ended
const CLOSE_HOST: u32 = WM_APP + 27; // sent by close_bar: wp 0 = release host for Explorer, 1 = restore after rollback
const HOST_TIMER: usize = 45; // tray host gone with explorer: is the new explorer the shell yet (host_back)
const SNIP: u32 = WM_APP + 13; // posted by the keyboard hook: PrtSc / Win+Shift+S with no explorer to handle them
static EXPLORER_UP: AtomicBool = AtomicBool::new(true); // explorer's taskbar exists (it handles PrtSc itself then); refreshed by the bar

/// Windows' own Win+Space switcher lives in Explorer (#400: seen as the shell with no taskbar but ours).
fn system_switcher() -> bool {
    EXPLORER_UP.load(Relaxed) || SHELL_EXPLORER.load(Relaxed)
}

struct Pin {
    lnk: Vec<u16>,
    target: String, // lower-case exe path, "" if unknown
    args: String,   // what the shortcut passes to it (browser profile), "" if none
    aumid: String,  // lower-case AppUserModelID the shortcut carries (a browser profile's own, #132), "" if none
    icon: HICON,
    file_manager: bool,
}
struct Btn {
    pin: Option<usize>,
    wins: Vec<HWND>,
    icon: HICON, // the window's icon for unpinned buttons, looked up on refresh, not every animation frame
    mon: isize, // the other monitor whose bar alone shows it; 0 = the main bar
    title: String,
}

/// One notification-area icon, as an app registered it through Shell_NotifyIcon (we own the "Shell_TrayWnd" they talk to).
struct TIcon {
    hwnd: HWND, // the app's callback window
    uid: u32,
    guid: [u8; 16], // zero unless the app identifies the icon by GUID
    pid: u32,       // process that registered the icon: a GUID icon may only be changed by it
    icon: HICON,    // our own copy
    cb: u32,        // uCallbackMessage
    ver: u32,       // NIM_SETVERSION value; >= 4 means the NOTIFYICON_VERSION_4 message format
    hidden: bool,
    tip: String,
    key: String, // owner exe file name, lower-case: what the "keep on the bar" choice is stored under
}
const WM_COPYDATA: u32 = 0x4A;
#[repr(C)]
struct Cds {
    dw: usize,
    cb: u32,
    p: *const u8,
}

/// The bar's small settings: a number in a file of its own, 0 = the default. Read once, the paint code asks for them all the time.
#[derive(Clone, Copy)]
pub(crate) enum Opt { NoSearch, NoTaskView, NoGear, StartFirst, Keyboard, BigAltTab, HideDelay, SearchPill, FontPct, NoToasts, CpuWidget, MemWidget, NoStore, NoAltHover, MenuClick, OwnMonitor, PrtScRegion, NoKill, NeverCombine, PreviewGlass, AppIconPx, Island, IslandNotch, IslandSlim, NetWidget, NoSnip, FitContent, IslandKeepOpen, IndicatorStyle, StartGrid, NoDiscordCount, IslandRest, IslandQuiet, StartAll, ShotAlways, ShotNoClip, ShotNoFile, ShotFormat, ShotQuality, ShotUpload, ShotKey, GroupClick, NoDragSnap, TrayIconPx, GpuWidget, RecycleBin, NoLang, NoStartPins, NoIconContrast, Spacing, PowerOrder, MidNew, CompactStats, IslandStats, IslandSpeed, IslandDelay, IslandFullscreen, FloatDock, StartRecent, NoMenuHints, DragCancel, NavigationIconPx, RecNoSound, SecondNoStart, SecondNoPins, SecondNoTray, SecondNoClock }
pub(crate) const OPTS: [(Opt, &str); 67] = [
    (Opt::NoSearch, "topbar-no-search.txt"),
    (Opt::NoTaskView, "topbar-no-taskview.txt"),
    (Opt::NoGear, "topbar-no-gear.txt"),
    (Opt::StartFirst, "topbar-start-first.txt"),
    (Opt::Keyboard, "topbar-keyboard.txt"),
    (Opt::BigAltTab, "topbar-big-alttab.txt"),
    (Opt::HideDelay, "topbar-hide-delay.txt"),
    (Opt::SearchPill, "topbar-search-pill.txt"),
    (Opt::FontPct, "topbar-font-percent.txt"),
    (Opt::NoToasts, "topbar-no-toasts.txt"),
    (Opt::CpuWidget, "topbar-widget-cpu.txt"),
    (Opt::MemWidget, "topbar-widget-memory.txt"),
    (Opt::NoStore, "topbar-no-store.txt"),
    (Opt::NoAltHover, "topbar-no-alttab-hover.txt"),
    (Opt::MenuClick, "topbar-menu-click.txt"),
    (Opt::OwnMonitor, "topbar-own-monitor.txt"),
    (Opt::PrtScRegion, "topbar-prtsc-region.txt"),
    (Opt::NoKill, "topbar-no-kill.txt"),
    (Opt::NeverCombine, "topbar-never-combine.txt"),
    (Opt::PreviewGlass, "topbar-preview-glass.txt"),
    (Opt::AppIconPx, "topbar-app-icon-px.txt"), // 0: follow the Icons size; else the app icons' size in logical px
    (Opt::Island, "topbar-island.txt"), // the Dynamic Island at the top of the screen
    (Opt::IslandNotch, "topbar-island-notch.txt"), // 1: hangs from the top edge like a notch instead of floating
    (Opt::IslandSlim, "topbar-island-slim.txt"), // 1: folds into a thin line when nothing is going on
    (Opt::NetWidget, "topbar-widget-network.txt"), // download and upload speed (#507)
    (Opt::NoSnip, "topbar-no-snip.txt"), // 1: Win+Shift+S / PrtSc reach Windows and other capture tools
    (Opt::FitContent, "topbar-fit-content.txt"),
    (Opt::IslandKeepOpen, "topbar-island-keep-open.txt"),
    (Opt::IndicatorStyle, "topbar-indicator-style.txt"), // the running-app mark: 0 pill, 1 dot, 2 wide line, 3 none
    (Opt::StartGrid, "topbar-start-grid.txt"), // 1: Start shows its apps as a grid of tiles
    (Opt::NoDiscordCount, "topbar-no-discord-count.txt"), // 1: no unread count on Discord's button
    (Opt::IslandRest, "topbar-island-rest.txt"), // what is left of the island at rest: 0 a tiny line, 1 nothing, 2 a pill with the clock
    (Opt::IslandQuiet, "topbar-island-quiet.txt"), // 1: it does not show changes (volume, Caps Lock, ...) by itself
    (Opt::StartAll, "topbar-start-all-shortcuts.txt"), // 1: Start lists every shortcut, not only what Windows' own Start lists
    (Opt::ShotAlways, "topbar-shot-always.txt"),
    (Opt::ShotNoClip, "topbar-shot-no-clipboard.txt"),
    (Opt::ShotNoFile, "topbar-shot-no-file.txt"),
    (Opt::ShotFormat, "topbar-shot-format.txt"),
    (Opt::ShotQuality, "topbar-shot-quality.txt"),
    (Opt::ShotUpload, "topbar-shot-upload.txt"),
    (Opt::ShotKey, "topbar-shot-key.txt"),
    (Opt::GroupClick, "topbar-group-click.txt"), // grouped button left-click: 0 default, 1 last active (minimize), 2 last active (cycle)
    (Opt::NoDragSnap, "topbar-no-drag-snap.txt"), // 1: dropping a window on a screen edge leaves it as it is (#936)
    (Opt::TrayIconPx, "topbar-tray-icon-px.txt"), // tray icon size, 0 = 16 (#615)
    (Opt::GpuWidget, "topbar-widget-gpu.txt"), // (#853)
    (Opt::RecycleBin, "topbar-recycle-bin.txt"), // 1: a Recycle Bin button by Task View (#956)
    (Opt::NoLang, "topbar-no-lang.txt"), // 1: no input-language label (DEU, ENG...) in the system group; the layouts and their hotkeys stay
    (Opt::NoStartPins, "topbar-no-start-pins.txt"), // 1: hide the classic Start pinned section
    (Opt::NoIconContrast, "topbar-no-icon-contrast.txt"), // 1: draw icons with their own colours, no contrast correction (#533)
    (Opt::Spacing, "topbar-spacing.txt"), // room around the app icons: an index into SPACING_AIR
    (Opt::PowerOrder, "topbar-power-order.txt"), // the pill's power buttons, left to right: 0 Restart, Hibernate, Shut down; 1 Restart, Shut down, Hibernate; 2 Hibernate, Restart, Shut down; 3 Hibernate, Shut down, Restart; 4 Shut down, Hibernate, Restart; 5 Shut down, Restart, Hibernate
    (Opt::MidNew, "topbar-mid-click.txt"), // middle click on a button: 0 close the window (default), 1 open a new instance
    (Opt::CompactStats, "topbar-compact-stats.txt"), // 1: the CPU and RAM pills share one pill, CPU over RAM, so the row keeps its air
    (Opt::IslandStats, "topbar-island-stats.txt"), // 1: the clock pill also shows the processor, the memory and the network
    (Opt::IslandSpeed, "topbar-island-speed.txt"), // how fast it opens and closes: 0 normal, 1 fast, 2 slow
    (Opt::IslandDelay, "topbar-island-delay.txt"), // how long the pointer rests on the edge first: 0 normal, 1 short, 2 long
    (Opt::IslandFullscreen, "topbar-island-fullscreen.txt"), // 1: it stays over full-screen apps too
    (Opt::FloatDock, "topbar-float-dock.txt"), // 1: the bar floats over full-screen windows; the option needs no auto-hide
    (Opt::StartRecent, "topbar-start-recent.txt"),
    (Opt::NoMenuHints, "topbar-no-menu-hints.txt"), // 1: the bar's right-click menu keeps its shortcut hints (Win+D and friends) to itself
    (Opt::DragCancel, "topbar-drag-cancel.txt"), // a drag over the bar is cancelled by: 0 the right button (the default), 1 the middle button, 2 never
    (Opt::NavigationIconPx, "topbar-navigation-icon-px.txt"), // taskbar buttons; 0 follows Icons
    (Opt::RecNoSound, "topbar-record-no-sound.txt"), // 1: screen recordings are silent
    (Opt::SecondNoStart, "topbar-second-no-start.txt"), // 1: the second screens' bars have no Start button
    (Opt::SecondNoPins, "topbar-second-no-pins.txt"), // 1: the second screens' bars show no pinned apps that are not running
    (Opt::SecondNoTray, "topbar-second-no-tray.txt"), // 1: the second screens' bars have no tray icons or overflow button
    (Opt::SecondNoClock, "topbar-second-no-clock.txt"), // 1: the second screens' bars have no clock
];

thread_local! {
    static HOST: Cell<HWND> = const { Cell::new(null_mut()) };
    static SKIP: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) }; // windows their app took off the taskbar (ITaskbarList::DeleteTab)
    static PINS: RefCell<Vec<Pin>> = const { RefCell::new(Vec::new()) };
    static BTNS: RefCell<Vec<Btn>> = const { RefCell::new(Vec::new()) }; // [0] is always Start (pin None, no wins)
    static BUTTON_ORDER: RefCell<Vec<DragButton>> = const { RefCell::new(Vec::new()) };
    static TAPPS: RefCell<Vec<TIcon>> = const { RefCell::new(Vec::new()) };
    static SHOWN: RefCell<Option<Vec<String>>> = const { RefCell::new(None) }; // tray icons kept on the bar (by exe); None = none: every tray icon lives in the chevron flyout
    static TRAYFLY: Cell<HWND> = const { Cell::new(null_mut()) };
    static HOT: Cell<i32> = const { Cell::new(NONE) };
    static ORDER: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) }; // unpinned windows in the order their buttons were added
    static HV: RefCell<HashMap<i32, (f32, u64)>> = RefCell::new(HashMap::new()); // hover fade per element: (0..1, last update ms)
    static BUSY: Cell<bool> = const { Cell::new(false) }; // a fade is still running: the painter asks for another frame
    static BAR_P: Cell<f32> = const { Cell::new(0.0) }; // bar slide: 0 = off screen, 1 = in place
    static SCALE: Cell<f32> = const { Cell::new(0.0) }; // 0 = not set on this thread, see display_scale
    static FS_WND: Cell<isize> = const { Cell::new(0) }; // the window last seen fullscreen (fullscreen_now)
    static OLD_STATE: Cell<usize> = const { Cell::new(ABS_ALWAYSONTOP as usize) };
    static BAT: Cell<(i32, bool)> = const { Cell::new((-1, false)) }; // (percent or -1 = no battery, on AC)
    static VOL: Cell<(i32, bool)> = const { Cell::new((-1, false)) }; // (percent or -1 = unknown, muted)
    static WIFI: Cell<i32> = const { Cell::new(-1) }; // signal quality 0..100, -1 = not on wifi
    static INET: Cell<bool> = const { Cell::new(true) }; // Windows sees a way to the internet (any adapter)
    static TB_MSG: Cell<u32> = const { Cell::new(0) }; // "TaskbarCreated"
    static EXP_TRAY: Cell<HWND> = const { Cell::new(null_mut()) }; // explorer's taskbar we registered with
    static OVERLAYS: RefCell<Vec<(HWND, HICON)>> = const { RefCell::new(Vec::new()) };
    static FLASH: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) }; // windows asking for attention (FlashWindowEx) until activated (#129)
    static FLASH_ON: Cell<bool> = const { Cell::new(true) }; // blink phase of the flashing buttons/tray icons, toggled by FLASH_TIMER
}

static SCALE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000); // 1.0f32 shared across worker threads

// ---------- taskbar / appbar ----------

const FCELL: i32 = 38;

#[cfg(test)]
mod tray_flyout_tests {
    

    #[test]
    fn overflow_stays_open_for_icon_clicks_and_the_apps_menu() {
        use super::*;

        unsafe {
            let create = || CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(),
                WS_POPUP | WS_VISIBLE, -28000, -26000, 96, 96, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            let flyout = create();
            let owner = create();
            assert!(!flyout.is_null() && !owner.is_null());
            TRAYFLY.set(flyout);
            const CALLBACK: u32 = WM_APP + 16;
            TAPPS.set(vec![TIcon { hwnd: owner, uid: 7, guid: [0; 16], pid: 0, icon: null_mut(), cb: CALLBACK,
                ver: 0, hidden: false, tip: String::new(), key: "tray-test".into() }]);
            let at = (sc(18) << 16 | sc(18)) as LPARAM;
            for (click, release) in [(WM_LBUTTONDOWN, WM_LBUTTONUP), (WM_RBUTTONDOWN, WM_RBUTTONUP)] {
                fly_proc(flyout, click, 0, at);
                assert_ne!(IsWindowVisible(flyout), 0);
                let mut message = MSG::default();
                assert_ne!(PeekMessageW(&mut message, owner, CALLBACK, CALLBACK, PM_REMOVE), 0);
                assert_eq!(message.lParam as u32, click);
                assert_ne!(PeekMessageW(&mut message, owner, CALLBACK, CALLBACK, PM_REMOVE), 0);
                assert_eq!(message.lParam as u32, release);
            }
            let mut pid = 0;
            GetWindowThreadProcessId(owner, &mut pid);
            tray_foreground_changed(owner, pid + 1); // the menu comes from a helper process (#1001)
            assert_ne!(IsWindowVisible(flyout), 0);
            fly_proc(flyout, WM_LBUTTONDOWN, 0, at);
            tray_foreground_changed(owner, pid); // the app's window after a left click
            assert_eq!(IsWindowVisible(flyout), 0);
            ShowWindow(flyout, SW_SHOWNA);
            fly_proc(flyout, WM_RBUTTONDOWN, 0, at);
            tray_foreground_changed(owner, pid);
            assert_ne!(IsWindowVisible(flyout), 0);
            tray_foreground_changed(owner, 0); // a foreground change outside the app's menu
            assert_eq!(IsWindowVisible(flyout), 0);
            ShowWindow(flyout, SW_SHOWNA);
            fly_proc(flyout, WM_KEYDOWN, VK_ESCAPE as usize, 0);
            assert_eq!(IsWindowVisible(flyout), 0);
            TAPPS.set(Vec::new());
            TRAYFLY.set(null_mut());
            DestroyWindow(owner);
            DestroyWindow(flyout);
        }
    }
}

// ---------- tray tooltip: a small popup under the icon after the mouse rests on it ----------

// ---------- Alt+Tab switcher: a grid of the open windows with live previews, most recently used first (#92) ----------

const SW_CLIP_TIMER: usize = 9;
const SW_OUTSIDE_TIMER: usize = 10; // Task View grid: a click elsewhere closes it (#863)


struct WorkFit {
    mon: HMONITOR,
    screen: RECT,
    old: RECT,
    want: RECT,
    refit_all: bool,
}

// ---------- data: windows, pins, tray apps, volume, wifi, battery ----------


pub(crate) use app_icon::APP_ICON_SIZES;


thread_local! {
    static PRIMARY_N: Cell<usize> = const { Cell::new(usize::MAX) };
}

const META_TTL: u64 = 4000;

// ---------- layout / hit-testing ----------

// ---------- Restart and Shut down on the bar (#173): one pill between the system group and the clock ----------

struct Layout {
    gear_x: i32,  // Style/Bar settings gear: far left normally, or right of Start when start_left is on
    start_x: i32, // Start (Windows) button: far left corner when start_left is on, or in the main group
    x0: i32,      // first slot of the main group: Search, Task View, then Start (unless start_left) and apps
    bw: i32,
    gap: i32,
    power: (i32, i32),
    apps: (i32, i32),
    sys: (i32, i32),
    lead: i32, // how many slots the row gives to search and Task View
    wid: (i32, i32), // the mods' widgets, between the tray icons and the system group
    clock: (i32, i32),
    btn_x: Vec<i32>,
    btn_w: Vec<i32>,
    edge: bool, // the row starts at the bar's start end: the first button sits next to the screen edge
}

impl Layout {
    fn btn_pos(&self, i: i32) -> i32 {
        if i == 0 {
            self.start_x
        } else if let Some(&x) = self.btn_x.get(i as usize) {
            x
        } else {
            self.x0 + (i + self.lead - i32::from(i18n::style::start_left())) * (self.bw + self.gap)
        }
    }

    fn btn_width(&self, i: i32) -> i32 {
        self.btn_w.get(i as usize).copied().unwrap_or(self.bw)
    }

    /// Where a lead button (search, Task View) starts; None when it is hidden.
    fn lead_pos(&self, key: i32) -> Option<i32> {
        let first = opt(Opt::StartFirst) != 0 && !i18n::style::start_left();
        lead_keys().iter().position(|&k| k == key).map(|i| self.x0 + (i as i32 + first as i32) * (self.bw + self.gap))
    }
}

#[derive(Clone, PartialEq, Eq)]
enum DragButton { Pin(Vec<u16>), Window(isize) }
struct ButtonDrag { button: DragButton, new_instance: bool, start_x: i32, start_y: i32, moved: bool, grab: i32, cur_x: i32 } // grab: where on the button it was taken
thread_local! { static BUTTON_DRAG: RefCell<Option<ButtonDrag>> = const { RefCell::new(None) }; }
thread_local! { static TRAY_DRAG: RefCell<Option<String>> = const { RefCell::new(None) }; } // the tray icon held down

/// The key of the tray icon kept on the bar that hit `h` is, None for anything else (the chevron too).
fn tray_key(h: i32) -> Option<String> {
    let slot = usize::try_from(h - TAPP).ok().filter(|s| (1..100).contains(s))?;
    bar_idx().get(slot - 1).and_then(|&i| TAPPS.with_borrow(|t| t.get(i).map(|x| x.key.clone())))
}
// where each button was last drawn (x), so one that changed slot glides there instead of jumping (Windows-style reorder)
thread_local! { static SLIDE: RefCell<Vec<(DragButton, f32)>> = const { RefCell::new(Vec::new()) }; }

// ---------- animation ----------


thread_local! {
    static FS_LEFT: Cell<u64> = const { Cell::new(0) }; // when Alt+Tab last picked another window than the fullscreen one
}


const CHARGE_BARS: i32 = 4;
const CHARGE_STEP_MS: u64 = 400; // one bar more per step

thread_local! {
    static WIN_DIRTY: Cell<bool> = const { Cell::new(false) }; // a window refresh is already scheduled (timer 8)
}


// ITaskbarList3::SetOverlayIcon on the Windows task band. Keep a copy; callers own the original.
const SET_OVERLAY: u32 = WM_USER + 79;
// Explorer sends this to the first Shell_TrayWnd (ours) on each touchpad four-finger desktop switch. Answered or not, it must
// arrive: while UIPI dropped it at the elevated bar, the swipe switched nothing (Ctrl+Win+arrows, which skip it, still did).
const DESKTOP_SWIPE: u32 = WM_USER + 449;


thread_local! {
    static FONTS: Cell<[([HFONT; 4], u64); 2]> = const { Cell::new([([null_mut(); 4], 0); 2]) }; // the last two sets: the primary scale and that of a monitor with its own DPI
}

// ---------- input ----------

thread_local! { static DRAG_HOOK: Cell<HHOOK> = const { Cell::new(null_mut()) }; }

/// Right click on Start: the Win+X menu (Explorer's own is gone with the bar).
/// Win+X: (label in ru/en/ja/pt/zh, target); "!" targets are actions of ours, the rest goes through `open`.
const WINX_TOOLS: [(&str, &str, &str, &str, &str, &str); 16] = [
    ("Центр мобильности", "Mobility Center", "モビリティ センター", "Central de Mobilidade", "移动中心", "mblctr.exe"),
    ("Приложения и возможности", "Apps and Features", "アプリと機能", "Aplicativos e Recursos", "应用和功能", "ms-settings:appsfeatures"),
    ("Электропитание", "Power Options", "電源オプション", "Opções de Energia", "电源选项", "powercfg.cpl"),
    ("Просмотр событий", "Event Viewer", "イベント ビューアー", "Visualizador de Eventos", "事件查看器", "eventvwr.msc"),
    ("Система", "System", "システム", "Sistema", "系统", "ms-settings:about"),
    ("Диспетчер устройств", "Device Manager", "デバイス マネージャー", "Gerenciador de Dispositivos", "设备管理器", "devmgmt.msc"),
    ("Сетевые подключения", "Network Connections", "ネットワーク接続", "Conexões de Rede", "网络连接", "ms-settings:network"),
    ("Управление дисками", "Disk Management", "ディスクの管理", "Gerenciamento de Disco", "磁盘管理", "diskmgmt.msc"),
    ("Управление компьютером", "Computer Management", "コンピューターの管理", "Gerenciamento do Computador", "计算机管理", "compmgmt.msc"),
    ("Терминал", "Terminal", "ターミナル", "Terminal", "终端", "!term"),
    ("Диспетчер задач", "Task Manager", "タスク マネージャー", "Gerenciador de Tarefas", "任务管理器", "taskmgr.exe"),
    ("Параметры", "Settings", "設定", "Configurações", "设置", "ms-settings:"),
    ("Проводник", "File Explorer", "エクスプローラー", "Explorador de Arquivos", "文件资源管理器", "shell:MyComputerFolder"),
    ("Выполнить", "Run", "ファイル名を指定して実行", "Executar", "运行", "!run"),
    ("Рабочий стол", "Desktop", "デスクトップ", "Área de Trabalho", "桌面", "!desktop"),
    ("Представление задач", "Task View", "タスク ビュー", "Visão de Tarefas", "任务视图", "!taskview"),
];
const WINX_POWER: [(&str, &str, &str, &str, &str, &str); 5] = [
    ("Блокировка", "Lock", "ロック", "Bloquear", "锁定", "!lock"),
    ("Сон", "Sleep", "スリープ", "Suspender", "睡眠", "!sleep"),
    ("Гибернация", "Hibernate", "休止状態", "Hibernar", "休眠", "!hibernate"),
    ("Перезагрузка", "Restart", "再起動", "Reiniciar", "重启", "!restart"),
    ("Завершение работы", "Shut down", "シャットダウン", "Desligar", "关机", "!shutdown"),
];
/// The letters of each Win+X item in order, Windows' own (#321): Win+X, U, U shuts down; U, R restarts. The test below
/// keeps them on their items: one item added on top once shifted them all, and U, U hibernated.
const WINX_KEYS: [&str; 21] = ["b", "f", "o", "v", "y", "m", "w", "k", "g", "i", "t", "n", "e", "r", "d", "", "", "us", "uh", "ur", "uu"];

// ---------- window magnet (#133): a dragged window that ends near a screen edge or another window's edge sticks to it ----------


unsafe fn click(h: i32, left: bool, mid: bool) {
    liquid::note(&format!("click {h} left {left}"));
    match h {
        // the wide pill is a search field itself: typing goes into it, the results open over it (#228)
        SEARCH if left && lead_keys().iter().filter(|&&k| k == SEARCH).count() > 1 => {
            fly::toggle(fly::Kind::Start);
            let bar = BAR.load(Relaxed) as HWND;
            let (mut r, mut c): (RECT, RECT) = (zeroed(), zeroed());
            GetWindowRect(bar, &mut r);
            GetClientRect(bar, &mut c);
            if fly::is_open(fly::Kind::Start) {
                if let Some(x) = layout(c.right).lead_pos(SEARCH) {
                    fly::move_over_pill(r.left + x);
                }
            }
        }
        SEARCH if left => {
            // our search (rs-launcher listens for Alt+Space); without it the Start panel's own search
            let exe = std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join(r"rs-search\rs-launcher.exe")).filter(|p| p.is_file());
            if let Some(exe) = exe {
                if !open_launcher() {
                    // killed: restart it; faked Alt+Space opens the window menu (#291)
                    let _ = i18n::launch::program(&exe.to_string_lossy());
                    fly::toggle(fly::Kind::Start);
                }
            } else {
                fly::toggle(fly::Kind::Start);
            }
        }
        // virtual desktops (#83). Task View lives in explorer's shell: without it Win+Tab does nothing (#120), so the button
        // opens our window grid instead (the Alt+Tab one: click a card, arrows + Enter, Esc or the button again closes)
        TASKVIEW if left && !find_other("Shell_TrayWnd").is_null() => keys(&[VK_LWIN, VK_TAB]),
        // right click: the virtual desktops (#367). Windows' own shortcuts for them need Explorer, like Win+Tab above
        TASKVIEW if !left && !mid && !find_other("Shell_TrayWnd").is_null() => desktops_menu(tip_cx(&bar_layout(BAR.load(Relaxed) as HWND), TASKVIEW)),
        TASKVIEW if left => {
            if IsWindowVisible(SWWND.get()) != 0 {
                SWITCHING.store(false, Relaxed);
                alt_done(true);
            } else {
                SWITCHING.store(true, Relaxed);
                alt_tab(false);
                // no Alt to release here, so an outside click has to close it (#863)
                SetTimer(SWWND.get(), SW_OUTSIDE_TIMER, 30, None);
            }
        }
        // left: the language picker; right: straight to the next one (Win+Space is explorer's, gone under rs-shell)
        LANG if left => lang_menu(BAR.load(Relaxed) as HWND),
        LANG => next_lang(BAR.load(Relaxed) as HWND, false),
        WIFI_I if left => fly::toggle_click(fly::Kind::Quick),
        WIFI_I => match net_right_click(quick::has_wifi()) {
            NetRightClick::WifiFlyout => fly::toggle_click(fly::Kind::Wifi),
            NetRightClick::SettingsMenu => {
                // right click with no wireless adapter: only Network settings (like Windows 11's Ethernet icon)
                let items = vec![
                    fly::MItem::new(t!("Параметры сети", "Network settings", ja: "ネットワーク設定", pt: "Configurações de rede", zh: "网络设置", es: "Configuración de red", de: "Netzwerkeinstellungen", fr: "Paramètres réseau", tr: "Ağ ayarları", tw: "網路設定")),
                ];
                fly::menu(tip_cx(&bar_layout(BAR.load(Relaxed) as HWND), WIFI_I), None, items, |_| {
                    open(&wide("ms-settings:network"));
                });
            }
        },
        // right click on the speaker: straight to the list of sound outputs
        VOL_I if !left => {
            fly::close_now();
            fly::output_menu(false);
        }
        VOL_I | BAT_I | DEV_I => fly::toggle_click(fly::Kind::Quick),
        CLOCK | BELL if left => fly::toggle_click(fly::Kind::Cal), // the notifications are under the calendar
        CLOCK => clock_menu(tip_cx(&bar_layout(BAR.load(Relaxed) as HWND), CLOCK)), // right click: date and time and notifications (#126)
        SHOWDESK if left => winrust_common::desktop::toggle(),
        POW_R | POW_S | POW_H if left => power_click(h),
        POW_R => restart_menu(tip_cx(&bar_layout(BAR.load(Relaxed) as HWND), POW_R)),
        KEYB if left => fly::touch_keyboard(),
        TRASH if left => { open(&wide("shell:RecycleBinFolder")); }
        TRASH => {
            let items = vec![fly::MItem::new(t!("Очистить корзину", "Empty Recycle Bin", ja: "ごみ箱を空にする", pt: "Esvaziar Lixeira", zh: "清空回收站", es: "Vaciar la Papelera", de: "Papierkorb leeren", fr: "Vider la Corbeille", tr: "Geri Dönüşüm Kutusunu boşalt", tw: "清理資源回收筒", ko: "휴지통 비우기"))];
            fly::menu(tip_cx(&bar_layout(BAR.load(Relaxed) as HWND), TRASH), None, items, |_| {
                // Windows asks before it deletes; its own thread, a big bin takes a while
                std::thread::spawn(|| unsafe { windows_sys::Win32::UI::Shell::SHEmptyRecycleBinW(null_mut(), null(), 0) });
            });
        }
        // WinRust Settings, as asked (#852); the bar's own settings are on right-click. Without it: the bar's.
        GEAR => match winrust_settings().map(|exe| i18n::launch::program(&exe.to_string_lossy())) {
            Some(true) => {}
            _ => bar_settings(),
        },
        TAPP..=-900 => {
            let slot = (h - TAPP) as usize;
            if slot == 0 {
                if left {
                    fly_toggle();
                } else if !mid {
                    choose_shown(); // right-click / two-finger tap: manage which icons stay on the bar
                }
            } else if mid || (left && GetAsyncKeyState(VK_CONTROL as i32) < 0) {
                if let Some(k) = bar_idx().get(slot - 1).and_then(|&i| TAPPS.with_borrow(|t| t.get(i).map(|x| x.key.clone()))) {
                    toggle_shown(&k); // back into the flyout
                    fly_refresh();
                }
            } else {
                let ti = bar_idx().get(slot - 1).and_then(|&i| TAPPS.with_borrow(|t| t.get(i).map(|x| (x.hwnd, x.uid, x.cb, x.ver))));
                ti.into_iter().for_each(|ti| tray_click(ti, left));
            }
        }
        0 if left => fly::toggle_click(fly::Kind::Start),
        0 => start_menu(tip_cx(&bar_layout(BAR.load(Relaxed) as HWND), 0)),
        1.. => {
            if mid && opt(Opt::MidNew) != 0 {
                if let Some(button) = button_key(h) {
                    launch_instance(button);
                }
                return;
            }
            let (wins, pin) = BTNS.with_borrow(|b| b.get(h as usize).map(|b| (b.wins.clone(), b.pin))).unwrap_or_default();
            match (wins.first(), left) {
                // not running: launch the pinned app (a Store app may have updated since the pins were loaded)
                (None, true) => {
                    let launch = PINS.with_borrow_mut(|pins| pin.and_then(|i| pins.get_mut(i)).map(|p| {
                        if !p.file_manager {
                            p.target = fix_msix_pin(&p.lnk, &p.target).unwrap_or(std::mem::take(&mut p.target));
                        }
                        (p.file_manager, p.lnk.clone(), p.target.clone())
                    }));
                    if let Some((manager, lnk, target)) = launch {
                        if mac_dock() {
                            // the Mac's launch bounce, until the app's window shows up
                            if let Some(p) = pin {
                                mac::bounce(-(p as isize) - 1, false);
                            }
                        }
                        if manager {
                            if let Some(exe) = file_manager::replacement() { open_file_manager(&exe, false); }
                        } else if let Some(w) = hidden_window_of(&target) {
                            // the app is running with its window hidden: show it instead of starting a second instance
                            if IsIconic(w) != 0 { ShowWindow(w, SW_RESTORE); } else { ShowWindow(w, SW_SHOW); }
                            bring(w);
                        } else {
                            open(&lnk);
                        }
                    }
                }
                (Some(&w), false) => close_window(w), // right / middle click
                // several windows of one app: pick which one (the same list the right-click menu opens with)
                (Some(_), true) if wins.len() > 1 => {
                    if !click_group(&wins) {
                        let bar = BAR.load(Relaxed) as HWND;
                        if opt(Opt::MenuClick) != 0 || !thumbs::show_preview(h, tip_cx(&bar_layout(bar), h)) {
                            app_menu(bar, h); // (#358)
                        }
                    }
                }
                (Some(&w), true) => {
                    // like the Windows taskbar: the active app's button minimizes it, a minimized one restores, any other raises
                    let fg = GetForegroundWindow();
                    if wins.contains(&fg) && IsIconic(fg) == 0 {
                        note_minimize(fg);
                        ShowWindowAsync(fg, SW_MINIMIZE); // never wait for the app: a busy one held the bar
                    } else {
                        bring(w);
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

#[repr(C)]
struct ShellHookInfo {
    hwnd: HWND,
    rc: RECT,
}

const APPCOMMAND_BROWSER_SEARCH: u32 = 5;
const APPCOMMAND_VOLUME_MUTE: u32 = 8;
const APPCOMMAND_VOLUME_DOWN: u32 = 9;
const APPCOMMAND_VOLUME_UP: u32 = 10;
const APPCOMMAND_MEDIA_NEXTTRACK: u32 = 11;
const APPCOMMAND_MEDIA_PREVIOUSTRACK: u32 = 12;
const APPCOMMAND_MEDIA_STOP: u32 = 13;
const APPCOMMAND_MEDIA_PLAY_PAUSE: u32 = 14;
const APPCOMMAND_LAUNCH_MAIL: u32 = 15;
const APPCOMMAND_LAUNCH_APP1: u32 = 17;
const APPCOMMAND_LAUNCH_APP2: u32 = 18;
const APPCOMMAND_MEDIA_PLAY: u32 = 46;
const APPCOMMAND_MEDIA_PAUSE: u32 = 47;

/// HSHELL_GETMINRECT: a window is minimizing / restoring and asks where its taskbar button is: the shrink animation
/// flies there instead of to the bottom left corner of the screen.
/// `info` comes from any sender (the message is let past UIPI), so it is never dereferenced: Read/WriteProcessMemory on
/// ourselves fail instead of crashing, and nothing is written unless the struct holds a live window.
unsafe fn min_rect(info: usize, bar: HWND) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
    let me = windows_sys::Win32::System::Threading::GetCurrentProcess();
    let mut got: ShellHookInfo = zeroed();
    if ReadProcessMemory(me, info as *const _, &mut got as *mut _ as *mut _, size_of::<ShellHookInfo>(), null_mut()) == 0 || IsWindow(got.hwnd) == 0 {
        return false;
    }
    let (w, l) = (got.hwnd, bar_layout(bar));
    let exe = exe_of(w);
    let i = BTNS.with_borrow(|b| b.iter().position(|b| b.wins.contains(&w)).or_else(|| b.iter().position(|b| !exe.is_empty() && b.wins.first().is_some_and(|&x| exe_of(x) == exe))));
    let (x, bw) = match i {
        Some(i) => (l.btn_pos(i as i32), l.btn_width(i as i32)),
        None => ((l.x0 + l.apps.0) / 2, l.bw), // no button (yet): the middle of the bar
    };
    let rc = if vert() {
        let left = bar_x() + sc(4);
        let x = crate::barmon::top() + x;
        RECT { left, top: x, right: left + bar_h() - sc(8), bottom: x + bw }
    } else {
        let (top, x) = (bar_top() + sc(4), x + bar_x_w().0);
        RECT { left: x, top, right: x + bw, bottom: top + bar_h() - sc(8) }
    };
    let to = info.wrapping_add(std::mem::offset_of!(ShellHookInfo, rc));
    WriteProcessMemory(me, to as *const _, &rc as *const _ as *const _, size_of::<RECT>(), null_mut()) != 0
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NetRightClick {
    WifiFlyout,
    SettingsMenu,
}

fn net_right_click(has_wifi: bool) -> NetRightClick {
    if has_wifi { NetRightClick::WifiFlyout } else { NetRightClick::SettingsMenu }
}

/// Screen coordinate along the bar's main axis for a client-area click `(x, y)` on the primary bar.
fn bar_click_axis(vertical: bool, bar_x: i32, x: i32, y: i32) -> i32 {
    if vertical { y } else { bar_x + x }
}

/// Screen x of the middle of a bar element, for its tooltip and menus.
unsafe fn tip_cx(l: &Layout, h: i32) -> i32 {
    // along the bar: screen x for a bottom bar, screen y for a side bar
    (if vert() { crate::barmon::top() } else { bar_x_w().0 }) + match h {
        GEAR => l.gear_x + sc(GEAR_X.1 / 2),
        TRASH => l.lead_pos(h).unwrap_or(l.x0) + l.bw / 2,
        SEARCH | TASKVIEW if mac_dock() => mac::lead_cx(h),
        BELL => mac::bell_x(l) + mac::bell_w() / 2,
        SEARCH | TASKVIEW => l.lead_pos(h).unwrap_or(l.x0) + l.bw / 2,
        CLOCK => (l.clock.0 + l.clock.1) / 2,
        SHOWDESK => l.clock.1 + sc(3),
        POW_R | POW_S | POW_H | KEYB => l.power.0 + power_keys().iter().position(|&k| k == h).unwrap_or(0) as i32 * sc(32) + sc(16),
        CPU_METER => l.wid.0 + widgets::meter_width() / 2,
        LANG => l.sys.0 + sc(lang_slot()) / 2,
        WIFI_I => l.sys.0 + sc(lang_slot()) + sc(SYS_WIFI) / 2,
        VOL_I => l.sys.0 + sc(lang_slot()) + sc(SYS_WIFI) + sc(SYS_VOL) / 2,
        BAT_I => l.sys.0 + sc(lang_slot()) + sc(SYS_WIFI) + sc(SYS_VOL) + sc(SYS_BAT) / 2,
        DEV_I => l.sys.1 - sc(SYS_END + SYS_DEV * devbat::list().len() as i32) / 2,
        t if (TAPP..TAPP + 100).contains(&t) => l.apps.0 + (t - TAPP - i32::from(!tray::chevron_shown())).max(0) * sc(24) + sc(12),
        i => l.btn_pos(i) + l.btn_width(i) / 2,
    }
}

unsafe fn bar_layout(hwnd: HWND) -> Layout {
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);
    layout(if vert() { r.bottom } else { r.right })
}

/// Registers the bar as an appbar with explorer (again after explorer restarts: its list starts empty).
unsafe fn appbar_new(hwnd: HWND) {
    let mut ab: APPBARDATA = zeroed();
    ab.cbSize = size_of::<APPBARDATA>() as u32;
    ab.hWnd = hwnd;
    ab.uCallbackMessage = CALLBACK;
    SHAppBarMessage(ABM_NEW, &mut ab);
    LAST_APPBAR.set((u32::MAX, 0, 0, 0, 0));
    EXP_TRAY.set(tray()[0]);
    watch_explorer(hwnd, EXP_TRAY.get());
}

/// True while a flashing window is in its "lit" phase (FLASH_TIMER toggles `FLASH_ON` every 500 ms).
fn flash_phase() -> bool { FLASH_ON.get() }

/// PID of a window; 0 when it is gone.
unsafe fn pid_of(w: HWND) -> u32 {
    let mut pid = 0u32;
    GetWindowThreadProcessId(w, &mut pid);
    pid
}

/// Any of `wins` is (a) listed as flashing, or (b) belongs to a process that has a flashing window.
/// (b) is what makes tray-only apps like WeChat flash their button: the window that calls
/// FlashWindowEx is hidden (closed to the tray), so it is not in the bar's window list, but the
/// chat windows the app keeps open are (#129).
fn flashing_in(wins: &[HWND]) -> bool {
    FLASH.with_borrow(|f| {
        f.iter().any(|&w| {
            wins.contains(&w) || {
                let pw = unsafe { pid_of(w) };
                pw != 0 && wins.iter().any(|&x| unsafe { pid_of(x) } == pw)
            }
        })
    })
}

/// A tray icon (by index into TAPPS) flashes when its owning process has a flashing window.
fn tray_flashing(ix: usize) -> bool {
    let pid = TAPPS.with_borrow(|t| t.get(ix).map_or(0, |ti| unsafe { pid_of(ti.hwnd) }));
    pid != 0 && FLASH.with_borrow(|f| f.iter().any(|&w| unsafe { pid_of(w) } == pid))
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == kb::WM_KB_FROM_DESKTOP { kb::from_desktop(hwnd, wp as i32); return 0; }
    if msg == kb::WM_KB_ACT { kb::on_a11y_click(hwnd, wp); return 0; }
    if msg == WM_KEYDOWN && kb::focused().is_some() {
        let shift = GetKeyState(VK_SHIFT as i32) < 0;
        if kb::on_key(hwnd, wp as u16, shift) { return 0; }
    }
    if msg == WM_KILLFOCUS && kb::focused().is_some() { kb::drop_focus(hwnd); return 0; }
    if msg == WM_GETOBJECT { if let Some(r) = kb::get_object(wp, lp) { return r; } }
    if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONUP) { drop_target::bar_press(msg == WM_LBUTTONDOWN); } // a held click of our own is no file drag
    if msg == i18n::shortcuts::msg() {
        i18n::shortcuts::reload(); // the shortcut settings changed: the keyboard hook reads the cached table
        settings::invalidate();
        hist::invalidate();
        return 0;
    }
    if msg == WM_SETTINGCHANGE {
        clear_clock_date(); // regional formats can change during the day
        // Send the usual style notification once, so open plugins also rebuild their text fonts.
        if wp == SPI_SETNONCLIENTMETRICS as usize && BAR.load(Relaxed) == hwnd as isize {
            i18n::style::broadcast();
        }
    }
    if (msg == WM_THEMECHANGED || (msg == WM_SETTINGCHANGE && wp == 0)) && i18n::style::refresh_windows_look() {
        // A saved look can change the bar's shape and opacity too, not just its RGB palette.
        if BAR.load(Relaxed) != 0 { relook(true); }
        i18n::style::broadcast();
        fly::invalidate();
        for popup in [SWWND.get(), thumbs::PVWND.get(), TIPWND.get(), TRAYFLY.get()] {
            if !popup.is_null() && IsWindowVisible(popup) != 0 { InvalidateRect(popup, null(), 0); }
        }
    }
    // another program (Settings) changed the look: the bar moves, resizes and repaints at once
    if msg == i18n::style::msg() && BAR.load(Relaxed) == hwnd as isize {
        i18n::style::reload();
        reload_icons();
        relook(true);
        second::invalidate();
        fly::invalidate();
    }
    if msg != 0 && msg == SH_MSG.get() {
        if wp == 5 && lp != 0 {
            return min_rect(lp as usize, hwnd) as isize; // HSHELL_GETMINRECT
        }
        // Without Explorer, nobody handles shell-level APPCOMMANDs (media keys, Calculator, Mail, etc., #572).
        if wp == HSHELL_APPCOMMAND as usize && !EXPLORER_UP.load(Relaxed) {
            return handle_appcommand(hwnd, appcommand_of(lp)) as isize;
        }
        let w = lp as HWND;
        match wp {
            0x8006 => {
                FLASH.with_borrow_mut(|f| if !f.contains(&w) { f.push(w) }); // HSHELL_FLASH
                FLASH_ON.set(true);
                SetTimer(hwnd, FLASH_TIMER, 500, None); // blink while a window asks for attention
            }
            4 | 0x8004 | 2 => FLASH.with_borrow_mut(|f| f.retain(|&x| x != w)), // activated (HSHELL_WINDOWACTIVATED / RUDEAPPACTIVATED), destroyed
            _ => return 0,
        }
        InvalidateRect(hwnd, null(), 0);
        second::invalidate();
        return 0;
    }
    if msg != 0 && msg == TB_MSG.get() {
        // also our own announce(): act only when explorer's taskbar is a new window (explorer restarted / came back)
        let t = tray()[0];
        if !t.is_null() && t != EXP_TRAY.get() {
            appbar_new(hwnd);
            hide_taskbar();
            place(hwnd);
        }
        return 0;
    }
    match msg {
        WM_INPUT => {
            touchpad::input(lp);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        msg if msg == winrust_common::fg::WM_FORCE => {
            winrust_common::fg::take_foreground(hwnd);
            return 0;
        }
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return 1,
        WM_TIMER if wp == 41 => mac::width_step(hwnd),
        WM_TIMER if wp == 43 => {
            KillTimer(hwnd, 43);
            liquid::refresh(hwnd);
            InvalidateRect(hwnd, null(), 0);
        }
        WM_TIMER if wp == 42 => {
            KillTimer(hwnd, 42);
            let h = HOT.get();
            if h >= 1 && !fly::any_open() && thumbs::show_preview(h, tip_cx(&bar_layout(hwnd), h)) {
                hide_tip(hwnd);
            }
        }
        WM_TIMER if wp == 2 && mac_dock() => {
            KillTimer(hwnd, 2);
            let h = HOT.get();
            if h != NONE && !(h == SEARCH && mac::search().2) && !fly::any_open() {
                if thumbs::preview_of() == h {
                    return 0; // back on the app whose previews are open: they say more than its name
                }
                thumbs::hide_preview(); // another app's
                let cx = tip_cx(&bar_layout(hwnd), h);
                show_tip(if h >= 0 { mac::label(h) } else { tip_text(h) }, cx, false);
                if h >= 1 {
                    SetTimer(hwnd, 42, 900, None);
                }
            }
        }
        WM_TIMER if wp == 2 => {
            KillTimer(hwnd, 2);
            let h = HOT.get();
            if h != NONE && !fly::any_open() {
                let cx = tip_cx(&bar_layout(hwnd), h);
                // an app button with windows shows their live previews (#92), anything else its tip
                if !thumbs::show_preview(h, cx) {
                    thumbs::hide_preview();
                    show_tip(tip_text(h), cx, false);
                }
            }
        }
        WM_TIMER if wp == 6 => {
            // the volume readout after a wheel turn, a screenshot's notice (which waits while the pointer is on it)
            if shot::notice_on() {
                shot::notice_tick(hwnd); // the fade line ticks, the pointer's presence holds it, the end brings the next shot up
            } else {
                let (mut pt, mut tr): (POINT, RECT) = (zeroed(), zeroed());
                GetCursorPos(&mut pt);
                GetWindowRect(TIPWND.get(), &mut tr);
                if pt.x >= tr.left && pt.x < tr.right && pt.y >= tr.top && pt.y < tr.bottom {
                    SetTimer(hwnd, 6, 1000, None);
                } else {
                    KillTimer(hwnd, 6);
                    shot::forget_notice();
                    hide_tip(hwnd);
                }
            }
        }
        WM_TIMER if wp == 3 => fs_update(hwnd),
        WM_TIMER if wp == 44 => edge_watch(hwnd),
        WM_TIMER if wp == 45 => drop_target::bring_rest(hwnd), // a drag rested on an app button: its first window comes forward
        WM_TIMER if wp == 46 => drop_target::drag_tick(), // a drag is over the bar: its picture stays above the bar, the cancel is polled
        EXPLORER_GONE => explorer_gone(hwnd),
        CLOSE_HOST => if wp == 0 { release_host(hwnd); } else { restore_host(); },
        WM_TIMER if wp == HOST_TIMER => host_back(hwnd),
        WM_TIMER if wp == 7 => {
            KillTimer(hwnd, 7);
            let (tid, before, next) = LANG_TRY.get();
            if GetKeyboardLayout(tid) as usize == before && !system_switcher() {
                // no explorer, so no system switcher to fall back on: ask the app's top-level window as well (some apps
                // only listen there, not on the focused child)
                PostMessageW(app_window(), WM_INPUTLANGCHANGEREQUEST, 0, next as isize);
            } else if GetKeyboardLayout(tid) as usize == before {
                let w = app_window();
                if GetForegroundWindow() != w {
                    force_fg(w); // Win+Space switches the window in front: put the app back there first
                }
                keys(&[VK_LWIN, VK_SPACE]); // the app ignored the request: the system switcher always works (with explorer)
            }
            refresh_lang();
        }
        WM_TIMER if wp == FLASH_TIMER => {
            // the flash blink: toggle the lit phase of flashing buttons and tray icons (1 s period)
            if FLASH.with_borrow(|f| f.is_empty()) {
                KillTimer(hwnd, FLASH_TIMER);
            } else {
                FLASH_ON.set(!FLASH_ON.get());
                InvalidateRect(hwnd, null(), 0);
                second::invalidate();
            }
        }
        WM_TIMER if wp == LANG_TIMER => {
            refresh_lang();
            drop_target::poll(); // a drag held over a button of an elevated bar (no drop target there) brings its window forward
        }
        LANG_READY => lang_ready(hwnd),
        WM_TIMER if wp == 9 => _ = InvalidateRect(hwnd, null(), 0), // the next charging bar
        WM_TIMER if wp == 4 => {
            InvalidateRect(hwnd, null(), 0);
        }
        WM_TIMER if wp == 5 => bar_step(hwnd),
        START_CHANGED => {
            fs_update(hwnd);
            // a game can sit topmost over a bar that never hid: Start came up alone, without it. Raise the bar with Start
            if fly::is_open(fly::Kind::Start) {
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        WIN_START => fly::toggle(fly::Kind::Start),
        ALT_TAB => alt_tab(wp == 1),
        WIN_NUM => win_num(wp),
        WIN_ARROW => win_arrow(wp, lp == 1),
        WIN_MIN => min_windows(wp),
        WIN_X => start_menu(tip_cx(&bar_layout(hwnd), 0)),
        FOCUS_WIN if IsWindow(wp as HWND) != 0 => {
            bring(wp as HWND);
            SetForegroundWindow(wp as HWND);
        }
        WIN_V => {
            let (x, w) = bar_x_w();
            hist::show(hwnd, x + w / 2);
        }
        WIN_EMOJI => emoji::show(),
        0x031D => hist::on_update(hwnd), // WM_CLIPBOARDUPDATE
        hist::READ => hist::read_done(),
        NEXT_LANG => next_lang(hwnd, wp == 1),
        TILE_WINDOWS => tile_windows(),
        ALT_UP if wp == 2 => alt_close(SW.with_borrow(|(_, i)| *i)),
        ALT_UP => alt_done(wp == 1),
        TOAST => {
            let fresh: Vec<notif::Note> = notif::FRESH.lock().unwrap().drain(..).collect();
            if let Some(n) = fresh.last() {
                island::note(&n.app, &n.text);
            }
            let text = fresh.iter().map(|n| format!("{}\n{}", n.app, n.text)).collect::<Vec<_>>().join("\n\n");
            if !text.is_empty() && !fly::any_open() && show_tip(text, tip_cx(&bar_layout(hwnd), CLOCK), false) {
                SetTimer(hwnd, 6, 6000, None);
            }
        }
        SNIP if wp == 1 && !prtsc_region() => screenshot_notice(hwnd, false),
        SNIP if wp == 3 => screenshot_notice(hwnd, true), // Alt: the window in front
        SNIP if wp == 4 => upload_notice(hwnd),
        SNIP if wp == 2 => clip_notice(hwnd),
        SNIP if wp == 5 => clip::text_notice(hwnd), // OCR of the selection: copied, or why not
        SNIP if wp == 7 => rec_notice(hwnd),
        SNIP if wp == 6 && rec::running() => rec::stop(), // Win+Shift+R again
        SNIP => {
            // the screen is copied as it is now: an open menu is in the picture, and the dimmed copy then covers
            // everything of ours (the desktop corner would take the selection's first click)
            mac::corner_hide();
            clip::start(wp == 6);
        }
        VOLKEY => {
            if wp == 2 { toggle_mute() } else { add_volume(if wp == 0 { 4 } else { -4 }) }
            KillTimer(hwnd, 2);
            if show_tip(vol_tip(), tip_cx(&bar_layout(hwnd), VOL_I), false) {
                SetTimer(hwnd, 6, 1200, None);
            }
            InvalidateRect(hwnd, null(), 0);
        }
        WM_DROPFILES => on_drop(hwnd, wp as HDROP),
        WM_TIMER if wp == 8 => {
            // window events since the last look (win_event): one refresh for the whole burst; defer until a slide lands so
            // EnumWindows / WM_GETICON / multi-bar repaints do not hitch the bar animation
            KillTimer(hwnd, 8);
            if bar_sliding() {
                WIN_DIRTY.set(true);
                return 0;
            }
            WIN_DIRTY.set(false);
            hide_taskbar_if_shown();
            refresh_windows();
            keep_in_place(hwnd); // content-fit sizing follows opened, closed, or retitled app buttons immediately
            repaint_if_changed(hwnd, false);
        }
        WM_TIMER => {
            second::follow_hidden(); // a display taken off or put back on the list in rust-settings
            if bar_sliding() {
                return 0;
            }
            hide_taskbar_if_shown();
            if work_area_drifted() && may_fix_drift() { fix_work_area_drift(hwnd); }
            refresh_status();
            note_front();
            argus::poll(hwnd); // an Argus readings strip is taken over, followed, or given back here
            if widgets::poll() {
                if HOT.get() == CPU_METER && IsWindowVisible(TIPWND.get()) != 0 {
                    show_tip(widgets::cpu_tip(), tip_cx(&bar_layout(hwnd), CPU_METER), false);
                }
                // a mod's widget text changed (a file date check, once a second); this tick may run on another window.
                // Only that strip is repainted: a pill keeps its width, so nothing else on the bar has to move (#466)
                let bar = BAR.load(Relaxed) as HWND;
                let l = bar_layout(bar);
                let mut cr: RECT = zeroed();
                GetClientRect(bar, &mut cr);
                let strip = RECT { left: (l.wid.0 - sc(4)).max(0), top: 0, right: (l.wid.1 + sc(4)).min(cr.right), bottom: cr.bottom };
                if strip.right > strip.left {
                    InvalidateRect(bar, &strip, 0);
                }
            }
            if TICK.get().is_multiple_of(5) {
                refresh_windows(); // safety net for a window event the hook did not report
            }
            if TICK.get().is_multiple_of(30) {
                i18n::shortcuts::reload(); // a safety net for a missed broadcast, kept off the hook thread
            }
            fs_update(hwnd); // style switches (auto-hide, dock) take effect without a window event
            keep_in_place(hwnd);
            repaint_if_changed(hwnd, true);
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xffff) as i16 as i32;
            let y = (lp >> 16) as i16 as i32;
            BUTTON_DRAG.with_borrow_mut(|d| if let Some(d) = d { d.cur_x = x; if (x - d.start_x).abs() >= sc(4) || (y - d.start_y).abs() >= sc(4) { d.moved = true; } });
            let moving = BUTTON_DRAG.with_borrow(|d| d.as_ref().filter(|d| d.moved).map(|d| d.button.clone()));
            if let Some(from) = moving {
                if !arrange::locked() {
                    if let Some(to) = drag_target(hwnd, x, y) { reorder_buttons(from, to); }
                }
                hide_tip(hwnd);
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            let h = hit(hwnd, (lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            TrackMouseEvent(&mut tme);
            if HOT.replace(h) != h {
                // the previews stay: the way up to them leaves the app's button, often across a neighbour's. They
                // close by themselves a moment after the pointer has left both them and their app (thumbs: timer 1)
                hide_tip(hwnd);
                KillTimer(hwnd, 42);
                if h != NONE {
                    // the Mac shows an app's name at once; its windows' previews only when the pointer rests
                    SetTimer(hwnd, 2, if mac_dock() { 380 } else { 450 }, None);
                }
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_MOUSELEAVE => {
            hide_tip(hwnd);
            KillTimer(hwnd, 42); // (not the previews: they are above the dock, and the pointer leaves it to reach them)
            HOT.set(-1);
            InvalidateRect(hwnd, null(), 0);
        }
        // the wheel on the Task View button goes through the virtual desktops (#367), with Explorer's own shortcuts
        WM_MOUSEWHEEL if HOT.get() == TASKVIEW && !find_other("Shell_TrayWnd").is_null() => step_desktops(if (wp >> 16) as i16 > 0 { -1 } else { 1 }),
        WM_MOUSEWHEEL => {
            add_volume(if (wp >> 16) as i16 > 0 { 2 } else { -2 }); // wheel anywhere on the bar = volume
            press(VOL_I); // the speaker flashes so it is clear what the wheel changed
            KillTimer(hwnd, 2);
            if !fly::any_open() && show_tip(vol_tip(), tip_cx(&bar_layout(hwnd), VOL_I), false) {
                SetTimer(hwnd, 6, 1200, None); // and the level shows above it for a moment
            }
            InvalidateRect(hwnd, null(), 0);
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let x = (lp & 0xffff) as i16 as i32;
            let y = (lp >> 16) as i16 as i32;
            let h = hit(hwnd, x, y);
            if msg == WM_LBUTTONDOWN {
                if let Some(button) = button_key(h) {
                    let grab = if vert() { 0 } else { (x - bar_layout(hwnd).btn_pos(h)).clamp(0, bar_layout(hwnd).bw) };
                    BUTTON_DRAG.set(Some(ButtonDrag { button, new_instance: shift_click(msg, wp), start_x: x, start_y: y, moved: false, grab, cur_x: x }));
                    SetCapture(hwnd);
                    hide_tip(hwnd);
                    thumbs::hide_preview();
                    press(h);
                    InvalidateRect(hwnd, null(), 0);
                    return 0;
                }
            }
            // a tray icon can be dragged to another place (#821): its click waits for the release
            if msg == WM_LBUTTONDOWN && GetAsyncKeyState(VK_CONTROL as i32) >= 0 && let Some(key) = tray_key(h) {
                TRAY_DRAG.set(Some(key));
                SetCapture(hwnd);
                hide_tip(hwnd);
                press(h);
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            hide_tip(hwnd);
            thumbs::hide_preview();
            if h != NONE {
                press(h);
            }
            if h == NONE && msg == WM_RBUTTONDOWN {
                fly::context_menu(bar_click_axis(vert(), if vert() { crate::barmon::top() } else { bar_x_w().0 }, x, y)); // right click on an empty spot
            } else if h >= 1 && msg == WM_RBUTTONDOWN {
                app_menu(hwnd, h);
            } else {
                click(h, msg == WM_LBUTTONDOWN, msg == WM_MBUTTONDOWN);
            }
            InvalidateRect(hwnd, null(), 0);
        }
        WM_LBUTTONUP => {
            if let Some(key) = TRAY_DRAG.take() {
                ReleaseCapture();
                let h = hit(hwnd, (lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
                if let Some(target) = tray_key(h) {
                    if target == key { click(h, true, false); } else { drag_shown(&key, &target); }
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            let drag = BUTTON_DRAG.take();
            if let Some(drag) = drag {
                ReleaseCapture();
                let target = hit(hwnd, (lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32);
                if drag.moved {
                    if !arrange::locked() { // "Lock the taskbar" stops the buttons from being dragged into a new order
                        if let Some(to) = drag_target(hwnd, (lp & 0xffff) as i16 as i32, (lp >> 16) as i16 as i32) { reorder_buttons(drag.button, to); }
                        save_button_order();
                    }
                } else if button_key(target).as_ref() == Some(&drag.button) {
                    if drag.new_instance { launch_instance(drag.button); } else { click(target, true, false); }
                }
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_CAPTURECHANGED => { TRAY_DRAG.take(); if BUTTON_DRAG.take().is_some_and(|d| d.moved) { save_button_order(); } }
        CALLBACK => {
            if wp == ABN_FULLSCREENAPP as usize {
                fs_update(hwnd);
            } else if wp == ABN_POSCHANGED as usize && work_area_drifted() && may_fix_drift() {
                place(hwnd);
            }
        }
        WM_DPICHANGED => {
            fly::close_now();
            liquid::refresh(hwnd);
            reset_drift_gate();
            DISPLAY_AT.set(now_ms());
            barmon::apply();
            let dpi = (wp & 0xffff) as u32;
            let s = if dpi > 0 { dpi as f32 / 96.0 } else { main_bar_scale() };
            apply_main_scale(s);
            place(hwnd);
        }
        WM_DISPLAYCHANGE => {
            fly::close_now();
            liquid::refresh(hwnd);
            reset_drift_gate();
            DISPLAY_AT.set(now_ms());
            barmon::apply(); // the chosen monitor may have come, gone or moved
            if !apply_main_scale(main_bar_scale()) {
                second::clear_icons();
            }
            place(hwnd);
        }
        // the wallpaper changed: the glass shows the new one (a moment later, once it is on screen)
        WM_SETTINGCHANGE if wp == 0x14 && mac_dock() => {
            SetTimer(hwnd, 43, 700, None);
        }
        WM_SETTINGCHANGE if wp == SPI_SETWORKAREA as usize => {
            if work_area_drifted() && may_fix_drift() { fix_work_area_drift(hwnd); }
        }
        WM_DESTROY => {
            lang::stop();
            drop_target::uninstall(hwnd);
            let mut ab: APPBARDATA = zeroed();
            ab.cbSize = size_of::<APPBARDATA>() as u32;
            ab.hWnd = hwnd;
            SHAppBarMessage(ABM_REMOVE, &mut ab);
            let [l, t, r, b] = barmon::rect();
            set_work_area(RECT { left: l, top: t, right: r, bottom: b }); // ours: give the strip back
            second::release();
            release_host(hwnd);
            argus::release(hwnd); // the readings strip goes back under its taskbar before the bar's children go down
            show_taskbar(OLD_STATE.get());
            forget_taskbar_state();
            rec::finish(); // a recording's file does not play until it is closed
            announce(); // icons go back to explorer's tray
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

unsafe fn init_dpi_awareness() {
    use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
        SetProcessDPIAware();
    }
}

pub(crate) unsafe fn main_bar_scale() -> f32 {
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let (mut dx, mut dy) = (0u32, 0u32);
    let mon = barmon::hmon();
    if !mon.is_null() && GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 && dx > 0 {
        return dx as f32 / 96.0;
    }
    let dc = GetDC(null_mut());
    let s = GetDeviceCaps(dc, LOGPIXELSX as i32) as f32 / 96.0;
    ReleaseDC(null_mut(), dc);
    if s > 0.0 { s } else { 1.0 }
}

pub(crate) unsafe fn apply_main_scale(s: f32) -> bool {
    if !s.is_finite() || s <= 0.0 {
        return false;
    }
    let changed = (SCALE.get() - s).abs() >= 0.001;
    SCALE.set(s);
    SCALE_BITS.store(s.to_bits(), Relaxed);
    if changed {
        reload_icons();
    }
    changed
}

fn main() {
    unsafe {
        // `topbar --activate <app id>`: the short-lived helper of an elevated bar (see activate_app); no bar, no hooks
        let argv: Vec<String> = std::env::args().collect();
        if let Some(id) = activate_request(&argv) {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            std::process::exit(if activate_here(id) { 0 } else { 1 }); // the exit code tells whether the app started
        }
        if std::env::args().any(|a| a == "--restore") {
            show_taskbar(saved_taskbar_state().unwrap_or(ABS_ALWAYSONTOP as usize));
            forget_taskbar_state();
            barmon::apply();
            let [l, t, r, b] = barmon::rect();
            set_work_area(RECT { left: l, top: t, right: r, bottom: b }); // a killed bar's reserved strip
            second::restore_work_areas();
            announce(); // a killed bar took its tray icons with it; apps re-register with explorer
            return;
        }
        if let Some(file) = std::env::args().skip_while(|a| a != "--edit").nth(1) {
            shot::edit(std::path::Path::new(&file)); // a picture in the editor a screenshot's notice opens
            return;
        }
        if std::env::args().any(|a| a == "--shot") {
            init_dpi_awareness();
            barmon::apply();
            let s = main_bar_scale();
            SCALE.set(s);
            SCALE_BITS.store(s.to_bits(), Relaxed);
            let (mut tok, mut inp): (usize, GdiplusStartupInput) = (0, zeroed());
            inp.GdiplusVersion = 1;
            GdiplusStartup(&mut tok, &inp, null_mut());
            screenshot();
            return;
        }
        // `topbar --clip [video]`: the clipper of Win+Shift+S without a bar, until it and a recording it started are done
        if std::env::args().any(|a| a == "--clip") {
            SetProcessDPIAware();
            winrust_common::style::load_private_fonts();
            let (mut tok, mut inp): (usize, GdiplusStartupInput) = (0, zeroed());
            inp.GdiplusVersion = 1;
            GdiplusStartup(&mut tok, &inp, null_mut());
            clip::run(std::env::args().any(|a| a == "video"));
            while rec::running() {
                thread::sleep(std::time::Duration::from_millis(50));
            }
            return;
        }
        // `topbar --preview quick|wifi|start|menu|month|settings`: one flyout (or the settings window) on its own (no bar, no hooks),
        // to look at a style change (`month`: the calendar the island's date opens); the process is closed by hand
        // `topbar --end-app <window handle> [dry]`: what "End process" does for that window's app, without a bar (to
        // check it on a window made for the test); with `dry` it only lists the processes in the trace file
        if let Some(h) = std::env::args().skip_while(|a| a != "--end-app").nth(1).and_then(|h| h.parse::<isize>().ok()) {
            end_app(&[h as HWND], std::env::args().any(|a| a == "dry"));
            return;
        }
        if let Some(p) = std::env::args().skip_while(|a| a != "--preview").nth(1) {
            init_dpi_awareness();
            barmon::apply();
            let s = main_bar_scale();
            SCALE.set(s);
            SCALE_BITS.store(s.to_bits(), Relaxed);
            let catalog = (p == "start").then(|| thread::Builder::new().spawn(fly::load_apps));
            winrust_common::style::load_private_fonts();
            let (mut tok, mut inp): (usize, GdiplusStartupInput) = (0, zeroed());
            inp.GdiplusVersion = 1;
            GdiplusStartup(&mut tok, &inp, null_mut());
            fly::init(GetModuleHandleW(null()));
            fly::PREVIEW.store(true, Relaxed);
            // as the running bar sees it, so the tiles that depend on it look the same: its own tray host window is not Explorer's
            let pid = |h: HWND| {
                let mut p = 0;
                GetWindowThreadProcessId(h, &mut p);
                p
            };
            let (bar, class) = (FindWindowW(wide("topbar").as_ptr(), null()), wide("Shell_TrayWnd"));
            let mut h = null_mut();
            EXPLORER_UP.store(
                loop {
                    h = FindWindowExW(null_mut(), h, class.as_ptr(), null());
                    if h.is_null() || bar.is_null() || pid(h) != pid(bar) {
                        break !h.is_null();
                    }
                },
                Relaxed,
            );
            if let Some(file) = std::env::var_os("OXID_PREVIEW_SHOT") {
                let _ = liquid::PICTURE.set(file.into());
            }
            if p == "settings" {
                settings::bar_settings();
            } else if p == "menu" {
                // an app button's menu with three windows, laid out like app_menu's; nothing in it acts
                let row = |t: &str| fly::MItem::new(t).closable();
                let items = vec![
                    row("README.md - Notepad"),
                    row("notes.txt - Notepad"),
                    row("todo.txt - Notepad"),
                    fly::MItem::new(t!("Новое окно", "New window", ja: "新しいウィンドウ", pt: "Nova janela", zh: "新建窗口", es: "Nueva ventana", de: "Neues Fenster", fr: "Nouvelle fenêtre", tr: "Yeni pencere", tw: "開啟新視窗")).sep(),
                    fly::MItem::new(t!("Закрыть все окна", "Close all windows", ja: "すべてのウィンドウを閉じる", pt: "Fechar todas as janelas", zh: "关闭所有窗口", es: "Cerrar todas las ventanas", de: "Alle Fenster schließen", fr: "Fermer toutes les fenêtres", tr: "Tüm pencereleri kapat", tw: "關閉所有視窗")).hint("Alt+F4").sep(),
                    fly::MItem::new(t!("Завершить процесс", "End process", ja: "プロセスを終了", pt: "Finalizar processo", zh: "结束进程", es: "Finalizar proceso", de: "Prozess beenden", fr: "Terminer le processus", tr: "İşlemi sonlandır", tw: "結束處理程序")).danger(),
                ];
                let sub = tf!("Запущено · {}", "Running · {}", ja: "実行中 · {}", pt: "Em execução · {}", zh: "运行中 · {}", es: "En ejecución · {}", de: "Aktiv · {}", fr: "En cours · {}", tr: "Çalışıyor · {}", tw: "執行中 · {}", windows_ru(3));
                fly::menu(barmon::width() / 2, Some((null_mut(), "\u{E8A5}", "Notepad".into(), sub)), items, |_| {});
                fly::menu_closer(|_| {});
            } else if p == "month" {
                fly::toggle_month(barmon::left() + barmon::width() / 2, barmon::top() + sc(40));
            } else if p == "clip" {
                hist::preview(null_mut());
            } else if p == "alttab" {
                // the Alt+Tab grid on its own: a dev hook for the UIA tree and screen-reader announcements (no bar, no hook)
                let hi = GetModuleHandleW(null());
                let swc = wide("topbar_alttab");
                RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(sw_proc), hInstance: hi, lpszClassName: swc.as_ptr(), ..zeroed() });
                let sw = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, swc.as_ptr(), null(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), hi, null());
                SWWND.set(sw);
                sw_a11y::init(sw);
                alt_tab(false);
            } else if p == "start" {
                fly::preview_start(catalog.and_then(|r| r.ok()));
                if let Ok(q) = std::env::var("OXID_PREVIEW_TYPE") {
                    fly::preview_type(&q); // as if this had been typed into the search
                }
            } else {
                fly::toggle(match p.as_str() { "wifi" => fly::Kind::Wifi, "bt" => fly::Kind::Bt, "cal" => fly::Kind::Cal, _ => fly::Kind::Quick });
            }
            let mut msg: MSG = zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                if msg.message == ALT_TAB {
                    alt_tab(msg.wParam == 1); // --preview alttab: the next card, as the keyboard hook would ask
                    continue;
                }
                if msg.message == ALT_UP {
                    alt_done(msg.wParam == 1); // --preview alttab: Alt released / Esc, as the keyboard hook would ask
                    continue;
                }
                if fly::start_admin_key(&msg) { continue; }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            return;
        }
        // Atomic single-instance guard (FindWindow alone raced when two launchers started us at once); the handle lives until exit.
        let m = windows_sys::Win32::System::Threading::CreateMutexW(null(), 0, wide("Local\\topbar-single").as_ptr());
        if m.is_null() || GetLastError() == ERROR_ALREADY_EXISTS || !FindWindowW(wide("topbar").as_ptr(), null()).is_null() {
            return; // already running
        }
        // our Shell_TrayWnd up before Explorer's kept a sign-in Explorer from becoming the shell (no Settings, no Win+I)
        winrust_common::settings::wait_for_explorer(std::time::Duration::from_secs(45));
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // Without explorer nobody hides minimized windows: they sit as small caption stubs at the bottom left of the screen.
        // ARW_HIDE moves them off screen (this session only: fWinIni 0 does not touch the saved setting).
        let mut mm: MINIMIZEDMETRICS = zeroed();
        mm.cbSize = size_of::<MINIMIZEDMETRICS>() as u32;
        if SystemParametersInfoW(SPI_GETMINIMIZEDMETRICS, mm.cbSize, &mut mm as *mut _ as *mut _, 0) != 0 {
            mm.iArrange |= ARW_HIDE;
            SystemParametersInfoW(SPI_SETMINIMIZEDMETRICS, mm.cbSize, &mut mm as *mut _ as *mut _, 0);
        }
        let (mut gtok, mut gin): (usize, GdiplusStartupInput) = (0, zeroed());
        gin.GdiplusVersion = 1;
        GdiplusStartup(&mut gtok, &gin, null_mut()); // anti-aliased shapes; fill() falls back to GDI if this failed
        winrust_common::style::load_private_fonts(); // Inter for the macOS style, when it ships next to the exe
        TB_MSG.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
        SH_MSG.set(RegisterWindowMessageW(wide("SHELLHOOK").as_ptr()));
        init_dpi_awareness();
        barmon::apply(); // the monitor chosen for the main bar (default: the primary one)
        let s = main_bar_scale();
        SCALE.set(s);
        SCALE_BITS.store(s.to_bits(), Relaxed);
        thread::spawn(fly::load_apps); // overlap the shortcut scan with reading tray preferences and pins
        // our own list once the user moved an icon; before that, what Windows 11 shows on its taskbar
        SHOWN.set(std::fs::read_to_string(appdata_file("topbar-tray.txt")).ok().map(|s| s.lines().map(str::to_string).collect()).or_else(windows_promoted));
        load_pins();
        fly::init(GetModuleHandleW(null()));
        thread::spawn(winrust_common::eco::auto_loop); // efficiency mode for background CPU hogs while the Game profile is on
        thread::spawn(winrust_common::mem::auto_loop); // standby purge when memory runs short, switched on from the task manager's Speed page
        let hi = GetModuleHandleW(null());
        let class = wide("topbar");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hi, hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: class.as_ptr(), ..zeroed() };
        RegisterClassW(&wc);
        let [bx, by, br, _] = barmon::rect();
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED, class.as_ptr(), class.as_ptr(), WS_POPUP, bx, by, br - bx, bar_h(), null_mut(), null_mut(), hi, null());
        create_host();
        // The bar may run elevated while apps and explorer do not; UIPI would drop their messages to us (appbar callbacks).
        ChangeWindowMessageFilterEx(hwnd, SH_MSG.get(), MSGFLT_ALLOW, null_mut());
        ChangeWindowMessageFilterEx(hwnd, CALLBACK, MSGFLT_ALLOW, null_mut());
        ChangeWindowMessageFilterEx(hwnd, TB_MSG.get(), MSGFLT_ALLOW, null_mut()); // explorer restarted (it runs unelevated)
        drop_target::install(hwnd); // OLE drops: a file on an app's button opens with it; WM_DROPFILES stays as well
        ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, null_mut());
        ChangeWindowMessageFilterEx(hwnd, kb::WM_KB_FROM_DESKTOP, MSGFLT_ALLOW, null_mut()); // rust-explorer (not elevated) posts it
        kb::init(hwnd);
        let fc = wide("topbar_trayfly");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(fly_proc), hInstance: hi, hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: fc.as_ptr(), ..zeroed() });
        TRAYFLY.set(CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, fc.as_ptr(), null(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), hi, null()));
        let tipc = wide("topbar_tip");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(tip_proc), hInstance: hi, lpszClassName: tipc.as_ptr(), ..zeroed() });
        TIPWND.set(CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, tipc.as_ptr(), null(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), hi, null()));
        let swc = wide("topbar_alttab");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(sw_proc), hInstance: hi, lpszClassName: swc.as_ptr(), ..zeroed() });
        SWWND.set(CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, swc.as_ptr(), null(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), hi, null()));
        sw_a11y::init(SWWND.get());
        let pvc = wide("topbar_preview");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(thumbs::pv_proc), hInstance: hi, hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: pvc.as_ptr(), ..zeroed() });
        thumbs::PVWND.set(CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, pvc.as_ptr(), null(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), hi, null()));
        OLD_STATE.set(remember_taskbar_state());
        appbar_new(hwnd);
        // Without explorer nobody is the "taskman" window, so Windows treats minimized windows as loose icons and leaves
        // them as caption stubs on the desktop. Becoming that window (what explorer's taskbar does) makes them hide properly
        // and gets us HSHELL_GETMINRECT. Only when explorer's taskbar is absent: with it running its own registration stays.
        if find_other("Shell_TrayWnd").is_null() {
            if let Some(f) = GetProcAddress(GetModuleHandleW(wide("user32.dll").as_ptr()), b"SetTaskmanWindow\0".as_ptr()) {
                std::mem::transmute::<_, unsafe extern "system" fn(HWND) -> i32>(f)(hwnd);
            }
        }
        // window events for the shell (minimize target, HSHELL_FLASH): also next to explorer, whose taskbar we hide
        RegisterShellHookWindow(hwnd);
        hide_taskbar();
        lang::init(hwnd);
        refresh_lang();
        place(hwnd);
        refresh();
        update_remote_fg(GetForegroundWindow());
        quick::refresh();
        announce(); // apps already running re-add their icons to us
        SetTimer(hwnd, 1, 1000, None); // status poll; windows come from win_event
        SetTimer(hwnd, LANG_TIMER, 80, None); // Shift can change IME mode without changing the layout or focus
        BAR.store(hwnd as isize, Relaxed);
        touchpad::listen(hwnd); // three-finger swipe down: Explorer's own does nothing while its taskbar is hidden
        i18n::shortcuts::allow_broadcast(hwnd as _); // the bar may run elevated, rust-shortcuts does not
        shared::let_users_write();
        hist::init(hwnd);
        island::update(); // the Dynamic Island, when it is switched on
        bar_anim(hwnd); // the bar slides in (it starts hidden above the screen)
        mac::welcome(); // a first install of Oxid: its welcome page, once
        SetTimer(hwnd, 3, 250, None); // fullscreen watch
        windows_sys::Win32::UI::Accessibility::SetWinEventHook(0x000A, 0x000B, null_mut(), Some(snap_proc), 0, 0, 0); // EVENT_SYSTEM_MOVESIZESTART..END
        // Foreground includes our own popups, so opening Start or another panel dismisses the tray.
        windows_sys::Win32::UI::Accessibility::SetWinEventHook(0x0003, 0x0003, null_mut(), Some(win_event), 0, 0, 0);
        // Minimize start/end, create..hide, name, cloaked/uncloaked (2 = WINEVENT_SKIPOWNPROCESS). Not
        // LOCATIONCHANGE: it fires for every caret and cursor move; a fullscreen switch comes as ABN_FULLSCREENAPP and the 1 s tick
        for (a, b) in [(0x0016, 0x0017), (0x8000, 0x8003), (0x800C, 0x800C), (0x8017, 0x8018)] {
            windows_sys::Win32::UI::Accessibility::SetWinEventHook(a, b, null_mut(), Some(win_event), 0, 0, 2);
        }
        i18n::shortcuts::reload();
        let legacy_shot = opt(Opt::ShotKey);
        if legacy_shot != 0 {
            if i18n::shortcuts::get(i18n::shortcuts::Action::BarScreenshot) == i18n::shortcuts::Action::BarScreenshot.default() {
                let _ = i18n::shortcuts::set(i18n::shortcuts::Action::BarScreenshot, shotcfg::to_shortcut(legacy_shot));
            }
            set_opt(Opt::ShotKey, 0);
        }
        snip::watch_external_capture();
        thread::spawn(|| {
            // every key waits for this thread: a game using all cores must not delay it (#308)
            windows_sys::Win32::System::Threading::SetThreadPriority(windows_sys::Win32::System::Threading::GetCurrentThread(), 15); // THREAD_PRIORITY_TIME_CRITICAL
            let mut hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook), GetModuleHandleW(null()), 0);
            // Windows silently drops a low-level hook that once answers too slowly (busy boot), leaving Win+R, Start and
            // Alt+Tab dead with no explorer to fall back on: set it again now and then. Callbacks run only inside
            // GetMessageW on this thread, so swapping here never delivers a key twice.
            SetTimer(null_mut(), 0, 30_000, None);
            let mut m: MSG = zeroed();
            while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
                if m.message == WM_TIMER {
                    if !REMOTE_FG.load(Relaxed) {
                        let new = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook), GetModuleHandleW(null()), 0);
                        if !new.is_null() {
                            if !hook.is_null() {
                                UnhookWindowsHookEx(hook);
                            }
                            hook = new;
                        }
                    }
                }
            }
        });
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if fly::start_admin_key(&m) { continue; }
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

#[cfg(test)]
mod appcommand_tests {
    use super::*;

    #[test]
    fn decodes_appcommand_from_lparam_with_flags() {
        assert_eq!(appcommand_of((APPCOMMAND_MEDIA_PLAY_PAUSE as isize) << 16), APPCOMMAND_MEDIA_PLAY_PAUSE);
        assert_eq!(appcommand_of((APPCOMMAND_LAUNCH_APP2 as isize) << 16), APPCOMMAND_LAUNCH_APP2);
        // FAPPCOMMAND_MOUSE (0x8000) sets bit 31, which sign-extends on 64-bit LPARAM.
        let neg_lp = ((0x8000u32 | APPCOMMAND_MEDIA_NEXTTRACK) << 16) as i32 as LPARAM;
        assert_eq!(appcommand_of(neg_lp), APPCOMMAND_MEDIA_NEXTTRACK);
        let oem_lp = (((0x1000u32 | APPCOMMAND_MEDIA_PREVIOUSTRACK) << 16) | 0x0004) as i32 as LPARAM;
        assert_eq!(appcommand_of(oem_lp), APPCOMMAND_MEDIA_PREVIOUSTRACK);
    }
}

#[cfg(test)]
mod pin_match_tests {
    use super::pin_of_other_exe;

    #[test]
    fn windows_find_their_pin_across_exes() {
        let up = r"c:\users\a\appdata\local\discord\update.exe";
        let app = r"c:\users\a\appdata\local\discord\app-1.0.9002\discord.exe";
        assert!(pin_of_other_exe(up, "--processStart Discord.exe", "", app, ""));
        assert!(pin_of_other_exe(up, "--processStart=\"Discord.exe\"", "", app, ""));
        assert!(pin_of_other_exe(r"c:\users\a\appdata\local\discord\app-1.0.9001\discord.exe", "", "", app, ""));
        assert!(pin_of_other_exe(r"c:\x\launcher.exe", "", "com.app", app, "com.app"));
        assert!(!pin_of_other_exe(up, "--processStart Slack.exe", "", app, ""));
        assert!(!pin_of_other_exe(r"c:\x\launcher.exe", "", "", app, ""));
        assert!(!pin_of_other_exe("", "", "", app, ""));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn grouped_overlay_keeps_a_copy_and_falls_back_when_cleared() {
        use super::*;
        unsafe {
            let a = GetDesktopWindow();
            let b = GetShellWindow();
            let icon = LoadIconW(null_mut(), IDI_APPLICATION);
            assert!(!icon.is_null());
            set_overlay(a, icon);
            let first = overlay_for(&[a]);
            assert!(!first.is_null() && first != icon);
            if !b.is_null() && b != a {
                set_overlay(b, icon);
                assert_ne!(overlay_for(&[a, b]), first);
                set_overlay(b, null_mut());
                assert_eq!(overlay_for(&[a, b]), first);
            }
            set_overlay(a, null_mut());
            assert!(overlay_for(&[a]).is_null());
        }
    }

    #[test]
    fn attention_marker_only_paints_the_upper_right_of_an_alerting_icon() {
        use super::*;
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let screen = GetDC(null_mut());
            let bmp = CreateCompatibleBitmap(screen, 96, 96);
            ReleaseDC(null_mut(), screen);
            let old = SelectObject(dc, bmp);
            let original_scale = SCALE.get();
            for (size, scale, shift) in [(16, 1.0, 2), (24, 1.0, 3), (32, 1.0, 3), (48, 1.5, 4), (64, 1.0, 3), (64, 2.0, 6)] {
                SCALE.set(scale);
                PatBlt(dc, 0, 0, 96, 96, BLACKNESS);
                let x = 8 + size - size / 5 + shift;
                let y = 8 + size / 5 - shift;
                task_icon(dc, null_mut(), 8, 8, size, false, &[]);
                assert_eq!(GetPixel(dc, x, y), 0);
                task_icon(dc, null_mut(), 8, 8, size, true, &[]);
                assert_eq!(GetPixel(dc, x, y), BAD);
                assert_eq!(GetPixel(dc, 8 + size / 2, 8 + size / 2), 0);
                // At 64px and 100% scale the three pixels outside the icon are the rim.
                let edge = if size == 64 && scale == 1.0 { pal().bg } else { BAD };
                assert_eq!(GetPixel(dc, 8 + size, y), edge);
                assert_eq!(GetPixel(dc, x, 7), edge);
                assert_eq!(GetPixel(dc, 8 + size + shift, y), 0);
                assert_eq!(GetPixel(dc, x, 7 - shift), 0);
            }
            SCALE.set(original_scale);
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
        }
    }

    #[test]
    fn switcher_close_preserves_selection_until_the_window_closes() {
        use super::*;
        use windows_sys::Win32::{
            System::{StationsAndDesktops::*, Threading::{GetCurrentProcessId, GetCurrentThreadId}},
            UI::{Accessibility::{SetWinEventHook, UnhookWinEvent}, Input::Ime::ImmDisableIME},
        };

        unsafe extern "system" fn app_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            if msg == WM_CLOSE && GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0 { return 0; } // the app vetoes close
            DefWindowProcW(hwnd, msg, wp, lp)
        }

        unsafe {
            let original = GetThreadDesktop(GetCurrentThreadId());
            let desk_name = wide(&format!("WinRustCloseTest-{}", std::process::id()));
            let desk = CreateDesktopW(desk_name.as_ptr(), null(), null(), 0, DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS, null());
            assert!(!desk.is_null());
            assert_ne!(SetThreadDesktop(desk), 0);
            ImmDisableIME(GetCurrentThreadId()); // avoid msctfmonitor!UninitLocalMsCtfMonitor deadlock on teardown
            let hi = GetModuleHandleW(null());
            let (switcher_class, app_class) = (wide("WinRustTestSwitcher"), wide("WinRustTestCloseApp"));
            let classes: [(&[u16], WNDPROC); 2] = [(&switcher_class, Some(sw_proc)), (&app_class, Some(app_proc))];
            for (class, proc) in classes {
                RegisterClassW(&WNDCLASSW { lpfnWndProc: proc, hInstance: hi, lpszClassName: class.as_ptr(), ..zeroed() });
            }
            let sw = CreateWindowExW(WS_EX_NOACTIVATE, switcher_class.as_ptr(), null(), WS_POPUP, 0, 0, 240, 100, null_mut(), null_mut(), hi, null());
            let app = || CreateWindowExW(0, app_class.as_ptr(), wide("Test app").as_ptr(), WS_POPUP | WS_VISIBLE | WS_MINIMIZEBOX, 30, 30, 200, 100, null_mut(), null_mut(), hi, null());
            let [pointed, selected] = [app(), app()];
            assert!([sw, pointed, selected].iter().all(|w| !w.is_null()));
            ShowWindow(pointed, SW_SHOWMINNOACTIVE);
            SWWND.set(sw);
            SW_MON.set(RECT { left: 0, top: 0, right: 1920, bottom: 1080 });
            SW.set((vec![pointed, selected], 1));
            SW_CARDS.set((vec![
                RECT { left: 10, top: 10, right: 100, bottom: 90 },
                RECT { left: 110, top: 10, right: 200, bottom: 90 },
            ], Vec::new()));
            ShowWindow(sw, SW_SHOWNOACTIVATE);

            let opt = &opt_vals()[Opt::NoAltHover as usize];
            let saved = opt.swap(1, Relaxed);
            let first_card = (50 << 16) | 50;
            SW_PT.set(Some(cursor()));
            SendMessageW(sw, WM_MOUSEMOVE, 0, first_card);
            assert!(SW_HOVER.get().is_none(), "a card appearing under a still mouse must not pick it");
            SW_PT.set(None);
            SendMessageW(sw, WM_MOUSEMOVE, 0, first_card);
            assert_eq!(SW_HOVER.get(), Some(0));
            assert_eq!(SW.with_borrow(|(_, i)| *i), 1);
            SendMessageW(sw, WM_MOUSELEAVE, 0, 0);
            assert!(SW_HOVER.get().is_none());
            opt.store(0, Relaxed);
            SendMessageW(sw, WM_MOUSEMOVE, 0, first_card);
            assert_eq!(SW.with_borrow(|(_, i)| *i), 0, "hover still picks a window when enabled");
            opt.store(1, Relaxed);
            alt_tab(false);

            let close = SW_CARDS.with_borrow(|(cards, _)| thumbs::close_rect(&cards[0]));
            let at_close = ((close.top + 2) << 16 | (close.left + 2)) as isize;
            let click_close = || {
                SendMessageW(sw, WM_MOUSEMOVE, 0, at_close);
                SendMessageW(sw, WM_LBUTTONDOWN, 0, at_close);
                SendMessageW(sw, WM_LBUTTONUP, 0, at_close);
            };
            let dispatch_close = |target| {
                let mut msg: MSG = zeroed();
                assert_ne!(PeekMessageW(&mut msg, target, WM_CLOSE, WM_CLOSE, PM_REMOVE), 0);
                DispatchMessageW(&msg);
            };
            click_close();
            dispatch_close(pointed);
            SW.with_borrow(|(wins, i)| assert_eq!((wins.as_slice(), *i), (&[pointed, selected][..], 1)));
            assert_ne!(IsIconic(pointed), 0, "requesting close must not restore the other window");
            wndproc(sw, ALT_UP, 2, 0); // Delete still requests close on the selected card.
            dispatch_close(selected);
            assert_ne!(IsWindowVisible(sw), 0);

            let hook = SetWinEventHook(0x8001, 0x8003, null_mut(), Some(win_event), GetCurrentProcessId(), GetCurrentThreadId(), 0);
            assert!(!hook.is_null());
            SetWindowLongPtrW(pointed, GWLP_USERDATA, 1);
            click_close();
            dispatch_close(pointed);
            assert_eq!(IsWindow(pointed), 0);
            let start = std::time::Instant::now();
            while SW.with_borrow(|(wins, _)| wins.len()) > 1 && start.elapsed().as_secs() < 2 {
                let mut msg: MSG = zeroed();
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 { DispatchMessageW(&msg); }
                thread::sleep(std::time::Duration::from_millis(10));
            }
            UnhookWinEvent(hook);
            SW.with_borrow(|(wins, i)| assert_eq!((wins.as_slice(), *i), (&[selected][..], 0)));
            assert_ne!(IsWindowVisible(sw), 0);

            opt.store(saved, Relaxed);
            alt_done(true);
            DestroyWindow(sw);
            DestroyWindow(selected);
            SWWND.set(null_mut());
            UnregisterClassW(app_class.as_ptr(), hi);
            UnregisterClassW(switcher_class.as_ptr(), hi);
            SetThreadDesktop(original); // best effort: fails while a system window (IME) is left on the thread, which ends here anyway
            CloseDesktop(desk);
        }
    }

    #[test]
    fn win_x_letters_sit_on_their_items() {
        let targets: Vec<&str> = super::WINX_TOOLS.iter().chain(super::WINX_POWER.iter()).map(|t| t.5).collect();
        assert_eq!(targets.len(), super::WINX_KEYS.len(), "an item without a letter (or a letter without an item)");
        let key = |to: &str| super::WINX_KEYS[targets.iter().position(|&t| t == to).unwrap()];
        // the letters Windows' own Win+X menu uses
        for (to, k) in [("mblctr.exe", "b"), ("ms-settings:appsfeatures", "f"), ("powercfg.cpl", "o"), ("eventvwr.msc", "v"), ("ms-settings:about", "y"),
            ("devmgmt.msc", "m"), ("ms-settings:network", "w"), ("diskmgmt.msc", "k"), ("compmgmt.msc", "g"), ("!term", "i"), ("taskmgr.exe", "t"),
            ("ms-settings:", "n"), ("shell:MyComputerFolder", "e"), ("!run", "r"), ("!desktop", "d"), ("!sleep", "us"), ("!hibernate", "uh"),
            ("!restart", "ur"), ("!shutdown", "uu")]
        {
            assert_eq!(key(to), k, "{to}");
        }
    }

    #[test]
    fn a_nudge_does_not_pick_an_alt_tab_card() {
        assert!(super::nudged((500, 300), (500, 300), 10)); // the switcher appeared under a still pointer
        assert!(super::nudged((500, 300), (507, 296), 10)); // the hand on the mouse while typing
        assert!(!super::nudged((500, 300), (512, 300), 10)); // a real move: the pointer picks
        assert!(!super::nudged((500, 300), (500, 280), 10));
    }

    #[test]
    fn an_overlay_of_a_tray_app_gets_no_button() {
        use super::{app_style, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW};
        const NOACTIVATE: u32 = 0x0800_0000;
        assert!(app_style(0), "an ordinary window");
        assert!(app_style(WS_EX_APPWINDOW));
        assert!(app_style(WS_EX_TOOLWINDOW | WS_EX_APPWINDOW), "a tool window that asks for a button");
        assert!(!app_style(WS_EX_TOOLWINDOW), "a plain tool window");
        assert!(!app_style(WS_EX_TOOLWINDOW | WS_EX_APPWINDOW | NOACTIVATE), "a full-screen layer that cannot be activated");
        assert!(app_style(NOACTIVATE), "no-activate alone is not a tool window: it keeps its button");
    }

    #[test]
    fn flyout_width_follows_the_grid_and_wraps_its_hint() {
        // 0 icons: no blank 38 px icon row above "No more icons"; the minimum three cells (3 * 38 + 16) set the width
        let (cols, w, h) = super::fly_dimensions(0, 20, 38, 8);
        assert_eq!((cols, w, h), (1, 130, 28));

        // 1 icon: still three cells wide, not the hint's old single-line width; the hint band is the wrapped height, so the panel grows downward instead (#677)
        let (cols, w, h) = super::fly_dimensions(1, 36, 38, 8);
        assert_eq!((cols, w, h), (1, 130, 90));

        // 2 icons: same width as one (the three-cell minimum), the height follows the single row
        let (cols, w, h) = super::fly_dimensions(2, 20, 38, 8);
        assert_eq!((cols, w, h), (2, 130, 74));

        // 7 icons: 6 columns x 2 rows; the grid width (6 * 38 + 16 = 244) is the width now
        let (cols, w, h) = super::fly_dimensions(7, 20, 38, 8);
        assert_eq!((cols, w, h), (6, 244, 112));
    }

    #[test]
    fn tray_menu_entries_deduplicate_by_process_key() {
        let got = super::dedup_tray_entries([
            ("openmausbot.exe".into(), String::new()),
            ("discord.exe".into(), "Discord".into()),
            ("OpenMausBot.exe".into(), "OpenMausBot".into()),
            ("discord.exe".into(), "Discord Helper".into()),
        ]);
        assert_eq!(got, vec![
            ("openmausbot.exe".into(), "OpenMausBot".into()),
            ("discord.exe".into(), "Discord".into()),
        ]);
    }

    #[test]
    fn work_area_fights_end() {
        let mut g = (0, 0);
        let ok: Vec<bool> = (0..5).map(|i| { let (n, ok) = super::drift_gate(g, 1000 + i); g = n; ok }).collect();
        assert_eq!(ok, [true, true, true, false, false]);
        assert!(super::drift_gate(g, 70_000).1);
    }

    #[test]
    fn maximized_rect_expands_when_work_area_reclaims_hidden_taskbar_strip() {
        use windows_sys::Win32::Foundation::RECT;
        let eq = |a: RECT, b: RECT| (a.left, a.top, a.right, a.bottom) == (b.left, b.top, b.right, b.bottom);
        // Explorer temporarily carved 48 px off the right edge, then topbar restored 1920x1032
        let old = RECT { left: 0, top: 0, right: 1872, bottom: 1032 };
        let want = RECT { left: 0, top: 0, right: 1920, bottom: 1032 };
        let cur = RECT { left: -8, top: -8, right: 1880, bottom: 1040 };
        assert!(eq(super::maximized_rect(cur, old, want, 8, 8, false), RECT { left: -8, top: -8, right: 1928, bottom: 1040 }));

        // Window still stuck at a lower fullscreen resolution (1280x1024 -> 1920x1080) expands on display change
        let old_res = RECT { left: -8, top: -8, right: 1240, bottom: 1032 };
        assert!(eq(super::maximized_rect(old_res, old, want, 8, 8, true), RECT { left: -8, top: -8, right: 1928, bottom: 1040 }));

        // Shrinking the bottom edge still trims without stretching an unrelated narrower right edge
        let full = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let narrow = RECT { left: -8, top: -8, right: 1000, bottom: 1088 };
        assert!(eq(super::maximized_rect(narrow, full, want, 8, 8, false), RECT { left: -8, top: -8, right: 1000, bottom: 1040 }));

        // Moving the bar from left to bottom expands left and trims bottom
        let left_bar = RECT { left: 60, top: 0, right: 1920, bottom: 1080 };
        let was_left = RECT { left: 52, top: -8, right: 1928, bottom: 1088 };
        assert!(eq(super::maximized_rect(was_left, left_bar, want, 8, 8, false), RECT { left: -8, top: -8, right: 1928, bottom: 1040 }));
    }

    #[test]
    fn frame_overhang_respects_borderless_and_custom_inset_windows() {
        use windows_sys::Win32::Foundation::RECT;
        let old = RECT { left: 0, top: 0, right: 1872, bottom: 1032 };
        let framed = RECT { left: -8, top: -8, right: 1880, bottom: 1040 };
        let flush = RECT { left: 0, top: 0, right: 1872, bottom: 1032 };
        assert_eq!(super::frame_overhang(super::WS_THICKFRAME, framed, old, 8, 8), (8, 8));
        assert_eq!(super::frame_overhang(0, framed, old, 8, 8), (0, 0));
        assert_eq!(super::frame_overhang(super::WS_THICKFRAME, flush, old, 8, 8), (0, 0));
    }

    #[test]
    fn magnet_picks_the_nearest_edge_within_reach() {
        let r = windows_sys::Win32::Foundation::RECT { left: 105, top: 50, right: 505, bottom: 350 };
        assert_eq!(super::magnet(r, &[100, 900], &[0, 1000], 14), (-5, 0)); // left edge to 100
        assert_eq!(super::magnet(r, &[512, 100], &[], 14), (-5, 0)); // 105->100 (5) beats 505->512 (7)
        assert_eq!(super::magnet(r, &[515], &[340], 14), (10, -10)); // right edge to 515, bottom to 340
        assert_eq!(super::magnet(r, &[130, 0], &[80], 14), (0, 0)); // nothing close enough
    }

    #[test]
    fn a_far_off_appbar_edge_goes_back_to_the_screen_edge() {
        assert_eq!(super::sane_edge(48, 1080), 48); // another bar below ours: stack above it
        assert_eq!(super::sane_edge(540, 1080), 0); // half the screen (#106)
        assert_eq!(super::sane_edge(-20, 1080), 0);
    }

    /// The clock cell is measured from the time and the date in the bar's own fonts, so the air around the block is the
    /// same in every language, and the date of a locale still fits (no ellipsis, no clipped slash).
    #[test]
    fn clock_cell_fits_every_locale() {
        use super::*;
        const LOCALES: [(u32, &str); 5] = [(0x0409, "en-US"), (0x0419, "ru-RU"), (0x0411, "ja-JP"), (0x0416, "pt-BR"), (0x0804, "zh-CN")];
        unsafe {
            SCALE.set(2.0); // the 200 % case, the tightest one: everything else scales with it
            let [_, f_date, _, f_time] = bar_fonts(); // the fonts the bar paints the clock with
            let dc = CreateCompatibleDC(null_mut());
            for (locale, name, seconds) in LOCALES.into_iter().flat_map(|(l, n)| [(l, n, false), (l, n, true)]) {
                let (tm, dt) = clock_texts_of(locale, seconds);
                assert!(!tm.is_empty() && !dt.is_empty(), "{name}: empty clock");
                let (tw, dw) = (text_size(dc, f_time, &tm).0, text_size(dc, f_date, &dt).0);
                let w = clock_cell_w(tw, dw);
                assert!(tw <= w - 2 * sc(CLOCK_PAD), "{name}: the time {tm} does not fit its cell");
                assert!(dw <= w - 2 * sc(CLOCK_PAD), "{name}: the date {dt} does not fit its cell");
                assert!(w >= sc(CLOCK_MIN), "{name}: the cell is narrower than the minimum");
            }
            DeleteDC(dc);
        }
    }

    #[test]
    fn single_layout_indicator_has_a_compact_slot() {
        use super::*;
        set_opt(Opt::NoLang, 0); // these tests are about the label being there
        let saved = LANG_LABEL.replace("ENG".to_string());
        assert_eq!(lang_slot(), SYS_LANG);
        LANG_LABEL.set("中".to_string());
        if !vert() { assert_eq!(lang_slot(), 28); }
        LANG_LABEL.set(saved);
    }

    /// The right group ends where its last icon ends: a wider slot was the hole between the volume icon and the clock
    /// (and a battery panel under a click on empty space).
    #[test]
    fn system_group_is_as_wide_as_it_draws() {
        use super::*;
        if mac_dock() {
            return; // this PC runs the Oxid dock, which lays the group out by its symbols' ink (mac::status)
        }
        set_opt(Opt::NoLang, 0);
        BAT.set((-1, false)); // a desktop: no battery in the group
        assert_eq!(sys_w(), SYS_LANG + SYS_WIFI + SYS_VOL + SYS_END);
        BAT.set((80, false));
        assert_eq!(sys_w(), SYS_LANG + SYS_WIFI + SYS_VOL + SYS_BAT + SYS_END);
        BAT.set((-1, false));
    }

    #[test]
    fn borderless_games_count_as_fullscreen() {
        use super::{RECT, covers_monitor};
        let m = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        assert!(covers_monitor(m, m, false, false, || None)); // plain borderless / exclusive fullscreen
        assert!(covers_monitor(m, m, true, false, || None)); // borderless window that kept its caption style
        // Minecraft (SDL_app): caption style, not maximized, sized one pixel past the monitor — still fullscreen
        assert!(covers_monitor(RECT { left: 0, top: 0, right: 1921, bottom: 1080 }, m, true, false, || None));
        assert!(!covers_monitor(RECT { left: -8, top: -8, right: 1928, bottom: 1088 }, m, true, true, || None)); // framed maximized window (#88)
        let framed_game = RECT { left: -8, top: -31, right: 1928, bottom: 1088 };
        assert!(covers_monitor(framed_game, m, true, false, || Some(m)));
        assert!(!covers_monitor(framed_game, m, true, false, || Some(RECT { bottom: 1032, ..m })));
        assert!(!covers_monitor(framed_game, m, true, true, || Some(m)));
        assert!(!covers_monitor(m, m, true, true, || None)); // a maximized window is never a game
        assert!(!covers_monitor(RECT { left: -8, top: -8, right: 1928, bottom: 1088 }, m, true, false, || None)); // same, IsZoomed false (#237)
        assert!(!covers_monitor(RECT { left: 0, top: 0, right: 1920, bottom: 1032 }, m, false, false, || None)); // leaves the bar's strip
    }

    #[test]
    fn a_middle_click_goes_round_the_monitors() {
        let m = [[0, 0, 1000, 1000], [1000, 0, 3000, 500]];
        assert_eq!(super::next_spot((500, 500), &m), Some((2000, 250)));
        assert_eq!(super::next_spot((2000, 250), &m), Some((500, 500)));
        assert_eq!(super::next_spot((500, 500), &m[..1]), None);
    }

    #[test]
    fn a_window_keeps_its_place_on_the_next_monitor() {
        let r = |l, t, rr, b| super::RECT { left: l, top: t, right: rr, bottom: b };
        let (a, b) = ([0, 0, 1920, 1080], [1920, 0, 3200, 1024]);
        assert_eq!(super::same_spot(r(100, 50, 900, 650), a, b), (2020, 50));
        assert_eq!(super::same_spot(r(1200, 600, 1900, 1070), a, b), (2500, 554)); // pulled in
        assert_eq!(super::same_spot(r(0, 0, 1920, 1080), a, b), (1920, 0)); // bigger than the monitor: its corner
    }

    #[test]
    fn slots_follow_the_hidden_buttons_and_start() {
        use super::{SEARCH, TASKVIEW, slot_key};
        let row = |lead: &[i32], first, corner| (0..4).map(|i| slot_key(i, lead, first, corner)).collect::<Vec<_>>();
        assert_eq!(row(&[SEARCH, TASKVIEW], false, false), [SEARCH, TASKVIEW, 0, 1]);
        assert_eq!(row(&[SEARCH, TASKVIEW], true, false), [0, SEARCH, TASKVIEW, 1]);
        assert_eq!(row(&[SEARCH, TASKVIEW], true, true), [SEARCH, TASKVIEW, 1, 2]); // Start in the corner
        assert_eq!(row(&[TASKVIEW], false, false), [TASKVIEW, 0, 1, 2]);
        assert_eq!(row(&[], true, false), [0, 1, 2, 3]);
        assert_eq!(row(&[], false, true), [1, 2, 3, 4]);
    }

    #[test]
    fn pinned_and_running_items_can_be_reordered_together() {
        use super::DragButton::{Pin, Window};
        let mut items = vec![Pin(vec![1]), Window(42), Pin(vec![2])];
        assert!(super::move_item(&mut items, 0, 1));
        assert!(matches!(items.as_slice(), [Window(42), Pin(_), Pin(_)]));
        assert!(super::move_item(&mut items, 2, 0));
        assert!(matches!(items.as_slice(), [Pin(_), Window(42), Pin(_)]));
    }
    #[test]
    fn drag_accepts_gaps_and_edges_without_targeting_start() {
        assert_eq!(super::drag_slot(208, 100, 40, 4, 5, 400, 1), Some(1));
        assert_eq!(super::drag_slot(232, 100, 40, 4, 5, 400, 1), Some(2));
        assert_eq!(super::drag_slot(399, 100, 40, 4, 5, 400, 1), Some(4));
        assert_eq!(super::drag_slot(400, 100, 40, 4, 5, 400, 1), None);
        // search and Task View before Start: the first button after Start is three slots in
        assert_eq!(super::drag_slot(100 + 3 * 44, 100, 40, 4, 5, 400, 2), Some(1));
    }
    #[test]
    fn network_icon_state() {
        use super::{INET, Link, WIFI, WIRED, arcs_lit, net};
        let at = |q: i32, inet: bool, wired: bool| {
            WIFI.set(q);
            INET.set(inet);
            WIRED.set(wired);
            net()
        };
        assert!(at(80, true, false) == Link::Wifi(80));
        assert!(at(80, false, false) == Link::NoInternet(80)); // wifi without a way out: the warning icon
        assert!(at(-1, true, false) == Link::Cable);
        assert!(at(-1, false, false) == Link::Offline); // nothing at all: the crossed-out wifi icon
        assert!(at(80, true, true) == Link::Cable); // a cable in use outranks connected wifi (#555)
        assert_eq!((arcs_lit(0), arcs_lit(40), arcs_lit(100)), (1, 2, 3));
    }

    #[test]
    fn network_right_click_opens_wifi_only_when_wireless_present() {
        assert_eq!(super::net_right_click(true), super::NetRightClick::WifiFlyout);
        assert_eq!(super::net_right_click(false), super::NetRightClick::SettingsMenu);
    }

    #[test]
    fn file_manager_windows_belong_to_the_file_explorer_pin() {
        use super::as_pinned_exe;
        let (rx, ex) = (r"c:\program files\rust-explorer\rust-explorer.exe", r"c:\windows\explorer.exe");
        assert_eq!(as_pinned_exe(rx, ex, true), ex); // the pin the user clicks gets the windows
        assert_eq!(as_pinned_exe(rx, ex, false), rx); // no such pin: the file manager's own pin keeps them
        assert_eq!(as_pinned_exe(r"c:\tools\other.exe", ex, true), r"c:\tools\other.exe");
    }

    #[test]
    fn bar_fonts_key_changes_with_icon_size() {
        let a = super::bar_fonts_key(1.0, "Segoe UI Variable", "Segoe Fluent Icons", 60);
        let b = super::bar_fonts_key(1.0, "Segoe UI Variable", "Segoe Fluent Icons", 100);
        assert_ne!(a, b);
    }

    #[test]
    fn mix_blends() {
        assert_eq!(super::mix(super::rgb(0, 0, 0), super::rgb(200, 100, 50), 0.0), super::rgb(0, 0, 0));
        assert_eq!(super::mix(super::rgb(0, 0, 0), super::rgb(200, 100, 50), 1.0), super::rgb(200, 100, 50));
        assert_eq!(super::mix(super::rgb(0, 0, 0), super::rgb(200, 100, 50), 0.5), super::rgb(100, 50, 25));
    }

    #[test]
    fn msix_family_from_package_path() {
        let f = super::msix_family(r"C:\Program Files\WindowsApps\Claude_5.11492.5.0_x64__pzs8sxrjxfjjc\app\claude.exe");
        assert_eq!(f, Some(("claude_pzs8sxrjxfjjc".into(), r"app\claude.exe".into())));
        assert_eq!(super::msix_family(r"C:\Program Files\Steam\steam.exe"), None);
    }

    #[test]
    fn stale_claude_pin_resolves_to_installed_version() {
        // real system check: skipped where the Claude package is not installed (CI)
        let old = r"c:\program files\windowsapps\claude_5.11492.5.0_x64__pzs8sxrjxfjjc\app\claude.exe";
        let Some((fam, _)) = super::msix_family(old) else { panic!() };
        let mut n = 0u32;
        let mut len = 0u32;
        unsafe { windows_sys::Win32::Storage::Packaging::Appx::GetPackagesByPackageFamily(super::wide(&fam).as_ptr(), &mut n, std::ptr::null_mut(), &mut len, std::ptr::null_mut()) };
        if n == 0 {
            return;
        }
        let tmp = std::env::temp_dir().join("topbar-msix-test.lnk");
        let _ = std::fs::remove_file(&tmp);
        unsafe {
            use windows::Win32::System::Com::*;
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let sl: windows::Win32::UI::Shell::IShellLinkW = CoCreateInstance(&windows::Win32::UI::Shell::ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            sl.SetPath(windows::core::PCWSTR(super::wide(old).as_ptr())).unwrap();
            windows::core::Interface::cast::<IPersistFile>(&sl).unwrap().Save(windows::core::PCWSTR(super::wide(&tmp.to_string_lossy()).as_ptr()), true).unwrap();
            let lnk = super::wide(&tmp.to_string_lossy());
            let new = super::fix_msix_pin(&lnk, old).expect("re-pointed");
            assert!(std::path::Path::new(&new).exists() && new.ends_with(r"\app\claude.exe"), "{new}");
            assert_eq!(super::lnk_target(&lnk), new);
        }
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod env_tests {
    #[test]
    fn expands_known_variables_only() {
        let windir = std::env::var("windir").unwrap();
        assert_eq!(super::expand_env(r"%windir%\explorer.exe"), format!(r"{windir}\explorer.exe"));
        assert_eq!(super::expand_env(r"%no_such_var_x%\a.exe"), r"%no_such_var_x%\a.exe");
        assert_eq!(super::expand_env("100% sure"), "100% sure");
    }
}

#[cfg(test)]
mod restore_rect_tests {
    use super::*;

    #[test]
    fn maximized_restore_rect_fits_under_a_top_bar() {
        let m = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let work = workspace(RECT { top: 40, ..m }, m);
        let mut n = RECT { left: -8, top: -8, right: 1928, bottom: 1088 };
        assert!(clamp_rect(&mut n, work));
        assert_eq!((n.left, n.top, n.right, n.bottom), (0, 0, 1920, 1040));
        assert!(!clamp_rect(&mut n, work));
    }
}

#[cfg(test)]
mod mark_color_tests {
    #[test]
    fn colours_file_skips_bad_lines() {
        let m = super::parse_mark_colors("c:\\a\\x.exe\tFF0000\nbroken\n\t00FF00\nc:\\y.exe\tGGGGGG\nc:\\z.exe\t1000000\n");
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("c:\\a\\x.exe"), Some(&0xFF0000));
    }
}

#[cfg(test)]
mod pill_tests {
    #[test]
    fn the_pill_shows_the_end_of_a_long_query() {
        assert_eq!(super::pill_text("paint"), "paint|");
        assert_eq!(super::pill_text("abcdefghijklmnopqrstuvwxyz"), "klmnopqrstuvwxyz|");
    }
}

#[cfg(test)]
mod monitor_tests {
    use super::*;

    #[test]
    fn each_bar_gets_its_own_windows() {
        let h = |n: usize| n as HWND;
        let b = |pin, wins: Vec<HWND>| Btn { pin, wins, icon: null_mut(), mon: 0, title: "win".into() };
        // window numbers double as their monitor: 1 = primary, 2 = the other one
        let (out, primary) = by_monitor(vec![b(None, vec![]), b(Some(0), vec![h(2)]), b(None, vec![h(1), h(2)])], 1, |w| w as isize);
        let got: Vec<(isize, usize, &str)> = out.iter().map(|b| (b.mon, b.wins.len(), b.title.as_str())).collect();
        assert_eq!(primary, 3); // Start, the idle pin, the loose app
        assert_eq!(got, [(0, 0, "win"), (0, 0, "win"), (0, 1, "win"), (2, 1, "win"), (2, 1, "win")]);
    }

    #[test]
    fn compute_widths_expands_labels_and_shrinks_under_crowding() {
        // Plenty of room: compact buttons stay icon_max (44), labeled buttons take label_max (160)
        assert_eq!(super::compute_widths(1000, 4, 3, 2, 16, 44, 160, false), (44, 160));
        // Moderate crowding: compact stays 44, labeled shrinks proportionally to fit
        assert_eq!(super::compute_widths(350, 4, 3, 2, 16, 44, 160, false), (44, 101));
        // Heavy crowding: both compact and labeled shrink together down to icon_min
        assert_eq!(super::compute_widths(150, 4, 3, 2, 16, 44, 160, false), (26, 26));
        assert_eq!(super::compute_widths(60, 4, 3, 2, 16, 44, 160, false), (16, 16));
        // Content-fit bars preserve natural button widths instead of shrinking to the fitted window.
        assert_eq!(super::compute_widths(150, 4, 3, 2, 16, 44, 160, true), (44, 160));
        assert_eq!(super::compute_widths(60, 4, 3, 2, 16, 44, 160, true), (44, 160));
    }

}

#[cfg(test)]
mod smart_hide_tests {
    #[test]
    fn only_a_window_under_the_bar_hides_it() {
        let bar = [0, 1032, 1920, 1080];
        assert!(super::in_the_way("Notepad", true, [-8, -8, 1928, 1040], bar));
        assert!(super::in_the_way("Notepad", false, [100, 600, 700, 1050], bar));
        assert!(!super::in_the_way("Notepad", false, [100, 100, 700, 900], bar));
        assert!(!super::in_the_way("RustExplorer", false, [0, 0, 1920, 1080], bar)); // the desktop
        assert!(super::in_the_way("RustExplorer", true, [0, 0, 1920, 1080], bar)); // a maximized file manager
        assert!(!super::in_the_way("Progman", false, [0, 0, 1920, 1080], bar));
    }
}

#[cfg(test)]
mod opacity_tests {
    use super::*;

    #[test]
    fn only_the_background_fades() {
        let bg = 0x0064_3210;
        assert_eq!(composite_pixel(bg, bg, 128), 0x8032_1908);
        assert_eq!(composite_pixel(bg, 0x00FF_FFFF, 128), 0xFFFF_FFFF); // text
        assert_eq!(composite_pixel(bg, 0xFF10_2030, 128), 0xFF10_2030); // an icon pixel
    }

    /// The window must keep getting WM_PAINT and take each mode in turn, or the bar would stay invisible.
    #[test]
    fn a_window_changes_between_both_layered_modes() {
        unsafe {
            let class = wide("STATIC");
            let w = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE, class.as_ptr(), null(), WS_POPUP, 0, 0, 40, 20, null_mut(), null_mut(), null_mut(), null());
            assert!(!w.is_null());
            ShowWindow(w, SW_SHOWNOACTIVATE);
            for per_pixel in [true, false, true] {
                layer(w, per_pixel);
                assert_ne!(GetUpdateRect(w, null_mut(), 0), 0, "nothing to paint");
                let wdc = GetDC(w);
                let dc = CreateCompatibleDC(wdc);
                let (bmp, bits) = back_buffer(wdc, 40, 20, per_pixel);
                let old = SelectObject(dc, bmp);
                let bg = background(bits, 40, 20);
                assert!(present(w, wdc, dc, bits, &bg, RECT { left: 0, top: 0, right: 40, bottom: 20 }, 128));
                if per_pixel {
                    assert_eq!(GetLayeredWindowAttributes(w, null_mut(), null_mut(), null_mut()), 0);
                } else {
                    assert_ne!(GetLayeredWindowAttributes(w, null_mut(), null_mut(), null_mut()), 0);
                }
                SelectObject(dc, old);
                DeleteObject(bmp);
                DeleteDC(dc);
                ReleaseDC(w, wdc);
                ValidateRect(w, null());
            }
            DestroyWindow(w);
        }
    }
}

#[cfg(test)]
mod fullscreen_hold_tests {
    #[test]
    fn start_temporarily_reveals_the_bar_in_fullscreen() {
        assert!(super::hide_for_fullscreen(true, false));
        assert!(!super::hide_for_fullscreen(true, true));
        assert!(!super::hide_for_fullscreen(false, true));
        assert!(!super::hide_for_fullscreen(false, false));
    }

    use super::keeps_fullscreen;

    #[test]
    fn work_on_another_monitor_keeps_the_fullscreen_one() {
        assert!(keeps_fullscreen(false, false, false)); // a window clicked on the other screen
        assert!(keeps_fullscreen(false, true, true)); // the desktop spans every screen
        assert!(keeps_fullscreen(true, false, true));
        assert!(!keeps_fullscreen(false, false, true)); // another window brought up over it
    }
}

#[cfg(test)]
mod announce_tests {
    use super::announce_due;

    #[test]
    fn keeps_asking_while_the_tray_is_still_filling() {
        assert!(announce_due(2, 0)); // no icons at all
        assert!(announce_due(6, 1)); // one system icon arrived, apps may still be missing (#552)
        assert!(announce_due(58, 3));
        assert!(!announce_due(7, 1)); // not on every tick
        assert!(!announce_due(62, 3)); // after the first minute only an empty tray is worth waking every window
        assert!(announce_due(62, 0));
    }

    #[test]
    fn a_minimized_full_screen_window_is_left_once_another_window_holds_the_front() {
        use super::left_for_real;
        assert!(left_for_real(true, true, 200));
        assert!(!left_for_real(true, true, 100)); // the front changed just now: give it a moment
        assert!(!left_for_real(false, true, 5000)); // still shown: a mode switch, wait it out
        assert!(!left_for_real(true, false, 5000)); // no other program's window in front (none, or its own)
    }

    #[test]
    fn empty_bar_right_click_uses_screen_axis() {
        assert_eq!(super::bar_click_axis(false, 0, 240, 20), 240);
        assert_eq!(super::bar_click_axis(false, 560, 240, 20), 800);
        assert_eq!(super::bar_click_axis(true, 1860, 20, 310), 310);
    }
}
