//! Windows Explorer's pinned Quick access folders, read from its own Jump List (#1109).
//!
//! Explorer keeps them in the `DestList` stream of
//! `%APPDATA%\Microsoft\Windows\Recent\AutomaticDestinations\f01b4d95cf55d32a.automaticDestinations-ms`,
//! an OLE compound file. Windows has no API for reading them, so the file is parsed here read-only.
//! A damaged, truncated or unknown file gives no pins; the caller then keeps its usual list.
//! Network shares are kept as plain paths and never touched here, so a disconnected share is fine.

use std::{collections::HashSet, path::PathBuf};
use windows::core::GUID;

const FILE: &str = r"Microsoft\Windows\Recent\AutomaticDestinations\f01b4d95cf55d32a.automaticDestinations-ms";
const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_STREAM: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;

/// Explorer's pinned folders in the order Explorer shows them. Never fails: unreadable or unknown
/// files yield an empty list.
pub fn pinned_folders() -> Vec<PathBuf> {
    let Some(file) = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(FILE)) else { return Vec::new(); };
    let Ok(meta) = std::fs::metadata(&file) else { return Vec::new(); };
    if !meta.is_file() || meta.len() > MAX_FILE { return Vec::new(); }
    let Ok(bytes) = std::fs::read(&file) else { return Vec::new(); };
    parse_file(&bytes)
}

fn parse_file(file: &[u8]) -> Vec<PathBuf> {
    let Some(stream) = cfb_stream(file, "DestList") else { return Vec::new(); };
    destlist_pins(&stream).into_iter().filter_map(|raw| resolve_pin(&raw)).collect()
}

/// A DestList path is either a real path (drive or UNC; shares are not checked) or a known folder.
fn resolve_pin(raw: &str) -> Option<PathBuf> {
    let raw = raw.trim_end_matches('\0').trim();
    if raw.is_empty() { return None; }
    if let Some((tag, rest)) = raw.split_once(':') {
        if tag.eq_ignore_ascii_case("knownfolder") {
            let guid = parse_guid(rest)?;
            return crate::sh::known_dir(&guid);
        }
    }
    if raw.starts_with("::") || raw.starts_with("shell:") { return None; }
    Some(PathBuf::from(raw))
}

fn parse_guid(text: &str) -> Option<GUID> {
    let s = text.trim();
    let s = s.strip_prefix('{').unwrap_or(s);
    let s = s.strip_suffix('}').unwrap_or(s);
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5 { return None; }
    for (part, len) in parts.iter().zip([8usize, 4, 4, 4, 12]) {
        if part.len() != len || !part.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    }
    let d1 = u32::from_str_radix(parts[0], 16).ok()?;
    let d2 = u16::from_str_radix(parts[1], 16).ok()?;
    let d3 = u16::from_str_radix(parts[2], 16).ok()?;
    let tail = format!("{}{}", parts[3], parts[4]);
    let bytes = tail.as_bytes();
    let mut d4 = [0u8; 8];
    for i in 0..8 {
        let hi = (bytes[i * 2] as char).to_digit(16)? as u8;
        let lo = (bytes[i * 2 + 1] as char).to_digit(16)? as u8;
        d4[i] = (hi << 4) | lo;
    }
    Some(GUID::from_values(d1, d2, d3, d4))
}

/// Pinned entries of a `DestList` stream, ordered by their pin place (`pin_status >= 0`).
/// Versions 1, 3, 4 and 6 are known; anything else is ignored.
fn destlist_pins(stream: &[u8]) -> Vec<String> {
    if stream.len() < 32 { return Vec::new(); }
    let version = le_u32(stream, 0).unwrap();
    if !matches!(version, 1 | 3 | 4 | 6) { return Vec::new(); }
    let count = (le_u32(stream, 4).unwrap() as usize).min(MAX_ENTRIES);
    let mut offset = 32usize;
    let mut pins: Vec<(i32, String)> = Vec::new();
    for _ in 0..count {
        let Some(entry) = destlist_entry(stream, offset, version) else { break; };
        if entry.pin_status >= 0 { pins.push((entry.pin_status, entry.path)); }
        if entry.len == 0 { break; }
        let Some(next) = offset.checked_add(entry.len) else { break; };
        offset = next;
    }
    pins.sort_by_key(|(order, _)| *order); // stable: equal pin places keep the stream order
    pins.into_iter().map(|(_, path)| path).collect()
}

struct DestEntry { pin_status: i32, path: String, len: usize }

fn destlist_entry(stream: &[u8], off: usize, version: u32) -> Option<DestEntry> {
    // Pin status sits at 0x6c in every layout.
    let pin_status = le_i32(stream, off.checked_add(0x6c)?)?;
    let (path_chars, path_start, tail) = if version == 1 {
        (le_u16(stream, off.checked_add(0x70)?)? as usize, off.checked_add(0x72)?, 0usize)
    } else {
        // v3/v4/v6: recent rank, access count, two reserved words, then the path and a property store
        (le_u16(stream, off.checked_add(0x80)?)? as usize, off.checked_add(0x82)?, 4usize)
    };
    let path_end = path_start.checked_add(path_chars.checked_mul(2)?)?;
    let mut end = path_end.checked_add(tail)?;
    if end > stream.len() { return None; }
    if version != 1 {
        let sps = le_u32(stream, path_end)? as usize;
        end = end.checked_add(sps)?;
        if end > stream.len() { return None; }
    }
    let bytes = stream.get(path_start..path_end)?;
    let mut units = Vec::with_capacity(path_chars);
    for chunk in bytes.chunks_exact(2) { units.push(u16::from_le_bytes([chunk[0], chunk[1]])); }
    let path = String::from_utf16_lossy(&units).trim_end_matches('\0').to_string();
    Some(DestEntry { pin_status, path, len: end.checked_sub(off)? })
}

fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn le_i32(b: &[u8], at: usize) -> Option<i32> { Some(le_u32(b, at)? as i32) }

fn le_u64(b: &[u8], at: usize) -> Option<u64> {
    let s = b.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
}

#[cfg(test)]
const CFB_END: u32 = 0xFFFF_FFFE;
const CFB_LAST: u32 = 0xFFFF_FFFA; // anything at or above is a chain terminator or marker

/// Reads one stream out of an OLE compound file (CFB v3/v4). Streams below the mini cutoff
/// (all Jump List streams usually are) live in the root entry's mini stream.
fn cfb_stream(file: &[u8], wanted: &str) -> Option<Vec<u8>> {
    const MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    if file.len() < 512 || file[..8] != MAGIC { return None; }
    let major = le_u16(file, 26)?;
    let sector_shift = le_u16(file, 30)? as u32;
    let mini_shift = le_u16(file, 32)? as u32;
    if !(9..=12).contains(&sector_shift) || !(3..=sector_shift).contains(&mini_shift) { return None; }
    let sector = 1usize << sector_shift;
    let mini = 1usize << mini_shift;
    let num_fat = le_u32(file, 44)? as usize;
    let first_dir = le_u32(file, 48)?;
    let cutoff = le_u32(file, 56)? as usize;
    let first_minifat = le_u32(file, 60)?;
    let num_minifat = le_u32(file, 64)? as usize;
    let first_difat = le_u32(file, 68)?;
    let num_difat = le_u32(file, 72)? as usize;
    if num_fat == 0 || num_fat > 1024 { return None; }
    let total = (file.len() / sector).checked_sub(1)? as u32; // sectors after the header sector
    let sector_bytes = |n: u32| -> Option<&[u8]> {
        let idx = n as usize;
        if idx >= total as usize { return None; }
        let start = (idx + 1) * sector;
        file.get(start..start.checked_add(sector)?)
    };

    // FAT sector numbers: 109 in the header, then (rare, for big files) chains of DIFAT sectors.
    let mut fat_sectors: Vec<u32> = Vec::with_capacity(num_fat);
    for i in 0..109 {
        if fat_sectors.len() >= num_fat { break; }
        let s = le_u32(file, 76 + i * 4)?;
        if s >= CFB_LAST { break; }
        fat_sectors.push(s);
    }
    if fat_sectors.len() < num_fat && first_difat < CFB_LAST && num_difat > 0 {
        let per = sector / 4 - 1;
        let mut cur = first_difat;
        let mut seen = HashSet::new();
        while cur < CFB_LAST && fat_sectors.len() < num_fat && seen.insert(cur) && seen.len() <= num_difat.min(1024) {
            let b = sector_bytes(cur)?;
            for i in 0..per {
                if fat_sectors.len() >= num_fat { break; }
                let s = le_u32(b, i * 4)?;
                if s < CFB_LAST { fat_sectors.push(s); }
            }
            cur = le_u32(b, per * 4)?;
        }
    }
    if fat_sectors.len() != num_fat { return None; }
    let per_fat = sector / 4;
    let mut fat: Vec<u32> = Vec::with_capacity(num_fat * per_fat);
    for s in &fat_sectors {
        let b = sector_bytes(*s)?;
        for i in 0..per_fat { fat.push(le_u32(b, i * 4)?); }
    }
    let chain = |start: u32, limit: usize| -> Vec<u32> {
        let mut out = Vec::new();
        let mut cur = start;
        let mut seen = HashSet::new();
        while cur < CFB_LAST && out.len() < limit {
            let idx = cur as usize;
            if idx >= fat.len() || !seen.insert(cur) { break; }
            out.push(cur);
            cur = fat[idx];
        }
        out
    };
    let read_chain = |start: u32, limit: usize| -> Option<Vec<u8>> {
        let secs = chain(start, limit);
        let mut out = Vec::with_capacity(secs.len().checked_mul(sector)?);
        for s in secs { out.extend_from_slice(sector_bytes(s)?); }
        Some(out)
    };

    // Directory: the root entry (type 5) owns the mini stream; streams are type 2.
    let dir = read_chain(first_dir, 4096)?;
    let mut root: Option<(u32, usize)> = None;
    let mut stream: Option<(u32, usize)> = None;
    for entry in dir.chunks_exact(128) {
        let kind = entry[66];
        if kind != 2 && kind != 5 { continue; }
        let nlen = le_u16(entry, 64)? as usize;
        if !(2..=64).contains(&nlen) { continue; }
        let name_bytes = entry.get(..nlen - 2)?;
        if name_bytes.len() % 2 != 0 { continue; }
        let units: Vec<u16> = name_bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let name = String::from_utf16_lossy(&units);
        let start = le_u32(entry, 116)?;
        let raw_size = le_u64(entry, 120)?;
        let size = if major == 3 { (raw_size & 0xFFFF_FFFF) as usize } else { raw_size as usize };
        if kind == 5 && root.is_none() {
            root = Some((start, size));
        } else if kind == 2 && name.eq_ignore_ascii_case(wanted) {
            stream = Some((start, size));
        }
    }
    let (start, size) = stream?;
    if size > MAX_STREAM { return None; }
    if size == 0 { return Some(Vec::new()); }
    if size < cutoff {
        let (root_start, root_size) = root?;
        if first_minifat >= CFB_LAST || num_minifat == 0 || num_minifat > 4096 { return None; }
        let root_data = read_chain(root_start, MAX_STREAM / sector + 1)?;
        let mini_data = root_data.get(..root_size.min(root_data.len()))?;
        let mf = read_chain(first_minifat, num_minifat)?;
        let minifat: Vec<u32> = mf.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let mut out = Vec::with_capacity(size);
        let mut cur = start;
        let mut seen = HashSet::new();
        while cur < CFB_LAST && out.len() < size {
            let idx = cur as usize;
            if idx >= minifat.len() || !seen.insert(cur) { break; }
            let piece = mini_data.get(idx.checked_mul(mini)?..idx.checked_mul(mini)?.checked_add(mini)?)?;
            out.extend_from_slice(piece);
            cur = minifat[idx];
        }
        if out.len() < size { return None; }
        out.truncate(size);
        Some(out)
    } else {
        let mut data = read_chain(start, size / sector + 2)?;
        if data.len() < size { return None; }
        data.truncate(size);
        Some(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn destlist(version: u32, entries: &[(i32, &str)]) -> Vec<u8> {
        let mut out = vec![0u8; 32];
        out[0..4].copy_from_slice(&version.to_le_bytes());
        out[4..8].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        for (pin, path) in entries {
            let head = if version == 1 { 0x72 } else { 0x82 };
            let mut e = vec![0u8; head];
            e[0x6c..0x70].copy_from_slice(&pin.to_le_bytes());
            let utf16: Vec<u16> = path.encode_utf16().chain([0]).collect();
            let chars = utf16.len() as u16;
            if version == 1 {
                e[0x70..0x72].copy_from_slice(&chars.to_le_bytes());
            } else {
                e[0x80..0x82].copy_from_slice(&chars.to_le_bytes());
            }
            out.extend_from_slice(&e);
            for u in utf16 { out.extend_from_slice(&u.to_le_bytes()); }
            if version != 1 { out.extend_from_slice(&0u32.to_le_bytes()); } // empty property store
        }
        out
    }

    #[test]
    fn pinned_entries_come_out_in_pin_order_and_unpinned_ones_are_skipped() {
        let dl = destlist(6, &[(1, r"\\server\b"), (-1, r"C:\Recent"), (0, r"\\server\a")]);
        assert_eq!(destlist_pins(&dl), [r"\\server\a", r"\\server\b"]);
    }

    #[test]
    fn version_1_entries_without_a_property_store_are_read() {
        let dl = destlist(1, &[(0, r"C:\One"), (3, r"D:\Three"), (-1, r"E:\Recent")]);
        assert_eq!(destlist_pins(&dl), [r"C:\One", r"D:\Three"]);
    }

    #[test]
    fn damaged_or_unknown_streams_give_nothing() {
        assert!(destlist_pins(&[]).is_empty());
        assert!(destlist_pins(&[2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_empty());
        let mut dl = destlist(6, &[(0, r"\\server\a")]);
        dl.truncate(80);
        assert!(destlist_pins(&dl).is_empty());
        // A huge property store size must not push the parser past the stream.
        let mut dl = destlist(6, &[(0, r"\\server\a")]);
        let path_end = 32 + 0x82 + (r"\\server\a".encode_utf16().count() + 1) * 2;
        dl[path_end..path_end + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(destlist_pins(&dl).is_empty());
    }

    #[test]
    fn guids_and_plain_paths_are_resolved() {
        let g = parse_guid("{754AC886-DF64-4CBA-86B5-F7FBF4FBCEF5}").unwrap();
        assert_eq!(g.data1, 0x754AC886);
        assert_eq!(g.data2, 0xDF64);
        assert_eq!(g.data3, 0x4CBA);
        assert_eq!(g.data4, [0x86, 0xB5, 0xF7, 0xFB, 0xF4, 0xFB, 0xCE, 0xF5]);
        assert!(parse_guid("{754AC886-DF64-4CBA-86B5-F7FBF4FBCEF}").is_none());
        assert!(parse_guid("{zzzzzzzz-DF64-4CBA-86B5-F7FBF4FBCEF5}").is_none());
        assert!(parse_guid("not a guid").is_none());
        assert_eq!(resolve_pin(r"\\192.168.31.248\共享目录"), Some(PathBuf::from(r"\\192.168.31.248\共享目录")));
        assert_eq!(resolve_pin(r"C:\Users\ex\Docs"), Some(PathBuf::from(r"C:\Users\ex\Docs")));
        assert!(resolve_pin(r":::{20D04FE0-3AEA-1069-A2D8-08002B30309D}").is_none());
        assert!(resolve_pin("shell:AppsFolder").is_none());
        assert!(resolve_pin("").is_none());
    }

    fn dir_entry(name: &str, kind: u8, start: u32, size: u64) -> [u8; 128] {
        let mut e = [0u8; 128];
        let units: Vec<u16> = name.encode_utf16().chain([0]).collect();
        for (i, u) in units.iter().enumerate() { e[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes()); }
        e[64..66].copy_from_slice(&((units.len() * 2) as u16).to_le_bytes());
        e[66] = kind;
        e[67] = 1;
        for i in 68..80 { e[i] = 0xFF; } // no siblings / children
        e[116..120].copy_from_slice(&start.to_le_bytes());
        e[120..128].copy_from_slice(&size.to_le_bytes());
        e
    }

    /// Minimal v3 compound file: header, FAT sector 0, directory sector 1, data from sector 2.
    fn cfb_v3(entries: &[[u8; 128]], data: &[u8], fat: &[u32], first_minifat: u32, num_minifat: u32) -> Vec<u8> {
        let sector = 512usize;
        let data_sectors = data.len().div_ceil(sector).max(1);
        let mut dir_bytes = Vec::new();
        for e in entries { dir_bytes.extend_from_slice(e); }
        dir_bytes.resize(512, 0);
        let mut fat_bytes = vec![0xFFu8; 512];
        for (i, v) in fat.iter().enumerate() { fat_bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes()); }
        let mut file = vec![0u8; 512];
        file[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        file[24..26].copy_from_slice(&0x003Eu16.to_le_bytes());
        file[26..28].copy_from_slice(&3u16.to_le_bytes());
        file[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes());
        file[30..32].copy_from_slice(&9u16.to_le_bytes());
        file[32..34].copy_from_slice(&6u16.to_le_bytes());
        file[44..48].copy_from_slice(&1u32.to_le_bytes());
        file[48..52].copy_from_slice(&1u32.to_le_bytes());
        file[56..60].copy_from_slice(&4096u32.to_le_bytes());
        file[60..64].copy_from_slice(&first_minifat.to_le_bytes());
        file[64..68].copy_from_slice(&num_minifat.to_le_bytes());
        file[68..72].copy_from_slice(&CFB_END.to_le_bytes());
        file[76..80].copy_from_slice(&0u32.to_le_bytes()); // FAT is sector 0
        file.extend_from_slice(&fat_bytes);
        file.extend_from_slice(&dir_bytes);
        file.extend_from_slice(data);
        file.resize(512 + (2 + data_sectors) * sector, 0);
        file
    }

    #[test]
    fn a_jump_list_style_mini_stream_is_parsed() {
        // A short DestList stream inside the root entry's mini stream (sector 2); mini FAT in sector 3.
        let mut dl = destlist(6, &[(0, r"\\s\a")]);
        dl.resize(192, 0); // three 64-byte mini sectors
        let fat = [0xFFFF_FFFD, CFB_END, CFB_END, CFB_END];
        let entries = [dir_entry("Root Entry", 5, 2, 192), dir_entry("DestList", 2, 0, 192)];
        let mut data = vec![0u8; 1024]; // sector 2: mini stream (three mini sectors), sector 3: mini FAT
        data[..192].copy_from_slice(&dl);
        data[512..516].copy_from_slice(&1u32.to_le_bytes()); // mini sector 0 continues in 1
        data[516..520].copy_from_slice(&2u32.to_le_bytes()); // mini sector 1 continues in 2
        data[520..524].copy_from_slice(&CFB_END.to_le_bytes());
        let file = cfb_v3(&entries, &data, &fat, 3, 1);
        assert_eq!(cfb_stream(&file, "DestList").unwrap(), dl);
        assert_eq!(parse_file(&file), [PathBuf::from(r"\\s\a")]);
        assert!(cfb_stream(&file, "Nope").is_none());
        let mut bad = file.clone();
        bad[0] = 0;
        assert!(cfb_stream(&bad, "DestList").is_none());
    }

    #[test]
    fn a_large_regular_stream_is_parsed() {
        let mut dl = destlist(4, &[(0, r"\\server\big"), (2, r"D:\Two")]);
        dl.resize(5000, 0);
        let mut fat = vec![0xFFFF_FFFD, CFB_END];
        for i in 0..11 { fat.push(if i == 10 { CFB_END } else { i + 3 }); } // sectors 2..=12 chained
        let entries = [dir_entry("Root Entry", 5, CFB_END, 0), dir_entry("DestList", 2, 2, 5000)];
        let mut data = dl.clone();
        data.resize(11 * 512, 0);
        let file = cfb_v3(&entries, &data, &fat, CFB_END, 0);
        assert_eq!(cfb_stream(&file, "DestList").unwrap(), dl);
        assert_eq!(destlist_pins(&dl), [r"\\server\big", r"D:\Two"]);
    }
}
