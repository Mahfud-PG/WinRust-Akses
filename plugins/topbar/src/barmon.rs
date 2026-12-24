//! topbar: which monitor hosts the main bar. `topbar-bar-monitor.txt` holds its GDI name (e.g. `\\.\DISPLAY2`);
//! absent or empty = the primary monitor. What used to mean "the primary monitor" reads the rectangle from here.
use super::*;
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HMONITOR, MONITORINFOEXW, MonitorFromRect};

thread_local! {
    static MON: Cell<[i32; 4]> = const { Cell::new([0, 0, 0, 0]) }; // chosen monitor [left, top, right, bottom]; 0 = not read yet
}

pub(crate) fn file() -> PathBuf {
    appdata_file("topbar-bar-monitor.txt")
}

/// The display name stored for the main bar; None means the primary monitor.
pub(crate) fn chosen() -> Option<String> {
    let s = std::fs::read_to_string(file()).ok()?;
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn device_name(mi: &MONITORINFOEXW) -> String {
    let n = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
    String::from_utf16_lossy(&mi.szDevice[..n])
}

/// Every monitor, left to right and top to bottom: (GDI name, rectangle, primary).
pub(crate) unsafe fn all() -> Vec<(String, [i32; 4], bool)> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> i32 {
        let mut mi: MONITORINFOEXW = zeroed();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut mi as *mut _ as *mut MONITORINFO) != 0 {
            let r = mi.monitorInfo.rcMonitor;
            (*(lp as *mut Vec<(String, [i32; 4], bool)>)).push((device_name(&mi), [r.left, r.top, r.right, r.bottom], mi.monitorInfo.dwFlags & 1 != 0));
        }
        1
    }
    let mut v: Vec<(String, [i32; 4], bool)> = Vec::new();
    EnumDisplayMonitors(null_mut(), null(), Some(each), &mut v as *mut _ as LPARAM);
    v.sort_by_key(|m| (m.1[0], m.1[1]));
    v
}

/// Reads the choice again and stores the chosen monitor's rectangle. True when the rectangle changed.
/// A monitor that is gone falls back to the primary one; the choice stays, so it comes back when the monitor does.
pub(crate) fn apply() -> bool {
    let mons = unsafe { all() };
    let r = pick(chosen().as_deref(), &mons).unwrap_or_else(|| unsafe { [0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)] });
    MON.with(|c| {
        let old = c.get();
        c.set(r);
        old != r
    })
}

/// Stores the chosen monitor (its GDI name, "" = primary), reads it back and tells the bar to place itself again.
pub(crate) fn set_chosen(dev: &str) {
    let _ = if dev.is_empty() { std::fs::remove_file(file()) } else { std::fs::write(file(), dev) };
    apply();
    unsafe { crate::apply_main_scale(crate::main_bar_scale()); }
}

/// The monitor of `mons` (name, rectangle, primary) that hosts the bar: the stored choice by name, else the primary
/// one, else the first. None for an empty list.
pub(crate) fn pick(want: Option<&str>, mons: &[(String, [i32; 4], bool)]) -> Option<[i32; 4]> {
    want.and_then(|w| mons.iter().find(|(d, ..)| d == w)).or_else(|| mons.iter().find(|m| m.2)).or_else(|| mons.first()).map(|m| m.1)
}

/// Rectangle [left, top, right, bottom] of the monitor that hosts the main bar.
pub(crate) fn rect() -> [i32; 4] {
    let r = MON.with(|c| c.get());
    if r[2] > r[0] && r[3] > r[1] {
        r
    } else {
        unsafe { [0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)] }
    }
}

pub(crate) fn left() -> i32 {
    rect()[0]
}

pub(crate) fn top() -> i32 {
    rect()[1]
}

pub(crate) fn width() -> i32 {
    let r = rect();
    r[2] - r[0]
}

pub(crate) fn height() -> i32 {
    let r = rect();
    r[3] - r[1]
}

/// The monitor handle of the bar's monitor.
pub(crate) unsafe fn hmon() -> HMONITOR {
    let r = rect();
    MonitorFromRect(&RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] }, MONITOR_DEFAULTTONEAREST)
}

#[cfg(test)]
mod tests {
    use super::pick;

    const A: [i32; 4] = [0, 0, 1920, 1080];
    const B: [i32; 4] = [1920, 0, 4480, 1440];

    fn mons() -> Vec<(String, [i32; 4], bool)> {
        vec![("\\\\.\\DISPLAY1".into(), A, true), ("\\\\.\\DISPLAY2".into(), B, false)]
    }

    #[test]
    fn no_choice_means_the_primary_monitor() {
        assert_eq!(pick(None, &mons()), Some(A));
    }

    #[test]
    fn a_chosen_monitor_is_found_by_its_name() {
        assert_eq!(pick(Some("\\\\.\\DISPLAY2"), &mons()), Some(B));
    }

    #[test]
    fn a_monitor_that_is_gone_falls_back_to_the_primary_one() {
        assert_eq!(pick(Some("\\\\.\\DISPLAY9"), &mons()), Some(A));
        assert_eq!(pick(Some("\\\\.\\DISPLAY9"), &mons()[1..]), Some(B)); // primary flag is just a hint
        assert_eq!(pick(None, &[]), None);
    }
}
