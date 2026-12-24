//! The physical disk behind a drive letter: its model and whether it is an SSD or an HDD. Read-only and without admin:
//! the volume is opened with no access rights (enough for IOCTL_STORAGE_QUERY_PROPERTY), nothing is written.
use std::sync::Mutex;
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{IO::DeviceIoControl, Ioctl::*},
};

const BUS_NVME: i32 = BusTypeNvme;
const BUS_USB: i32 = BusTypeUsb;

/// A NUL-terminated ASCII string at `off` in `buf` (0 = not reported), trimmed; None when empty or out of range.
fn field(buf: &[u8], off: u32) -> Option<String> {
    let off = off as usize;
    if off == 0 || off >= buf.len() {
        return None;
    }
    let raw = &buf[off..];
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    // some bridges pad with 0xFF or control bytes: keep printable ASCII only
    let s: String = raw[..end].iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { ' ' }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

fn u32_at(buf: &[u8], off: usize) -> Option<u32> {
    buf.get(off..off + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The model and bus type from a STORAGE_DEVICE_DESCRIPTOR (the bytes DeviceIoControl returned). The vendor is put in
/// front of the product only when it says something: not empty, not a generic "ATA"/"NVMe", not already in the product.
pub fn parse_device(buf: &[u8]) -> Option<(String, i32)> {
    // Version, Size, DeviceType, DeviceTypeModifier, RemovableMedia, CommandQueueing, VendorIdOffset (12),
    // ProductIdOffset (16), ProductRevisionOffset, SerialNumberOffset, BusType (28)
    let bus = u32_at(buf, 28)? as i32;
    let product = field(buf, u32_at(buf, 16)?);
    let vendor = field(buf, u32_at(buf, 12)?).filter(|v| {
        let lv = v.to_ascii_lowercase();
        !matches!(lv.as_str(), "ata" | "nvme" | "scsi") && !product.as_ref().is_some_and(|p| p.to_ascii_lowercase().contains(&lv))
    });
    let model = match (vendor, product) {
        (Some(v), Some(p)) => format!("{v} {p}"),
        (v, p) => v.or(p)?,
    };
    Some((model, bus))
}

/// The flag of a DEVICE_SEEK_PENALTY_DESCRIPTOR / DEVICE_TRIM_DESCRIPTOR (Version, Size, then the BOOLEAN).
pub fn parse_flag(buf: &[u8]) -> Option<bool> {
    buf.get(8).map(|&b| b != 0)
}

/// What the row shows after the drive letter: "Samsung SSD 990 PRO 2TB · SSD" ("· USB SSD" for a disk on USB), the model
/// or the type alone when only one is known, None when nothing is. `seek`/`trim` are the seek-penalty and trim
/// descriptors, when they were read.
pub fn describe(device: Option<&[u8]>, seek: Option<&[u8]>, trim: Option<&[u8]>) -> Option<String> {
    let dev = device.and_then(parse_device);
    // a seek penalty means spinning platters; no penalty, TRIM or an NVMe bus mean flash
    let ssd = seek.and_then(parse_flag).map(|p| !p).or_else(|| trim.and_then(parse_flag).filter(|&t| t)).or_else(|| dev.as_ref().is_some_and(|d| d.1 == BUS_NVME).then_some(true));
    let usb = dev.as_ref().is_some_and(|d| d.1 == BUS_USB);
    let kind = match (usb, ssd) {
        (u, Some(s)) => Some(format!("{}{}", if u { "USB " } else { "" }, if s { "SSD" } else { "HDD" })),
        (true, None) => Some("USB".to_string()),
        (false, None) => None,
    };
    match (dev.map(|d| d.0), kind) {
        (Some(m), Some(k)) => Some(format!("{m} · {k}")),
        (m, k) => m.or(k),
    }
}

/// One IOCTL_STORAGE_QUERY_PROPERTY standard query; the bytes returned.
fn query(h: HANDLE, id: STORAGE_PROPERTY_ID, cap: usize) -> Option<Vec<u8>> {
    let q = STORAGE_PROPERTY_QUERY { PropertyId: id, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
    let mut buf = vec![0u8; cap];
    let mut n = 0u32;
    let ok = unsafe { DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, &q as *const _ as _, size_of_val(&q) as u32, buf.as_mut_ptr() as _, cap as u32, &mut n, std::ptr::null_mut()) } != 0;
    (ok && n > 0).then(|| {
        buf.truncate(n as usize);
        buf
    })
}

type Raw = (Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>);

/// The device, seek-penalty and trim descriptors of the disk behind `letter` (TRIM only asked when the seek penalty
/// is not reported); None when the volume cannot be opened.
fn read_raw(letter: char) -> Option<Raw> {
    let path: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().chain([0]).collect();
    let h = unsafe { CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE {
        return None;
    }
    let dev = query(h, StorageDeviceProperty, 1024);
    let seek = query(h, StorageDeviceSeekPenaltyProperty, 64);
    let trim = if seek.is_none() { query(h, StorageDeviceTrimProperty, 64) } else { None };
    unsafe { CloseHandle(h) };
    Some((dev, seek, trim))
}

/// Reads the disk behind `letter` (None: the volume could not be opened or told nothing, e.g. it spans several disks).
pub fn read(letter: char) -> Option<String> {
    let (dev, seek, trim) = read_raw(letter)?;
    describe(dev.as_deref(), seek.as_deref(), trim.as_deref())
}

/// The disks already read, by letter and size (a different disk under the same letter has another size, so it is read
/// again): the page is rebuilt every few seconds on the window's thread.
static SEEN: Mutex<Vec<(char, u64, Option<String>)>> = Mutex::new(Vec::new());

/// `read`, once per drive letter and size for the life of the process.
pub fn text(letter: char, total: u64) -> Option<String> {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, s)) = seen.iter().find(|(l, t, _)| *l == letter && *t == total) {
        return s.clone();
    }
    let s = read(letter);
    seen.retain(|(l, _, _)| *l != letter);
    seen.push((letter, total, s.clone()));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A STORAGE_DEVICE_DESCRIPTOR with the strings after the 40-byte header (offset 0 for a missing one).
    fn desc(vendor: Option<&[u8]>, product: Option<&[u8]>, bus: i32) -> Vec<u8> {
        let mut b = vec![0u8; 40];
        let put = |b: &mut Vec<u8>, at: usize, s: Option<&[u8]>| {
            if let Some(s) = s {
                let off = b.len() as u32;
                b.extend_from_slice(s);
                b.push(0);
                b[at..at + 4].copy_from_slice(&off.to_le_bytes());
            }
        };
        put(&mut b, 12, vendor);
        put(&mut b, 16, product);
        b[28..32].copy_from_slice(&bus.to_le_bytes());
        let n = b.len() as u32;
        b[4..8].copy_from_slice(&n.to_le_bytes());
        b
    }

    fn flag(v: bool) -> Vec<u8> {
        let mut b = vec![0u8; 12];
        b[0] = 12;
        b[4] = 12;
        b[8] = v as u8;
        b
    }

    #[test]
    fn product_alone_with_trailing_spaces() {
        let d = desc(None, Some(b"Samsung SSD 990 PRO 2TB   "), BUS_NVME);
        assert_eq!(parse_device(&d), Some(("Samsung SSD 990 PRO 2TB".into(), BUS_NVME)));
    }

    #[test]
    fn empty_and_generic_vendors_are_dropped() {
        let d = desc(Some(b"        "), Some(b"WDC WD40EFRX-68N32N0"), 11);
        assert_eq!(parse_device(&d).unwrap().0, "WDC WD40EFRX-68N32N0");
        let d = desc(Some(b"ATA     "), Some(b"ST4000DM004-2CV104"), 11);
        assert_eq!(parse_device(&d).unwrap().0, "ST4000DM004-2CV104");
        let d = desc(Some(b"NVMe    "), Some(b"KINGSTON SNV2S1000G"), BUS_NVME);
        assert_eq!(parse_device(&d).unwrap().0, "KINGSTON SNV2S1000G");
    }

    #[test]
    fn vendor_joins_the_product_unless_already_in_it() {
        let d = desc(Some(b"Samsung "), Some(b"SSD 870 EVO 1TB "), 11);
        assert_eq!(parse_device(&d).unwrap().0, "Samsung SSD 870 EVO 1TB");
        let d = desc(Some(b"Samsung"), Some(b"Samsung SSD 870 EVO 1TB"), 11);
        assert_eq!(parse_device(&d).unwrap().0, "Samsung SSD 870 EVO 1TB");
        let d = desc(Some(b"WD      "), Some(b"Elements 25A3   "), BUS_USB);
        assert_eq!(parse_device(&d).unwrap().0, "WD Elements 25A3");
    }

    #[test]
    fn zero_or_bad_offsets_and_short_buffers() {
        assert_eq!(parse_device(&desc(None, None, 11)), None);
        let mut d = desc(None, Some(b"Disk"), 11);
        d[16..20].copy_from_slice(&5000u32.to_le_bytes()); // past the end
        assert_eq!(parse_device(&d), None);
        assert_eq!(parse_device(&[0u8; 20]), None);
        assert_eq!(parse_flag(&[1, 0, 0]), None);
    }

    #[test]
    fn type_from_seek_penalty_then_trim_then_bus() {
        let sata = desc(None, Some(b"Samsung SSD 870 EVO 1TB"), 11);
        let hdd = desc(None, Some(b"ST4000DM004-2CV104"), 11);
        assert_eq!(describe(Some(&sata), Some(&flag(false)), None).as_deref(), Some("Samsung SSD 870 EVO 1TB · SSD"));
        assert_eq!(describe(Some(&hdd), Some(&flag(true)), None).as_deref(), Some("ST4000DM004-2CV104 · HDD"));
        assert_eq!(describe(Some(&sata), None, Some(&flag(true))).as_deref(), Some("Samsung SSD 870 EVO 1TB · SSD"));
        // no TRIM does not prove a hard disk
        assert_eq!(describe(Some(&hdd), None, Some(&flag(false))).as_deref(), Some("ST4000DM004-2CV104"));
        let nvme = desc(None, Some(b"Samsung SSD 990 PRO 2TB"), BUS_NVME);
        assert_eq!(describe(Some(&nvme), None, None).as_deref(), Some("Samsung SSD 990 PRO 2TB · SSD"));
    }

    #[test]
    fn usb_disks_say_so() {
        let stick = desc(Some(b"Acme"), Some(b"Flash Drive 64"), BUS_USB);
        assert_eq!(describe(Some(&stick), None, Some(&flag(true))).as_deref(), Some("Acme Flash Drive 64 · USB SSD"));
        let hdd = desc(Some(b"WD      "), Some(b"Elements 25A3   "), BUS_USB);
        assert_eq!(describe(Some(&hdd), Some(&flag(true)), None).as_deref(), Some("WD Elements 25A3 · USB HDD"));
        assert_eq!(describe(Some(&hdd), None, None).as_deref(), Some("WD Elements 25A3 · USB"));
    }

    #[test]
    fn whatever_is_known_or_nothing() {
        assert_eq!(describe(None, Some(&flag(false)), None).as_deref(), Some("SSD"));
        assert_eq!(describe(None, None, None), None);
        let vhd = desc(Some(b"Msft    "), Some(b"Virtual Disk    "), BusTypeFileBackedVirtual);
        assert_eq!(describe(Some(&vhd), None, None).as_deref(), Some("Msft Virtual Disk"));
    }

    /// Prints what this PC's fixed drives report (read-only): cargo test -p rust-settings -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_fixed_drives() {
        for (l, free, total) in crate::power::drives() {
            println!("{l}: {} free of {}", crate::power::size(free), crate::power::size(total));
            match read_raw(l) {
                None => println!("   volume not opened: {}", std::io::Error::last_os_error()),
                Some((dev, seek, trim)) => {
                    println!("   device descriptor: {:?}", dev.as_deref().map(|d| (d.len(), parse_device(d))));
                    println!("   seek penalty: {:?}, trim: {:?}", seek.as_deref().map(parse_flag), trim.as_deref().map(parse_flag));
                }
            }
            println!("   row text: {:?}", text(l, total));
        }
    }
}
