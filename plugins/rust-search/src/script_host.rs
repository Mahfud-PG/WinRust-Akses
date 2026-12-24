//! The Win32 side of the mod language (script.rs decides what a mod may do; this only does it). Lives in rs-launcher,
//! which runs with the user's normal rights: a mod can never reach more than the user's own programs.
use super::*;
use script::{Host, Win};
use windows_sys::Win32::System::{
    Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
    SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
    Threading::GetSystemTimes,
};

pub struct WinHost;

fn win_of(h: HWND) -> Option<Win> {
    unsafe {
        if h.is_null() || IsWindow(h) == 0 {
            return None;
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        let exe = winrust_common::proc::exe_name(pid).unwrap_or_default();
        let app = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(&exe).to_string();
        Some(Win { hwnd: h as i64, title: String::from_utf16_lossy(&buf[..n]), app, pid: pid as i64 })
    }
}

/// A window someone would call "a window": visible, top level, has a title, not a tool window, not cloaked (other
/// desktops, suspended Store apps), not one of ours.
unsafe fn real_window(h: HWND) -> bool {
    let mut cloaked = 0u32;
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, &mut pid);
    let hidden = windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute(h, 14, &mut cloaked as *mut _ as _, 4) == 0 && cloaked != 0; // DWMWA_CLOAKED
    IsWindowVisible(h) != 0
        && !hidden
        && GetWindow(h, GW_OWNER).is_null()
        && GetWindowTextLengthW(h) > 0
        && GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
        && pid != std::process::id()
}

pub fn is_real_window(h: HWND) -> bool {
    unsafe { real_window(h) }
}

unsafe extern "system" fn collect(h: HWND, lp: LPARAM) -> windows_sys::core::BOOL {
    if real_window(h) {
        (*(lp as *mut Vec<HWND>)).push(h);
    }
    1
}

/// "Win+Shift+D", "Ctrl+V", "Alt+F4", "Enter": modifiers then one key.
fn combo_keys(s: &str) -> Option<Vec<u16>> {
    let mut v = vec![];
    for p in s.split('+').map(str::trim) {
        v.push(match p.to_ascii_lowercase().as_str() {
            "win" => VK_LWIN,
            "ctrl" | "control" => VK_CONTROL,
            "alt" => VK_MENU,
            "shift" => VK_SHIFT,
            k => winrust_common::mods::combo(&format!("ctrl+{k}"))?.1 as u16, // the key names mods already know
        });
    }
    (!v.is_empty()).then_some(v)
}

fn send(keys: &[(u16, bool)]) {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(vk, up)| {
            let mut i: INPUT = unsafe { zeroed() };
            i.r#type = INPUT_KEYBOARD;
            i.Anonymous.ki = KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 };
            i
        })
        .collect();
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
}

pub fn type_unicode(text: &str) {
    let mut inputs = vec![];
    for u in text.encode_utf16() {
        for up in [false, true] {
            let mut i: INPUT = unsafe { zeroed() };
            i.r#type = INPUT_KEYBOARD;
            i.Anonymous.ki = KEYBDINPUT { wVk: 0, wScan: u, dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 };
            inputs.push(i);
        }
    }
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
}

pub fn backspaces(n: usize) {
    let keys: Vec<(u16, bool)> = (0..n).flat_map(|_| [(VK_BACK, false), (VK_BACK, true)]).collect();
    send(&keys);
}

fn ft(f: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64
}

impl Host for WinHost {
    fn open(&self, t: &str) {
        unsafe { ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(t).as_ptr(), null(), null(), SW_SHOWNORMAL) };
    }
    fn say(&self, title: &str, text: &str) {
        unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), MB_ICONINFORMATION | MB_TOPMOST | MB_SETFOREGROUND) };
    }
    fn copy(&self, t: &str) {
        unsafe { set_clip(t) }
    }
    fn paste(&self) -> String {
        unsafe { get_clip() }
    }
    fn now(&self) -> String {
        let mut t: SYSTEMTIME = unsafe { zeroed() };
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }
    fn windows(&self) -> Vec<Win> {
        let mut v: Vec<HWND> = vec![];
        unsafe { EnumWindows(Some(collect), &mut v as *mut _ as LPARAM) };
        v.into_iter().filter_map(win_of).collect()
    }
    fn active(&self) -> Option<Win> {
        win_of(unsafe { GetForegroundWindow() })
    }
    fn win_op(&self, hwnd: i64, op: &str, arg: &str, n: [i64; 4]) -> bool {
        let h = hwnd as HWND;
        unsafe {
            if IsWindow(h) == 0 {
                return false;
            }
            let place = |x: i32, y: i32, w: i32, ht: i32| {
                ShowWindow(h, SW_RESTORE); // a maximized window ignores a new position
                SetWindowPos(h, null_mut(), x, y, w, ht, SWP_NOZORDER | SWP_NOACTIVATE) != 0
            };
            match op {
                "focus" => {
                    if IsIconic(h) != 0 {
                        ShowWindow(h, SW_RESTORE);
                    }
                    winrust_common::fg::force(h);
                    true
                }
                "close" => PostMessageW(h, WM_CLOSE, 0, 0) != 0,
                "minimize" => ShowWindow(h, SW_MINIMIZE) != 0,
                "maximize" => ShowWindow(h, SW_MAXIMIZE) != 0,
                "restore" => ShowWindow(h, SW_RESTORE) != 0,
                "move" => place(n[0] as i32, n[1] as i32, n[2] as i32, n[3] as i32),
                "snap" => {
                    let mut mi: MONITORINFO = zeroed();
                    mi.cbSize = size_of::<MONITORINFO>() as u32;
                    GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
                    let r = mi.rcWork;
                    let (w, ht) = (r.right - r.left, r.bottom - r.top);
                    match arg {
                        "left" => place(r.left, r.top, w / 2, ht),
                        "right" => place(r.left + w / 2, r.top, w - w / 2, ht),
                        "top" => place(r.left, r.top, w, ht / 2),
                        "bottom" => place(r.left, r.top + ht / 2, w, ht - ht / 2),
                        _ => ShowWindow(h, SW_MAXIMIZE) != 0,
                    }
                }
                _ => false,
            }
        }
    }
    fn cpu(&self) -> f64 {
        // busy share since the previous call (the first call compares with the boot)
        static LAST: std::sync::Mutex<(u64, u64)> = std::sync::Mutex::new((0, 0));
        let (mut idle, mut kernel, mut user) = unsafe { (zeroed(), zeroed(), zeroed()) };
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return 0.0;
        }
        let (i, t) = (ft(idle), ft(kernel) + ft(user));
        let mut last = LAST.lock().unwrap();
        let (di, dt) = (i.saturating_sub(last.0), t.saturating_sub(last.1));
        *last = (i, t);
        if dt == 0 { 0.0 } else { 100.0 * (1.0 - di as f64 / dt as f64) }
    }
    fn ram(&self) -> f64 {
        let mut m: MEMORYSTATUSEX = unsafe { zeroed() };
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 { 0.0 } else { m.dwMemoryLoad as f64 }
    }
    fn battery(&self) -> i64 {
        let mut p: SYSTEM_POWER_STATUS = unsafe { zeroed() };
        if unsafe { GetSystemPowerStatus(&mut p) } == 0 || p.BatteryLifePercent == 255 { -1 } else { p.BatteryLifePercent as i64 }
    }
    fn media(&self, op: &str) {
        let vk = match op {
            "play_pause" => VK_MEDIA_PLAY_PAUSE,
            "next_track" => VK_MEDIA_NEXT_TRACK,
            "previous_track" => VK_MEDIA_PREV_TRACK,
            "volume_up" => VK_VOLUME_UP,
            "volume_down" => VK_VOLUME_DOWN,
            _ => VK_VOLUME_MUTE,
        };
        send(&[(vk, false), (vk, true)]);
    }
    fn keys(&self, combo: &str) -> bool {
        let Some(k) = combo_keys(combo) else { return false };
        let mut seq: Vec<(u16, bool)> = k.iter().map(|&v| (v, false)).collect();
        seq.extend(k.iter().rev().map(|&v| (v, true)));
        send(&seq);
        true
    }
    fn type_text(&self, text: &str) {
        type_unicode(text);
    }
    fn fetch(&self, url: &str) -> Option<String> {
        winrust_common::mods::fetch(url)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn combos() {
        assert_eq!(super::combo_keys("Ctrl+V"), Some(vec![0x11, b'V' as u16]));
        assert_eq!(super::combo_keys("Alt+F4"), Some(vec![0x12, 0x73]));
        assert_eq!(super::combo_keys("Enter"), Some(vec![0x0D]));
        assert_eq!(super::combo_keys("Ctrl+Nope"), None);
    }
}
