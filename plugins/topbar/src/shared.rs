//! topbar: the look files in %ProgramData%\WinRust. The bar runs elevated, so the ones it creates are read-only to the
//! user's other programs; Settings (rust-settings) changes the look too, so users may write them (write only: not delete).

pub(crate) fn let_users_write() {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle, process::CommandExt};
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, GetFileInformationByHandle};
    let Some(dir) = winrust_common::style::data_dir() else { return };
    let icacls = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join(r"System32\icacls.exe");
    std::thread::spawn(move || {
        for name in winrust_common::style::SHARED_FILES {
            let f = dir.join(name);
            // a plain file with one name only: never through a symlink or a hard link. The handle stays open (no delete
            // sharing) while icacls runs, so the name cannot be swapped for a link in between.
            let Ok(held) = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&f) else { continue };
            let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
            let read = unsafe { GetFileInformationByHandle(held.as_raw_handle() as _, &mut info) } != 0;
            if read && info.nNumberOfLinks == 1 && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 && held.metadata().is_ok_and(|m| m.is_file()) {
                let _ = std::process::Command::new(&icacls).arg(&f).args(["/grant", "*S-1-5-32-545:(W)"]).creation_flags(0x0800_0000 /* CREATE_NO_WINDOW */).output();
            }
        }
    });
}
