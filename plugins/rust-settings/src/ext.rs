//! The parts that used to be links to Windows' Settings: proxy, VPN (Remote Access API), disk cleanup (temp files, recycle bin),
//! night light and the list of installed programs. Only documented Win32 calls; nothing here runs a shell.
use crate::sys::{self, wide};
use std::{
    path::Path,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::{Duration, SystemTime},
};
use windows_sys::Win32::{
    Foundation::*,
    NetworkManagement::Rras::*,
    Networking::WinInet::{INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW},
    System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
};

fn utf16(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())])
}

// ---- proxy (the per-user WinINet settings every browser and the system read) ----

pub const INET: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

pub fn proxy_text() -> String {
    sys::string_long(HKEY_CURRENT_USER, INET, "ProxyServer").filter(|s| !s.is_empty()).unwrap_or_else(|| t!("не задан", "not set", ja: "未設定", pt: "não definido", zh: "未设置", es: "sin configurar", de: "nicht festgelegt", fr: "non défini", tr: "ayarlanmamış", tw: "未設定").into())
}

pub fn pac_text() -> String {
    sys::string_long(HKEY_CURRENT_USER, INET, "AutoConfigURL").filter(|s| !s.is_empty()).unwrap_or_else(|| t!("не задан", "not set", ja: "未設定", pt: "não definido", zh: "未设置", es: "sin configurar", de: "nicht festgelegt", fr: "non défini", tr: "ayarlanmamış", tw: "未設定").into())
}

/// A proxy address as WinINet takes it: `host:port` or `http=h:p;https=h:p`. Empty clears it.
pub fn valid_proxy(s: &str) -> bool {
    s.len() <= 200 && !s.chars().any(|c| c.is_control() || c == ' ' || c == '"' || c == '<' || c == '>')
}

/// A script address for automatic configuration: http(s) or file URL.
pub fn valid_pac(s: &str) -> bool {
    s.is_empty() || (s.len() <= 400 && ["http://", "https://", "file://"].iter().any(|p| s.to_ascii_lowercase().starts_with(p)) && !s.chars().any(|c| c.is_control() || c == ' '))
}

/// Saves the proxy address (or the script address) and tells running programs to read the settings again.
pub fn set_proxy(pac: bool, v: &str) -> bool {
    let ok = sys::set_hkcu_string(INET, if pac { "AutoConfigURL" } else { "ProxyServer" }, v);
    if ok && !pac && !v.is_empty() {
        sys::set_hkcu_dword(INET, "ProxyEnable", 1);
    }
    proxy_changed();
    ok
}

pub fn proxy_changed() {
    unsafe {
        InternetSetOptionW(null(), INTERNET_OPTION_SETTINGS_CHANGED, null(), 0);
        InternetSetOptionW(null(), INTERNET_OPTION_REFRESH, null(), 0);
    }
}

// ---- VPN ----

#[derive(Clone, Debug)]
pub struct Vpn {
    pub name: String,
    pub pbk: Option<String>, // the phone book that holds it (None: the default one)
    pub on: bool,
}

fn user_pbk() -> Option<String> {
    let p = std::path::PathBuf::from(std::env::var_os("APPDATA")?).join(r"Microsoft\Network\Connections\Pbk\rasphone.pbk");
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

fn entries(pbk: Option<&str>) -> Vec<String> {
    let w = pbk.map(wide);
    let (mut cb, mut n) = (size_of::<RASENTRYNAMEW>() as u32, 0u32);
    let mut v: Vec<RASENTRYNAMEW> = vec![unsafe { std::mem::zeroed() }; 1];
    v[0].dwSize = cb;
    let ptr = |w: &Option<Vec<u16>>| w.as_ref().map_or(null(), |w| w.as_ptr());
    let mut rc = unsafe { RasEnumEntriesW(null(), ptr(&w), v.as_mut_ptr(), &mut cb, &mut n) };
    if rc == ERROR_BUFFER_TOO_SMALL {
        v = vec![unsafe { std::mem::zeroed() }; cb as usize / size_of::<RASENTRYNAMEW>() + 1];
        v.iter_mut().for_each(|e| e.dwSize = size_of::<RASENTRYNAMEW>() as u32);
        rc = unsafe { RasEnumEntriesW(null(), ptr(&w), v.as_mut_ptr(), &mut cb, &mut n) };
    }
    if rc != 0 {
        return vec![];
    }
    v.iter().take(n as usize).map(|e| utf16(&e.szEntryName)).collect()
}

fn active() -> Vec<(String, HRASCONN)> {
    let (mut cb, mut n) = (size_of::<RASCONNW>() as u32, 0u32);
    let mut v: Vec<RASCONNW> = vec![unsafe { std::mem::zeroed() }; 1];
    v[0].dwSize = cb;
    let mut rc = unsafe { RasEnumConnectionsW(v.as_mut_ptr(), &mut cb, &mut n) };
    if rc == ERROR_BUFFER_TOO_SMALL {
        v = vec![unsafe { std::mem::zeroed() }; cb as usize / size_of::<RASCONNW>() + 1];
        v.iter_mut().for_each(|e| e.dwSize = size_of::<RASCONNW>() as u32);
        rc = unsafe { RasEnumConnectionsW(v.as_mut_ptr(), &mut cb, &mut n) };
    }
    if rc != 0 {
        return vec![];
    }
    v.iter().take(n as usize).map(|c| (utf16(&c.szEntryName), c.hrasconn)).collect()
}

/// The VPN profiles of this PC (Settings' VPN list and the classic ones) and whether each is connected.
pub fn vpns() -> Vec<Vpn> {
    let on = active();
    let mut out: Vec<Vpn> = vec![];
    for (pbk, names) in [(None, entries(None)), (user_pbk(), user_pbk().map_or(vec![], |p| entries(Some(&p))))] {
        for name in names {
            if !out.iter().any(|v| v.name == name) {
                out.push(Vpn { on: on.iter().any(|c| c.0 == name), name, pbk: pbk.clone() });
            }
        }
    }
    out
}

pub fn ras_error(code: u32) -> String {
    let mut buf = [0u16; 256];
    if unsafe { RasGetErrorStringW(code, buf.as_mut_ptr(), buf.len() as u32) } == 0 {
        let s = utf16(&buf);
        if !s.is_empty() {
            return s;
        }
    }
    tf!("код {}", "code {}", ja: "コード {}", pt: "código {}", zh: "代码 {}", es: "código {}", de: "Code {}", tr: "kod {}", tw: "代碼 {}", code)
}

/// Dials a profile with the credentials Windows saved for it. Blocks until it is up or has failed: call from a thread.
pub fn dial(name: &str, pbk: Option<&str>) -> Result<(), String> {
    unsafe {
        let mut p: RASDIALPARAMSW = std::mem::zeroed();
        p.dwSize = size_of::<RASDIALPARAMSW>() as u32;
        for (d, s) in p.szEntryName.iter_mut().zip(name.encode_utf16().take(256)) {
            *d = s;
        }
        let w = pbk.map(wide);
        let wp = w.as_ref().map_or(null(), |w| w.as_ptr());
        let mut saved = 0;
        let rc = RasGetEntryDialParamsW(wp, &mut p, &mut saved);
        if rc != 0 {
            return Err(ras_error(rc));
        }
        let mut h: HRASCONN = null_mut();
        let rc = RasDialW(null(), wp, &p, 0, null(), &mut h);
        p.szPassword.fill(0);
        if rc != 0 {
            if !h.is_null() {
                RasHangUpW(h);
            }
            return Err(if rc == ERROR_AUTHENTICATION_FAILURE || saved == 0 { t!("Нет сохранённого пароля: введите его один раз в параметрах VPN Windows", "No saved password: enter it once in Windows' VPN settings", ja: "保存されたパスワードがありません。Windows の VPN 設定で一度入力してください", pt: "Nenhuma senha salva: digite-a uma vez nas configurações de VPN do Windows", zh: "没有保存的密码：请先在 Windows 的 VPN 设置中输入一次", es: "No hay contraseña guardada: introdúcela una vez en la configuración de VPN de Windows", de: "Kein gespeichertes Kennwort: Geben Sie es einmal in den VPN-Einstellungen von Windows ein", fr: "Aucun mot de passe enregistré : saisissez-le une fois dans les paramètres VPN de Windows", tr: "Kayıtlı parola yok: Windows VPN ayarlarından bir kez gir", tw: "沒有已儲存的密碼：請先在 Windows VPN 設定中輸入一次").into() } else { ras_error(rc) });
        }
        Ok(())
    }
}

/// Hangs up the connection of that profile.
pub fn hang_up(name: &str) -> bool {
    let Some((_, h)) = active().into_iter().find(|c| c.0 == name) else { return false };
    unsafe { RasHangUpW(h) == 0 }
}

// ---- disk cleanup ----

/// u64::MAX: not measured yet.
pub static TEMP_BYTES: AtomicU64 = AtomicU64::new(u64::MAX);

const BIN_UNSET: u64 = u64::MAX;
const BIN_BUSY: u64 = u64::MAX - 1;
/// BIN_UNSET: not measured yet; BIN_BUSY: query in flight off the UI thread (#720).
pub static BIN_BYTES: AtomicU64 = AtomicU64::new(BIN_UNSET);

fn old_enough(m: &std::fs::Metadata, min_age: Duration) -> bool {
    m.modified().ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|a| a >= min_age)
}

fn reparse(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 0x400 != 0
}

/// Deletes the files under `dir` that are at least `min_age` old (empty folders go too); files in use, links and junctions are
/// left alone. Returns (bytes freed, files deleted).
pub fn clean_dir(dir: &Path, min_age: Duration) -> (u64, u32) {
    let (mut bytes, mut files) = (0u64, 0u32);
    let Ok(rd) = std::fs::read_dir(dir) else { return (0, 0) };
    for e in rd.flatten() {
        let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
        if reparse(&m) {
            continue;
        }
        if m.is_dir() {
            let (b, f) = clean_dir(&e.path(), min_age);
            (bytes, files) = (bytes + b, files + f);
            let _ = std::fs::remove_dir(e.path()); // only succeeds when empty
        } else if old_enough(&m, min_age) && std::fs::remove_file(e.path()).is_ok() {
            (bytes, files) = (bytes + m.len(), files + 1);
        }
    }
    (bytes, files)
}

/// Bytes of the files under `dir` that `clean_dir` could delete.
pub fn dir_bytes(dir: &Path, min_age: Duration) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .filter_map(|e| Some((e.path(), std::fs::symlink_metadata(e.path()).ok()?)))
        .filter(|(_, m)| !reparse(m))
        .map(|(p, m)| if m.is_dir() { dir_bytes(&p, min_age) } else if old_enough(&m, min_age) { m.len() } else { 0 })
        .sum()
}

const TEMP_AGE: Duration = Duration::from_secs(24 * 3600);

fn temp_dir() -> std::path::PathBuf {
    std::env::temp_dir()
}

/// Measures the temp folder in a thread (it can be large); `done` runs afterwards.
pub fn measure_temp(done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        TEMP_BYTES.store(dir_bytes(&temp_dir(), TEMP_AGE), Relaxed);
        done();
    });
}

/// Deletes the user's temp files older than a day, in a thread; `done` gets the message to show.
pub fn clean_temp(done: impl FnOnce(String) + Send + 'static) {
    std::thread::spawn(move || {
        let (b, n) = clean_dir(&temp_dir(), TEMP_AGE);
        TEMP_BYTES.store(dir_bytes(&temp_dir(), TEMP_AGE), Relaxed);
        done(tf!("Удалено файлов: {} ({})", "Files deleted: {} ({})", ja: "削除したファイル: {} ({})", pt: "Arquivos excluídos: {} ({})", zh: "已删除文件：{}（{}）", es: "Archivos eliminados: {} ({})", de: "Gelöschte Dateien: {} ({})", fr: "Fichiers supprimés : {} ({})", tr: "Silinen dosyalar: {} ({})", tw: "已刪除檔案：{}（{}）", n, crate::power::size(b)));
    });
}

fn measuring_text() -> String {
    t!("считаю…", "measuring…", ja: "測定中…", pt: "medindo…", zh: "正在计算…", es: "midiendo…", de: "wird gemessen …", fr: "mesure…", tr: "ölçülüyor…", tw: "正在計算…").into()
}

pub fn temp_text() -> String {
    match TEMP_BYTES.load(Relaxed) {
        u64::MAX => measuring_text(),
        b => crate::power::size(b),
    }
}

/// Size of the recycle bin (all drives).
pub fn bin_bytes() -> u64 {
    use windows_sys::Win32::UI::Shell::*;
    let mut i: SHQUERYRBINFO = unsafe { std::mem::zeroed() };
    i.cbSize = size_of::<SHQUERYRBINFO>() as u32;
    if unsafe { SHQueryRecycleBinW(null(), &mut i) } == 0 { i.i64Size.max(0) as u64 } else { 0 }
}

fn begin_bin(slot: &AtomicU64) -> bool {
    slot.compare_exchange(BIN_UNSET, BIN_BUSY, Relaxed, Relaxed).is_ok()
}

fn finish_bin(slot: &AtomicU64, bytes: u64) -> bool {
    slot.compare_exchange(BIN_BUSY, bytes.min(BIN_BUSY - 1), Relaxed, Relaxed).is_ok()
}

/// Measures the recycle bin in a thread: SHQueryRecycleBinW walks every drive and can stall on an empty card reader (#720).
/// Starts at most one query; a stale result is dropped if `empty_bin` cleared the bin meanwhile.
pub fn measure_bin(done: impl FnOnce() + Send + 'static) {
    if !begin_bin(&BIN_BYTES) {
        return;
    }
    std::thread::spawn(move || {
        if finish_bin(&BIN_BYTES, bin_bytes()) {
            done();
        }
    });
}

fn format_bin(raw: u64) -> String {
    match raw {
        BIN_UNSET | BIN_BUSY => measuring_text(),
        0 => t!("пуста", "empty", ja: "空", pt: "vazia", zh: "空", es: "vacía", de: "leer", fr: "vide", tr: "boş", tw: "空白").into(),
        b => crate::power::size(b),
    }
}

pub fn bin_text() -> String {
    format_bin(BIN_BYTES.load(Relaxed))
}

/// Empties the recycle bin; Windows asks for the confirmation itself. Returns false when it was refused or cancelled.
pub fn empty_bin(hwnd: HWND) -> bool {
    use windows_sys::Win32::UI::Shell::*;
    let ok = unsafe { SHEmptyRecycleBinW(hwnd, null(), SHERB_NOSOUND) == 0 };
    if ok {
        BIN_BYTES.store(0, Relaxed);
    }
    ok
}

// ---- night light ----
// Windows' own night light is an undocumented per-build registry blob, so this is a colour-temperature filter of its own:
// a gamma ramp on every display, kept by a small background process of this exe (`--nightlight`) that follows the setting.

const NIGHT: &str = r"Software\WinRust\NightLight";
use winrust_common::startup::RUN_KEY as RUN;

/// The strengths on offer: Kelvin (0 = off).
pub const NIGHT_STEPS: [u32; 6] = [0, 5500, 4800, 4200, 3600, 2500];

pub fn night_kelvin() -> u32 {
    sys::dword(HKEY_CURRENT_USER, NIGHT, "Kelvin").unwrap_or(0)
}

pub fn night_text() -> String {
    match night_kelvin() {
        0 => t!("Выкл.", "Off", ja: "オフ", pt: "Desligado", zh: "关", es: "Desactivado", de: "Aus", fr: "Désactivé", tr: "Kapalı", tw: "關閉").into(),
        k => format!("{k} K"),
    }
}

/// Switches the filter: the helper starts (and starts with Windows) while it is on, and puts the colours back when it is off.
pub fn set_night(k: u32) {
    sys::set_hkcu_dword(NIGHT, "Kelvin", k);
    if k > 0 {
        // the strength chosen last: the bar's Night light tile turns the filter back on at it, not at a fixed 4800 K
        sys::set_hkcu_dword(NIGHT, "LastKelvin", k);
        if let Ok(exe) = std::env::current_exe() {
            sys::set_hkcu_string(RUN, "WinRustNightLight", &format!("\"{}\" --nightlight", exe.display()));
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new(exe).arg("--nightlight").creation_flags(0x0800_0000).spawn();
        }
    } else {
        sys::set_hkcu_string(RUN, "WinRustNightLight", "");
    }
}

/// Red, green and blue gains (0..=1) of a colour temperature (Tanner Helland's approximation, relative to a 6500 K screen).
pub fn gains(kelvin: u32) -> [f32; 3] {
    let t = kelvin.clamp(1000, 6500) as f32 / 100.0;
    let r = if t <= 66.0 { 255.0 } else { 329.698_73 * (t - 60.0).powf(-0.133_204_76) };
    let g = if t <= 66.0 { 99.470_8 * t.ln() - 161.119_57 } else { 288.122_17 * (t - 60.0).powf(-0.075_514_85) };
    let b = if t >= 66.0 { 255.0 } else if t <= 19.0 { 0.0 } else { 138.517_73 * (t - 10.0).ln() - 305.044_8 };
    [r, g, b].map(|c| (c / 255.0).clamp(0.0, 1.0))
}

fn ramp(k: u32) -> [[u16; 256]; 3] {
    ramp_toward(k, 1.0)
}

/// `k`'s ramp taken only `share` (0..=1) of the way from neutral.
fn ramp_toward(k: u32, share: f32) -> [[u16; 256]; 3] {
    let g = if k == 0 { [1.0; 3] } else { gains(k).map(|c| 1.0 - share * (1.0 - c)) };
    let mut r = [[0u16; 256]; 3];
    for (c, ch) in r.iter_mut().enumerate() {
        for (i, v) in ch.iter_mut().enumerate() {
            *v = (i as f32 * 257.0 * g[c]).round() as u16;
        }
    }
    r
}

type GammaRamp = [[u16; 256]; 3];
type DisplayName = [u16; 32];
type Ramp = GammaRamp;

fn neutral() -> Ramp {
    std::array::from_fn(|_| std::array::from_fn(|i| i as u16 * 257))
}

/// The display's calibration `base` with the gains already in `r` (a ramp made from neutral).
fn calibrated(base: &Ramp, r: &GammaRamp) -> GammaRamp {
    std::array::from_fn(|c| std::array::from_fn(|i| (u32::from(base[c][i]) * u32::from(r[c][i]) / (i as u32 * 257).max(1)).min(65535) as u16))
}

/// The ramps the displays had before the filter, by device name. Kept in a file while the filter is on: a helper that was
/// killed (or a shutdown) leaves it, and the next one must not take a filtered ramp for the calibration.
struct Base(Vec<([u16; 32], Ramp)>);

const BASE_ENTRY: usize = 32 + 3 * 256; // u16s

impl Base {
    fn file() -> Option<std::path::PathBuf> {
        Some(std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"WinRust\gamma-base.bin"))
    }

    fn load() -> Base {
        let bytes = Self::file().and_then(|f| std::fs::read(f).ok()).unwrap_or_default();
        Self::parse(&bytes)
    }

    fn parse(bytes: &[u8]) -> Base {
        let words: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        Base(words.chunks_exact(BASE_ENTRY).map(|e| (std::array::from_fn(|i| e[i]), std::array::from_fn(|c| std::array::from_fn(|i| e[32 + c * 256 + i])))).collect())
    }

    fn bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|(name, r)| name.iter().chain(r.iter().flatten())).flat_map(|w| w.to_le_bytes()).collect()
    }

    /// The ramp of a display; one not seen yet is read from the screen (before the filter touches it) and remembered.
    fn of(&mut self, name: &[u16; 32], dc: windows_sys::Win32::Graphics::Gdi::HDC) -> Ramp {
        if let Some(e) = self.0.iter().find(|e| e.0 == *name) {
            return e.1;
        }
        let mut r = [[0u16; 256]; 3];
        let read = unsafe { windows_sys::Win32::UI::ColorSystem::GetDeviceGammaRamp(dc, r.as_mut_ptr() as _) } != 0;
        if !read || r[0][255] == 0 {
            r = neutral();
        }
        self.0.push((*name, r));
        if let Some(f) = Self::file() {
            let _ = f.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(f, self.bytes());
        }
        r
    }
}


/// Calls `f` with the device name and context of each display on the desktop.
fn each_display(mut f: impl FnMut(DisplayName, windows_sys::Win32::Graphics::Gdi::HDC)) {
    use windows_sys::Win32::Graphics::Gdi::*;
    for i in 0.. {
        let mut dd: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        dd.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        if unsafe { EnumDisplayDevicesW(null(), i, &mut dd, 0) } == 0 {
            break;
        }
        if dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 {
            continue;
        }
        unsafe {
            let dc = CreateDCW(wide("DISPLAY").as_ptr(), dd.DeviceName.as_ptr(), null(), null());
            if !dc.is_null() {
                f(dd.DeviceName, dc);
                DeleteDC(dc);
            }
        }
    }
}

/// Try the requested ramp, then back off to the strongest reported successful ramp if rejected.
fn apply_ramp(base: &Ramp, k: u32, write: &mut impl FnMut(&GammaRamp) -> bool) -> Option<GammaRamp> {
    let r = calibrated(base, &ramp(k));
    if write(&r) {
        return Some(r);
    }
    if k == 0 {
        return None;
    }
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..7 {
        let mid = (lo + hi) / 2.0;
        if write(&calibrated(base, &ramp_toward(k, mid))) { lo = mid } else { hi = mid }
    }
    let accepted = calibrated(base, &ramp_toward(k, lo));
    write(&accepted).then_some(accepted)
}

#[derive(Default)]
struct DisplayRamp {
    /// the calibration read before the filter; none = neutral
    base: Option<Ramp>,
    kelvin: Option<u32>,
    written: Option<GammaRamp>,
    shown: Option<GammaRamp>,
    attempted: Duration,
}

impl DisplayRamp {
    fn update(&mut self, k: u32, now: Duration, mut read: impl FnMut() -> Option<GammaRamp>, mut write: impl FnMut(&GammaRamp) -> bool) {
        let before = read();
        let changed = self.kelvin != Some(k);
        if !changed {
            let retry = now.saturating_sub(self.attempted) >= Duration::from_secs(3);
            let needs_write = if self.written.is_none() {
                retry // If the driver rejected even neutral, retry at the slow cadence.
            } else {
                match (self.shown, before) {
                    (Some(shown), Some(current)) => shown != current,
                    _ => retry,
                }
            };
            if !needs_write {
                return;
            }
            if let Some(r) = &self.written {
                if write(r) {
                    self.shown = confirmed_ramp(before, read(), r);
                    self.attempted = now;
                    return;
                }
            }
        }
        self.kelvin = Some(k);
        self.attempted = now;
        self.written = apply_ramp(&self.base.unwrap_or_else(neutral), k, &mut write);
        self.shown = self.written.as_ref().and_then(|r| confirmed_ramp(before, read(), r));
    }
}

/// A successful setter can silently leave the prior ramp unchanged. Accept a
/// changed readback (the driver may round it) or an exact match, but retry
/// an unconfirmed write at the slow cadence.
fn confirmed_ramp(before: Option<GammaRamp>, after: Option<GammaRamp>, requested: &GammaRamp) -> Option<GammaRamp> {
    after.filter(|shown| shown == requested || before.is_some_and(|previous| previous != *shown))
}

/// The helper process keeps the filter on, using remembered ramps to recover after resets without visibly probing
/// again. It leaves with normal colours when the setting is turned off. A second copy exits at once.
pub fn night_helper() {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    unsafe {
        let m = CreateMutexW(null(), 0, wide("WinRustNightLight").as_ptr());
        if m.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
    }
    use std::collections::BTreeMap;
    use windows_sys::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};
    let start = std::time::Instant::now();
    let mut displays = BTreeMap::<DisplayName, DisplayRamp>::new();
    let mut base = Base::load();
    loop {
        let k = night_kelvin();
        let now = start.elapsed();
        let mut connected = Vec::new();
        each_display(|name, dc| {
            connected.push(name);
            displays.entry(name).or_insert_with(|| DisplayRamp { base: Some(base.of(&name, dc)), ..Default::default() }).update(
                k,
                now,
                || unsafe {
                    let mut r = [[0u16; 256]; 3];
                    (GetDeviceGammaRamp(dc, r.as_mut_ptr() as _) != 0).then_some(r)
                },
                |r| unsafe { SetDeviceGammaRamp(dc, r.as_ptr() as _) != 0 },
            );
        });
        displays.retain(|name, _| connected.contains(name));
        if k == 0 {
            // the calibration is back on screen: the next start reads it again
            let _ = Base::file().map(std::fs::remove_file);
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod night_ramp_tests {
    use super::*;
    use std::cell::RefCell;

    struct Driver {
        current: GammaRamp,
        minimum_blue: u16,
        readable: bool,
        ignores_writes: bool,
        writes: Vec<GammaRamp>,
    }

    impl Driver {
        fn new(minimum_blue: u16, readable: bool) -> Self {
            Self { current: ramp(0), minimum_blue, readable, ignores_writes: false, writes: vec![] }
        }

        fn tick(driver: &RefCell<Self>, state: &mut DisplayRamp, k: u32, elapsed_ms: u64) {
            state.update(
                k,
                Duration::from_millis(elapsed_ms),
                || {
                    let d = driver.borrow();
                    d.readable.then_some(d.current)
                },
                |r| {
                    let mut d = driver.borrow_mut();
                    d.writes.push(*r);
                    if r[2][255] < d.minimum_blue {
                        return false;
                    }
                    if d.ignores_writes {
                        return true;
                    }
                    d.current = *r;
                    // Some drivers round the value they accepted.
                    d.current[2][255] &= !1;
                    true
                },
            );
        }
    }

    #[test]
    fn stable_readable_display_does_not_spend_each_tick_probing_and_resets_reuse_one_write() {
        let driver = RefCell::new(Driver::new(32859, true));
        let mut state = DisplayRamp::default();
        Driver::tick(&driver, &mut state, 2500, 0);
        assert_eq!(driver.borrow().writes.len(), 9);
        assert_eq!([driver.borrow().current[1][255], driver.borrow().current[2][255]], [48584, 32860]);
        let cached = state.written.unwrap();
        driver.borrow_mut().writes.clear();
        for elapsed_ms in (250..=30_000).step_by(250) {
            Driver::tick(&driver, &mut state, 2500, elapsed_ms);
        }
        assert!(driver.borrow().writes.is_empty());
        driver.borrow_mut().current = ramp(0);
        Driver::tick(&driver, &mut state, 2500, 30_250);
        assert_eq!(driver.borrow().writes.as_slice(), &[cached]);
    }

    #[test]
    fn unreadable_display_retries_the_cached_ramp_and_does_not_touch_a_readable_neighbor() {
        let left = RefCell::new(Driver::new(32859, true));
        let right = RefCell::new(Driver::new(32859, false));
        let (mut l, mut r) = (DisplayRamp::default(), DisplayRamp::default());
        Driver::tick(&left, &mut l, 2500, 0);
        Driver::tick(&right, &mut r, 2500, 0);
        left.borrow_mut().writes.clear();
        right.borrow_mut().writes.clear();
        Driver::tick(&left, &mut l, 2500, 2999);
        Driver::tick(&right, &mut r, 2500, 2999);
        assert!(right.borrow().writes.is_empty());
        Driver::tick(&left, &mut l, 2500, 3000);
        Driver::tick(&right, &mut r, 2500, 3000);
        assert!(left.borrow().writes.is_empty());
        assert_eq!(right.borrow().writes.as_slice(), &[r.written.unwrap()]);
    }

    #[test]
    fn silent_success_uses_slow_cached_retry_until_readback_confirms_the_change() {
        let driver = RefCell::new(Driver::new(32859, true));
        driver.borrow_mut().ignores_writes = true;
        let mut state = DisplayRamp::default();
        Driver::tick(&driver, &mut state, 2500, 0);
        let cached = state.written.unwrap();
        assert!(state.shown.is_none());
        driver.borrow_mut().writes.clear();
        for elapsed in (250..3000).step_by(250) {
            Driver::tick(&driver, &mut state, 2500, elapsed);
        }
        assert!(driver.borrow().writes.is_empty());
        Driver::tick(&driver, &mut state, 2500, 3000);
        assert_eq!(driver.borrow().writes.as_slice(), &[cached]);
        assert!(state.shown.is_none());
        driver.borrow_mut().ignores_writes = false;
        Driver::tick(&driver, &mut state, 2500, 6000);
        assert_eq!(driver.borrow().writes.as_slice(), &[cached, cached]);
        assert_eq!(state.shown, Some(driver.borrow().current));
        Driver::tick(&driver, &mut state, 2500, 9000);
        assert_eq!(driver.borrow().writes.as_slice(), &[cached, cached]);
    }

    #[test]
    fn rejected_cached_ramp_is_reprobed_and_strength_changes_use_fresh_ramps() {
        let driver = RefCell::new(Driver::new(32859, true));
        let mut state = DisplayRamp::default();
        Driver::tick(&driver, &mut state, 2500, 0);
        {
            let mut d = driver.borrow_mut();
            d.minimum_blue = 40_000;
            d.current = ramp(0);
            d.writes.clear();
        }
        Driver::tick(&driver, &mut state, 2500, 250);
        assert_eq!(driver.borrow().writes.len(), 10);
        assert!(state.written.unwrap()[2][255] >= 40_000);
        driver.borrow_mut().writes.clear();
        Driver::tick(&driver, &mut state, 5500, 500);
        Driver::tick(&driver, &mut state, 0, 750);
        assert_eq!(driver.borrow().writes.as_slice(), &[ramp(5500), ramp(0)]);
    }
}

// ---- installed programs ----

#[derive(Clone)]
pub struct App {
    pub name: String,
    pub search_name: String,
    pub version: String,
    pub uninstall: String,
    pub date: String, // "YYYYMMDD", empty when the program did not say
    pub kb: u32,
    /// (file, index) of the program's icon, as Windows' own list finds it; None: the generic program icon.
    pub icon: Option<(String, i32)>,
}

/// `%NAME%` replaced by the environment variable; an unknown one is left as it is.
fn expand(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(a) = rest.find('%') {
        let Some(b) = rest[a + 1..].find('%') else { break };
        let name = &rest[a + 1..a + 1 + b];
        match std::env::var(name) {
            Ok(v) if !name.is_empty() => {
                out.push_str(&rest[..a]);
                out.push_str(&v);
            }
            _ => out.push_str(&rest[..a + 2 + b]),
        }
        rest = &rest[a + 2 + b..];
    }
    out.push_str(rest);
    out
}

/// "path,index" split at a trailing integer; a comma inside a folder name is no index.
fn split_index(s: &str) -> (&str, &str) {
    match s.rsplit_once(',') {
        Some((p, i)) if i.trim().parse::<i32>().is_ok() => (p, i),
        _ => (s, ""),
    }
}

/// A DisplayIcon or ProductIcon value: a path, quoted or not, optionally followed by ",index" (negative: a resource id),
/// also written with the index inside the quotes.
pub fn icon_spec(s: &str) -> Option<(String, i32)> {
    let s = s.trim();
    let (path, rest) = if let Some(q) = s.strip_prefix('"') {
        let end = q.find('"')?;
        let after = q[end + 1..].trim().trim_start_matches(',');
        if after.trim().is_empty() { split_index(&q[..end]) } else { (&q[..end], after) }
    } else {
        split_index(s)
    };
    let index = rest.trim().parse().unwrap_or(0);
    let path = expand(path.trim());
    (!path.is_empty()).then_some((path, index))
}

/// The exe an uninstall command starts, unless it is a generic host (msiexec, rundll32 ...) whose icon says nothing.
pub fn uninstaller_exe(cmd: &str) -> Option<String> {
    let c = cmd.trim();
    let exe = if let Some(q) = c.strip_prefix('"') {
        &q[..q.find('"')?]
    } else {
        &c[..c.to_ascii_lowercase().find(".exe")? + 4]
    };
    let name = Path::new(exe).file_name()?.to_string_lossy().to_ascii_lowercase();
    if ["msiexec.exe", "rundll32.exe", "cmd.exe", "powershell.exe", "wscript.exe", "cscript.exe"].contains(&name.as_str()) {
        return None;
    }
    Some(expand(exe))
}

/// Windows Installer's packed form of a product code ({GUID}): the key name under Installer\Products.
pub fn packed_guid(code: &str) -> Option<String> {
    let h: Vec<char> = code.trim_start_matches('{').trim_end_matches('}').chars().filter(|&c| c != '-').collect();
    if h.len() != 32 || !h.iter().all(char::is_ascii_hexdigit) || code.len() != 38 {
        return None;
    }
    let mut s: String = [0..8, 8..12, 12..16].into_iter().flat_map(|r| h[r].iter().rev().copied().collect::<Vec<_>>()).collect();
    for i in (16..32).step_by(2) {
        s.push(h[i + 1]);
        s.push(h[i]);
    }
    Some(s.to_ascii_uppercase())
}

/// The icon Windows' list shows: DisplayIcon, else the icon an MSI package registered, else the uninstaller's own.
fn app_icon(root: HKEY, key: &str, sub: &str, cmd: &str) -> Option<(String, i32)> {
    let msi = || {
        let p = packed_guid(sub)?;
        sys::string_long(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\Installer\Products\{p}"), "ProductIcon")
            .or_else(|| sys::string_long(HKEY_CURRENT_USER, &format!(r"Software\Microsoft\Installer\Products\{p}"), "ProductIcon"))
    };
    // a source whose file is missing gives way to the next one; network paths are skipped, so that drawing the list
    // never waits for a share that is offline
    let usable = |(f, i): (String, i32)| (!f.starts_with(r"\\") && Path::new(&f).is_file()).then_some((f, i));
    sys::string_long(root, key, "DisplayIcon")
        .and_then(|s| icon_spec(&s))
        .and_then(usable)
        .or_else(|| msi().and_then(|s| icon_spec(&s)).and_then(usable))
        .or_else(|| uninstaller_exe(cmd).map(|e| (e, 0)).and_then(usable))
}

/// The programs of the classic list (HKLM 64/32-bit and HKCU), by name; components and updates are left out.
pub fn programs() -> Vec<App> {
    use windows_sys::Win32::System::Registry::{KEY_QUERY_VALUE, RegCloseKey, RegOpenKeyExW};
    // Read all fields through one handle per program, including early exits for hidden entries.
    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) { unsafe { RegCloseKey(self.0) }; }
    }
    let base = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
    let wow = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
    let mut out: Vec<App> = vec![];
    for (root, path) in [(HKEY_LOCAL_MACHINE, base), (HKEY_LOCAL_MACHINE, wow), (HKEY_CURRENT_USER, base)] {
        for sub in sys::subkeys(root, path) {
            let mut h = null_mut();
            let path = wide(&format!(r"{path}\{sub}"));
            if unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, KEY_QUERY_VALUE, &mut h) } != ERROR_SUCCESS { continue; }
            let key = Key(h);
            let Some(name) = sys::string_long(key.0, "", "DisplayName").filter(|n| !n.trim().is_empty()) else { continue };
            let Some(cmd) = sys::string_long(key.0, "", "UninstallString").filter(|c| !c.trim().is_empty()) else { continue };
            if sys::dword(key.0, "", "SystemComponent") == Some(1) || sys::string_long(key.0, "", "ParentKeyName").is_some() {
                continue;
            }
            if !out.iter().any(|a| a.name == name) {
                let icon = app_icon(key.0, "", &sub, &cmd);
                out.push(App { date: sys::string(key.0, "", "InstallDate").unwrap_or_default(), kb: sys::dword(key.0, "", "EstimatedSize").unwrap_or(0), version: sys::string_long(key.0, "", "DisplayVersion").unwrap_or_default(), search_name: name.to_lowercase(), name, uninstall: cmd, icon });
            }
        }
    }
    out.sort_by(|a, b| a.search_name.cmp(&b.search_name));
    out
}

/// Starts a program's own uninstaller (the command line it registered, as Windows' own list does).
pub fn uninstall(cmd: &str) -> bool {
    use windows_sys::Win32::System::Threading::*;
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let mut line = wide(cmd);
        if CreateProcessW(null(), line.as_mut_ptr(), null(), null(), 0, 0, null(), null(), &si, &mut pi) == 0 {
            return false;
        }
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_and_pac_addresses_are_checked() {
        assert!(valid_proxy("") && valid_proxy("proxy.corp:8080") && valid_proxy("http=a:1;https=b:2"));
        assert!(!valid_proxy("a b") && !valid_proxy("a\"b"));
        assert!(valid_pac("") && valid_pac("http://x/proxy.pac") && valid_pac("FILE://C:/p.pac"));
        assert!(!valid_pac("ftp://x") && !valid_pac("proxy.pac"));
    }

    #[test]
    fn night_light_keeps_the_calibration() {
        let mut r = neutral();
        r[2][255] = 60000;
        assert_eq!(calibrated(&r, &ramp(0))[2][255], 60000);
        assert!(calibrated(&r, &ramp(2500))[2][255] < 60000);
        let back = Base::parse(&Base(vec![([7; 32], r)]).bytes());
        assert!(back.0 == vec![([7; 32], r)]);
    }

    #[test]
    fn warmer_light_cuts_blue_first() {
        let (w, n) = (gains(6500), gains(3600));
        assert!(w.iter().all(|&g| g > 0.95));
        assert!(n[0] > 0.99 && n[2] < n[1] && n[1] < n[0] && n[2] > 0.4); // never so dark that Windows refuses the ramp
        let r = ramp(3600);
        assert_eq!(r[0][0], 0);
        assert_eq!(r[0][255], 65535);
        assert!(r[2][255] < r[0][255]);
        assert_eq!(ramp(0)[2][255], 65535);
        // part of the way: between neutral and the full filter
        let (full, half) = (ramp(2500)[2][255], ramp_toward(2500, 0.5)[2][255]);
        assert!(full < half && half < 65535);
        assert_eq!(ramp_toward(2500, 0.0)[2][255], 65535);
        assert_eq!(ramp_toward(2500, 1.0), ramp(2500));
    }

    #[test]
    fn cleaning_removes_old_files_and_empty_folders_and_counts_them() {
        let d = std::env::temp_dir().join(format!("rs-clean-test-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub/deeper")).unwrap();
        std::fs::write(d.join("a.tmp"), [0u8; 10]).unwrap();
        std::fs::write(d.join("sub/deeper/b.tmp"), [0u8; 5]).unwrap();
        assert_eq!(dir_bytes(&d, Duration::from_secs(3600)), 0); // too new for a real clean
        assert_eq!(dir_bytes(&d, Duration::ZERO), 15);
        assert_eq!(clean_dir(&d, Duration::ZERO), (15, 2));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        std::fs::remove_dir(&d).unwrap();
    }

    #[test]
    fn program_icons_are_read_like_windows_list() {
        let s = |p: &str, i| Some((p.to_string(), i));
        assert_eq!(icon_spec(r"C:\Apps\a.exe"), s(r"C:\Apps\a.exe", 0));
        assert_eq!(icon_spec(r"C:\Apps\a.exe,3"), s(r"C:\Apps\a.exe", 3));
        assert_eq!(icon_spec(r#""C:\Program Files\b\b.exe",-101"#), s(r"C:\Program Files\b\b.exe", -101));
        assert_eq!(icon_spec(r#""C:\Program Files\b\b.ico""#), s(r"C:\Program Files\b\b.ico", 0));
        assert_eq!(icon_spec(r"C:\a,b\c.ico"), s(r"C:\a,b\c.ico", 0)); // a comma in a folder name is no index
        assert_eq!(icon_spec(r"%RS_ICON_TEST_UNSET%\x.ico"), s(r"%RS_ICON_TEST_UNSET%\x.ico", 0));
        assert_eq!(icon_spec(r#""C:\Apps\a.exe,2""#), s(r"C:\Apps\a.exe", 2)); // the index inside the quotes
        assert_eq!(icon_spec("  "), None);
        assert!(!expand("%SystemRoot%").contains('%'));
    }

    #[test]
    fn the_uninstaller_icon_is_used_only_for_its_own_exe() {
        assert_eq!(uninstaller_exe(r#""C:\Program Files\EqualizerAPO\Uninstall.exe""#).as_deref(), Some(r"C:\Program Files\EqualizerAPO\Uninstall.exe"));
        assert_eq!(uninstaller_exe(r"C:\Apps\x\unins000.EXE /SILENT").as_deref(), Some(r"C:\Apps\x\unins000.EXE"));
        assert_eq!(uninstaller_exe("MsiExec.exe /X{1D8E6291-B0D5-35EC-8441-6616F567A0F7}"), None);
        assert_eq!(uninstaller_exe(r"rundll32.exe C:\x.dll,Uninstall"), None);
        assert_eq!(uninstaller_exe("uninstall"), None);
    }

    #[test]
    fn msi_product_codes_pack_like_windows_installer() {
        assert_eq!(packed_guid("{90120000-0030-0000-0000-0000000FF1CE}").as_deref(), Some("00002109030000000000000000F01FEC"));
        assert_eq!(packed_guid("WinRust"), None);
        assert_eq!(packed_guid("{90120000-0030-0000-0000-0000000FF1C}"), None);
    }
}

#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore] // prints this machine's VPNs, programs and proxy: cargo test -p rust-settings live -- --ignored --nocapture
    fn print_system() {
        println!("vpns: {:?}", vpns());
        println!("proxy: {} | pac: {}", proxy_text(), pac_text());
        println!("programs: {}", programs().len());
        println!("bin: {} bytes, night: {}", bin_bytes(), night_text());
    }
}

#[cfg(test)]
mod bin_tests {
    use super::*;

    #[test]
    fn measure_runs_once_and_does_not_overwrite_emptied_bin() {
        let slot = AtomicU64::new(BIN_UNSET);
        assert!(begin_bin(&slot));
        assert!(!begin_bin(&slot), "already measuring");
        assert!(finish_bin(&slot, 4096));
        assert_eq!(slot.load(Relaxed), 4096);
        assert!(!begin_bin(&slot), "already cached");

        // emptying while a slow query is in flight wins over the stale result
        let raced = AtomicU64::new(BIN_UNSET);
        assert!(begin_bin(&raced));
        raced.store(0, Relaxed);
        assert!(!finish_bin(&raced, 999_999));
        assert_eq!(raced.load(Relaxed), 0);
        assert!(!begin_bin(&raced), "emptied bin stays cached at 0");
    }

    #[test]
    fn bin_label_matches_sentinel_and_size_states() {
        assert_eq!(format_bin(BIN_UNSET), "считаю…");
        assert_eq!(format_bin(BIN_BUSY), "считаю…");
        assert_eq!(format_bin(0), "пуста");
        assert_eq!(format_bin(2048), crate::power::size(2048));
    }
}
