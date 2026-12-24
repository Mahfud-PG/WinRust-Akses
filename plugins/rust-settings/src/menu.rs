//! The right-click menu (#300): the COM extensions programs add to it, each of which Windows skips when its CLSID is listed
//! under "Shell Extensions\Blocked". Only the HKCU list is written, so turning a row back on undoes it completely.
//! Our entries carry the data "WinRust": uninstalling rust-settings removes exactly those (src/install/tools.rs).
// shortcut: only COM handlers (7-Zip, antivirus, cloud drives...), not the plain "shell\verb" entries; add them if asked.

use crate::sys::{self, wide};
use windows_sys::Win32::{Foundation::ERROR_SUCCESS, System::Registry::*};

const BLOCKED: &str = r"Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked";
const ROOTS: [&str; 6] = ["*", "AllFilesystemObjects", "Directory", r"Directory\Background", "Folder", "Drive"];

pub struct Entry {
    pub name: String,
    pub clsid: String,
    pub on: bool,
}

/// A handler's CLSID: the key's default value, or the key's own name.
fn clsid_of(key: &str, value: Option<&str>) -> Option<String> {
    [value.unwrap_or(""), key].into_iter().map(str::trim).find(|s| s.len() == 38 && s.starts_with('{') && s.ends_with('}')).map(str::to_ascii_uppercase)
}

fn blocked(root: HKEY, clsid: &str) -> bool {
    sys::string(root, BLOCKED, clsid).is_some()
}

/// Every handler once, by name. The ones blocked for all users (HKLM) are left out: they can't be turned on from here.
pub fn entries() -> Vec<Entry> {
    let mut out: Vec<Entry> = vec![];
    for r in ROOTS {
        let base = format!(r"{r}\shellex\ContextMenuHandlers");
        for key in sys::subkeys(HKEY_CLASSES_ROOT, &base) {
            let value = sys::string(HKEY_CLASSES_ROOT, &format!(r"{base}\{key}"), "");
            let Some(clsid) = clsid_of(&key, value.as_deref()) else { continue };
            if out.iter().any(|e| e.clsid == clsid) || blocked(HKEY_LOCAL_MACHINE, &clsid) {
                continue;
            }
            // the key name says more than the class name ("7-Zip" vs "7-Zip Shell Extension"); a bare CLSID needs the class name
            let name = if key.starts_with('{') { sys::string(HKEY_CLASSES_ROOT, &format!(r"CLSID\{clsid}"), "").filter(|s| !s.is_empty()).unwrap_or(key) } else { key };
            let on = !blocked(HKEY_CURRENT_USER, &clsid);
            out.push(Entry { name, clsid, on });
        }
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

pub fn set(clsid: &str, on: bool) {
    unsafe {
        if on {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(BLOCKED).as_ptr(), wide(clsid).as_ptr());
        } else {
            let data = wide("WinRust");
            let rc = RegSetKeyValueW(HKEY_CURRENT_USER, wide(BLOCKED).as_ptr(), wide(clsid).as_ptr(), REG_SZ, data.as_ptr() as _, (data.len() * 2) as u32);
            debug_assert_eq!(rc, ERROR_SUCCESS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clsid_of;

    #[test]
    fn the_clsid_is_the_value_or_the_key_name() {
        let id = "{23170F69-40C1-278A-1000-000100020000}";
        assert_eq!(clsid_of("7-Zip", Some(id)).as_deref(), Some(id));
        assert_eq!(clsid_of(&id.to_lowercase(), None).as_deref(), Some(id));
        assert_eq!(clsid_of("Broken", Some("not a clsid")), None);
    }
}
