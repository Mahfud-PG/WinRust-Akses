// NTFS MFT reader shared by rs-du (console) and wiztree (GUI).
use std::{collections::HashMap, mem::size_of, ptr};
use crate::{mft_runs, t, tf};
use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*, System::{IO::DeviceIoControl, Ioctl::*}};

pub const MASK: u64 = 0xFFFF_FFFF_FFFF;
pub const ROOT: u32 = 5;

pub struct Rec { pub parent: u32, pub name: String, pub dir: bool, pub alloc: u64, pub logical: u64 }

pub fn rd(b: &[u8], o: usize, n: usize) -> Option<u64> {
    let s = b.get(o..o.checked_add(n)?)?;
    Some(s.iter().rev().fold(0u64, |a, &x| (a << 8) | x as u64))
}

/// Checks the "FILE" magic and undoes the update-sequence fixups. None for garbage or torn records.
pub fn fixup(b: &mut [u8]) -> Option<()> {
    if b.get(..4)? != b"FILE" { return None; }
    let (uo, uc) = (rd(b, 4, 2)? as usize, rd(b, 6, 2)? as usize);
    let seq = [*b.get(uo)?, *b.get(uo + 1)?];
    for i in 1..uc {
        let end = i * 512 - 2;
        if end + 2 > b.len() { break; }
        if b[end..end + 2] != seq { return None; } // torn record
        let (x, y) = (*b.get(uo + 2 * i)?, *b.get(uo + 2 * i + 1)?);
        b[end] = x;
        b[end + 1] = y;
    }
    Some(())
}

/// Data runs (lcn, clusters) of the first unnamed non-resident $DATA of a fixed-up record. Sparse runs have lcn 0.
pub fn data_runs(b: &[u8]) -> Option<Vec<(u64, u64)>> {
    let mut o = rd(b, 0x14, 2)? as usize;
    let attr_end = loop {
        let ty = rd(b, o, 4)?;
        if ty == 0xFFFF_FFFF { return None; }
        let len = rd(b, o.checked_add(4)?, 4)? as usize;
        let end = o.checked_add(len)?;
        if len == 0 || end > b.len() { return None; }
        if ty == 0x80 && end >= o.checked_add(10)? && rd(b, o.checked_add(8)?, 1)? != 0 && rd(b, o.checked_add(9)?, 1)? == 0 { break end; }
        o = end;
    };
    if o.checked_add(0x22)? > attr_end { return None; }
    let p = o.checked_add(rd(b, o.checked_add(0x20)?, 2)? as usize)?;
    if p >= attr_end { return None; }
    mft_runs::decode(b.get(p..attr_end)?)
}

/// Parses one raw MFT record into (base record ref, what it holds). Extension records (base != 0) carry attributes
/// that did not fit in their base record (often $FILE_NAME or more $DATA); `merge` joins them. None for unused/garbage.
pub fn parse(b: &mut [u8]) -> Option<(u64, Rec)> {
    fixup(b)?;
    let flags = rd(b, 0x16, 2)?;
    let base = rd(b, 0x20, 8)? & MASK;
    if flags & 1 == 0 { return None; }
    let used = (rd(b, 0x18, 4)? as usize).min(b.len());
    let mut o = rd(b, 0x14, 2)? as usize;
    let (mut name, mut parent, mut ns) = (None::<String>, 0u32, 2u64);
    let (mut alloc, mut logical) = (0u64, 0u64);
    while o + 8 <= used {
        let ty = rd(b, o, 4)?;
        let len = rd(b, o + 4, 4)? as usize;
        let attr_end = o.checked_add(len)?;
        if ty == 0xFFFF_FFFF || len == 0 || attr_end > used { break; }
        let nonres = rd(b, o + 8, 1)? != 0;
        if ty == 0x30 && !nonres {
            if let (Some(co), Some(cl)) = (rd(b, o + 0x14, 2), rd(b, o + 0x10, 4)) {
                if let (Some(c), Some(val_end)) = (o.checked_add(co as usize), o.checked_add(co as usize).and_then(|c| c.checked_add(cl as usize))) {
                    let bound = val_end.min(attr_end);
                    if c.checked_add(0x42).is_some_and(|hdr_end| hdr_end <= bound) {
                        let n = rd(b, c + 0x41, 1)?;
                        let nl = rd(b, c + 0x40, 1)? as usize;
                        if (name.is_none() || (ns == 2 && n != 2)) && c.checked_add(0x42 + 2 * nl).is_some_and(|end| end <= bound) { // prefer a non-DOS name
                            let u16s: Vec<u16> = (0..nl).map(|i| rd(b, c + 0x42 + 2 * i, 2).unwrap_or(0) as u16).collect();
                            name = Some(String::from_utf16_lossy(&u16s));
                            parent = (rd(b, c, 8)? & MASK) as u32;
                            ns = n;
                        }
                    }
                }
            }
        } else if ty == 0x80 {
            if !nonres { logical += rd(b, o + 0x10, 4)?; }
            else if rd(b, o + 0x10, 8)? == 0 { alloc += rd(b, o + 0x28, 8)?; logical += rd(b, o + 0x30, 8)?; }
        }
        o += len;
    }
    Some((base, Rec { parent, name: name.unwrap_or_default(), dir: flags & 2 != 0, alloc, logical }))
}

pub fn merge(recs: &mut HashMap<u32, Rec>, id: u32, r: Rec) {
    match recs.entry(id) {
        std::collections::hash_map::Entry::Vacant(v) => { v.insert(r); }
        std::collections::hash_map::Entry::Occupied(o) => {
            let e = o.into_mut();
            if e.name.is_empty() { e.name = r.name; e.parent = r.parent; }
            e.dir |= r.dir;
            e.alloc += r.alloc;
            e.logical += r.logical;
        }
    }
}

/// Closes the volume handle however `scan` returns: every error path must release it.
struct Volume(HANDLE);

impl Drop for Volume {
    fn drop(&mut self) { unsafe { CloseHandle(self.0) }; }
}

pub fn scan(drive: char) -> Result<HashMap<u32, Rec>, String> {
    let path: Vec<u16> = format!("\\\\.\\{drive}:").encode_utf16().chain([0]).collect();
    let h = unsafe { CreateFileW(path.as_ptr(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, ptr::null(), OPEN_EXISTING, 0, ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE { return Err(tf!("не удалось открыть том {0}: (нужны права администратора), код {1}", "cannot open volume {0}: (run as administrator), error {1}", ja: "ボリューム {0}: を開けません (管理者として実行してください)、エラー {1}", pt: "não foi possível abrir o volume {0}: (execute como administrador), erro {1}", zh: "无法打开卷 {0}:（请以管理员身份运行），错误 {1}", es: "no se puede abrir el volumen {0}: (ejecuta como administrador), error {1}", de: "Volume {0}: kann nicht geöffnet werden (als Administrator ausführen), Fehler {1}", tr: "{0} birimi açılamadı: (yönetici olarak aç), hata {1}", tw: "無法開啟磁碟區 {0}:（請以系統管理員身分執行），錯誤 {1}", drive, unsafe { GetLastError() })); }
    let h = Volume(h);
    let mut vd: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
    let mut n = 0u32;
    let ok = unsafe { DeviceIoControl(h.0, FSCTL_GET_NTFS_VOLUME_DATA, ptr::null(), 0, &mut vd as *mut _ as _, size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32, &mut n, ptr::null_mut()) };
    if ok == 0 { return Err(tf!("{0}: не NTFS (код {1})", "{0}: is not NTFS (error {1})", ja: "{0}: は NTFS ではありません (エラー {1})", pt: "{0}: não é NTFS (erro {1})", zh: "{0}: 不是 NTFS（错误 {1}）", es: "{0}: no es NTFS (error {1})", de: "{0}: ist nicht NTFS (Fehler {1})", tr: "{0}: NTFS değil (hata {1})", tw: "{0}: 不是 NTFS（錯誤 {1}）", drive, unsafe { GetLastError() })); }
    let (rs, cl) = (vd.BytesPerFileRecordSegment as usize, vd.BytesPerCluster as u64);
    if rs == 0 { return Err(t!("размер записи MFT равен нулю", "the MFT record size is zero", tw: "MFT 記錄大小為零").to_string()); }
    // Record 0 is $MFT itself: its data runs say where the whole table lives, then we read it in big chunks.
    let mut out = vec![0u8; 12 + rs];
    let inp = NTFS_FILE_RECORD_INPUT_BUFFER { FileReferenceNumber: 0 };
    let ok = unsafe { DeviceIoControl(h.0, FSCTL_GET_NTFS_FILE_RECORD, &inp as *const _ as _, size_of::<NTFS_FILE_RECORD_INPUT_BUFFER>() as u32, out.as_mut_ptr() as _, out.len() as u32, &mut n, ptr::null_mut()) };
    if ok == 0 { return Err(tf!("не удалось прочитать запись $MFT, код {0}", "cannot read the $MFT record, error {0}", ja: "$MFT レコードを読めません、エラー {0}", pt: "não foi possível ler o registro $MFT, erro {0}", zh: "无法读取 $MFT 记录，错误 {0}", es: "no se puede leer el registro de $MFT, error {0}", de: "Der $MFT-Eintrag kann nicht gelesen werden, Fehler {0}", tr: "$MFT kaydı okunamadı, hata {0}", tw: "無法讀取 $MFT 記錄，錯誤 {0}", unsafe { GetLastError() })); }
    let rec0 = out[12..12 + rs].to_vec();
    // the ioctl already hands back a record with the fixups undone (raw reads below do not)
    let runs = data_runs(&rec0).ok_or_else(|| t!("в записи $MFT нет потоков $DATA", "no $DATA runs in the $MFT record", ja: "$MFT レコードに $DATA のランがありません", pt: "não há runs $DATA no registro $MFT", zh: "$MFT 记录里没有 $DATA 数据运行", es: "el registro de $MFT no tiene tramos de $DATA", de: "keine $DATA-Läufe im $MFT-Eintrag", tr: "$MFT kaydında $DATA akışı yok", tw: "$MFT 記錄中沒有 $DATA 資料區段").to_string())?;
    let mut left = vd.MftValidDataLength as u64; // bytes of the table still to read
    let mut recs = HashMap::with_capacity(left as usize / rs / 2);
    let (mut idx, mut buf) = (0u32, vec![0u8; 4 << 20]);
    let (mut seen, mut magic) = (0u32, 0u32);
    for (lcn, clusters) in runs {
        let mut len = (clusters * cl).min(left);
        left -= len;
        if lcn == 0 { idx += (len / rs as u64) as u32; continue; } // sparse hole
        let mut pos = (lcn * cl) as i64;
        while len > 0 {
            let want = len.min(buf.len() as u64) as usize;
            let mut got = 0u32;
            let ok = unsafe { SetFilePointerEx(h.0, pos, ptr::null_mut(), FILE_BEGIN) != 0 && ReadFile(h.0, buf.as_mut_ptr() as _, want as u32, &mut got, ptr::null_mut()) != 0 };
            if !ok || got as usize != want { return Err(tf!("не удалось прочитать MFT на байте {0}, код {1}", "reading the MFT failed at byte {0}, error {1}", ja: "バイト {0} で MFT を読めません、エラー {1}", pt: "falha ao ler a MFT no byte {0}, erro {1}", zh: "读取 MFT 在字节 {0} 处失败，错误 {1}", es: "falló la lectura de la MFT en el byte {0}, error {1}", de: "Lesen der MFT bei Byte {0} fehlgeschlagen, Fehler {1}", tr: "MFT okuması {0} bayt konumunda başarısız, hata {1}", tw: "讀取 MFT 時在位元組 {0} 處失敗，錯誤 {1}", pos, unsafe { GetLastError() })); }
            for c in buf[..want].chunks_exact_mut(rs) {
                seen += 1;
                magic += (&c[..4] == b"FILE") as u32;
                if let Some((base, r)) = parse(c) { merge(&mut recs, if base == 0 { idx } else { base as u32 }, r); }
                idx += 1;
            }
            pos += want as i64;
            len -= want as u64;
        }
    }
    recs.retain(|_, r| !r.name.is_empty()); // no $FILE_NAME anywhere (e.g. attribute list in a record we never saw)
    eprintln!("mft: {seen} slots read, {magic} with FILE magic, {} named", recs.len());
    Ok(recs)
}

pub fn path_of(recs: &HashMap<u32, Rec>, mut id: u32, drive: char) -> (String, usize) {
    let mut parts = vec![];
    for _ in 0..128 {
        if id == ROOT { break; }
        let Some(r) = recs.get(&id) else { parts.push("?".into()); break };
        parts.push(r.name.clone());
        id = r.parent;
    }
    let d = parts.len();
    parts.reverse();
    (format!("{drive}:\\{}", parts.join("\\")), d)
}

pub fn human(b: u64) -> String {
    let (mut v, mut i) = (b as f64, 0);
    while v >= 1024.0 && i < 4 { v /= 1024.0; i += 1; }
    format!("{v:.1} {}", ["B", "KB", "MB", "GB", "TB"][i])
}

/// Bytes under every record (a folder = everything below it), summed up the parent chain. Skips root and $BadClus.
pub fn totals(recs: &HashMap<u32, Rec>, logical: bool) -> HashMap<u32, u64> {
    let mut tot: HashMap<u32, u64> = HashMap::new();
    for (&id, r) in recs {
        let s = if logical { r.logical } else { r.alloc };
        if s == 0 || id == ROOT || id == 8 { continue; } // 8 = $BadClus, a sparse file that claims the whole volume
        *tot.entry(id).or_default() += s;
        let mut p = r.parent;
        for _ in 0..128 { // the cap also breaks parent cycles
            *tot.entry(p).or_default() += s;
            if p == ROOT { break; }
            p = match recs.get(&p) { Some(x) => x.parent, None => break };
        }
    }
    tot
}

#[cfg(test)]
mod tests {
    use super::{data_runs, parse};

    fn make_record_with_filename(name_len_units: u8, actual_utf16: &str, attr_value_len: u32, extra_after: &[u8]) -> Vec<u8> {
        let mut rec = vec![0u8; 512];
        rec[..4].copy_from_slice(b"FILE");
        rec[4..6].copy_from_slice(&48u16.to_le_bytes()); // update seq offset
        rec[6..8].copy_from_slice(&1u16.to_le_bytes()); // seq count (header only, no sector fixup)
        rec[0x14..0x16].copy_from_slice(&56u16.to_le_bytes()); // first attribute offset
        rec[0x16..0x18].copy_from_slice(&1u16.to_le_bytes()); // in-use flag

        let o = 56usize;
        let c = o + 24;
        let mut payload = vec![0u8; 0x42];
        payload[..8].copy_from_slice(&5u64.to_le_bytes()); // parent = ROOT
        payload[0x40] = name_len_units;
        payload[0x41] = 1; // Win32 namespace
        for u in actual_utf16.encode_utf16() {
            payload.extend_from_slice(&u.to_le_bytes());
        }
        let attr_len = (24 + payload.len() + 7) & !7;
        rec[o..o + 4].copy_from_slice(&0x30u32.to_le_bytes());
        rec[o + 4..o + 8].copy_from_slice(&(attr_len as u32).to_le_bytes());
        rec[o + 8] = 0; // resident
        rec[o + 0x10..o + 0x14].copy_from_slice(&attr_value_len.to_le_bytes());
        rec[o + 0x14..o + 0x16].copy_from_slice(&24u16.to_le_bytes());
        rec[c..c + payload.len()].copy_from_slice(&payload);

        let next = o + attr_len;
        rec[next..next + extra_after.len()].copy_from_slice(extra_after);
        let end = next + extra_after.len();
        rec[end..end + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let used = (end + 8) as u32;
        rec[0x18..0x1C].copy_from_slice(&used.to_le_bytes());
        rec
    }

    #[test]
    fn parse_reads_valid_filename_and_ignores_truncated_filename_attr() {
        let valid_value_len = (0x42 + 4 * 2) as u32;
        let mut ok = make_record_with_filename(4, "test", valid_value_len, &[]);
        let (_, r) = parse(&mut ok).expect("valid record should parse");
        assert_eq!(r.name, "test");
        assert_eq!(r.parent, 5);

        // Claim 10 UTF-16 code units while only 4 fit in the attribute value; must not read into trailing bytes.
        let mut bad = make_record_with_filename(10, "test", valid_value_len, b"ABCD1234EFGH");
        let (_, r) = parse(&mut bad).expect("record with truncated filename should still parse without garbage");
        assert_eq!(r.name, "");
    }

    #[test]
    fn data_runs_stays_within_attribute_and_record_bounds() {
        let mut rec = vec![0u8; 256];
        rec[0x14..0x16].copy_from_slice(&0x38u16.to_le_bytes());
        let o = 0x38usize;
        rec[o..o + 4].copy_from_slice(&0x80u32.to_le_bytes());
        rec[o + 4..o + 8].copy_from_slice(&0x48u32.to_le_bytes());
        rec[o + 8] = 1; // non-resident, unnamed (rec[o + 9] == 0)
        // Valid runlist of 6 bytes (no 0x00 terminator) ending right at attr_end (0x80),
        // followed by a third valid-looking run at 0x80 that must not be read.
        rec[o + 0x20..o + 0x22].copy_from_slice(&0x42u16.to_le_bytes());
        rec[0x7A..0x80].copy_from_slice(&[0x11, 0x05, 0x10, 0x11, 0x02, 0x01]);
        rec[0x80..0x84].copy_from_slice(&[0x11, 0x03, 0x02, 0x00]);
        assert_eq!(data_runs(&rec), Some(vec![(0x10, 5), (0x11, 2)]));

        // run_offset pointing at/past attr_end (0x48 == attr_len) must be rejected.
        rec[o + 0x20..o + 0x22].copy_from_slice(&0x48u16.to_le_bytes());
        assert_eq!(data_runs(&rec), None);

        // Attribute length past record end must be rejected.
        rec[o + 0x20..o + 0x22].copy_from_slice(&0x42u16.to_le_bytes());
        rec[o + 4..o + 8].copy_from_slice(&0x200u32.to_le_bytes());
        assert_eq!(data_runs(&rec), None);

        // Attribute shorter than the non-resident run_offset field (0x22 bytes) must be rejected.
        rec[o + 4..o + 8].copy_from_slice(&0x20u32.to_le_bytes());
        assert_eq!(data_runs(&rec), None);
    }
}
