//! Replacement for SuperSaver.ps1: 60 Hz, Power Saver-based scheme, launchers closed.
use std::{fs, path::PathBuf, process::Command};
use windows_sys::Win32::Graphics::Gdi::*;

const NAME: &str = "SuperSaver";
const SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a"; // built-in Power Saver
const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
const BRIGHTNESS: &str = "aded5e82-b909-4619-9949-f5d71dac0bcb"; // SUB_VIDEO / VIDEO BRIGHTNESS
const SUB_VIDEO: &str = "7516b95f-f776-4464-8c53-06167f40cc99";
const LAUNCHERS: &[&str] = &["steam", "steamwebhelper", "Discord", "EpicGamesLauncher", "Battle.net", "RiotClientServices", "GalaxyClient", "EADesktop", "Origin"];

fn hz_file() -> PathBuf {
    crate::data_dir().join("saver_hz.txt")
}

fn devmode() -> DEVMODEA {
    let mut dm: DEVMODEA = unsafe { std::mem::zeroed() };
    dm.dmSize = size_of::<DEVMODEA>() as u16;
    unsafe { EnumDisplaySettingsA(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm) };
    dm
}

fn get_hz() -> u32 { devmode().dmDisplayFrequency }

fn set_hz(hz: u32) -> bool {
    let mut dm = devmode();
    dm.dmDisplayFrequency = hz;
    dm.dmFields = DM_DISPLAYFREQUENCY;
    // CDS_TEST first so an unsupported rate never touches the display; flags 0 = this session only
    unsafe { ChangeDisplaySettingsA(&dm, CDS_TEST) == DISP_CHANGE_SUCCESSFUL && ChangeDisplaySettingsA(&dm, 0) == DISP_CHANGE_SUCCESSFUL }
}

fn powercfg(args: &[&str]) -> String {
    Command::new("powercfg").args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// GUID of our scheme from `powercfg /l`, if it exists.
fn find_scheme() -> Option<String> {
    powercfg(&["/l"]).lines().find(|l| l.contains(NAME)).and_then(guid_in)
}

/// The GUID on a line of powercfg's output, found by its shape: the label before it is translated.
fn guid_in(s: &str) -> Option<String> {
    let guid = |w: &&str| w.len() == 36 && w.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() });
    s.split_whitespace().find(guid).map(str::to_owned)
}

pub fn run(on: bool) -> i32 {
    let existing = find_scheme();
    if !on {
        powercfg(&["/setactive", BALANCED]);
        if let Some(g) = existing { powercfg(&["/d", &g]); }
        if let Some(hz) = fs::read_to_string(hz_file()).ok().and_then(|s| s.trim().parse().ok()) {
            if set_hz(hz) { let _ = fs::remove_file(hz_file()); }
        }
        return 0;
    }
    let cur = get_hz();
    if cur != 60 {
        if !hz_file().exists() { let _ = fs::write(hz_file(), cur.to_string()); } // remember for 'off'
        if !set_hz(60) { eprintln!("{}", winrust_common::t!("60 Hz not supported on this display", "60 Hz not supported on this display", tw: "這部顯示器不支援 60 Hz")); }
    }
    let mut kill = Command::new("taskkill");
    kill.arg("/F");
    for n in LAUNCHERS { kill.args(["/IM", &format!("{n}.exe")]); }
    let _ = kill.output(); // not running -> error exit, ignored on purpose

    let g = match existing.or_else(|| guid_in(&powercfg(&["/duplicatescheme", SAVER]))) {
        Some(g) => g,
        None => { eprintln!("{}", winrust_common::t!("could not create power scheme", "could not create power scheme", tw: "無法建立電源計劃")); return 1; }
    };
    powercfg(&["/changename", &g, NAME, "Max battery life"]);
    // DC = on battery: CPU 40%, no turbo, passive cooling, screen off 1 min, sleep 10 min, brightness 20%
    for (sub, set, v) in [
        ("SUB_PROCESSOR", "PROCTHROTTLEMAX", "40"), ("SUB_PROCESSOR", "PERFBOOSTMODE", "0"), ("SUB_PROCESSOR", "SYSCOOLPOL", "0"),
        ("SUB_VIDEO", "VIDEOIDLE", "60"), ("SUB_SLEEP", "STANDBYIDLE", "600"), (SUB_VIDEO, BRIGHTNESS, "20"),
    ] {
        powercfg(&["/setdcvalueindex", &g, sub, set, v]);
    }
    powercfg(&["/setactive", &g]);
    0
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_guid() {
        let id = "a1841308-3541-4fab-bc81-f71556f20b4a";
        for line in [format!("Power Scheme GUID: {id}  (SuperSaver)"), format!("GUID схемы питания: {id}  (SuperSaver)")] {
            assert_eq!(super::guid_in(&line).as_deref(), Some(id));
        }
        assert_eq!(super::guid_in("nothing"), None);
    }
}
