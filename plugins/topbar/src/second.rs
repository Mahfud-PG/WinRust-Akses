//! topbar: a bar on every other monitor (#124), like Windows 11's: Start, the same pins and windows, the clock, and the
//! tray icons chosen for that monitor (#305). The system group stays on the main bar.
//! shortcut: always horizontal (a side bar or the dock is a plain strip here), no tooltips
//! or previews; a button with several windows steps through them. A right click opens the same menus as on the primary
//! bar (app menu, the bar menu, Start, the clock), over this bar at the click.
use super::*;
use super::workarea::{bar_rect, work};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HMONITOR, MONITORINFOEXW, MonitorFromPoint};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext};

thread_local! {
    static BARS: RefCell<Vec<(HWND, [i32; 4])>> = const { RefCell::new(Vec::new()) }; // window and its monitor (l, t, r, b)
    // the scale the rest of the bar (and the shared icon caches) run at, noted while a bar is drawn at its own monitor's scale
    static BASE: Cell<f32> = const { Cell::new(1.0) };
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    // icon caches of the other scales (scale in percent): the shared ones hold icons rendered at the main bar's pixel size,
    // and a 24 px icon stretched over 42 px is jagged, so each scale gets icons rendered at its own size
    static ICONS: RefCell<HashMap<i32, HashMap<String, HICON>>> = RefCell::new(HashMap::new());
    static HOT: Cell<(HWND, i32)> = const { Cell::new((null_mut(), NONE)) };
    static HIDDEN: RefCell<(u64, String)> = const { RefCell::new((0, String::new())) }; // (read at, the displays without a bar)
    static APPLIED: RefCell<Option<String>> = const { RefCell::new(None) }; // the list the bars and taskbars follow now
}

/// The displays without a taskbar (rust-settings' Display page writes the list), read at most once a second.
fn hidden() -> String {
    let now = unsafe { now_ms() };
    HIDDEN.with_borrow_mut(|(at, list)| {
        if now.saturating_sub(*at) > 1000 {
            (*at, *list) = (now, winrust_common::bar_displays::list());
        }
        list.clone()
    })
}

/// No taskbar on this display (`dev` is its GDI name, \\.\DISPLAY2). The main display is never asked.
fn hidden_display(list: &str, dev: &[u16]) -> bool {
    !list.is_empty() && winrust_common::bar_displays::monitor_key(dev).is_some_and(|k| winrust_common::bar_displays::listed(list, &k))
}

/// Explorer's taskbar `t` sits on the monitor that hosts the main bar: our bar replaces it there.
pub(crate) unsafe fn on_bar_monitor(t: HWND) -> bool {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromWindow(t, MONITOR_DEFAULTTONEAREST), &mut mi) != 0
        && [mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right, mi.rcMonitor.bottom] == crate::barmon::rect()
}

/// Explorer's taskbar `t` of another monitor sits on a display without a taskbar.
pub(crate) unsafe fn hidden_at(t: HWND) -> bool {
    let list = hidden();
    if list.is_empty() {
        return false;
    }
    let mut mi: MONITORINFOEXW = zeroed();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    GetMonitorInfoW(MonitorFromWindow(t, MONITOR_DEFAULTTONEAREST), &mut mi as *mut _ as *mut MONITORINFO) != 0
        && mi.monitorInfo.dwFlags & 1 == 0 // not the primary monitor
        && !on_bar_monitor(t)
        && hidden_display(&list, &mi.szDevice)
}

/// A display was taken off or put back on the list: the bars follow, and Explorer's taskbar comes back on a display that is
/// back on the list while the bar keeps to the primary monitor. Once a second, from the bar's timer.
pub(crate) unsafe fn follow_hidden() {
    let list = hidden();
    if APPLIED.with_borrow(|a| a.as_ref() == Some(&list)) {
        return;
    }
    sync();
    let hide = ours_to_hide();
    for t in tray().into_iter().skip(1).filter(|t| !t.is_null() && !hide.contains(t) && !on_bar_monitor(*t)) {
        ShowWindow(t, SW_SHOWNA);
    }
    hide_taskbar_if_shown();
    refresh_windows(); // the buttons follow at once: that display's windows move to the primary bar or back to their own
}

/// The monitor of `id` (`mon_id`) has a bar of its own. False for one without a taskbar: its windows go on the main bar.
pub(crate) fn has_bar(id: isize) -> bool {
    let key = |m: [i32; 4]| {
        let raw = ((m[0] as i64) << 32 | (m[1] as i64 & 0xffff_ffff)) as isize;
        if raw == 0 { isize::MIN + 1 } else { raw } // as mon_id: 0 is the main bar's mark
    };
    bars().iter().any(|(_, m)| key(*m) == id)
}

fn off_marker() -> PathBuf {
    appdata_file("topbar-primary-only.txt")
}

pub(crate) fn enabled() -> bool {
    !off_marker().exists()
}

pub(crate) fn set_enabled(on: bool) {
    let _ = if on { std::fs::remove_file(off_marker()) } else { std::fs::write(off_marker(), "1") };
    if !on {
        for &t in unsafe { tray() }.iter().skip(1).filter(|&&t| !unsafe { hidden_at(t) || on_bar_monitor(t) }) {
            unsafe { ShowWindow(t, SW_SHOWNA) }; // our bars go: explorer's own come back on those monitors (not on a display without a taskbar, nor under the main bar)
        }
    }
}

fn bars() -> Vec<(HWND, [i32; 4])> {
    BARS.with_borrow(|b| b.clone())
}

/// Whether `w` is the bar window of one of the other monitors.
pub(super) fn is_bar(w: HWND) -> bool {
    BARS.with_borrow(|b| b.iter().any(|&(h, _)| h == w))
}

fn rect([left, top, right, bottom]: [i32; 4]) -> RECT {
    RECT { left, top, right, bottom }
}

const PER_MONITOR_V2: isize = -4; // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2

/// Runs `f` as the bar window `hwnd` of one monitor: per-monitor aware, so a pixel is a real pixel and `sc` scales by that
/// monitor's own DPI. The window used to be drawn at the primary monitor's scale and stretched by Windows, which made a
/// portrait monitor at 175 % soft and its icons and spacing differ from the main bar; drawn natively it is as sharp as that.
unsafe fn at_monitor<R>(hwnd: HWND, f: impl FnOnce() -> R) -> R {
    let ctx = SetThreadDpiAwarenessContext(PER_MONITOR_V2 as _);
    let dpi = GetDpiForWindow(hwnd);
    let scale = SCALE.replace(if dpi == 0 { SCALE.get() } else { dpi as f32 / 96.0 });
    if DEPTH.replace(DEPTH.get() + 1) == 0 {
        BASE.set(scale);
    }
    let out = f();
    DEPTH.set(DEPTH.get() - 1);
    SCALE.set(scale);
    SetThreadDpiAwarenessContext(ctx);
    out
}

/// The icon of a button at this monitor's own pixel size (`fallback`, the one the shared caches hold, when the scale is the
/// main bar's anyway or the shell has none): pins by their shortcut, running apps the way the main bar finds theirs.
unsafe fn crisp_icon(b: &Btn, fallback: HICON) -> HICON {
    let scale = SCALE.get();
    if (scale - BASE.get()).abs() < 0.01 {
        return fallback;
    }
    let key = (scale * 100.0).round() as i32;
    let ic = match b.pin {
        Some(p) => {
            let pin = PINS.with_borrow(|pins| pins.get(p).map(|p| (p.lnk.clone(), p.target.clone(), p.file_manager)));
            pin.map_or(null_mut(), |(lnk, target, file_manager)| {
                // the pin of a file manager that replaces Explorer takes its icon from that program, as `load_pins` does
                let lnk = if file_manager { wide(&target) } else { lnk };
                let name = format!("pin:{}", wstr_of(&lnk));
                if let Some(ic) = ICONS.with_borrow(|m| m.get(&key).and_then(|m| m.get(&name)).copied()) {
                    return ic;
                }
                let ic = lnk_icon(&lnk, &target);
                ICONS.with_borrow_mut(|m| m.entry(key).or_default().insert(name, ic));
                ic
            })
        }
        None => match b.wins.first() {
            Some(&w) => {
                // win_icon fills EXE_ICONS: lend it this scale's cache for the call
                let mut mine = ICONS.with_borrow_mut(|m| m.remove(&key)).unwrap_or_default();
                EXE_ICONS.with_borrow_mut(|e| std::mem::swap(e, &mut mine));
                let ic = win_icon(w, &win_aumid(w));
                EXE_ICONS.with_borrow_mut(|e| std::mem::swap(e, &mut mine));
                ICONS.with_borrow_mut(|m| m.insert(key, mine));
                ic
            }
            None => null_mut(),
        },
    };
    if ic.is_null() { fallback } else { ic }
}

/// Drops the icons of the other scales (the size or the theme changed).
pub(crate) unsafe fn clear_icons() {
    for (_, m) in ICONS.take() {
        for (_, ic) in m {
            if !ic.is_null() {
                DestroyIcon(ic);
            }
        }
    }
}

/// The bar's rectangle on the monitor `m` in real pixels: the window is per-monitor aware.
unsafe fn real_bar(m: [i32; 4]) -> [i32; 4] {
    let mon = MonitorFromPoint(POINT { x: (m[0] + m[2]) / 2, y: (m[1] + m[3]) / 2 }, MONITOR_DEFAULTTONEAREST);
    let ctx = SetThreadDpiAwarenessContext(PER_MONITOR_V2 as _);
    // asked as a per-monitor aware thread: a system-aware one is told the system DPI (96 here) for every monitor
    let (mut dx, mut dy) = (96u32, 96u32);
    GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    let known = GetMonitorInfoW(mon, &mut mi) != 0;
    let scale = SCALE.replace(dx as f32 / 96.0);
    let h = height();
    SCALE.set(scale);
    SetThreadDpiAwarenessContext(ctx);
    if known {
        let r = mi.rcMonitor;
        bar_rect([r.left, r.top, r.right, r.bottom], h, at_top())
    } else {
        bar_rect(m, height(), at_top())
    }
}

/// Every monitor but the one that hosts the main bar.
pub unsafe fn others() -> Vec<[i32; 4]> {
    monitors().into_iter().map(|(m, ..)| m).collect()
}

/// Every monitor but the main bar's one and its current work area, for the drift check in main.
pub(crate) unsafe fn work_areas() -> Vec<([i32; 4], [i32; 4])> {
    if !enabled() { return Vec::new(); }
    with_bar()
}

/// The other monitors that get a bar: all but the displays without a taskbar. (monitor rect, current work area)
unsafe fn with_bar() -> Vec<([i32; 4], [i32; 4])> {
    let list = hidden();
    monitors().into_iter().filter(|(.., dev)| !hidden_display(&list, dev)).map(|(m, w, _)| (m, w)).collect()
}

type Monitor = ([i32; 4], [i32; 4], [u16; 32]);

/// Every monitor but the main bar's one: (monitor rect, current work area, GDI name).
unsafe fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> i32 {
        let mut mi: MONITORINFOEXW = zeroed();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut mi as *mut _ as *mut MONITORINFO) != 0 {
            let (r, w) = (mi.monitorInfo.rcMonitor, mi.monitorInfo.rcWork);
            let m = [r.left, r.top, r.right, r.bottom];
            if m != crate::barmon::rect() {
                (*(lp as *mut Vec<Monitor>)).push((m, [w.left, w.top, w.right, w.bottom], mi.szDevice));
            }
        }
        1
    }
    let mut v: Vec<Monitor> = Vec::new();
    EnumDisplayMonitors(null_mut(), null(), Some(each), &mut v as *mut _ as LPARAM);
    v
}

fn height() -> i32 {
    if vert() { sc(BAR_H) } else { bar_h() }
}

/// True when the bar has to place itself again: some other monitor's work area is not what its bar reserves (#601).
/// `primary` is the primary monitor's (reserved, current) work area, `None` when it could not be read.
pub(crate) unsafe fn drifted(primary: Option<([i32; 4], [i32; 4])>) -> bool {
    let autohide = i18n::style::autohide();
    let others: Vec<([i32; 4], [i32; 4], i32)> = work_areas()
        .into_iter()
        .map(|(m, w)| {
            let strip = if autohide { 0 } else { let b = real_bar(m); b[3] - b[1] };
            (m, w, strip)
        })
        .collect();
    workarea::drifted(primary, &others, at_top())
}

/// Creates, moves or removes the bars to match the monitors and settings. Called whenever the main bar is placed.
pub(crate) unsafe fn sync() {
    APPLIED.set(Some(hidden()));
    let want: Vec<[i32; 4]> = if enabled() { with_bar().into_iter().map(|(m, _)| m).collect() } else { Vec::new() };
    if bars().iter().map(|b| b.1).ne(want.iter().copied()) {
        release();
        let hi = GetModuleHandleW(null());
        let class = wide("topbar_second");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: hi, hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: class.as_ptr(), ..zeroed() });
        // per-monitor aware (see `at_monitor`): made in that context, at the monitor's real top left, placed in real pixels below
        let ctx = SetThreadDpiAwarenessContext(PER_MONITOR_V2 as _);
        let made = want.iter().map(|&m| {
            let at = real_bar(m);
            (CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED, class.as_ptr(), null(), WS_POPUP, at[0], at[1], 1, 1, null_mut(), null_mut(), hi, null()), m)
        }).collect();
        SetThreadDpiAwarenessContext(ctx);
        BARS.set(made);
        for (w, _) in bars() {
            crate::drop_target::install(w);
        }
    }
    for (w, m) in bars() {
        apply_opacity(w);
        let b = real_bar(m);
        let ctx = SetThreadDpiAwarenessContext(PER_MONITOR_V2 as _);
        SetWindowPos(w, HWND_TOPMOST, b[0], b[1], b[2] - b[0], b[3] - b[1], SWP_NOACTIVATE);
        SetThreadDpiAwarenessContext(ctx);
        let strip = if i18n::style::autohide() { 0 } else { b[3] - b[1] };
        set_work_area(rect(work(m, strip, at_top())));
        InvalidateRect(w, null(), 0);
    }
    update(BAR.load(Relaxed) as HWND);
}

/// Hidden under a fullscreen window of its monitor, and with auto-hide while the pointer is away.
pub(crate) unsafe fn update(main: HWND) {
    let list = bars();
    if list.is_empty() {
        return;
    }
    let covered = fullscreen_monitors(main);
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    for (w, m) in list {
        let shown = IsWindowVisible(w) != 0;
        let b = real_bar(m);
        let edge = if at_top() { pt.y <= m[1] } else { pt.y >= m[3] - 1 };
        let over = pt.x >= b[0] && pt.x < b[2] && (edge || (shown && pt.y >= b[1] && pt.y < b[3]));
        let hides = match i18n::style::autohide_mode() {
            i18n::style::AutoHide::Always => true,
            i18n::style::AutoHide::Smart => front_covers(w, b),
            i18n::style::AutoHide::Off => false,
        };
        let show = !covered.contains(&m) && (!hides || over || fly::any_open());
        if show != shown {
            if show {
                SetWindowPos(w, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            } else {
                ShowWindow(w, SW_HIDE);
            }
        }
    }
}

pub(crate) unsafe fn invalidate() {
    for (w, _) in bars() {
        InvalidateRect(w, null(), 0);
    }
}

/// Removes the bars and gives their strips back.
pub(crate) unsafe fn release() {
    for (w, _) in BARS.take() {
        crate::drop_target::uninstall(w);
        DestroyWindow(w);
    }
    restore_work_areas();
}

/// Also for `--restore`: a killed bar's strips are still reserved.
pub(crate) unsafe fn restore_work_areas() {
    for m in others() {
        set_work_area(rect(m));
    }
}

/// (left of the first button, button width) for `n` buttons on a bar `w` wide whose right `side` pixels hold the tray
/// and the clock. Centred on the whole bar like the main one, pushed left only when the row would reach the right group;
/// keeping `side` free at both ends halved the room on a narrow (portrait) monitor and shrank every button.
fn row(w: i32, n: i32, gap: i32, min: i32, max: i32, side: i32, left: bool) -> (i32, i32) {
    let n = n.max(1);
    let room = (w - side - 2 * gap).max(1);
    let bw = ((room + gap) / n - gap).clamp(min, max);
    let used = n * (bw + gap) - gap;
    (if left { gap } else { ((w - used) / 2).min(w - side - gap - used).max(gap) }, bw)
}

/// (smallest, largest compact, largest labeled) button width in never-combine mode: the main bar's (`buttons::layout`),
/// so both follow the chosen bar size.
fn limits() -> (i32, i32, i32) {
    let s = i18n::style::bar_size() as usize % 4;
    (sc(16), sc(44 + [-6, 0, 8, -12][s] + crate::spacing_delta()), sc(160 + [-12, 0, 20, -24][s]))
}

/// The right group of a bar: the tray (the chevron, then `icons` cells `cell` px wide) and the clock (`clock_w` px), either
/// of them hidden by its setting (topbar-second-no-tray.txt, topbar-second-no-clock.txt). Plain numbers in this bar's
/// pixels, so the slots, the hit test, the paint and the tray's icon rectangles all place it the same way.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Side {
    tray: bool,
    clock: bool,
    icons: usize, // the tray icons shown: 0 with the tray hidden
    clock_w: i32, // 0 with the clock hidden: the tray then meets the bar's right edge
    cell: i32,
}

impl Side {
    fn new(tray: bool, clock: bool, icons: usize, clock_w: i32, cell: i32) -> Side {
        Side { tray, clock, icons: if tray { icons } else { 0 }, clock_w: if clock { clock_w.max(0) } else { 0 }, cell: cell.max(1) }
    }

    /// The room the row of buttons leaves free on the right: the clock, the chevron and the icons shown, 0 with both hidden.
    fn width(&self) -> i32 {
        self.clock_w + if self.tray { (self.icons as i32 + 1) * self.cell } else { 0 }
    }

    /// Left edge of tray cell `k` (the chevron is the leftmost, k = 0) on a bar `width` wide.
    fn tray_x(&self, width: i32, k: usize) -> i32 {
        width - self.clock_w - (self.icons as i32 + 1 - k as i32) * self.cell
    }

    /// CLOCK, CHEV or TAPP + the icon's place at `x` on a bar `width` wide, NONE right of the last cell when no clock follows,
    /// None left of the group (all of the bar when nothing is shown there): the buttons' side.
    fn hit(&self, width: i32, x: i32) -> Option<i32> {
        if self.clock && x >= width - self.clock_w {
            return Some(CLOCK);
        }
        if !self.tray || x < self.tray_x(width, 0) {
            return None;
        }
        Some(match ((x - self.tray_x(width, 0)) / self.cell) as usize {
            0 => CHEV,
            k if k <= self.icons => TAPP + k as i32 - 1,
            _ => NONE,
        })
    }
}

/// A button is about 1.5x the icon wide with a hair of air between buttons: tighter than Windows' 8 px padding so the row
/// stays compact while the icons themselves are large (24 px through the app icon size, see `icon_px`).
const BTN_W: i32 = 36; // button width, logical px
const BTN_GAP: i32 = 2; // gap between buttons, logical px

fn clock_w() -> i32 {
    sc(96)
}

const CHEV: i32 = -20; // chooses the tray icons of this monitor
const TRAY_W: i32 = 28; // one tray cell, logical px

/// topbar-tray-monitors.txt: one "left,top<TAB>icon key" line per icon kept on a monitor.
fn kept(file: &str, monitor: [i32; 4]) -> Vec<String> {
    let id = format!("{},{}\t", monitor[0], monitor[1]);
    file.lines().filter_map(|l| l.strip_prefix(&id)).map(str::to_string).collect()
}

fn flipped(file: &str, monitor: [i32; 4], key: &str) -> String {
    let line = format!("{},{}\t{key}", monitor[0], monitor[1]);
    let mut v: Vec<&str> = file.lines().filter(|l| *l != line).collect();
    if v.len() == file.lines().count() {
        v.push(&line);
    }
    v.join("\n")
}

fn tray_file() -> PathBuf {
    appdata_file("topbar-tray-monitors.txt")
}

thread_local! {
    static KEPT: RefCell<Option<String>> = const { RefCell::new(None) }; // the file, read once: paint asks all the time
}

fn kept_file() -> String {
    KEPT.with_borrow_mut(|k| k.get_or_insert_with(|| std::fs::read_to_string(tray_file()).unwrap_or_default()).clone())
}

fn monitor_of(hwnd: HWND) -> [i32; 4] {
    bars().into_iter().find(|b| b.0 == hwnd).map_or([0; 4], |b| b.1)
}

/// Indices into TAPPS of the running icons this bar shows.
fn icons(hwnd: HWND) -> Vec<usize> {
    let keys = kept(&kept_file(), monitor_of(hwnd));
    TAPPS.with_borrow(|t| (0..t.len()).filter(|&i| !t[i].hidden && keys.contains(&t[i].key)).collect())
}

/// This bar's right group at the scale in effect, and the TAPPS indices of the tray icons it shows (none with the tray hidden).
fn right(hwnd: HWND) -> (Side, Vec<usize>) {
    let tray = crate::opt(crate::Opt::SecondNoTray) == 0;
    let shown = if tray { icons(hwnd) } else { Vec::new() };
    (Side::new(tray, crate::opt(crate::Opt::SecondNoClock) == 0, shown.len(), clock_w(), sc(TRAY_W)), shown)
}

/// Tray icon `slot` of `side`, `size` px square, on a bar whose client area is `client`.
fn tray_icon_bounds(client: RECT, side: &Side, slot: usize, size: i32) -> RECT {
    let left = side.tray_x(client.right, slot + 1) + (side.cell - size) / 2;
    let top = client.bottom / 2 - size / 2;
    RECT { left, top, right: left + size, bottom: top + size }
}

pub(super) unsafe fn tray_icon_rects(index: usize) -> Vec<(HWND, RECT)> {
    bars().into_iter().filter_map(|(window, _)| {
        if IsWindowVisible(window) == 0 { return None; }
        at_monitor(window, || {
            let (side, shown) = right(window); // a hidden tray shows no icon: no rectangle to light up or click
            let slot = shown.iter().position(|&i| i == index)?;
            let mut client = RECT::default();
            (GetClientRect(window, &mut client) != 0)
                .then_some((window, tray_icon_bounds(client, &side, slot, sc(crate::tray::tray_px()))))
        })
    }).collect()

}

unsafe fn choose(hwnd: HWND) {
    let monitor = monitor_of(hwnd);
    let keys = kept(&kept_file(), monitor);
    let all: Vec<(String, String)> = TAPPS.with_borrow(|t| t.iter().filter(|x| !x.hidden).map(|x| (x.key.clone(), x.tip.lines().next().unwrap_or("").trim().to_string())).collect());
    let items = all.iter().map(|(key, tip)| fly::MItem::new(if tip.is_empty() { key.clone() } else { tip.clone() }).on(keys.contains(key))).collect();
    let head = (null_mut(), "\u{E7F4}", t!("Значки на этом мониторе", "Icons on this monitor", ja: "このモニターのアイコン", pt: "Ícones neste monitor", zh: "此显示器上的图标", es: "Iconos en este monitor", de: "Symbole auf diesem Monitor", fr: "Icônes sur cet écran", tr: "Bu ekrandaki simgeler", tw: "此顯示器上的圖示").to_string(), t!("Нажмите, чтобы показать или убрать", "Click to show or hide", ja: "クリックで表示 / 非表示", pt: "Clique para mostrar ou ocultar", zh: "点击显示或隐藏", es: "Haz clic para mostrar u ocultar", de: "Klicken zum Ein- oder Ausblenden", fr: "Cliquez pour afficher ou masquer", tr: "Göstermek veya gizlemek için tıkla", tw: "按一下以顯示或隱藏").to_string());
    let mut b: RECT = zeroed();
    GetWindowRect(hwnd, &mut b);
    fly::menu((b.left + b.right) / 2, Some(head), items, move |i| {
        if let Some((key, _)) = all.get(i) {
            let new = flipped(&kept_file(), monitor, key);
            let _ = std::fs::write(tray_file(), &new);
            KEPT.set(Some(new));
            invalidate();
        }
    });
    fly::move_to_bar(fly::Kind::Menu, hwnd, at_top());
}

/// What choosing a bar's buttons needs of a BTNS entry: its monitor (`mon_id`, 0 = the primary bar's), its pin, its windows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    mon: isize,
    pin: Option<usize>,
    running: bool,
}

/// The BTNS indices a bar shows, Start (index 0) first. `own` is this bar's monitor with OwnMonitor on, None with it off.
/// `no_start` leaves Start out, `no_pins` the pins with no window here; running buttons, pinned or not, always stay.
fn pick(btns: &[Entry], own: Option<isize>, no_start: bool, no_pins: bool) -> Vec<usize> {
    // Start stays unless hidden; another button unless pins are hidden and it is a pin with no window here
    let keep = |i: usize| if i == 0 { !no_start } else { !(no_pins && btns[i].pin.is_some() && !btns[i].running) };
    let Some(m) = own else {
        // the primary bar's buttons, mirrored
        return (0..btns.len()).filter(|&i| keep(i)).collect();
    };
    // Start (listed even before BTNS fills, as it always was), then pins with no window here (their primary entry launches,
    // even when the app runs on another monitor), then this monitor's buttons. With the settings off this is the old pick
    // exactly, `mon_id` failing (0) included: the primary bar's entries, Start again among them, then count as this bar's own.
    let idle = |&i: &usize| i > 0 && !no_pins && btns[i].mon == 0 && btns[i].pin.is_some() && !btns.iter().any(|o| o.mon == m && o.pin == btns[i].pin);
    let here = |&i: &usize| btns[i].mon == m && keep(i);
    (!no_start).then_some(0).into_iter().chain((0..btns.len()).filter(idle)).chain((0..btns.len()).filter(here)).collect()
}

/// The BTNS indices this bar shows, Start first (unless hidden).
unsafe fn shown(w: HWND) -> Vec<usize> {
    let own = if crate::opt(crate::Opt::OwnMonitor) != 0 { Some(crate::mon_id(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST))) } else { None };
    let entries: Vec<Entry> = BTNS.with_borrow(|b| b.iter().map(|b| Entry { mon: b.mon, pin: b.pin, running: !b.wins.is_empty() }).collect());
    pick(&entries, own, crate::opt(crate::Opt::SecondNoStart) != 0, crate::opt(crate::Opt::SecondNoPins) != 0)
}

/// `row`'s `n` buttons as (x, width) each: none for an empty row.
fn row_slots(w: i32, n: usize, gap: i32, min: i32, max: i32, side: i32, left: bool) -> Vec<(i32, i32)> {
    let (x0, bw) = row(w, n as i32, gap, min, max, side, left);
    (0..n).map(|slot| (x0 + slot as i32 * (bw + gap), bw)).collect()
}

/// Each button's (x, width) on a bar `width` wide whose right `side` pixels hold the tray and the clock (`Side::width`).
/// Reserving room for up to 8 tray icons of the whole tray here, as before, squeezed the buttons on bars that show only a
/// few of them.
unsafe fn slots(width: i32, list: &[usize], side: i32) -> Vec<(i32, i32)> {
    if list.is_empty() {
        return Vec::new();
    }
    let gap = sc(BTN_GAP);
    if !crate::uncombine() {
        return row_slots(width, list.len(), gap, sc(16), sc(BTN_W + crate::spacing_delta()), side, i18n::style::align_left());
    }
    let own = crate::opt(crate::Opt::OwnMonitor) != 0;
    let labeled: Vec<bool> = BTNS.with_borrow(|btns| {
        list.iter()
            .map(|&i| i > 0 && btns.get(i).is_some_and(|b| !(own && b.mon == 0) && !b.wins.is_empty()))
            .collect()
    });
    let labeled_n = labeled.iter().filter(|&&on| on).count() as i32;
    let compact_n = labeled.len() as i32 - labeled_n;
    let avail = (width - side - 2 * gap).max(1);
    let (icon_min, icon_max, label_max) = limits();
    let (bw, lw) = crate::compute_widths(avail, gap, compact_n, labeled_n, icon_min, icon_max, label_max, false);
    let row_w = compact_n * bw + labeled_n * lw + (labeled.len() as i32 - 1).max(0) * gap;
    let right_limit = width - side - gap - row_w;
    let mut cur = if i18n::style::align_left() { gap } else { ((width - row_w) / 2).min(right_limit).max(gap) };
    labeled
        .into_iter()
        .map(|on| {
            let w_i = if on { lw } else { bw };
            let out = (cur, w_i);
            cur += w_i + gap;
            out
        })
        .collect()
}

/// The right group's element at `x`, else the button `list[slot]` whose slot holds `x`, else NONE: the hit test of a bar
/// `width` wide, pure.
fn classify(side: &Side, width: i32, x: i32, slots: &[(i32, i32)], list: &[usize]) -> i32 {
    side.hit(width, x).unwrap_or_else(|| {
        slots.iter().zip(list).find(|&(&(sx, sw), _)| x >= sx && x < sx + sw).map_or(NONE, |(_, &i)| i as i32)
    })
}

/// CLOCK, CHEV, TAPP + the icon's place on this bar, a button index (0 = Start) or NONE.
unsafe fn hit(w: HWND, x: i32) -> i32 {
    let mut r: RECT = zeroed();
    GetClientRect(w, &mut r);
    let (side, _) = right(w);
    if let Some(h) = side.hit(r.right, x) {
        return h;
    }
    let list = shown(w);
    classify(&side, r.right, x, &slots(r.right, &list, side.width()), &list)
}

/// `hit` for where the pointer is right now: a drag over the bar sends it no mouse messages (drop_target.rs).
pub(super) unsafe fn button_at_cursor(hwnd: HWND) -> i32 {
    at_monitor(hwnd, || {
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        ScreenToClient(hwnd, &mut p);
        hit(hwnd, p.x)
    })
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let wdc = BeginPaint(hwnd, &mut ps);
    let mut cr: RECT = zeroed();
    GetClientRect(hwnd, &mut cr);
    let alpha = bar_alpha();
    let dc = CreateCompatibleDC(wdc);
    let (bmp, bits) = back_buffer(wdc, cr.right, cr.bottom, alpha < 255);
    let old = SelectObject(dc, bmp);
    SetBkMode(dc, TRANSPARENT as i32);
    let [f_txt, f_small, _, f_bold] = bar_fonts();
    let of = SelectObject(dc, f_txt);
    fill(dc, cr, pal().bg, 0);
    let edge = if at_top() { cr.bottom - 1 } else { 0 };
    fill(dc, RECT { left: 0, top: edge, right: cr.right, bottom: edge + 1 }, pal().line, 0);
    let bg = background(bits, cr.right, cr.bottom);

    let (top, bot) = (sc(4), cr.bottom - sc(4));
    let mid = (top + bot) / 2;
    let hot = if HOT.get().0 == hwnd { HOT.get().1 } else { NONE };
    let fg = GetForegroundWindow();
    let list = shown(hwnd);
    let (side, kept) = right(hwnd);
    let slots = slots(cr.right, &list, side.width());
    BTNS.with_borrow(|btns| {
        for (slot, &i) in list.iter().enumerate() {
            let Some(b) = btns.get(i) else { continue };
            let (x, bw) = slots[slot];
            let r = RECT { left: x, top, right: x + bw, bottom: bot };
            let away = crate::opt(crate::Opt::OwnMonitor) != 0 && b.mon == 0;
            let labeled = crate::uncombine() && i > 0 && !away && !b.wins.is_empty() && bw > sc(60);
            let act = !away && b.wins.contains(&fg);
            let att = !act && flash_phase() && flashing_in(&b.wins);
            if att {
                fill(dc, r, mix(pal().bg, pal().accent, 0.4), sc(8));
            } else if act {
                fill(dc, r, mix(pal().active, pal().accent, 0.12), sc(8));
            } else if hot == i as i32 {
                fill(dc, r, pal().hover, sc(8));
            } else if labeled {
                fill(dc, r, mix(pal().bg, pal().text, 0.05), sc(8));
            }
            if i == 0 {
                crate::paint::start_logo(dc, r, 0.0, 0.0);
                continue;
            }
            let ic = match b.pin {
                Some(p) => PINS.with_borrow(|pins| pins.get(p).map_or(null_mut(), |p| p.icon)),
                None => b.icon,
            };
            let ic = if ic.is_null() { b.wins.first().map_or(ic, |&w| icon_of(w)) } else { ic };
            let ic = crisp_icon(b, ic);
            if labeled {
                let isz = icon_px().min(labeled_icon_cap()).min((bot - top - sc(8)).max(sc(12)));
                let ix = x + sc(8);
                task_icon(dc, ic, ix, mid - isz / 2 - sc(1), isz, att, &b.wins);
                let min = b.wins.iter().all(|&w| IsIconic(w) != 0);
                let tc = if act || att { pal().text } else if min { mix(pal().dim, pal().text, 0.3) } else { mix(pal().text, pal().dim, 0.15) };
                text(dc, &b.title, RECT { left: ix + isz + sc(6), top, right: x + bw - sc(8), bottom: bot - sc(2) }, tc, DT_LEFT);
                let pw = if act { sc(24) } else { sc(8) };
                let col = if act || att { pal().accent } else if min { mix(pal().dim, pal().bg, 0.45) } else { pal().dim };
                app_mark(dc, RECT { left: x + (bw - pw) / 2, top: bot - sc(4), right: x + (bw + pw) / 2, bottom: bot - sc(1) }, bw, &b.wins, col, act || att, false);
            } else {
                let isz = icon_px().min(bw - sc(6));
                task_icon(dc, ic, x + (bw - isz) / 2, mid - isz / 2 - sc(2), isz, att, &b.wins);
                if !away && !b.wins.is_empty() {
                    let pw = if act { sc(18) } else { sc(6) };
                    app_mark(dc, RECT { left: x + (bw - pw) / 2, top: bot - sc(4), right: x + (bw + pw) / 2, bottom: bot - sc(1) }, bw, &b.wins, if act || att { pal().accent } else { pal().dim }, act || att, false);
                }
            }
        }
    });

    if side.tray {
        let cell = |k: usize| {
            let left = side.tray_x(cr.right, k);
            RECT { left, top, right: left + side.cell, bottom: bot }
        };
        if hot == CHEV {
            fill(dc, cell(0), pal().hover, sc(8));
        }
        text(dc, if at_top() { "⌄" } else { "⌃" }, cell(0), pal().dim, DT_CENTER);
        let size = sc(crate::tray::tray_px());
        TAPPS.with_borrow(|t| {
            for (k, &i) in kept.iter().enumerate() {
                let Some(app) = t.get(i) else { continue };
                if hot == TAPP + k as i32 {
                    fill(dc, cell(k + 1), pal().hover, sc(8));
                }
                let bounds = tray_icon_bounds(cr, &side, k, size);
                icon_contrast::draw(dc, bounds.left, bounds.top, app.icon, size);
            }
        });
    }

    if side.clock {
        let cb = RECT { left: cr.right - side.clock_w, top, right: cr.right - sc(6), bottom: bot };
        if hot == CLOCK {
            fill(dc, cb, pal().hover, sc(8));
        }
        let (tm, dt) = clock_texts();
        SelectObject(dc, f_bold);
        text(dc, &tm, RECT { bottom: mid + sc(1), ..cb }, pal().text, DT_CENTER);
        SelectObject(dc, f_small);
        text(dc, &dt, RECT { top: mid - sc(1), ..cb }, mix(pal().dim, pal().text, 0.35), DT_CENTER);
    }

    present(hwnd, wdc, dc, bits, &bg, cr, alpha);
    SelectObject(dc, of);
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    EndPaint(hwnd, &ps);
}

/// Start and the calendar open next to this bar instead of the primary one.
unsafe fn panel(hwnd: HWND, kind: fly::Kind) {
    fly::toggle_click(kind);
    fly::move_to_bar(kind, hwnd, at_top());
}

unsafe fn press_button(hwnd: HWND, i: i32, msg: u32, wp: WPARAM) {
    match i {
        CLOCK if msg == WM_LBUTTONDOWN => panel(hwnd, fly::Kind::Cal),
        CHEV if msg == WM_LBUTTONDOWN => choose(hwnd),
        0 if msg == WM_LBUTTONDOWN => panel(hwnd, fly::Kind::Start),
        1.. => {
            if (shift_click(msg, wp) || (msg == WM_MBUTTONDOWN && crate::opt(crate::Opt::MidNew) != 0)) && let Some(button) = button_key(i) {
                launch_instance(button);
                return;
            }
            let mut wins = BTNS.with_borrow(|b| b.get(i as usize).map(|b| b.wins.clone())).unwrap_or_default();
            if crate::opt(crate::Opt::OwnMonitor) != 0 {
                wins.retain(|&w| MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST) == MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
            }
            match msg {
                // several windows: honor GroupClick if set, otherwise cycle (the list menu belongs to the primary bar)
                WM_LBUTTONDOWN if wins.len() > 1 => {
                    if !crate::click_group(&wins) {
                        let at = wins.iter().position(|&w| w == GetForegroundWindow());
                        let w = wins[at.map_or(0, |a| (a + 1) % wins.len())];
                        if IsIconic(w) != 0 {
                            ShowWindow(w, SW_RESTORE);
                        }
                        SetForegroundWindow(w);
                    }
                }
                // idle here but maybe open elsewhere: launch, and never touch that monitor's windows
                WM_LBUTTONDOWN | WM_MBUTTONDOWN if wins.is_empty() && crate::opt(crate::Opt::OwnMonitor) != 0 => {
                    if msg == WM_LBUTTONDOWN {
                        let pin = BTNS.with_borrow(|b| b.get(i as usize).and_then(|b| b.pin));
                        if let Some(l) = pin.and_then(|p| PINS.with_borrow(|v| v.get(p).map(|x| x.lnk.clone()))) {
                            crate::open(&l);
                        }
                    }
                }
                WM_LBUTTONDOWN => click(i, true, false),
                WM_MBUTTONDOWN => click(i, false, true),
                _ => {}
            }
        }
        _ => {}
    }
}

/// Screen x of the middle of button `i` on this bar, when the bar shows it.
unsafe fn button_cx(hwnd: HWND, i: i32) -> Option<i32> {
    let (mut r, mut b): (RECT, RECT) = (zeroed(), zeroed());
    if GetClientRect(hwnd, &mut r) == 0 || GetWindowRect(hwnd, &mut b) == 0 {
        return None;
    }
    let list = shown(hwnd);
    let slot = list.iter().position(|&x| x as i32 == i)?;
    let (sx, sw) = *slots(r.right, &list, right(hwnd).0.width()).get(slot)?;
    Some(b.left + sx + sw / 2)
}

/// Right click on this bar: the primary bar's menus, opened over this bar at the click. What the click hit is looked up in
/// this bar's real pixels; the menu is made by the rest of the bar and then moved here (`fly::move_menu`).
unsafe fn right_click(hwnd: HWND, x: i32) {
    let (h, cx) = at_monitor(hwnd, || {
        let h = hit(hwnd, x);
        let mut b: RECT = zeroed();
        GetWindowRect(hwnd, &mut b);
        let cx = match h {
            CLOCK => b.right - clock_w() / 2,
            0.. => button_cx(hwnd, h).unwrap_or(b.left + x),
            _ => b.left + x,
        };
        (h, cx)
    });
    let top = at_top();
    match h {
        NONE => fly::context_menu(cx),
        CHEV => return choose(hwnd),
        CLOCK => clock_menu(cx),
        0 => start_menu(cx),
        i if i > 0 => return app_menu_on(hwnd, i, Some((cx, hwnd, top))),
        _ => return, // a tray icon: its own menu comes from the icon itself on WM_RBUTTONUP
    }
    fly::move_menu(cx, hwnd, top);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let x = (lp & 0xffff) as i16 as i32;
    if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONUP) { drop_target::bar_press(msg == WM_LBUTTONDOWN); } // a held click of our own is no file drag
    // the pointer's x is in this bar's real pixels: the buttons are looked up at its monitor's own scale
    let over = || at_monitor(hwnd, || hit(hwnd, x));
    match msg {
        WM_PAINT => at_monitor(hwnd, || paint(hwnd)),
        WM_DROPFILES => {
            let hd = wp as HDROP;
            let mut pt: POINT = zeroed();
            // The point is in this bar's real pixels, but the shell's own verdict (DragQueryPoint's result) compares it with the
            // client size at another scale: on a 175 % monitor every drop was called "outside". Judge it by the real client size.
            DragQueryPoint(hd, &mut pt);
            let (h, inside) = at_monitor(hwnd, || {
                let mut r: RECT = zeroed();
                GetClientRect(hwnd, &mut r);
                (hit(hwnd, pt.x), dropopen::inside(r.right, r.bottom, pt.x, pt.y))
            });
            // Only app buttons gain a drop handler here. Never pin a miss or a drop over this bar's tray.
            let files = if inside && button_key(h).is_some() { pins::dropped_files(hd) } else { Vec::new() };
            DragFinish(hd);
            if !files.is_empty() {
                pins::drop_files(hwnd, h, files);
            }
        }
        WM_ERASEBKGND => return 1,
        WM_MOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            TrackMouseEvent(&mut tme);
            let now = (hwnd, over());
            if HOT.replace(now) != now {
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_MOUSELEAVE => {
            HOT.set((null_mut(), NONE));
            InvalidateRect(hwnd, null(), 0);
        }
        WM_LBUTTONUP | WM_RBUTTONUP if (TAPP..TAPP + 64).contains(&over()) => {
            let k = (over() - TAPP) as usize;
            if let Some(&i) = right(hwnd).1.get(k) {
                let t = TAPPS.with_borrow(|t| t.get(i).map(|x| (x.hwnd, x.uid, x.cb, x.ver)));
                t.into_iter().for_each(|t| tray_click(t, msg == WM_LBUTTONUP));
            }
        }
        WM_LBUTTONDOWN | WM_MBUTTONDOWN => {
            let h = over();
            press_button(hwnd, h, msg, wp);
            InvalidateRect(hwnd, null(), 0);
        }
        WM_RBUTTONDOWN => {
            right_click(hwnd, x);
            InvalidateRect(hwnd, null(), 0);
        }
        WM_DPICHANGED => {
            clear_icons();
            sync();
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_at_the_monitors_edge() {
        let m = [1920, -200, 3840, 880]; // right of the primary, higher up
        assert_eq!(bar_rect(m, 40, false), [1920, 840, 3840, 880]);
        assert_eq!(bar_rect(m, 40, true), [1920, -200, 3840, -160]);
        assert_eq!(work(m, 40, false), [1920, -200, 3840, 840]);
        assert_eq!(work(m, 0, true), m); // auto-hide reserves nothing
    }

    #[test]
    fn each_monitor_keeps_its_own_tray_icons() {
        let (a, b) = ([1920, 0, 3840, 1080], [-1280, 0, 0, 1024]);
        let f = flipped("", a, "steam");
        let f = flipped(&f, b, "discord");
        assert_eq!(kept(&f, a), ["steam"]);
        assert_eq!(kept(&f, b), ["discord"]);
        assert_eq!(kept(&flipped(&f, a, "steam"), a), Vec::<String>::new());
    }

    #[test]
    fn buttons_centered_and_shrinking() {
        assert_eq!(row(1000, 3, 4, 14, 44, 96, false), (430, 44));
        assert_eq!(row(1000, 3, 4, 14, 44, 96, true), (4, 44));
        let (x0, bw) = row(1000, 40, 4, 14, 44, 96, false);
        let used = 40 * (bw + 4) - 4;
        assert!(bw < 44 && x0 >= 4 && x0 + used <= 1000 - 96 - 4); // pushed left, clear of the tray and clock
    }

    #[test]
    fn a_portrait_monitor_keeps_full_size_buttons() {
        // a 1440 px wide portrait monitor at 125 % next to a 150 % primary: 1728 px in the bar's 150 % space, 23 buttons,
        // BTN_W 36 -> 54, gap 2 -> 3, the clock 144 + the chevron 42 on the right. Keeping clock + 8 tray icons free at
        // both ends left 768 px for the row, so every button was 30 px.
        let (x0, bw) = row(1728, 23, 3, 24, 54, 144 + 42, false);
        assert_eq!(bw, 54);
        assert!(x0 >= 3 && x0 + 23 * (bw + 3) - 3 <= 1728 - 186 - 3);
        assert_eq!(row(1728, 60, 3, 24, 54, 144 + 42, false).1, 24); // a row that cannot fit stops at the smallest width
    }

    // two other monitors as `mon_id` names them, and one with no window on it
    const M: isize = 7;
    const O: isize = 9;
    const EMPTY: isize = 42;
    const W: i32 = 1200;

    fn e(mon: isize, pin: Option<usize>, running: bool) -> Entry {
        Entry { mon, pin, running }
    }

    /// BTNS without OwnMonitor: Start, an idle pin, a running pin, a running app, another idle pin.
    fn mirrored() -> Vec<Entry> {
        vec![e(0, None, false), e(0, Some(0), false), e(0, Some(1), true), e(0, None, true), e(0, Some(2), false)]
    }

    /// BTNS as `by_monitor` lays them out with OwnMonitor on: the primary bar's entries (Start and every pin stay there),
    /// then M's, then O's. Pin 1 runs on the primary and on M, pin 2 on O only.
    fn per_monitor() -> Vec<Entry> {
        vec![
            e(0, None, false),    // 0 Start
            e(0, Some(0), false), // 1 pin 0, idle everywhere
            e(0, Some(1), true),  // 2 pin 1 on the primary
            e(0, Some(2), false), // 3 pin 2's primary entry: it runs on O only
            e(0, None, true),     // 4 an app on the primary
            e(M, Some(1), true),  // 5 pin 1 on M
            e(M, None, true),     // 6 an app on M
            e(O, Some(2), true),  // 7 pin 2 on O
        ]
    }

    /// The pick before the four settings: all of BTNS without OwnMonitor; Start, the idle pins, then the bar's own with it.
    fn before(b: &[Entry], own: Option<isize>) -> Vec<usize> {
        let Some(m) = own else { return (0..b.len()).collect() };
        let idle = |i: &usize| *i > 0 && b[*i].mon == 0 && b[*i].pin.is_some() && !b.iter().any(|o| o.mon == m && o.pin == b[*i].pin);
        std::iter::once(0).chain((0..b.len()).filter(idle)).chain((0..b.len()).filter(|i| b[*i].mon == m)).collect()
    }

    #[test]
    fn by_default_a_bar_shows_what_it_showed() {
        for f in [mirrored(), per_monitor(), Vec::new(), vec![e(0, None, false)]] {
            for own in [None, Some(M), Some(O), Some(EMPTY), Some(0)] {
                assert_eq!(pick(&f, own, false, false), before(&f, own), "{own:?} n {}", f.len());
            }
        }
        assert_eq!(pick(&mirrored(), None, false, false), [0, 1, 2, 3, 4]);
        assert_eq!(pick(&per_monitor(), Some(M), false, false), [0, 1, 3, 5, 6]);
        assert_eq!(pick(&per_monitor(), Some(O), false, false), [0, 1, 2, 7]);
        assert_eq!(pick(&per_monitor(), Some(EMPTY), false, false), [0, 1, 2, 3]);
    }

    #[test]
    fn without_pins_only_the_idle_ones_go() {
        // mirrored: the running pin stays, both idle ones go
        assert_eq!(pick(&mirrored(), None, false, true), [0, 2, 3]);
        assert_eq!(pick(&mirrored(), None, true, true), [2, 3]);
        assert_eq!(pick(&mirrored(), None, true, false), [1, 2, 3, 4]);
        // own monitor: the local running pin and app stay; the primary's pin entries go, pin 2's too though it runs on O
        assert_eq!(pick(&per_monitor(), Some(M), false, true), [0, 5, 6]);
        assert_eq!(pick(&per_monitor(), Some(M), true, true), [5, 6]);
        assert_eq!(pick(&per_monitor(), Some(M), true, false), [1, 3, 5, 6]);
        assert_eq!(pick(&per_monitor(), Some(O), false, true), [0, 7]);
        // a monitor without windows: Start alone, then nothing
        assert_eq!(pick(&per_monitor(), Some(EMPTY), false, true), [0]);
        assert_eq!(pick(&per_monitor(), Some(EMPTY), true, true), Vec::<usize>::new());
    }

    #[test]
    fn no_buttons_at_all() {
        // before BTNS fills, OwnMonitor lists Start's 0 as it always did (every lookup of it goes through `get`)
        for own in [None, Some(M), Some(0)] {
            for bits in 0..4 {
                let (no_start, no_pins) = (bits & 1 != 0, bits & 2 != 0);
                let want = if own.is_some() && !no_start { vec![0] } else { Vec::new() };
                assert_eq!(pick(&[], own, no_start, no_pins), want, "{own:?} {bits}");
            }
            let start = [e(0, None, false)];
            assert_eq!(pick(&start, own, false, false), before(&start, own), "{own:?}");
            assert!(pick(&start, own, true, false).is_empty(), "{own:?}");
        }
    }

    #[test]
    fn an_unknown_monitor_keeps_the_old_pick() {
        // mon_id answers 0 when the monitor cannot be read: with the settings off, what the old pick made of that
        for f in [mirrored(), per_monitor()] {
            assert_eq!(pick(&f, Some(0), false, false), before(&f, Some(0)), "n {}", f.len());
            // a hidden Start is gone there too, every time 0 would have come
            for no_pins in [false, true] {
                let list = pick(&f, Some(0), true, no_pins);
                assert!(list.iter().all(|&i| i > 0 && i < f.len()), "n {} {no_pins}", f.len());
            }
        }
    }

    #[test]
    fn the_right_group_by_default_is_the_old_one() {
        for n in 0..5usize {
            let s = Side::new(true, true, n, 96, 28);
            assert_eq!(s.width(), 96 + (n as i32 + 1) * 28);
            for k in 0..=n + 1 {
                assert_eq!(s.tray_x(W, k), W - 96 - (n as i32 + 1 - k as i32) * 28);
            }
            assert_eq!(s.tray_x(W, n + 1), W - 96); // the last cell meets the clock
            assert_eq!(s.hit(W, W - 96), Some(CLOCK));
            assert_eq!(s.hit(W, W + 5), Some(CLOCK)); // past the edge, as before
            assert_eq!(s.hit(W, W - 97), Some(if n == 0 { CHEV } else { TAPP + n as i32 - 1 }));
            assert_eq!(s.hit(W, s.tray_x(W, 0)), Some(CHEV));
            assert_eq!(s.hit(W, s.tray_x(W, 0) - 1), None);
            for k in 0..n {
                assert_eq!(s.hit(W, s.tray_x(W, k + 1)), Some(TAPP + k as i32));
                assert_eq!(s.hit(W, s.tray_x(W, k + 2) - 1), Some(TAPP + k as i32));
            }
        }
    }

    #[test]
    fn a_hidden_tray_leaves_no_chevron_and_no_icons() {
        let s = Side::new(false, true, 3, 96, 28);
        assert_eq!((s.icons, s.width()), (0, 96));
        for x in -10..W + 10 {
            let h = s.hit(W, x);
            assert!(h.is_none() || h == Some(CLOCK), "{x}: {h:?}");
            assert_eq!(h == Some(CLOCK), x >= W - 96, "{x}");
        }
    }

    #[test]
    fn a_hidden_clock_lets_the_tray_meet_the_edge() {
        let s = Side::new(true, false, 3, 96, 28);
        assert_eq!(s.width(), 4 * 28);
        assert_eq!(s.tray_x(W, 4), W);
        assert_eq!(s.hit(W, W - 1), Some(TAPP + 2));
        assert_eq!(s.hit(W, W - 28), Some(TAPP + 2));
        assert_eq!(s.hit(W, W - 29), Some(TAPP + 1));
        assert_eq!(s.hit(W, W - 112), Some(CHEV));
        assert_eq!(s.hit(W, W - 113), None);
        assert_eq!(s.hit(W, W), Some(NONE)); // no icon past the last one
        assert_eq!(s.hit(W, W + 40), Some(NONE));
        assert!((-10..W + 60).all(|x| s.hit(W, x) != Some(CLOCK)));
    }

    #[test]
    fn nothing_on_the_right_when_both_are_hidden() {
        let s = Side::new(false, false, 5, 96, 28);
        assert_eq!((s.icons, s.width()), (0, 0));
        assert!((-10..W + 10).all(|x| s.hit(W, x).is_none()));
        // the row centres on the whole bar, and a crowded one gets the freed room
        assert_eq!(row_slots(1000, 3, 4, 14, 44, s.width(), false), [(430, 44), (478, 44), (526, 44)]);
        let free = row_slots(400, 10, 4, 14, 44, 0, false);
        let kept = row_slots(400, 10, 4, 14, 44, 200, false);
        assert!(free[0].1 > kept[0].1);
        let last = free[9];
        assert!(free[0].0 >= 4 && last.0 + last.1 <= 400 - 4);
    }

    #[test]
    fn a_zero_cell_divides_nothing_by_zero() {
        let s = Side::new(true, true, 2, 0, 0);
        assert_eq!((s.cell, s.width()), (1, 3));
        assert!((-5..W + 5).all(|x| s.hit(W, x).is_none_or(|h| [CLOCK, CHEV, TAPP, TAPP + 1].contains(&h))));
        assert_eq!(s.hit(W, W), Some(CLOCK));
        assert_eq!(s.hit(W, W - 1), Some(TAPP + 1));
        assert_eq!(Side::new(true, true, 2, -50, 28).clock_w, 0);
    }

    #[test]
    fn tray_icons_sit_in_their_cells() {
        let client = RECT { left: 0, top: 0, right: W, bottom: 48 };
        for clock in [true, false] {
            let s = Side::new(true, clock, 3, 96, 28);
            for k in 0..3 {
                let b = tray_icon_bounds(client, &s, k, 16);
                assert_eq!(b.left, s.tray_x(W, k + 1) + 6, "{clock} {k}");
                assert!(b.right <= s.tray_x(W, k + 2), "{clock} {k}");
                assert_eq!((b.top, b.bottom), (16, 32));
                assert_eq!(s.hit(W, (b.left + b.right) / 2), Some(TAPP + k as i32));
            }
            assert!(tray_icon_bounds(client, &s, 2, 16).right <= W - if clock { 96 } else { 0 });
        }
    }

    #[test]
    fn an_empty_bar_answers_none() {
        let side = Side::new(false, false, 0, 96, 28);
        let slots = row_slots(W, 0, 2, 16, 36, side.width(), false);
        assert!(slots.is_empty());
        assert!((-8..W + 8).all(|x| classify(&side, W, x, &slots, &[]) == NONE));
        // slots and buttons that do not pair up never index past either
        assert_eq!(classify(&side, W, 10, &[(0, 20)], &[]), NONE);
        assert_eq!(classify(&side, W, 10, &[], &[3]), NONE);
    }

    #[test]
    fn every_setting_with_and_without_own_monitor() {
        let gap = 2;
        for bits in 0..16u32 {
            let (no_start, no_pins, no_tray, no_clock) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
            for f in [mirrored(), per_monitor(), Vec::new(), vec![e(0, None, false)]] {
                for own in [None, Some(M), Some(O), Some(EMPTY)] {
                    let at = format!("bits {bits:04b} own {own:?} n {}", f.len());
                    let list = pick(&f, own, no_start, no_pins);
                    // in bounds (but Start's 0, which OwnMonitor lists before BTNS fills), once each, Start first or nowhere
                    assert!(list.iter().all(|&i| i < f.len() || (i == 0 && own.is_some())), "{at}");
                    let mut seen = list.clone();
                    seen.sort();
                    seen.dedup();
                    assert_eq!(seen.len(), list.len(), "{at}");
                    assert_eq!(list.contains(&0), !no_start && (own.is_some() || !f.is_empty()), "{at}");
                    assert!(list.iter().skip(1).all(|&i| i != 0), "{at}");
                    // the old pick less what the settings take away, in the same order
                    let idle = |i: usize| match own {
                        None => f[i].pin.is_some() && !f[i].running,
                        Some(_) => f[i].mon == 0,
                    };
                    let want: Vec<usize> = before(&f, own).into_iter().filter(|&i| !(no_start && i == 0) && !(no_pins && i > 0 && idle(i))).collect();
                    assert_eq!(list, want, "{at}");
                    // every running button of this bar stays
                    for (i, b) in f.iter().enumerate().skip(1) {
                        if b.running && own.is_none_or(|m| b.mon == m) {
                            assert!(list.contains(&i), "{at}: {i}");
                        }
                    }

                    let side = Side::new(!no_tray, !no_clock, 2, 96, 28);
                    assert_eq!(side.width(), (if no_clock { 0 } else { 96 }) + (if no_tray { 0 } else { 3 * 28 }), "{at}");
                    let slots = row_slots(W, list.len(), gap, 16, 36, side.width(), false);
                    assert_eq!(slots.len(), list.len(), "{at}");
                    for (&(sx, sw), &i) in slots.iter().zip(&list) {
                        assert!(sx >= gap && sx + sw <= W - side.width() - gap, "{at}");
                        assert_eq!(classify(&side, W, sx + sw / 2, &slots, &list), i as i32, "{at}");
                    }
                    // nothing hidden answers: no Start, chevron, tray icon or clock that is not drawn
                    for x in -8..W + 8 {
                        let h = classify(&side, W, x, &slots, &list);
                        let ok = match h {
                            NONE => true,
                            CLOCK => !no_clock,
                            CHEV => !no_tray,
                            h if (TAPP..TAPP + 2).contains(&h) => !no_tray,
                            h => h >= 0 && list.contains(&(h as usize)),
                        };
                        assert!(ok, "{at}: x {x} hit {h}");
                    }
                    let edge = match (no_tray, no_clock) {
                        (_, false) => CLOCK,
                        (false, true) => TAPP + 1,
                        (true, true) => NONE,
                    };
                    assert_eq!(classify(&side, W, W - 1, &slots, &list), edge, "{at}");
                }
            }
        }
    }
}
