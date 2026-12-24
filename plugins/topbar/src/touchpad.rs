//! The precision touchpad's contacts, read through Raw Input, for the three-finger swipes Explorer no longer carries out (or
//! carries out with its own switcher) while the bar replaces its taskbar (gesture.rs holds the rule). The bar only listens:
//! Windows gets every report as before, and the one thing taken from it is its task switcher during a swipe that is ours.

use super::*;
use gesture::{Act, Allow, Tracker};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, HidP_GetUsageValue, HidP_GetUsages, HidP_GetValueCaps, HidP_Input,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, HRAWINPUT, RAWHID, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RIDI_PREPARSEDDATA,
    RID_INPUT, RIM_TYPEHID, RegisterRawInputDevices,
};

const DIGITIZER: u16 = 0x0D; // HID usage page: digitizers
const TOUCH_PAD: u16 = 0x05;
const TIP_SWITCH: u16 = 0x42;
const CONTACT_COUNT: u16 = 0x54;
const GENERIC: u16 = 0x01; // HID usage page: generic desktop (X 0x30, Y 0x31)

/// One touchpad: its HID report layout and, per finger collection, the X and Y ranges.
struct Pad {
    pp: Vec<u64>, // HIDP_PREPARSED_DATA, kept 8-byte aligned
    fingers: Vec<(u16, i32, i32)>, // (link collection, X logical max, Y logical max)
}

thread_local! {
    static PADS: RefCell<Vec<(isize, Pad)>> = const { RefCell::new(Vec::new()) };
    // the frame being put together: a hybrid-mode pad sends one finger per report, the first one carrying the count
    static FRAME: RefCell<(usize, usize, Vec<(f32, f32)>)> = const { RefCell::new((0, 0, Vec::new())) }; // (expected, seen, touching)
    static TRACK: Cell<Tracker> = Cell::new(Tracker::default());
    // our switcher is open for a swipe: Explorer's own (it still sees the swipe) is sent away while it lasts
    static SWIPING: Cell<bool> = const { Cell::new(false) };
}

/// Asks for the touchpad's reports also while another window has the focus (RIDEV_INPUTSINK). Windows still gets them.
pub(crate) unsafe fn listen(bar: HWND) {
    let rid = RAWINPUTDEVICE { usUsagePage: DIGITIZER, usUsage: TOUCH_PAD, dwFlags: RIDEV_INPUTSINK, hwndTarget: bar };
    RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32);
}

unsafe fn pad(dev: isize) -> Option<usize> {
    PADS.with_borrow_mut(|pads| {
        if let Some(i) = pads.iter().position(|(d, _)| *d == dev) {
            return Some(i);
        }
        let mut n = 0u32;
        GetRawInputDeviceInfoW(dev as _, RIDI_PREPARSEDDATA, null_mut(), &mut n);
        if n == 0 {
            return None;
        }
        let mut pp = vec![0u64; (n as usize).div_ceil(8)];
        if GetRawInputDeviceInfoW(dev as _, RIDI_PREPARSEDDATA, pp.as_mut_ptr() as _, &mut n) == u32::MAX {
            return None;
        }
        let mut caps: Vec<HIDP_VALUE_CAPS> = vec![zeroed(); 64];
        let mut len = caps.len() as u16;
        if HidP_GetValueCaps(HidP_Input, caps.as_mut_ptr(), &mut len, pp.as_ptr() as isize) != HIDP_STATUS_SUCCESS {
            return None;
        }
        let caps = &caps[..len as usize];
        let usage = |c: &HIDP_VALUE_CAPS| if c.IsRange { c.Anonymous.Range.UsageMin } else { c.Anonymous.NotRange.Usage };
        let max = |link: u16, u: u16| caps.iter().find(|c| c.UsagePage == GENERIC && c.LinkCollection == link && usage(c) == u).map(|c| c.LogicalMax);
        let fingers = caps
            .iter()
            .filter(|c| c.UsagePage == GENERIC && usage(c) == 0x30)
            .filter_map(|c| Some((c.LinkCollection, max(c.LinkCollection, 0x30)?, max(c.LinkCollection, 0x31)?)))
            .filter(|&(_, x, y)| x > 0 && y > 0)
            .collect();
        pads.push((dev, Pad { pp, fingers }));
        Some(pads.len() - 1)
    })
}

/// WM_INPUT on the bar: puts the frames together and acts on a recognized swipe.
pub(crate) unsafe fn input(lp: LPARAM) {
    let head = size_of::<RAWINPUTHEADER>() as u32;
    let mut n = 0u32;
    GetRawInputData(lp as HRAWINPUT, RID_INPUT, null_mut(), &mut n, head);
    if n < head + 8 {
        return;
    }
    let mut buf = vec![0u64; (n as usize).div_ceil(8)];
    if GetRawInputData(lp as HRAWINPUT, RID_INPUT, buf.as_mut_ptr() as _, &mut n, head) == u32::MAX {
        return;
    }
    let base = buf.as_ptr() as *const u8;
    let h = &*(base as *const RAWINPUTHEADER);
    if h.dwType != RIM_TYPEHID {
        return;
    }
    let Some(i) = pad(h.hDevice as isize) else { return };
    let hid = &*(base.add(head as usize) as *const RAWHID);
    let (size, count) = (hid.dwSizeHid as usize, hid.dwCount as usize);
    let data = base.add(head as usize + 8);
    if size == 0 || head as usize + 8 + size * count > n as usize {
        return;
    }
    for r in 0..count {
        let report = data.add(r * size);
        let frame = PADS.with_borrow(|pads| report_contacts(&pads[i].1, report, size as u32));
        for pts in frame {
            act(TRACK.with(|t| {
                let mut tr = t.get();
                let a = tr.frame(&pts, allow());
                t.set(tr);
                a
            }));
        }
    }
}

/// Reads one report into the frame being built; returns the frames that are complete.
unsafe fn report_contacts(pad: &Pad, report: *const u8, len: u32) -> Vec<Vec<(f32, f32)>> {
    let pp = pad.pp.as_ptr() as isize;
    let mut out = vec![];
    let mut cc = 0u32;
    let has_count = HidP_GetUsageValue(HidP_Input, DIGITIZER, 0, CONTACT_COUNT, &mut cc, pp, report, len) == HIDP_STATUS_SUCCESS;
    FRAME.with_borrow_mut(|(expected, seen, pts)| {
        if has_count && cc > 0 {
            // a new frame starts; one still unfinished is given as it is
            if *seen > 0 {
                out.push(std::mem::take(pts));
            }
            *expected = cc as usize;
            *seen = 0;
            pts.clear();
        }
        for &(link, xmax, ymax) in &pad.fingers {
            if *seen >= *expected {
                break;
            }
            let (mut x, mut y) = (0u32, 0u32);
            if HidP_GetUsageValue(HidP_Input, GENERIC, link, 0x30, &mut x, pp, report, len) != HIDP_STATUS_SUCCESS
                || HidP_GetUsageValue(HidP_Input, GENERIC, link, 0x31, &mut y, pp, report, len) != HIDP_STATUS_SUCCESS
            {
                continue;
            }
            let mut us = [0u16; 8];
            let mut ul = us.len() as u32;
            let tip = HidP_GetUsages(HidP_Input, DIGITIZER, link, us.as_mut_ptr(), &mut ul, pp, report as _, len) == HIDP_STATUS_SUCCESS
                && us[..ul as usize].contains(&TIP_SWITCH);
            *seen += 1;
            if tip {
                pts.push((x as f32 / xmax as f32, y as f32 / ymax as f32));
            }
        }
        if *expected > 0 && *seen >= *expected {
            out.push(std::mem::take(pts));
            *seen = 0;
            *expected = 0;
        }
    });
    out
}

/// What Windows' touchpad setting leaves to the bar; read when a gesture may start (a few microseconds).
fn allow() -> Allow {
    Allow::from_slide_setting(i18n::reg::get_dword(r"HKCU\Software\Microsoft\Windows\CurrentVersion\PrecisionTouchPad", "ThreeFingerSlideEnabled"))
}

/// A shell surface in front (Task View, Windows' Start or search: CoreWindows of their own; apps sit in an ApplicationFrameWindow).
/// A swipe down closes Task View there (Windows does that); it must not also show the desktop.
unsafe fn shell_surface_in_front() -> bool {
    let mut cls = [0u16; 32];
    let n = GetClassNameW(GetForegroundWindow(), cls.as_mut_ptr(), cls.len() as i32);
    String::from_utf16_lossy(&cls[..n.max(0) as usize]) == "Windows.UI.Core.CoreWindow"
}

/// Explorer's task switcher (Alt+Tab's, which the swipe opens as well) is the window in front.
unsafe fn explorer_switcher(w: HWND) -> bool {
    let mut cls = [0u16; 32];
    let n = GetClassNameW(w, cls.as_mut_ptr(), cls.len() as i32);
    String::from_utf16_lossy(&cls[..n.max(0) as usize]) == "MultitaskingViewFrame"
}

/// Closes Explorer's switcher with Esc, the key it closes on without switching; ours stays and switches on lift.
unsafe fn dismiss_explorer_switcher() {
    if explorer_switcher(GetForegroundWindow()) {
        keys(&[VK_ESCAPE]);
    }
}

/// EVENT_SYSTEM_FOREGROUND: Explorer's switcher can come to the front after ours opened (its own threshold is its own).
pub(crate) unsafe fn foreground(w: HWND) {
    if SWIPING.get() && explorer_switcher(w) {
        dismiss_explorer_switcher();
    }
}

unsafe fn act(a: Option<Act>) {
    let bar = BAR.load(Relaxed) as HWND;
    match a {
        Some(Act::ShowDesktop) if !shell_surface_in_front() => {
            std::thread::spawn(i18n::desktop::toggle);
        }
        // the same messages the keyboard hook posts for Alt+Tab, its arrows and the Alt release
        Some(Act::Switch { back }) if !SWITCHING.load(Relaxed) => {
            SWIPING.set(true);
            SWITCHING.store(true, Relaxed);
            PostMessageW(bar, ALT_TAB, back as usize, 0);
            dismiss_explorer_switcher();
        }
        Some(Act::Step { back }) if SWIPING.get() => {
            PostMessageW(bar, ALT_TAB, back as usize, 0);
        }
        Some(a @ (Act::Commit | Act::Cancel)) if SWIPING.replace(false) => {
            SWITCHING.store(false, Relaxed);
            PostMessageW(bar, ALT_UP, (a == Act::Cancel) as usize, 0);
        }
        _ => {}
    }
}
