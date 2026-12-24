//! topbar: which capture hotkey the bar takes for itself (split out of run.rs; pure, so it can be tested on the host).
use crate::i18n::shortcuts::{Action, MOD_ALT, Shortcut};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;

static EXTERNAL_CAPTURE: AtomicBool = AtomicBool::new(false);

pub(crate) fn external_capture_running() -> bool {
    EXTERNAL_CAPTURE.load(Relaxed)
}

fn is_external_capture_exe(name: &str) -> bool {
    ["ShareX.exe", "Greenshot.exe", "Snipaste.exe", "PicPick.exe"].iter().any(|exe| name.eq_ignore_ascii_case(exe))
}

fn session_of(pid: u32) -> Option<u32> {
    let mut session = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
}

fn matching_process_in_session(session: u32, matches: impl Fn(&str) -> bool) -> bool {
    winrust_common::proc::list().into_iter().any(|(pid, name)| matches(&name) && session_of(pid) == Some(session))
}

/// The low-level keyboard hook must not enumerate processes on a key press.
pub(crate) fn watch_external_capture() {
    std::thread::spawn(|| {
        let Some(session) = session_of(std::process::id()) else { return };
        loop {
            EXTERNAL_CAPTURE.store(matching_process_in_session(session, is_external_capture_exe), Relaxed);
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
}

const VK_SNAPSHOT: u32 = 0x2C; // PrtSc

/// The capture the bar makes instead of letting the key through.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Snip {
    Screen,
    Window,
    Region,
}

/// `no_snip`: the user asked the bar not to intercept the capture keys.
/// `external_capture`: a recognized screenshot utility is running in this interactive session.
/// `explorer_up`: Explorer's taskbar runs, so it opens its own capture for the default PrtSc, unless `always`.
/// `shot`: the configured screenshot shortcut (`Action::BarScreenshot`, default `PrtSc`).
/// `snip`: the configured region snip shortcut (`Action::BarSnip`, default `Win+Shift+S`).
/// `down`: the key went down (the screenshot key is taken on both, its release included). `mods`: `i18n::shortcuts` modifier bits.
pub(crate) fn owned(no_snip: bool, external_capture: bool, explorer_up: bool, always: bool, shot: Shortcut, snip: Shortcut, mods: u32, vk: u32, down: bool) -> Option<Snip> {
    if no_snip || (external_capture && vk == VK_SNAPSHOT) {
        return None; // leave Print Screen and its release available to other capture tools
    }
    if snip.matches(mods, vk) && (down || vk == VK_SNAPSHOT) {
        return Some(Snip::Region);
    }
    if shot.is_none() {
        return None;
    }
    let prtsc = shot == Action::BarScreenshot.default();
    let window = |alt: bool| if alt { Snip::Window } else { Snip::Region };
    if prtsc && vk == VK_SNAPSHOT && !explorer_up {
        return Some(window(mods & MOD_ALT != 0)); // nobody else takes PrtSc here, whatever is held with it
    }
    if prtsc && !always {
        return None;
    }
    if vk != shot.vk {
        return None;
    }
    if mods == shot.mods {
        Some(if prtsc { Snip::Region } else { Snip::Screen })
    } else if mods == (shot.mods | MOD_ALT) {
        Some(Snip::Window)
    } else {
        None
    }
}

/// Win+Shift+R (`Action::BarRecord`): opens the clipper to record, or ends the recording. The same switch as for the
/// capture keys above gives it back to Windows.
pub(crate) fn records(no_snip: bool, rec: Shortcut, mods: u32, vk: u32) -> bool {
    !no_snip && rec.matches(mods, vk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::shortcuts::{MOD_CONTROL, MOD_SHIFT, MOD_WIN, NONE};

    const S: u32 = b'S' as u32;

    #[test]
    fn recording_follows_its_shortcut_and_the_switch() {
        let rec = Action::BarRecord.default();
        assert!(records(false, rec, MOD_WIN | MOD_SHIFT, b'R' as u32));
        assert!(!records(false, rec, MOD_WIN, b'R' as u32)); // Run
        assert!(!records(true, rec, MOD_WIN | MOD_SHIFT, b'R' as u32));
        assert!(!records(false, NONE, MOD_WIN | MOD_SHIFT, b'R' as u32));
        let own = Shortcut::new(MOD_CONTROL | MOD_ALT, b'V' as u32);
        assert!(records(false, own, MOD_CONTROL | MOD_ALT, b'V' as u32));
        assert!(!records(false, own, MOD_WIN | MOD_SHIFT, b'R' as u32));
    }

    #[test]
    fn prtsc_is_ours_only_without_explorer_unless_asked() {
        let shot = Action::BarScreenshot.default();
        let snip = Action::BarSnip.default();
        assert_eq!(owned(false, false, false, false, shot, snip, 0, VK_SNAPSHOT, true), Some(Snip::Region));
        assert_eq!(owned(false, false, false, false, shot, snip, 0, VK_SNAPSHOT, false), Some(Snip::Region)); // the release too
        assert_eq!(owned(false, false, false, false, shot, snip, MOD_WIN, VK_SNAPSHOT, true), Some(Snip::Region));
        assert_eq!(owned(false, false, true, false, shot, snip, 0, VK_SNAPSHOT, true), None);
        assert_eq!(owned(false, false, true, true, shot, snip, 0, VK_SNAPSHOT, true), Some(Snip::Region));
        assert_eq!(owned(false, false, true, true, shot, snip, MOD_WIN, VK_SNAPSHOT, true), None); // Windows' own Win+PrtSc
    }

    #[test]
    fn alt_takes_the_window() {
        let shot = Action::BarScreenshot.default();
        let snip = Action::BarSnip.default();
        assert_eq!(owned(false, false, false, false, shot, snip, MOD_ALT, VK_SNAPSHOT, true), Some(Snip::Window));
        assert_eq!(owned(false, false, true, true, shot, snip, MOD_ALT, VK_SNAPSHOT, true), Some(Snip::Window));
    }

    #[test]
    fn a_key_of_ones_own_leaves_prtsc_alone_and_none_disables() {
        let custom = Shortcut::new(MOD_CONTROL, 0x70);
        let snip = Action::BarSnip.default();
        assert_eq!(owned(false, false, true, false, custom, snip, MOD_CONTROL, 0x70, true), Some(Snip::Screen));
        assert_eq!(owned(false, false, true, false, custom, snip, MOD_CONTROL | MOD_ALT, 0x70, true), Some(Snip::Window));
        assert_eq!(owned(false, false, true, false, custom, snip, 0, 0x70, true), None);
        assert_eq!(owned(false, false, false, false, custom, snip, 0, VK_SNAPSHOT, true), None);
        assert_eq!(owned(false, false, false, true, NONE, snip, 0, VK_SNAPSHOT, true), None);
    }

    #[test]
    fn win_shift_s_only_on_key_down_and_custom_snip_works() {
        let shot = Action::BarScreenshot.default();
        let snip = Action::BarSnip.default();
        assert_eq!(owned(false, false, true, false, shot, snip, MOD_WIN | MOD_SHIFT, S, true), Some(Snip::Region));
        assert_eq!(owned(false, false, true, false, shot, snip, MOD_WIN | MOD_SHIFT, S, false), None);
        assert_eq!(owned(false, false, true, false, shot, snip, MOD_SHIFT, S, true), None);
        assert_eq!(owned(false, false, true, false, shot, snip, MOD_WIN, S, true), None);
        assert_eq!(owned(false, false, true, false, shot, snip, MOD_WIN | MOD_SHIFT, b'X' as u32, true), None);

        let custom_snip = Shortcut::new(MOD_CONTROL | MOD_SHIFT, b'4' as u32);
        assert_eq!(owned(false, false, true, false, shot, custom_snip, MOD_CONTROL | MOD_SHIFT, b'4' as u32, true), Some(Snip::Region));
        assert_eq!(owned(false, false, true, false, shot, NONE, MOD_WIN | MOD_SHIFT, S, true), None);
    }

    #[test]
    fn a_running_capture_tool_gets_prtsc_but_not_other_shortcuts() {
        let shot = Action::BarScreenshot.default();
        let snip = Action::BarSnip.default();
        for mods in [0, MOD_CONTROL, MOD_ALT, MOD_SHIFT] {
            for down in [false, true] {
                assert_eq!(owned(false, true, false, false, shot, snip, mods, VK_SNAPSHOT, down), None);
            }
        }
        assert_eq!(owned(false, true, true, true, shot, snip, 0, VK_SNAPSHOT, true), None);
        assert_eq!(owned(false, true, false, false, shot, snip, MOD_WIN | MOD_SHIFT, S, true), Some(Snip::Region));
        let custom = Shortcut::new(MOD_CONTROL, 0x70);
        assert_eq!(owned(false, true, false, false, custom, snip, MOD_CONTROL, 0x70, true), Some(Snip::Screen));
    }

    #[test]
    fn recognizes_external_capture_executables_case_insensitively() {
        assert!(is_external_capture_exe("sHaReX.EXE"));
        assert!(is_external_capture_exe("Greenshot.exe"));
        assert!(!is_external_capture_exe("ShareX-helper.exe"));
        assert!(!is_external_capture_exe("SnippingTool.exe"));
    }

    #[test]
    fn the_windows_process_snapshot_can_match_the_current_session() {
        let this_session = session_of(std::process::id()).unwrap();
        let this_exe = std::env::current_exe().unwrap();
        let name = this_exe.file_name().unwrap().to_string_lossy();
        assert!(matching_process_in_session(this_session, |exe| exe.eq_ignore_ascii_case(&name)));
        assert!(!matching_process_in_session(this_session, |exe| exe == "definitely-not-a-winrust-test-process.exe"));
    }

    #[test]
    fn no_snip_lets_all_through() {
        let shot = Action::BarScreenshot.default();
        let snip = Action::BarSnip.default();
        assert_eq!(owned(true, false, false, true, shot, snip, 0, VK_SNAPSHOT, true), None);
        assert_eq!(owned(true, false, true, false, shot, snip, MOD_WIN | MOD_SHIFT, S, true), None);
    }
}
