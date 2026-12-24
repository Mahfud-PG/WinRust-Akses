//! The battery of connected devices (mice, keyboards, headsets, controllers) beside the PC's own battery on the bar.
//! Windows' Bluetooth battery property covers most of them; a DualSense, a Logitech receiver's mouse and an Arctis Nova 7
//! keep their level in their own HID reports, asked for here.
//! Polled every 30 s on a thread: SetupAPI walks every device of the PC, too slow for the bar's 1 s tick.

use std::{
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::{Mutex, Once},
    time::Duration,
};
use windows_sys::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::*, Properties::DEVPKEY_Device_FriendlyName},
        Foundation::{CloseHandle, DEVPROPKEY, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
        Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile},
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Threading::{CreateEventW, WaitForSingleObject},
        },
    },
    core::GUID,
};

#[derive(Clone, Hash, PartialEq, Debug)]
pub(crate) struct Dev {
    pub name: String,
    pub pct: u8,
    pub glyph: &'static str, // Segoe Fluent Icons
}

static DEVS: Mutex<Vec<Dev>> = Mutex::new(Vec::new());

const BATTERY: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5), pid: 2 }; // DEVPKEY_Bluetooth_Battery
const CONNECTED: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29), pid: 15 }; // a paired device's node stays "present" while it is off
const CLASS: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x2bd67d8b_8beb_48d5_87e0_6cda3428040a), pid: 10 }; // DEVPKEY_Bluetooth_ClassOfDevice

/// The devices last seen with a battery level, in a stable order.
pub(crate) fn list() -> Vec<Dev> {
    DEVS.lock().map(|d| d.clone()).unwrap_or_default()
}

/// Starts the polling thread (once).
pub(crate) fn start() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        std::thread::spawn(|| loop {
            let mut v = unsafe { bluetooth() };
            let ds = v.iter().any(|d| d.name.contains("DualSense"));
            for d in unsafe { hid_devices(ds) } {
                if !v.iter().any(|x| x.name == d.name) {
                    v.push(d);
                }
            }
            if let Ok(mut d) = DEVS.lock() {
                *d = v;
            }
            std::thread::sleep(Duration::from_secs(30));
        });
    });
}

unsafe fn prop(set: HDEVINFO, info: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<Vec<u8>> {
    let (mut ty, mut n, mut buf) = (0u32, 0u32, [0u8; 512]);
    let ok = unsafe { SetupDiGetDevicePropertyW(set, info, key, &mut ty, buf.as_mut_ptr(), buf.len() as u32, &mut n, 0) } != 0;
    ok.then(|| buf[..n as usize].to_vec())
}

unsafe fn bluetooth() -> Vec<Dev> {
    let mut out: Vec<Dev> = Vec::new();
    unsafe {
        let set = SetupDiGetClassDevsW(null(), null(), null_mut(), DIGCF_ALLCLASSES | DIGCF_PRESENT);
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return out;
        }
        let mut info: SP_DEVINFO_DATA = zeroed();
        info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
        let mut i = 0;
        while SetupDiEnumDeviceInfo(set, i, &mut info) != 0 {
            i += 1;
            let Some(&pct) = prop(set, &info, &BATTERY).as_deref().and_then(<[u8]>::first) else { continue };
            // DEVPROP_TYPE_BOOLEAN: 0 = false; no such property = a device that does not say, taken as connected
            if pct > 100 || prop(set, &info, &CONNECTED).is_some_and(|c| c.first() == Some(&0)) {
                continue;
            }
            let name = prop(set, &info, &DEVPKEY_Device_FriendlyName).map(|b| utf16(&b)).unwrap_or_default();
            if name.is_empty() || out.iter().any(|d| d.name == name) {
                continue; // one device can carry the level on several of its nodes
            }
            let cod = prop(set, &info, &CLASS).and_then(|c| c.get(..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))).unwrap_or(0);
            out.push(Dev { glyph: glyph(cod, &name), name, pct });
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

fn utf16(b: &[u8]) -> String {
    let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&w)
}

/// The icon by the Bluetooth class of device, else by the name.
fn glyph(cod: u32, name: &str) -> &'static str {
    let (major, minor) = ((cod >> 8) & 0x1f, (cod >> 2) & 0x3f);
    let (mouse, keyboard, pad, audio) = ("\u{E962}", "\u{E765}", "\u{E7FC}", "\u{E7F6}");
    match (major, minor & 0x30, minor & 0x0f) {
        (4, _, _) => return audio,
        (5, 0x20, _) => return mouse,
        (5, 0x10, _) => return keyboard,
        (5, _, 1 | 2) => return pad,
        _ => {}
    }
    let n = name.to_lowercase();
    let has = |ws: &[&str]| ws.iter().any(|w| n.contains(w));
    if has(&["mouse", "souris", "mx master", "mx anywhere"]) {
        mouse
    } else if has(&["keyboard", "clavier", "keys"]) {
        keyboard
    } else if has(&["controller", "manette", "gamepad", "dualsense", "xbox"]) {
        pad
    } else if has(&["head", "casque", "buds", "airpods", "ear", "audio", "speaker", "wh-", "wf-"]) {
        audio
    } else {
        "\u{E702}" // Bluetooth
    }
}

/// The HID interfaces present: (lowercase path for matching, NUL-terminated path for CreateFileW).
unsafe fn hid_paths() -> Vec<(String, Vec<u16>)> {
    unsafe {
        let mut g: GUID = zeroed();
        HidD_GetHidGuid(&mut g);
        let mut len = 0u32;
        if CM_Get_Device_Interface_List_SizeW(&mut len, &g, null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(&g, null(), buf.as_mut_ptr(), len, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS {
            return Vec::new();
        }
        buf.split(|&c| c == 0).filter(|p| !p.is_empty()).map(|p| (String::from_utf16_lossy(p).to_lowercase(), p.iter().copied().chain([0]).collect())).collect()
    }
}

/// A HID collection opened for overlapped I/O: every read and write gives up after 1.5 s, so a device that does not
/// answer (asleep, out of range) cannot hold up the poller. A mouse behind a Logitech receiver takes up to ~0.8 s.
struct Hid(HANDLE);

impl Hid {
    unsafe fn open(path: &[u16]) -> Option<Hid> {
        let h = unsafe { CreateFileW(path.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, FILE_FLAG_OVERLAPPED, null_mut()) };
        (h != INVALID_HANDLE_VALUE).then_some(Hid(h))
    }
    unsafe fn write(&self, b: &[u8]) -> bool {
        unsafe { self.io(b.as_ptr().cast_mut(), b.len(), true) }.is_some()
    }
    unsafe fn read(&self, b: &mut [u8]) -> Option<usize> {
        unsafe { self.io(b.as_mut_ptr(), b.len(), false) }
    }
    unsafe fn io(&self, p: *mut u8, n: usize, write: bool) -> Option<usize> {
        unsafe {
            let mut ov: OVERLAPPED = zeroed();
            ov.hEvent = CreateEventW(null(), 1, 0, null());
            if ov.hEvent.is_null() {
                return None;
            }
            let ok = if write { WriteFile(self.0, p, n as u32, null_mut(), &mut ov) } else { ReadFile(self.0, p, n as u32, null_mut(), &mut ov) };
            let mut got = 0u32;
            let done = (ok != 0 || GetLastError() == ERROR_IO_PENDING) && WaitForSingleObject(ov.hEvent, 1500) == WAIT_OBJECT_0 && GetOverlappedResult(self.0, &ov, &mut got, 0) != 0;
            if !done {
                CancelIoEx(self.0, &ov);
                GetOverlappedResult(self.0, &ov, &mut got, 1); // the buffer must outlive the cancelled request
            }
            CloseHandle(ov.hEvent);
            done.then_some(got as usize)
        }
    }
}

impl Drop for Hid {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// The devices that keep their level to themselves: a DualSense, a Logitech mouse or keyboard on a receiver (HID++), a
/// SteelSeries Arctis Nova 7 headset on its dongle.
unsafe fn hid_devices(skip_dualsense: bool) -> Vec<Dev> {
    let paths = unsafe { hid_paths() };
    let mut out = Vec::new();
    for (s, path) in &paths {
        if !skip_dualsense && s.contains("054c") && ["0ce6", "0df2"].iter().any(|p| s.contains(&format!("pid&{p}")) || s.contains(&format!("pid_{p}"))) {
            if let Some(pct) = unsafe { Hid::open(path).and_then(|h| read_dualsense(&h)) } {
                out.push(Dev { name: if s.contains("0df2") { "DualSense Edge" } else { "DualSense" }.into(), pct, glyph: "\u{E7FC}" });
            }
        }
        // the receiver's HID++ pair: short reports (0x10) go out on Col01, the long answers (0x11) come back on Col02
        if s.contains("vid_046d") && s.contains("&mi_02&col01") {
            let long = paths.iter().find(|(l, _)| hidpp_pair(s, l));
            if let (Some(short), Some(long)) = (unsafe { Hid::open(path) }, long.and_then(|(_, l)| unsafe { Hid::open(l) })) {
                // shortcut: device slots 1..=2 only (one mouse, maybe a keyboard); a Unifying receiver with more is rare
                out.extend((1..=2).filter_map(|dev| unsafe { logitech(&short, &long, dev) }));
            }
        }
        // shortcut: only the Arctis Nova 7 Gen 2 (1038:227E) is checked; other Arctis models answer other commands
        if s.contains("vid_1038&pid_227e&mi_03") {
            if let Some(pct) = unsafe { Hid::open(path).and_then(|h| read_arctis(&h)) } {
                out.push(Dev { name: "Arctis Nova 7".into(), pct, glyph: "\u{E7F6}" });
            }
        }
    }
    out
}

/// `long` is the Col02 sibling of the Col01 interface `short` (same device instance, next collection).
fn hidpp_pair(short: &str, long: &str) -> bool {
    let inst = |p: &str| p.split('#').nth(2).map(|i| i[..i.len().saturating_sub(4)].to_string());
    long.replace("&col02", "&col01").split('#').nth(1) == short.split('#').nth(1) && inst(long) == inst(short) && long.contains("&col02")
}

unsafe fn read_dualsense(h: &Hid) -> Option<u8> {
    let mut r = [0u8; 128];
    // Over Bluetooth the pad sends the short report 0x01 (no battery) until its calibration (feature 0x05) is read;
    // reading it switches the pad to the full report 0x31, as Steam and games do
    r[0] = 0x05;
    unsafe { HidD_GetFeature(h.0, r.as_mut_ptr().cast(), 41) };
    for _ in 0..30 {
        let n = unsafe { h.read(&mut r) }?;
        if let Some(p) = battery_of_report(&r[..n]) {
            return Some(p);
        }
    }
    None
}

/// One HID++ 2.0 request to device slot `dev` of a receiver and its answer (feature `feat`, function `func`).
unsafe fn hidpp(short: &Hid, long: &Hid, dev: u8, feat: u8, func: u8, params: [u8; 3]) -> Option<[u8; 20]> {
    const SW: u8 = 0x0a; // our software id, to tell our answers from G HUB's
    let id = func << 4 | SW;
    if !unsafe { short.write(&[0x10, dev, feat, id, params[0], params[1], params[2]]) } {
        return None;
    }
    let mut r = [0u8; 20];
    for _ in 0..8 {
        // other software and the device's own notices share the channel
        let n = unsafe { long.read(&mut r) }?;
        if n >= 5 && r[..4] == [0x11, dev, feat, id] {
            return Some(r);
        }
    }
    None
}

/// A Logitech device behind a receiver: its Unified Battery (0x1004) level and its name (0x0005).
/// shortcut: devices with only the older Battery Voltage feature (0x1001) are not read; add its voltage curve if one shows up
unsafe fn logitech(short: &Hid, long: &Hid, dev: u8) -> Option<Dev> {
    let feature = |id: u16| unsafe { hidpp(short, long, dev, 0, 0, [(id >> 8) as u8, id as u8, 0]) }.map(|r| r[4]).filter(|&i| i != 0);
    let bat = feature(0x1004)?;
    let pct = unsafe { hidpp(short, long, dev, bat, 1, [0; 3]) }?[4].min(100);
    let info = feature(0x0005); // DeviceNameType
    let name = info.and_then(|f| {
        let len = unsafe { hidpp(short, long, dev, f, 0, [0; 3]) }?[4] as usize;
        let mut b = Vec::new();
        while b.len() < len {
            let r = unsafe { hidpp(short, long, dev, f, 1, [b.len() as u8, 0, 0]) }?;
            b.extend_from_slice(&r[4..20]);
        }
        b.truncate(len);
        Some(String::from_utf8_lossy(&b).trim().to_string())
    });
    let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| "Logitech".into());
    let kind = info.and_then(|f| unsafe { hidpp(short, long, dev, f, 2, [0; 3]) }).map(|r| r[4]);
    Some(Dev { glyph: logitech_glyph(kind).unwrap_or_else(|| glyph(0, &name)), name, pct })
}

/// HID++ getDeviceType: 0 keyboard, 3 mouse, 4 trackpad, 5 trackball, 8 headset, 11/12 joystick/gamepad.
fn logitech_glyph(kind: Option<u8>) -> Option<&'static str> {
    match kind? {
        0 | 2 => Some("\u{E765}"),
        3..=5 => Some("\u{E962}"),
        8 => Some("\u{E7F6}"),
        11 | 12 => Some("\u{E7FC}"),
        _ => None,
    }
}

unsafe fn read_arctis(h: &Hid) -> Option<u8> {
    let mut r = [0u8; 65];
    r[1] = 0xb0;
    if !unsafe { h.write(&r) } {
        return None;
    }
    for _ in 0..4 {
        let n = unsafe { h.read(&mut r) }?;
        if let Some(p) = arctis_level(&r[..n]) {
            return Some(p);
        }
    }
    None
}

/// The answer to 0xb0: `00 b0 <state> <percent>`; state 0 = the headset is off (the dongle still answers).
fn arctis_level(r: &[u8]) -> Option<u8> {
    match r {
        [0, 0xb0, state, pct, ..] if *state != 0 && *pct <= 100 => Some(*pct),
        _ => None,
    }
}

/// The level in a DualSense input report: USB 0x01 (64 bytes) or Bluetooth 0x31; low nibble 0..10, high nibble 2 = full.
fn battery_of_report(r: &[u8]) -> Option<u8> {
    let b = match (r.first(), r.len()) {
        (Some(0x31), n) if n > 54 => r[54],
        (Some(0x01), n) if n >= 64 => r[53],
        _ => return None,
    };
    Some(if b >> 4 == 2 { 100 } else { ((b & 0x0f) * 10 + 5).min(100) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_by_class_then_name() {
        assert_eq!(glyph(0x2508, "Wireless Controller"), "\u{E7FC}"); // DualSense: peripheral, gamepad
        assert_eq!(glyph(0x0580, "x"), "\u{E962}"); // peripheral, pointing
        assert_eq!(glyph(0x240404, "x"), "\u{E7F6}"); // audio, headset
        assert_eq!(glyph(0, "MX Master 3S"), "\u{E962}");
        assert_eq!(glyph(0, "Galaxy S25+"), "\u{E702}");
    }

    #[test]
    fn dualsense_report_level() {
        let mut bt = [0u8; 78];
        bt[0] = 0x31;
        bt[54] = 0x07; // discharging, level 7
        assert_eq!(battery_of_report(&bt), Some(75));
        bt[54] = 0x2a; // full
        assert_eq!(battery_of_report(&bt), Some(100));
        let mut usb = [0u8; 64];
        usb[0] = 0x01;
        usb[53] = 0x1a; // charging, level 10
        assert_eq!(battery_of_report(&usb), Some(100));
        assert_eq!(battery_of_report(&[0x01; 10]), None); // Bluetooth's short report has no battery
    }

    #[test]
    fn arctis_answer() {
        assert_eq!(arctis_level(&[0x00, 0xb0, 0x02, 0x4f, 0x00, 0x64]), Some(79)); // read from a Nova 7 Gen 2 that was on
        assert_eq!(arctis_level(&[0x00, 0xb0, 0x00, 0x00]), None); // headset off
        assert_eq!(arctis_level(&[0x00, 0xb7, 0x4f]), None); // an answer to something else
    }

    #[test]
    fn hidpp_collections_pair_up() {
        let short = r"\\?\hid#vid_046d&pid_c547&mi_02&col01#c&1eeec483&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let long = r"\\?\hid#vid_046d&pid_c547&mi_02&col02#c&1eeec483&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let other = r"\\?\hid#vid_046d&pid_c547&mi_02&col02#c&99999999&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert!(hidpp_pair(short, long));
        assert!(!hidpp_pair(short, other));
        assert!(!hidpp_pair(short, short));
    }
}
