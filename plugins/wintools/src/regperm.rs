//! Who may do what with a key: the list, and granting or removing one account.
use crate::gui::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Security::{Authorization::*, *};
use windows_sys::Win32::System::Registry::{KEY_ALL_ACCESS, KEY_READ};
use winrust_common::{t, tf};

/// The path as the security functions spell it.
fn object(path: &str) -> Vec<u16> {
    let (root, sub) = path.split_once('\\').unwrap_or((path, ""));
    let root = match root {
        "HKEY_CLASSES_ROOT" => "CLASSES_ROOT",
        "HKEY_CURRENT_USER" => "CURRENT_USER",
        "HKEY_LOCAL_MACHINE" => "MACHINE",
        "HKEY_USERS" => "USERS",
        _ => "CONFIG",
    };
    w(&if sub.is_empty() { root.to_string() } else { format!("{root}\\{sub}") })
}

fn account(sid: PSID) -> String {
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut n, mut d, mut kind) = (256u32, 256u32, 0);
    if unsafe { LookupAccountSidW(null(), sid, name.as_mut_ptr(), &mut n, domain.as_mut_ptr(), &mut d, &mut kind) } == 0 {
        return "?".into();
    }
    let (name, domain) = (from_w(&name), from_w(&domain));
    if domain.is_empty() { name } else { format!("{domain}\\{name}") }
}

struct Dacl {
    acl: *mut ACL,
    descriptor: PSECURITY_DESCRIPTOR,
}
impl Drop for Dacl {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::LocalFree(self.descriptor) };
    }
}

fn read(path: &str) -> Result<Dacl, u32> {
    let mut d = Dacl { acl: null_mut(), descriptor: null_mut() };
    let e = unsafe { GetNamedSecurityInfoW(object(path).as_ptr(), SE_REGISTRY_KEY, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), &mut d.acl, null_mut(), &mut d.descriptor) };
    if e == 0 { Ok(d) } else { Err(e) }
}

fn list(path: &str) -> Result<String, u32> {
    let d = read(path)?;
    let mut out = String::new();
    let count = if d.acl.is_null() { 0 } else { unsafe { (*d.acl).AceCount } };
    for i in 0..count as u32 {
        let mut ace = null_mut();
        if unsafe { GetAce(d.acl, i, &mut ace) } == 0 {
            continue;
        }
        // allow (0) and deny (1) entries share this layout; others are not listed
        let a = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        if a.Header.AceType > 1 {
            continue;
        }
        let rights = if a.Mask & KEY_ALL_ACCESS == KEY_ALL_ACCESS || a.Mask & 0x1000_0000 != 0 {
            t!("полный доступ", "full control", tw: "完全控制")
        } else if a.Mask & KEY_READ == KEY_READ || a.Mask & 0x8000_0000 != 0 {
            t!("чтение", "read", tw: "讀取")
        } else {
            t!("особые права", "special rights", tw: "特殊權限")
        };
        let deny = if a.Header.AceType == 1 { t!("ЗАПРЕТ: ", "DENY: ", tw: "拒絕: ") } else { "" };
        let inherited = if a.Header.AceFlags & INHERITED_ACE as u8 != 0 { t!(" (унаследовано)", " (inherited)", tw: " (繼承)") } else { "" };
        out += &format!("{}: {deny}{rights}{inherited}\n", account((&a.SidStart as *const u32 as *mut u32).cast()));
    }
    Ok(out)
}

fn change(path: &str, user: &str, mode: ACCESS_MODE, mask: u32) -> Result<(), u32> {
    let d = read(path)?;
    let mut name = w(user);
    let mut entry: EXPLICIT_ACCESS_W = unsafe { std::mem::zeroed() };
    unsafe { BuildExplicitAccessWithNameW(&mut entry, name.as_mut_ptr(), mask, mode, CONTAINER_INHERIT_ACE) };
    let mut new: *mut ACL = null_mut();
    let e = unsafe { SetEntriesInAclW(1, &entry, d.acl, &mut new) };
    if e != 0 {
        return Err(e);
    }
    let e = unsafe { SetNamedSecurityInfoW(object(path).as_ptr(), SE_REGISTRY_KEY, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), new, null()) };
    unsafe { windows_sys::Win32::Foundation::LocalFree(new.cast()) };
    if e == 0 { Ok(()) } else { Err(e) }
}

/// Shows the list, then offers to change it.
pub fn dialog(h: HWND, path: &str) {
    let text = match list(path) {
        Ok(t) => t,
        Err(e) => return os_error(h, path, e),
    };
    if !confirm(h, &tf!("{path}\n\n{text}\nИзменить права?", "{path}\n\n{text}\nChange the permissions?", tw: "{path}\n\n{text}\n要變更權限嗎？")) {
        return;
    }
    let Some(user) = prompt(h, t!("Учётная запись", "Account", tw: "帳戶"), "").filter(|s| !s.is_empty()) else { return };
    let what = t!("Права: чтение, полный или убрать (r / f / -)", "Rights: read, full or remove (r / f / -)", tw: "權限：讀取、完全控制或移除 (r / f / -)");
    let Some(choice) = prompt(h, what, "r") else { return };
    let (mode, mask) = match choice.trim() {
        "r" => (GRANT_ACCESS, KEY_READ),
        "f" => (GRANT_ACCESS, KEY_ALL_ACCESS),
        "-" => (REVOKE_ACCESS, 0),
        _ => return,
    };
    let ask = tf!("Изменить права «{user}» на этот раздел?\n{path}", "Change what '{user}' may do with this key?\n{path}", tw: "要變更「{user}」對此機碼的權限嗎？\n{path}");
    if !confirm(h, &ask) {
        return;
    }
    match change(path, &user, mode, mask) {
        Ok(()) => info(h, &list(path).unwrap_or_default()),
        Err(e) => os_error(h, path, e),
    }
}
