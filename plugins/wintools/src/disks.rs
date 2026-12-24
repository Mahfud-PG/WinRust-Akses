//! Disks, partitions and volumes; open, rename, re-letter, format, delete, resize and create (all but open need
//! administrator). Format is Windows' own dialog, the rest its Storage cmdlets, so their refusals apply too.
//! On top of that: only lettered volumes can be destroyed (never EFI, recovery or the like), never the system
//! drive or the one this program runs from, and only after the letter is typed.
use crate::gui::*;
use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::*,
    System::{IO::DeviceIoControl, Ioctl::*},
    UI::Shell::{SHFMT_ERROR, SHFMT_ID_DEFAULT, SHFMT_NOFORMAT, SHFormatDrive, ShellExecuteW},
};
use winrust_common::{t, tf};

#[derive(Clone, Default)]
struct Volume {
    guid: String, // \\?\Volume{..}\
    mount: String, // "C:\" or empty
    label: String,
    fs: String,
    free: u64,
    disk: Option<(u32, i64)>, // disk number, starting offset
}

thread_local! {
    static ROWS: RefCell<Vec<Option<Volume>>> = const { RefCell::new(Vec::new()) }; // one per list row
    static LIST: Cell<isize> = const { Cell::new(0) };
    static HEADS: RefCell<Vec<(usize, u32)>> = const { RefCell::new(Vec::new()) }; // (list row, disk number) of disk lines
}

fn list_h() -> HWND {
    LIST.get() as HWND
}

pub fn size_text(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < units.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{n} B") } else { format!("{v:.1} {}", units[u]) }
}

/// Opened with no access rights: the queries below need none, so no administrator either.
fn device(path: &str) -> Option<HANDLE> {
    let h = unsafe { CreateFileW(w(path).as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
    (h != INVALID_HANDLE_VALUE).then_some(h)
}

/// The result of an ioctl in a buffer aligned for its structures.
fn ioctl(h: HANDLE, code: u32, input: &[u8]) -> Option<Vec<u64>> {
    let mut out = vec![0u64; 4096];
    let mut n = 0;
    let ok = unsafe { DeviceIoControl(h, code, input.as_ptr().cast(), input.len() as u32, out.as_mut_ptr().cast(), (out.len() * 8) as u32, &mut n, null_mut()) };
    (ok != 0).then_some(out)
}

fn volumes() -> Vec<Volume> {
    let mut all = vec![];
    let mut name = [0u16; 64];
    let find = unsafe { FindFirstVolumeW(name.as_mut_ptr(), 64) };
    if find == INVALID_HANDLE_VALUE {
        return all;
    }
    loop {
        let mut v = Volume { guid: from_w(&name), ..Default::default() };
        let mut paths = [0u16; 1024];
        let mut n = 0;
        if unsafe { GetVolumePathNamesForVolumeNameW(name.as_ptr(), paths.as_mut_ptr(), 1024, &mut n) } != 0 {
            v.mount = from_w(&paths);
        }
        let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
        if unsafe { GetVolumeInformationW(name.as_ptr(), label.as_mut_ptr(), 261, null_mut(), null_mut(), null_mut(), fs.as_mut_ptr(), 261) } != 0 {
            (v.label, v.fs) = (from_w(&label), from_w(&fs));
        }
        unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut v.free, null_mut(), null_mut()) };
        if let Some(h) = device(v.guid.trim_end_matches('\\')) {
            if let Some(b) = ioctl(h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[]) {
                let e = unsafe { &*(b.as_ptr() as *const VOLUME_DISK_EXTENTS) };
                if e.NumberOfDiskExtents > 0 {
                    v.disk = Some((e.Extents[0].DiskNumber, e.Extents[0].StartingOffset));
                }
            }
            unsafe { CloseHandle(h) };
        }
        all.push(v);
        if unsafe { FindNextVolumeW(find, name.as_mut_ptr(), 64) } == 0 {
            break;
        }
    }
    unsafe { FindVolumeClose(find) };
    all
}

fn model(h: HANDLE) -> String {
    let mut q: STORAGE_PROPERTY_QUERY = unsafe { std::mem::zeroed() };
    q.PropertyId = StorageDeviceProperty;
    q.QueryType = PropertyStandardQuery;
    let q = unsafe { std::slice::from_raw_parts(&q as *const _ as *const u8, size_of::<STORAGE_PROPERTY_QUERY>()) };
    let Some(b) = ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, q) else { return String::new() };
    let off = unsafe { (*(b.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR)).ProductIdOffset } as usize;
    let bytes = unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u8, b.len() * 8) };
    if off == 0 || off >= bytes.len() {
        return String::new();
    }
    String::from_utf8_lossy(bytes[off..].split(|&c| c == 0).next().unwrap_or(&[])).trim().to_string()
}

fn load() {
    let mut volumes = volumes();
    let mut rows: Vec<Option<Volume>> = vec![];
    clear(list_h());
    let mut add = |cells: [&str; 6], v: Option<Volume>| {
        row(list_h(), &cells);
        rows.push(v);
    };
    let mut heads = vec![];
    let mut at = 0;
    let volume_cells = |v: &Volume| (v.mount.clone(), v.label.clone(), v.fs.clone(), if v.fs.is_empty() { String::new() } else { size_text(v.free) });
    for n in 0..64u32 {
        let Some(h) = device(&format!(r"\\.\PhysicalDrive{n}")) else { continue };
        let size = ioctl(h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[]).map_or(0, |b| unsafe { (*(b.as_ptr() as *const DISK_GEOMETRY_EX)).DiskSize } as u64);
        heads.push((at, n));
        add([&tf!("Диск {n}: {}", "Disk {n}: {}", tw: "磁碟 {n}: {}", model(h)), "", "", "", &size_text(size), ""], None);
        at += 1;
        if let Some(b) = ioctl(h, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[]) {
            let layout = b.as_ptr() as *const DRIVE_LAYOUT_INFORMATION_EX;
            let count = unsafe { (*layout).PartitionCount as usize }.min(128);
            let first = unsafe { std::ptr::addr_of!((*layout).PartitionEntry) as *const PARTITION_INFORMATION_EX };
            for i in 0..count {
                let p = unsafe { &*first.add(i) };
                if p.PartitionLength == 0 || p.PartitionNumber == 0 {
                    continue;
                }
                let v = volumes.iter().position(|v| v.disk == Some((n, p.StartingOffset))).map(|i| volumes.remove(i));
                let (mount, label, fs, free) = v.as_ref().map(volume_cells).unwrap_or_default();
                add([&format!("    {} {}", t!("Раздел", "Partition", tw: "磁碟分割"), p.PartitionNumber), &mount, &label, &fs, &size_text(p.PartitionLength as u64), &free], v);
                at += 1;
            }
        }
        unsafe { CloseHandle(h) };
    }
    // optical drives, RAM disks: volumes on no listed disk
    for v in volumes {
        let (mount, label, fs, free) = volume_cells(&v);
        add([t!("Другой том", "Other volume", tw: "其他磁碟區"), &mount, &label, &fs, "", &free], Some(v));
    }
    ROWS.set(rows);
    HEADS.set(heads);
}

fn current(h: HWND) -> Option<Volume> {
    let v = selected(list_h()).and_then(|i| ROWS.with_borrow(|r| r.get(i).cloned().flatten()));
    if v.is_none() {
        info(h, t!("Выберите том", "Select a volume", tw: "請選擇磁碟區"));
    }
    v
}

fn denied(h: HWND) {
    let e = std::io::Error::last_os_error();
    info(h, &format!("{e}\n\n{}", t!("Нужны права администратора: меню «Действие».", "Administrator rights are needed: see the Action menu.", tw: "需要系統管理員權限：請見「動作」選單。")));
}

fn rename(h: HWND) {
    let Some(v) = current(h) else { return };
    let Some(label) = prompt(h, t!("Новая метка тома", "New volume label", tw: "新磁碟區標籤"), &v.label) else { return };
    if unsafe { SetVolumeLabelW(w(&v.guid).as_ptr(), w(&label).as_ptr()) } == 0 {
        denied(h);
    }
    load();
}

/// "d", "D:" -> "D:\". A and B are left alone.
pub fn mount_point(s: &str) -> Option<String> {
    let s = s.trim().trim_end_matches(['\\', ':']);
    let c = s.chars().next()?.to_ascii_uppercase();
    (s.len() == 1 && ('C'..='Z').contains(&c)).then(|| format!("{c}:\\"))
}

fn letter(h: HWND) {
    let Some(v) = current(h) else { return };
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\";
    if v.mount.eq_ignore_ascii_case(&system) {
        return info(h, t!("Букву системного диска менять нельзя", "The system drive keeps its letter", tw: "無法變更系統磁碟機的代號"));
    }
    if !v.mount.is_empty() && v.mount.len() != 3 {
        return info(h, t!("Том подключён в папку, здесь его не переназначить", "The volume is mounted in a folder; it cannot be changed here", tw: "此磁碟區已掛接至資料夾，無法在此變更"));
    }
    let Some(s) = prompt(h, t!("Новая буква (пусто — убрать)", "New letter (empty removes it)", tw: "新磁碟機代號 (留空以移除)"), v.mount.get(..1).unwrap_or("")) else { return };
    let new = if s.trim().is_empty() {
        None
    } else {
        match mount_point(&s) {
            Some(m) if unsafe { GetLogicalDrives() } & (1 << (m.as_bytes()[0] - b'A')) == 0 => Some(m),
            _ => return info(h, t!("Эта буква занята или не подходит", "That letter is taken or not valid", tw: "此磁碟機代號已被使用或無效")),
        }
    };
    if !v.mount.is_empty() && !confirm(h, &tf!("Программы, которые обращаются к {}, перестанут находить файлы. Продолжить?", "Programs that use {} will no longer find their files. Continue?", tw: "使用 {} 的程式將無法再找到檔案。確定要繼續嗎？", v.mount)) {
        return;
    }
    if !v.mount.is_empty() && !still_there(h, &v) {
        return;
    }
    // a volume holds one letter here: free the old one first and give it back if the new one fails
    if !v.mount.is_empty() && unsafe { DeleteVolumeMountPointW(w(&v.mount).as_ptr()) } == 0 {
        return denied(h);
    }
    if let Some(m) = new {
        if unsafe { SetVolumeMountPointW(w(&m).as_ptr(), w(&v.guid).as_ptr()) } == 0 {
            denied(h);
            if !v.mount.is_empty() {
                unsafe { SetVolumeMountPointW(w(&v.mount).as_ptr(), w(&v.guid).as_ptr()) };
            }
        }
    }
    load();
}

fn open(h: HWND) {
    let Some(v) = current(h) else { return };
    if !v.mount.is_empty() {
        unsafe { ShellExecuteW(h, w("open").as_ptr(), w(&v.mount).as_ptr(), null(), null(), SW_SHOW) };
    }
}

/// The letter of a volume that may be formatted, deleted or resized: "D:\\" that is neither the system drive
/// nor the one holding `exe`.
pub fn destructible(mount: &str, system: &str, exe: &str) -> Option<char> {
    let m = mount_point(mount).filter(|m| mount.len() == 3 && m.eq_ignore_ascii_case(mount))?;
    let on = |path: &str| path.get(..2).is_some_and(|p| p.eq_ignore_ascii_case(&m[..2]));
    (!on(system) && !on(exe)).then(|| m.as_bytes()[0] as char)
}

fn target(h: HWND) -> Option<(Volume, char)> {
    let v = current(h)?;
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    match destructible(&v.mount, &system, &exe) {
        Some(c) => Some((v, c)),
        None => {
            info(h, t!("Здесь можно менять только тома с буквой, кроме системного", "Only lettered volumes other than the system one can be changed here", tw: "此處僅能變更系統磁碟區以外、具有磁碟機代號的磁碟區"));
            None
        }
    }
}

/// The letter still leads to the volume that was picked: after a stick is swapped, the list still shows the old one.
fn still_there(h: HWND, v: &Volume) -> bool {
    let mut guid = [0u16; 64];
    let same = unsafe { GetVolumeNameForVolumeMountPointW(w(&v.mount).as_ptr(), guid.as_mut_ptr(), 64) } != 0 && from_w(&guid).eq_ignore_ascii_case(&v.guid);
    if !same {
        info(h, &tf!("Диск {} сменился, список обновлён. Ничего не изменено.", "Drive {} has changed, the list was refreshed. Nothing was done.", tw: "磁碟機 {} 已變更，清單已重新整理。未進行任何修改。", v.mount));
        load();
    }
    same
}

fn typed_letter(h: HWND, what: &str, letter: char) -> bool {
    let ask = tf!("{what} Введите {letter}, чтобы подтвердить", "{what} Type {letter} to confirm", tw: "{what} 請輸入 {letter} 以確認");
    prompt(h, &ask, "").is_some_and(|s| s.trim().eq_ignore_ascii_case(&letter.to_string()))
}

/// One Storage command; only numbers and a checked letter ever go into it.
fn storage(h: HWND, command: String) {
    use std::os::windows::process::CommandExt;
    let script = format!("$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; try {{ {command} | Out-Null }} catch {{ [Console]::Out.Write($_.Exception.Message); exit 1 }}");
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    // shortcut: the window waits for the command; move to a thread if a resize takes too long to sit through
    let out = std::process::Command::new(format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(0x0800_0000)
        .output();
    match out {
        Ok(o) if o.status.success() => {}
        Ok(o) => info(h, &format!("{}\n\n{}", String::from_utf8_lossy(&o.stdout).trim(), t!("Возможно, нужны права администратора: меню «Действие».", "Administrator rights may be needed: see the Action menu.", tw: "可能需要系統管理員權限：請見「動作」選單。"))),
        Err(e) => info(h, &e.to_string()),
    }
    load();
}

fn format_volume(h: HWND) {
    let Some((v, c)) = target(h) else { return };
    if !still_there(h, &v) {
        return;
    }
    // Windows' own dialog: it shows what will be lost and asks again
    let code = unsafe { SHFormatDrive(h, (c as u8 - b'A') as u32, SHFMT_ID_DEFAULT, 0) };
    if code == SHFMT_ERROR || code == SHFMT_NOFORMAT {
        info(h, t!("Форматирование не выполнено (нужны права администратора?)", "Not formatted (administrator rights needed?)", tw: "未完成格式化 (是否需要系統管理員權限？)"));
    }
    load();
}

fn delete(h: HWND) {
    let Some((v, c)) = target(h) else { return };
    let what = tf!("Удалить раздел {c}: «{}» и все файлы на нём? Это не отменить.", "Delete partition {c}: '{}' and every file on it? This cannot be undone.", tw: "要刪除磁碟分割 {c}:「{}」及其上的所有檔案嗎？此操作無法復原。", v.label);
    if confirm(h, &what) && typed_letter(h, &what, c) && still_there(h, &v) {
        storage(h, format!("Remove-Partition -DriveLetter {c} -Confirm:$false"));
    }
}

/// "12,5" GB -> bytes.
pub fn gigabytes(s: &str) -> Option<u64> {
    let v: f64 = s.trim().replace(',', ".").parse().ok()?;
    (0.01..1e7).contains(&v).then_some((v * (1u64 << 30) as f64) as u64)
}

fn resize(h: HWND) {
    let Some((v, c)) = target(h) else { return };
    let Some(s) = prompt(h, &tf!("Новый размер {c}: в гигабайтах", "New size of {c}: in gigabytes", tw: "{c}: 的新大小 (GB)"), "") else { return };
    let Some(bytes) = gigabytes(&s) else { return info(h, t!("Это не размер", "That is not a size", tw: "這不是有效的大小")) };
    let what = tf!("Изменить размер {c}: на {s} ГБ?", "Resize {c}: to {s} GB?", tw: "要將 {c}: 調整大小為 {s} GB 嗎？");
    if confirm(h, &what) && typed_letter(h, &what, c) && still_there(h, &v) {
        storage(h, format!("Resize-Partition -DriveLetter {c} -Size {bytes}"));
    }
}

/// A new NTFS volume in the free space of the selected disk; nothing existing is touched.
fn create(h: HWND) {
    let row = selected(list_h());
    let Some(n) = HEADS.with_borrow(|v| v.iter().find(|d| Some(d.0) == row).map(|d| d.1)) else {
        return info(h, t!("Выберите строку диска", "Select a disk line", tw: "請選擇磁碟列"));
    };
    let Some(s) = prompt(h, t!("Размер в гигабайтах (пусто — всё свободное)", "Size in gigabytes (empty = all free space)", tw: "大小 (GB，留空代表使用全部可用空間)"), "") else { return };
    let size = if s.trim().is_empty() {
        "-UseMaximumSize".to_string()
    } else {
        match gigabytes(&s) {
            Some(b) => format!("-Size {b}"),
            None => return info(h, t!("Это не размер", "That is not a size", tw: "這不是有效的大小")),
        }
    };
    if confirm(h, &tf!("Создать новый том NTFS на диске {n}?", "Create a new NTFS volume on disk {n}?", tw: "要在磁碟 {n} 上建立新的 NTFS 磁碟區嗎？")) {
        // only the partition made here is formatted
        storage(h, format!("New-Partition -DiskNumber {n} {size} -AssignDriveLetter | Format-Volume -FileSystem NTFS -Confirm:$false"));
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            LIST.set(list(h, 1, &[(t!("Диск / раздел", "Disk / partition", tw: "磁碟 / 磁碟分割"), 260), (t!("Буква", "Letter", tw: "代號"), 60), (t!("Метка", "Label", tw: "標籤"), 150), (t!("Файловая система", "File system", tw: "檔案系統"), 110), (t!("Размер", "Size", tw: "大小"), 90), (t!("Свободно", "Free", tw: "可用空間"), 90)]) as isize);
            menu(h, &[(t!("Действие", "Action", tw: "動作"), &[
                (1, t!("Открыть", "Open", tw: "開啟")),
                (2, t!("Изменить метку…", "Change label…", tw: "變更標籤…")),
                (3, t!("Изменить букву…", "Change letter…", tw: "變更磁碟機代號…")),
                (0, ""),
                (6, t!("Форматировать…", "Format…", tw: "格式化…")),
                (7, t!("Изменить размер…", "Resize…", tw: "調整大小…")),
                (8, t!("Создать том на диске…", "New volume on disk…", tw: "在磁碟上建立新磁碟區…")),
                (9, t!("Удалить раздел…", "Delete partition…", tw: "刪除磁碟分割…")),
                (0, ""),
                (4, t!("Обновить\tF5", "Refresh\tF5", tw: "重新整理\tF5")),
                (5, t!("Перезапустить от администратора", "Restart as administrator", tw: "以系統管理員身分重新啟動")),
            ])]);
            load();
        }
        WM_SIZE => {
            let (cx, cy) = client(h);
            place(list_h(), 0, 0, cx, cy);
        }
        WM_NOTIFY => {
            if notification(lp) == (1, NM_DBLCLK) {
                open(h);
            }
        }
        WM_COMMAND => match wp & 0xffff {
            1 => open(h),
            2 => rename(h),
            3 => letter(h),
            4 => load(),
            5 => elevate(h, "disks"),
            6 => format_volume(h),
            7 => resize(h),
            8 => create(h),
            9 => delete(h),
            _ => {}
        },
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    0
}

pub fn run() {
    let h = window("wintools-disks", t!("Управление дисками", "Disk Management", tw: "磁碟管理"), 840, 480, proc, MAIN, 0);
    crate::gui::run(h, &[(false, VK_F5, 4)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_letters() {
        assert_eq!(destructible("D:\\", "C:", r"C:\a\w.exe"), Some('D'));
        for (mount, exe) in [("C:\\", r"C:\w.exe"), ("c:\\", "x"), ("E:\\", r"e:\w.exe"), ("", "x"), ("D:\\mnt\\", "x"), ("A:\\", "x")] {
            assert_eq!(destructible(mount, "C:", exe), None, "{mount}");
        }
        assert_eq!(gigabytes("1,5"), Some(3 << 29));
        for bad in ["", "-1", "0", "1; format c:", "inf", "nan"] {
            assert_eq!(gigabytes(bad), None, "{bad}");
        }
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(2 << 40), "2.0 TB");
        assert_eq!(mount_point(" d: ").as_deref(), Some("D:\\"));
        for bad in ["", "a", "dd", "1", "ё"] {
            assert_eq!(mount_point(bad), None);
        }
    }
}
