//! The UI style shared by the WinRust programs: %ProgramData%\WinRust\style.txt holds its name (the topbar settings window writes it).
//! Programs re-read it at most once a second and repaint at once on the broadcast `set_style` sends (`msg()`).
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, PostMessageW, RegisterWindowMessageW};

mod windows_looks;
pub use windows_looks::{WindowsLooks, following_windows, refresh_windows_look, set_windows_looks, windows_looks};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Normal,
    Terminal, // monospace, green on black, square corners
    Dock,     // the bar is a floating pill in the middle
    Tiling,   // a thin status strip at the top, windows side by side
    Road,     // "White road": light ivory, faint triangles in the background
    Ruby,     // deep ruby, a smooth glossy gradient
    Win98,    // BETA: classic grey, navy accent, square corners, Tahoma
    Win7,     // BETA: Aero-like glass blue
    Win11Light,
    Win11Dark,
    Mac,      // Oxid: a Liquid Glass dock hugging its icons, glass menus, Inter type
}

pub const ALL: [Style; 11] = [Style::Normal, Style::Terminal, Style::Dock, Style::Tiling, Style::Road, Style::Ruby, Style::Win98, Style::Win7, Style::Win11Light, Style::Win11Dark, Style::Mac];
pub const OPACITIES: [u8; 6] = [100, 85, 70, 55, 40, 0];
pub const ICON_SIZES: [u8; 6] = [50, 60, 70, 80, 90, 100];
pub const SIDES: [Side; 4] = [Side::Bottom, Side::Top, Side::Left, Side::Right];
pub const AUTOHIDES: [AutoHide; 3] = [AutoHide::Off, AutoHide::Smart, AutoHide::Always];

/// Every shared file under %ProgramData%\WinRust that non-elevated settings apps may update.
pub const SHARED_FILES: &[&str] = &[
    "style.txt", "colors.txt", "side.txt", "autohide.txt", "bar-size.txt", "icon-size.txt",
    "bar-opacity.txt", "align-left.txt", "start-left.txt", "floating.txt", "themes.txt",
    "lang.txt", "glass.txt", "dock-apps.txt", "oxid-welcome.txt", "icons.txt",
    "windows-looks.txt", "tray-all.txt", "alttab-monitor.txt", "ui-font.txt",
];

/// %ProgramData%\WinRust, where shared look and bar settings live.
pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("ProgramData").map(|p| PathBuf::from(p).join("WinRust"))
}

/// %ProgramData%\WinRust\`name`.
pub fn data_file(name: &str) -> Option<PathBuf> {
    data_dir().map(|d| d.join(name))
}

fn read_file_in(dir: Option<&Path>, name: &str) -> Option<String> {
    std::fs::read_to_string(dir?.join(name)).ok()
}

pub(crate) fn read_file(name: &str) -> Option<String> {
    read_file_in(data_dir().as_deref(), name)
}

#[cfg(windows)]
fn replace_preserving_acl(target: &Path, tmp: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
    let to_wide = |p: &Path| -> Vec<u16> {
        p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    };
    let t = to_wide(target);
    let r = to_wide(tmp);
    let ok = unsafe {
        ReplaceFileW(
            t.as_ptr(),
            r.as_ptr(),
            std::ptr::null(),
            REPLACEFILE_IGNORE_MERGE_ERRORS,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(windows)]
fn keep_tmp_on_replace_error(err: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_UNABLE_TO_MOVE_REPLACEMENT, ERROR_UNABLE_TO_MOVE_REPLACEMENT_2};
    // With lpBackupFileName = null, 1176 leaves tmp as the only copy and 1177 leaves the original under a temp name.
    matches!(err.raw_os_error().map(|c| c as u32), Some(ERROR_UNABLE_TO_MOVE_REPLACEMENT | ERROR_UNABLE_TO_MOVE_REPLACEMENT_2))
}

fn write_tmp(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    use std::io::Write;
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), SEQ.fetch_add(1, Relaxed)));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    if let Err(e) = f.write_all(bytes) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(tmp)
}

fn rename_or_cleanup(tmp: &Path, target: &Path) -> io::Result<()> {
    let res = std::fs::rename(tmp, target);
    if res.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    res
}

/// Writes `text` to `dir/name` via a unique sibling temp file and replaces it atomically with `rename`.
pub(crate) fn write_atomic(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = write_tmp(dir, name, text.as_bytes())?;
    rename_or_cleanup(&tmp, &dir.join(name))
}

fn write_file_in(dir: Option<&Path>, name: &str, text: &str) -> io::Result<()> {
    let dir = dir.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ProgramData"))?;
    std::fs::create_dir_all(dir)?;
    let target = dir.join(name);
    let res = write_tmp(dir, name, text.as_bytes()).and_then(|tmp| {
        #[cfg(windows)]
        {
            // Preserve the target file's existing per-file ACL when replacing a shared file.
            match replace_preserving_acl(&target, &tmp) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => rename_or_cleanup(&tmp, &target),
                Err(e) => {
                    if !keep_tmp_on_replace_error(&e) {
                        let _ = std::fs::remove_file(&tmp);
                    }
                    Err(e)
                }
            }
        }
        #[cfg(not(windows))]
        rename_or_cleanup(&tmp, &target)
    });
    match res {
        Ok(()) => Ok(()),
        // Non-elevated settings apps may have ACL write access to an existing shared file without directory-create permission.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => std::fs::write(&target, text),
        Err(e) => Err(e),
    }
}

pub(crate) fn write_file(name: &str, text: &str) -> io::Result<()> {
    write_file_in(data_dir().as_deref(), name, text)
}

fn is_writable_in(dir: Option<&Path>, name: &str) -> bool {
    let Some(path) = dir.map(|d| d.join(name)) else { return false };
    !path.exists() || std::fs::OpenOptions::new().append(true).open(&path).is_ok()
}

/// True when `name` under %ProgramData%\WinRust does not exist yet or can be opened for writing.
pub fn is_writable(name: &str) -> bool {
    is_writable_in(data_dir().as_deref(), name)
}

impl Style {
    pub fn name(self) -> &'static str {
        match self {
            Style::Normal => "normal",
            Style::Terminal => "terminal",
            Style::Dock => "dock",
            Style::Tiling => "tiling",
            Style::Road => "road",
            Style::Ruby => "ruby",
            Style::Win98 => "win98",
            Style::Win7 => "win7",
            Style::Win11Light => "win11-light",
            Style::Win11Dark => "win11-dark",
            Style::Mac => "oxid",
        }
    }
    /// The name the user sees.
    pub fn title(self) -> &'static str {
        match self {
            Style::Normal => crate::t!("Обычный", "Normal", ja: "通常", pt: "Normal", zh: "正常", tw: "標準", ko: "기본"),
            Style::Terminal => crate::t!("Терминал", "Terminal", ja: "ターミナル", pt: "Terminal", zh: "终端", tw: "終端機", ko: "터미널"),
            Style::Dock => crate::t!("Плавающий док", "Floating dock", ja: "フローティング ドック", pt: "Dock flutuante", zh: "悬浮停靠", es: "Dock flotante", de: "Schwebendes Dock", fr: "Dock flottant", tr: "Yüzen dock", tw: "懸浮停靠列", ko: "플로팅 도크"),
            Style::Tiling => crate::t!("Тайлинг", "Tiling", ja: "タイル表示", pt: "Lado a lado", zh: "平铺", es: "Mosaico", de: "Kacheln", fr: "Mosaïque", tr: "Döşeme", tw: "並排", ko: "창 타일링"),
            Style::Road => crate::t!("Белая дорога", "White road", ja: "白い道", pt: "Estrada branca", zh: "白色道路", es: "Camino blanco", de: "Weiße Straße", fr: "Route blanche", tr: "Beyaz yol", tw: "白色道路", ko: "화이트 로드"),
            Style::Ruby => crate::t!("Рубин", "Ruby", ja: "ルビー", pt: "Rubi", zh: "红宝石", es: "Rubí", de: "Rubin", fr: "Rubis", tr: "Yakut", tw: "紅寶石", ko: "루비"),
            Style::Win98 => "Windows 98",
            Style::Win7 => "Windows 7",
            Style::Win11Light => crate::t!("Windows 11 (светлая)", "Windows 11 Light", ja: "Windows 11 ライト", pt: "Windows 11 claro", zh: "Windows 11 浅色", tw: "Windows 11 淺色"),
            Style::Win11Dark => crate::t!("Windows 11 (тёмная)", "Windows 11 Dark", ja: "Windows 11 ダーク", pt: "Windows 11 escuro", zh: "Windows 11 深色", tw: "Windows 11 深色"),
            Style::Mac => "Oxid",
        }
    }
    /// Unknown or empty text (no file yet, a hand edit) is the normal style.
    pub fn parse(s: &str) -> Style {
        if s.trim().eq_ignore_ascii_case("macos") {
            return Style::Mac; // what Oxid was called before it had a name
        }
        ALL.into_iter().find(|v| v.name().eq_ignore_ascii_case(s.trim())).unwrap_or(Style::Normal)
    }
    /// Square corners everywhere.
    // only the terminal keeps the monospace, square look; tiling uses the same sans and rounded shapes as the rest
    pub fn square(self) -> bool {
        matches!(self, Style::Terminal | Style::Win98)
    }
    /// Still unfinished: the menu marks it with a red BETA.
    pub fn beta(self) -> bool {
        matches!(self, Style::Win98 | Style::Win7 | Style::Mac)
    }
    /// Frosted glass: the bar and its panels blur what is behind them (DWM acrylic), drawn on black that DWM keys out.
    pub fn glass(self) -> bool {
        self == Style::Mac
    }
    pub fn mono(self) -> bool {
        self == Style::Terminal
    }
    /// Dark text on a light background.
    pub fn light(self) -> bool {
        matches!(self, Style::Road | Style::Win98 | Style::Win11Light) || (self == Style::Mac && mac_light())
    }
}

static CUR: AtomicU8 = AtomicU8::new(u8::MAX); // index into ALL; MAX = not read yet
static READ_AT: AtomicU64 = AtomicU64::new(0); // when the file was last read, ms since the epoch

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn store(s: Style) {
    CUR.store(ALL.iter().position(|&v| v == s).unwrap_or(0) as u8, Relaxed);
    READ_AT.store(now_ms().max(1), Relaxed);
}

/// A 0/1 switch in %ProgramData%\WinRust\<file>, read again at most once a second. No file = the caller's default.
struct Flag {
    file: &'static str,
    val: AtomicU8, // 0 off, 1 on, MAX not read yet
    at: AtomicU64,
}

impl Flag {
    const fn new(file: &'static str) -> Flag {
        Flag { file, val: AtomicU8::new(u8::MAX), at: AtomicU64::new(0) }
    }
    fn get_in(&self, dir: Option<&Path>, default: impl FnOnce() -> bool) -> bool {
        if self.val.load(Relaxed) == u8::MAX || now_ms().saturating_sub(self.at.load(Relaxed)) > 1000 {
            let on = read_file_in(dir, self.file).map_or_else(default, |s| s.trim() == "1");
            self.val.store(on as u8, Relaxed);
            self.at.store(now_ms().max(1), Relaxed);
        }
        self.val.load(Relaxed) == 1
    }
    fn get(&self, default: impl FnOnce() -> bool) -> bool {
        self.get_in(data_dir().as_deref(), default)
    }
    fn set_in(&self, dir: Option<&Path>, on: bool) -> io::Result<()> {
        write_file_in(dir, self.file, if on { "1" } else { "0" })?;
        self.val.store(on as u8, Relaxed);
        self.at.store(now_ms().max(1), Relaxed);
        Ok(())
    }
    fn set(&self, on: bool) -> io::Result<()> {
        self.set_in(data_dir().as_deref(), on)
    }
    fn invalidate(&self) {
        self.val.store(u8::MAX, Relaxed);
        self.at.store(0, Relaxed);
    }
    /// Back to the default: the file goes, the next `get` asks the default again.
    fn clear(&self) {
        self.invalidate();
        if let Some(f) = data_file(self.file) {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// A small integer setting in %ProgramData%\WinRust\<file>, read again at most once a second.
struct CachedU8 {
    file: &'static str,
    val: AtomicU8,
    at: AtomicU64,
}

impl CachedU8 {
    const fn new(file: &'static str, init: u8) -> CachedU8 {
        CachedU8 { file, val: AtomicU8::new(init), at: AtomicU64::new(0) }
    }
    fn get_in(&self, dir: Option<&Path>, parse: impl FnOnce(Option<String>) -> u8) -> u8 {
        if self.at.load(Relaxed) == 0 || now_ms().saturating_sub(self.at.load(Relaxed)) > 1000 {
            self.val.store(parse(read_file_in(dir, self.file)), Relaxed);
            self.at.store(now_ms().max(1), Relaxed);
        }
        self.val.load(Relaxed)
    }
    fn get(&self, parse: impl FnOnce(Option<String>) -> u8) -> u8 {
        self.get_in(data_dir().as_deref(), parse)
    }
    fn set_in(&self, dir: Option<&Path>, val: u8, text: &str) -> io::Result<()> {
        write_file_in(dir, self.file, text)?;
        self.val.store(val, Relaxed);
        self.at.store(now_ms().max(1), Relaxed);
        Ok(())
    }
    fn set(&self, val: u8, text: &str) -> io::Result<()> {
        self.set_in(data_dir().as_deref(), val, text)
    }
    fn invalidate(&self) {
        self.at.store(0, Relaxed);
    }
}

/// A structured setting in %ProgramData%\WinRust\<file>, read again at most once a second.
struct Cached<T> {
    file: &'static str,
    val: std::sync::Mutex<T>,
    at: AtomicU64,
}

impl<T: Clone> Cached<T> {
    const fn new(file: &'static str, init: T) -> Cached<T> {
        Cached { file, val: std::sync::Mutex::new(init), at: AtomicU64::new(0) }
    }
    fn get_in(&self, dir: Option<&Path>, parse: impl FnOnce(Option<&str>) -> T) -> T {
        let mut slot = self.val.lock().unwrap_or_else(|e| e.into_inner());
        let at = self.at.load(Relaxed);
        if at == 0 || now_ms().saturating_sub(at) > 1000 {
            *slot = parse(read_file_in(dir, self.file).as_deref());
            self.at.store(now_ms().max(1), Relaxed);
        }
        slot.clone()
    }
    fn get(&self, parse: impl FnOnce(Option<&str>) -> T) -> T {
        self.get_in(data_dir().as_deref(), parse)
    }
    fn store(&self, val: T) {
        *self.val.lock().unwrap_or_else(|e| e.into_inner()) = val;
        self.at.store(now_ms().max(1), Relaxed);
    }
    fn invalidate(&self) {
        self.at.store(0, Relaxed);
    }
}

/// Reads the file again now (on the "style changed" broadcast).
pub fn reload() {
    // another program changed something: every cached value is read again, not after its second
    for f in [&FLOATING, &ALIGN_LEFT, &TRAY_ALL, &START_LEFT, &ALTTAB_MON] {
        f.invalidate();
    }
    for c in [&HIDE, &SIDE, &SIZE, &ICON_SIZE, &OPACITY] {
        c.invalidate();
    }
    GLASS.invalidate();
    DOCK_APPS.invalidate();
    COLORS.invalidate();
    CUSTOM_FONT.invalidate();
    *WINDOWS_FACE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    reload_manual_style();
    if windows_looks::reload() {
        COLORS.invalidate();
        OPACITY.invalidate();
    }
}

fn reload_manual_style() {
    crate::reload_lang(); // the same broadcast also announces a language switch
    // WINRUST_STYLE overrides the file for this process only (to look at a style without switching every window)
    let name = std::env::var("WINRUST_STYLE").ok().or_else(|| read_file("style.txt"));
    store(Style::parse(&name.unwrap_or_default()));
}

/// The current style. The file is read again at most once a second, so a program that missed the broadcast still follows.
pub fn style() -> Style {
    if let Some(look) = windows_looks::active() { return look.style; }
    if CUR.load(Relaxed) == u8::MAX || now_ms().saturating_sub(READ_AT.load(Relaxed)) > 1000 {
        reload_manual_style();
    }
    ALL[CUR.load(Relaxed) as usize % ALL.len()]
}

/// Switches this process, writes the choice and tells the other WinRust windows to repaint in it.
pub fn try_set_style(s: Style) -> io::Result<()> {
    write_file("style.txt", s.name())?;
    windows_looks::clear();
    store(s);
    broadcast();
    Ok(())
}

pub fn set_style(s: Style) {
    let _ = try_set_style(s);
}

/// Notify windows after the effective look changes.
pub fn broadcast() {
    unsafe { PostMessageW(HWND_BROADCAST, msg(), 0, 0) };
}

/// The bar hides when the pointer is away and comes back at the screen edge: never, only while the window in front
/// is in its way, or always (#458). autohide.txt holds 0, 2 or 1.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AutoHide {
    Off,
    Always,
    Smart,
}

static HIDE: CachedU8 = CachedU8::new("autohide.txt", 0);

/// Re-read once a second.
pub fn autohide_mode() -> AutoHide {
    match HIDE.get(|s| s.and_then(|s| s.trim().parse().ok()).unwrap_or(0)) {
        1 => AutoHide::Always,
        2 => AutoHide::Smart,
        _ => AutoHide::Off,
    }
}

/// The bar may hide, so it reserves no strip of the screen.
pub fn autohide() -> bool {
    autohide_mode() != AutoHide::Off
}

pub fn try_set_autohide_mode(m: AutoHide) -> io::Result<()> {
    HIDE.set(m as u8, &(m as u8).to_string())
}

pub fn set_autohide_mode(m: AutoHide) {
    let _ = try_set_autohide_mode(m);
}

static FLOATING: Flag = Flag::new("floating.txt");

/// Whether non-Dock bars use the floating appearance. Re-read once a second.
pub fn floating() -> bool {
    FLOATING.get(|| false)
}

pub fn set_floating(on: bool) {
    let _ = FLOATING.set(on);
}

static ALIGN_LEFT: Flag = Flag::new("align-left.txt");

/// Start and the pinned apps sit at the bar's left end, like Windows 10. The file says 1 or 0; without it the bar looks like the
/// Windows it runs on: left on 10, centered on 11. Re-read once a second.
pub fn align_left() -> bool {
    ALIGN_LEFT.get(|| !crate::win11())
}

pub fn try_set_align_left(on: bool) -> io::Result<()> {
    ALIGN_LEFT.set(on)
}

pub fn set_align_left(on: bool) {
    let _ = try_set_align_left(on);
}

static TRAY_ALL: Flag = Flag::new("tray-all.txt");

/// Every tray icon sits on the bar, none behind the arrow. Without a choice of ours: Windows 10's "Always show all icons"
/// (Windows 11 dropped that switch; its per-icon choices seed the bar instead, see topbar's tray.rs).
pub fn tray_all() -> bool {
    TRAY_ALL.get(|| !crate::win11() && crate::reg::get_dword(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer", "EnableAutoTray") == Some(0))
}

pub fn set_tray_all(on: bool) {
    let _ = TRAY_ALL.set(on);
}

static START_LEFT: Flag = Flag::new("start-left.txt");

/// Start (Windows) button sits at the bar's far left end next to the gear, even when app buttons stay centered. Re-read once a second.
pub fn start_left() -> bool {
    START_LEFT.get(|| false)
}

pub fn try_set_start_left(on: bool) -> io::Result<()> {
    START_LEFT.set(on)
}

pub fn set_start_left(on: bool) {
    let _ = try_set_start_left(on);
}

/// Which screen edge the topbar sits on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Bottom,
    Top,
    Left,
    Right,
}

impl Side {
    pub fn parse(s: &str) -> Side {
        match s.trim().to_ascii_lowercase().as_str() {
            "top" => Side::Top,
            "left" => Side::Left,
            "right" => Side::Right,
            _ => Side::Bottom,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Side::Bottom => "bottom",
            Side::Top => "top",
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

static SIDE: CachedU8 = CachedU8::new("side.txt", 0);

fn side_code(s: Side) -> u8 {
    match s {
        Side::Bottom => 0,
        Side::Left => 1,
        Side::Right => 2,
        Side::Top => 3,
    }
}

/// The bar's edge (bottom unless %ProgramData%\WinRust\side.txt names another edge). Re-read once a second.
pub fn side() -> Side {
    match SIDE.get(|s| s.map_or(0, |s| side_code(Side::parse(&s)))) {
        1 => Side::Left,
        2 => Side::Right,
        3 => Side::Top,
        _ => Side::Bottom,
    }
}

pub fn try_set_side(s: Side) -> io::Result<()> {
    SIDE.set(side_code(s), s.name())
}

pub fn set_side(s: Side) {
    let _ = try_set_side(s);
}

/// The broadcast message a window gets when the style changed: call `reload()` and repaint.
pub fn msg() -> u32 {
    static M: AtomicU32 = AtomicU32::new(0);
    match M.load(Relaxed) {
        0 => {
            let n: Vec<u16> = "WinRustStyleChanged\0".encode_utf16().collect();
            let m = unsafe { RegisterWindowMessageW(n.as_ptr()) };
            M.store(m, Relaxed);
            m
        }
        m => m,
    }
}

/// Colours of one style, as COLORREF (0x00BBGGRR) like GDI wants them.
#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: u32,
    pub line: u32,
    pub hover: u32,
    pub active: u32,
    pub accent: u32,
    pub text: u32,
    pub dim: u32,
}

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

/// In the order of `ALL`. Neutral, low-contrast surfaces and one restrained accent (the look of macOS / modern fintech apps).
pub const PALS: [Pal; 11] = [
    // normal: graphite with the Apple system blue
    Pal { bg: rgb(22, 22, 24), line: rgb(46, 46, 50), hover: rgb(36, 36, 40), active: rgb(44, 44, 49), accent: rgb(10, 132, 255), text: rgb(245, 245, 247), dim: rgb(142, 142, 147) },
    // terminal: green on black
    Pal { bg: rgb(8, 11, 9), line: rgb(30, 48, 35), hover: rgb(16, 28, 20), active: rgb(22, 38, 27), accent: rgb(74, 222, 128), text: rgb(204, 232, 212), dim: rgb(98, 132, 108) },
    // dock: midnight ink with indigo
    Pal { bg: rgb(17, 18, 25), line: rgb(40, 42, 56), hover: rgb(29, 31, 42), active: rgb(37, 40, 54), accent: rgb(124, 134, 255), text: rgb(240, 241, 246), dim: rgb(138, 142, 160) },
    // tiling: dark with amber
    Pal { bg: rgb(16, 17, 20), line: rgb(38, 40, 46), hover: rgb(27, 29, 34), active: rgb(35, 37, 43), accent: rgb(245, 182, 82), text: rgb(224, 226, 231), dim: rgb(120, 125, 138) },
    // white road: warm ivory with gold
    Pal { bg: rgb(247, 245, 240), line: rgb(226, 220, 207), hover: rgb(238, 233, 222), active: rgb(232, 225, 210), accent: rgb(176, 134, 52), text: rgb(28, 26, 22), dim: rgb(124, 117, 104) },
    // ruby: deep garnet surfaces, a bright ruby accent, warm rose-white text
    Pal { bg: rgb(26, 7, 13), line: rgb(72, 22, 36), hover: rgb(46, 13, 24), active: rgb(60, 17, 31), accent: rgb(232, 52, 84), text: rgb(252, 238, 241), dim: rgb(178, 126, 139) },
    // win98: button-face grey, navy title colour
    Pal { bg: rgb(192, 192, 192), line: rgb(128, 128, 128), hover: rgb(212, 208, 200), active: rgb(160, 160, 160), accent: rgb(0, 0, 128), text: rgb(0, 0, 0), dim: rgb(64, 64, 64) },
    // win7: Aero glass blue
    Pal { bg: rgb(31, 58, 96), line: rgb(72, 108, 154), hover: rgb(58, 92, 138), active: rgb(74, 112, 160), accent: rgb(120, 190, 255), text: rgb(255, 255, 255), dim: rgb(176, 198, 226) },
    // Windows 11 light: neutral surfaces, subtle borders, and the system blue accent
    Pal { bg: rgb(243, 243, 243), line: rgb(229, 229, 229), hover: rgb(234, 234, 234), active: rgb(214, 214, 214), accent: rgb(0, 103, 192), text: rgb(26, 26, 26), dim: rgb(97, 97, 97) },
    // Windows 11 dark: charcoal surfaces and the brighter dark-mode system accent
    Pal { bg: rgb(32, 32, 32), line: rgb(59, 59, 59), hover: rgb(42, 42, 42), active: rgb(51, 51, 51), accent: rgb(96, 205, 255), text: rgb(255, 255, 255), dim: rgb(157, 157, 157) },
    // macos: dark vibrancy. Window graphite, separator grey, the system blue, label white and secondary label grey
    Pal { bg: rgb(30, 30, 32), line: rgb(62, 62, 66), hover: rgb(50, 50, 54), active: rgb(64, 64, 68), accent: rgb(10, 132, 255), text: rgb(242, 242, 247), dim: rgb(152, 152, 158) },
];

/// Status colours shared by every style (Apple's dark-mode system green, yellow, red).
pub const GOOD: u32 = rgb(48, 209, 88);
pub const WARN: u32 = rgb(255, 214, 10);
pub const BAD: u32 = rgb(255, 69, 58);

pub fn pal() -> &'static Pal {
    let base = if style() == Style::Mac && mac_light() { &MAC_LIGHT } else { &PALS[ALL.iter().position(|&s| s == style()).unwrap_or(0)] };
    let Some(o) = custom_colors() else { return base };
    // one leaked copy per (style, overrides): a handful at most, and pal() has to hand out a reference
    static CACHE: std::sync::Mutex<Vec<(usize, [u32; 7], &'static Pal)>> = std::sync::Mutex::new(Vec::new());
    let key = base as *const Pal as usize;
    let mut v = CACHE.lock().unwrap();
    if let Some(e) = v.iter().find(|e| e.0 == key && e.1 == o) {
        return e.2;
    }
    let p: &'static Pal = Box::leak(Box::new(custom_pal(base, o)));
    v.push((key, o, p));
    p
}

/// The style's palette with the user's colours on top. Lines, hover and pressed colours that were not set follow the
/// background and text colours, so changing just the background still gives a consistent bar.
fn custom_pal(base: &Pal, o: [u32; 7]) -> Pal {
    let get = |i: usize, d: u32| if o[i] == u32::MAX { d } else { o[i] };
    let bg = get(0, base.bg);
    let text = get(5, base.text);
    let derive = o[0] != u32::MAX || o[5] != u32::MAX;
    Pal {
        bg,
        line: get(1, if derive { mix(bg, text, 0.12) } else { base.line }),
        hover: get(2, if derive { mix(bg, text, 0.07) } else { base.hover }),
        active: get(3, if derive { mix(bg, text, 0.12) } else { base.active }),
        accent: get(4, base.accent),
        text,
        dim: get(6, if derive { mix(bg, text, 0.55) } else { base.dim }),
    }
}

/// Names of the colours the user can set, in the order of `Pal`'s fields (bg, line, hover, active, accent, text, dim).
/// The macOS style's own settings, from %ProgramData%\WinRust\glass.txt (`name=value` lines, written by the Glass
/// settings app). Re-read once a second, like colors.txt.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct GlassCfg {
    /// Liquid Glass drawn by rust-glass (off: a plain dark surface).
    pub liquid: bool,
    /// 0 = clear glass .. 100 = fully tinted.
    pub tint: u8,
    /// 0 = frosted .. 100 = clear (less blur, more bend).
    pub clarity: u8,
    /// 0 = light glass with dark text, 1 = dark glass with light text, 2 = as Windows' app theme.
    pub appearance: u8,
    /// Search on the dock: 0 = none, 1 = a pill, 2 = just an icon.
    pub search: u8,
    /// A button for the window switcher and the virtual desktops (Task View).
    pub taskview: bool,
    /// A bell with the number of notifications that wait; it opens them.
    pub bell: bool,
    /// Maximized apps fill the whole screen and the dock floats over them (off: they stop above the dock). The apps
    /// in dock-apps.txt do the opposite.
    pub fill: bool,
    /// The dock stays on top of an app that fills the screen (off: it slides away there and comes back when the
    /// pointer reaches the bottom edge).
    pub float: bool,
    /// A dock that slides away leaves a notch at the screen's bottom edge: the running apps' icons and the time
    /// (off: nothing is left of it).
    pub shelf: bool,
    /// The dock's app icons, logical px (0: as the icon size setting has them, 30 to 38).
    pub icon: u8,
    /// The dock's height, logical px (0: the icon and 9 more, as before the two were set apart).
    pub dock: u8,
    /// Start shows the pinned apps as a grid of favourites over the list.
    pub favorites: bool,
    /// Rows of six in that grid, 1 to 4: the pinned apps first, the most opened ones fill up the rest.
    pub rows: u8,
    /// Dots under running apps.
    pub dots: bool,
    /// The clock shows seconds.
    pub seconds: bool,
    /// 0 = Inter, 1 = Segoe UI Variable, 2 = the system's.
    pub font: u8,
    /// Dock corner roundness, 0 = square .. 100 = capsule.
    pub round: u8,
    /// Start's list begins with this many recent apps: the newly installed, then the last used (0: A to Z only).
    pub recent: u8,
    /// The places and tools listed at the right of Start: one bit per entry of `START_LINKS` (0: no such list).
    pub links: u32,
    /// The mod store's row at the top of Start.
    pub store: bool,
    /// How often the glass looks at what is behind it while a window lies under the dock, seconds (1 to 10);
    /// 0: only when a window comes, goes or moves there. Each new look is blended in (see topbar's fade.rs).
    pub look: u8,
    /// The apps opened most fill the places the pinned ones leave in Start's grid (off: only what is pinned).
    pub mostused: bool,
}

/// What Start can list at its right, in the order shown: (symbol of the icon font, label in ru/en/ja/pt/zh, target).
/// "folder:" targets are the user's own folders, "!" ones are the bar's own actions, the rest is opened as it is.
/// A link's bit in `GlassCfg::links` is its place here: add new ones at the end.
pub const START_LINKS: [(&str, &str, &str, &str, &str, &str, &str); 22] = [
    ("\u{EC50}", "Проводник", "File Explorer", "エクスプローラー", "Explorador de Arquivos", "文件资源管理器", "shell:MyComputerFolder"),
    ("\u{E896}", "Загрузки", "Downloads", "ダウンロード", "Downloads", "下载", "folder:Downloads"),
    ("\u{E8A5}", "Документы", "Documents", "ドキュメント", "Documentos", "文档", "folder:Documents"),
    ("\u{EB9F}", "Изображения", "Pictures", "ピクチャ", "Imagens", "图片", "folder:Pictures"),
    ("\u{EC4F}", "Музыка", "Music", "ミュージック", "Música", "音乐", "folder:Music"),
    ("\u{E714}", "Видео", "Videos", "ビデオ", "Vídeos", "视频", "folder:Videos"),
    ("\u{E713}", "Параметры", "Settings", "設定", "Configurações", "设置", "ms-settings:"),
    ("\u{E719}", "Microsoft Store", "Microsoft Store", "Microsoft Store", "Microsoft Store", "Microsoft Store", "ms-windows-store:"),
    ("\u{E71D}", "Установленные приложения", "Installed apps", "インストールされているアプリ", "Aplicativos instalados", "已安装的应用", "ms-settings:appsfeatures"),
    ("\u{E756}", "Терминал", "Terminal", "ターミナル", "Terminal", "终端", "!term"),
    ("\u{E9D9}", "Диспетчер задач", "Task Manager", "タスク マネージャー", "Gerenciador de Tarefas", "任务管理器", "taskmgr.exe"),
    ("\u{E9E9}", "Панель управления", "Control Panel", "コントロール パネル", "Painel de Controle", "控制面板", "control.exe"),
    ("\u{E772}", "Диспетчер устройств", "Device Manager", "デバイス マネージャー", "Gerenciador de Dispositivos", "设备管理器", "devmgmt.msc"),
    ("\u{E774}", "Сеть", "Network", "ネットワーク", "Rede", "网络", "ms-settings:network"),
    ("\u{E945}", "Электропитание", "Power options", "電源オプション", "Opções de Energia", "电源选项", "powercfg.cpl"),
    ("\u{EDA2}", "Управление дисками", "Disk Management", "ディスクの管理", "Gerenciamento de Disco", "磁盘管理", "diskmgmt.msc"),
    ("\u{E977}", "Управление компьютером", "Computer Management", "コンピューターの管理", "Gerenciamento do Computador", "计算机管理", "compmgmt.msc"),
    ("\u{E9F9}", "Просмотр событий", "Event Viewer", "イベント ビューアー", "Visualizador de Eventos", "事件查看器", "eventvwr.msc"),
    ("\u{E7F8}", "О системе", "About this PC", "この PC について", "Sobre este PC", "关于本机", "ms-settings:about"),
    ("\u{E706}", "Центр мобильности", "Mobility Center", "モビリティ センター", "Central de Mobilidade", "移动中心", "mblctr.exe"),
    ("\u{E768}", "Выполнить", "Run", "ファイル名を指定して実行", "Executar", "运行", "!run"),
    ("\u{E74D}", "Корзина", "Recycle Bin", "ごみ箱", "Lixeira", "回收站", "shell:RecycleBinFolder"),
];
/// The links a new install starts with: File Explorer, Downloads, Documents, Settings, Microsoft Store, Installed
/// apps, Terminal and Task Manager.
pub const START_LINKS_DEFAULT: u32 = 0b111_1100_0111;

/// The links that are switched on, as places in `START_LINKS`.
pub fn start_links(mask: u32) -> Vec<usize> {
    (0..START_LINKS.len()).filter(|i| mask & (1 << i) != 0).collect()
}

pub const GLASS_DEFAULT: GlassCfg = GlassCfg { liquid: true, tint: 35, clarity: 35, appearance: 2, search: 1, taskview: true, bell: true, fill: false, float: false, shelf: true, icon: 0, dock: 0, favorites: true, rows: 2, dots: true, seconds: false, font: 0, round: 60, recent: 6, links: START_LINKS_DEFAULT, store: false, look: 2, mostused: true };

/// The sizes the settings offer for the dock's app icons and for its height, logical px: XS to XL.
pub const DOCK_ICONS: [u8; 5] = [24, 28, 32, 35, 38];
pub const DOCK_HEIGHTS: [u8; 5] = [34, 38, 42, 44, 47];

/// The dock's app icon and its height, logical px, from the two settings. 0 is "as it was": the icon as the icon size
/// setting gives it (`old_icon`), the height 9 more than the icon. The icon leaves 7 px of the height free: air above
/// and below, and the line under a running app.
pub fn dock_sizes(icon: u8, dock: u8, old_icon: f32) -> (f32, f32) {
    let i = if icon > 0 { icon as f32 } else { old_icon };
    let d = if dock > 0 { dock as f32 } else { i + 9.0 };
    (i.min(d - 7.0), d)
}

/// How big the dock's side pieces are for a dock `dock` logical px high: the text (the clock, the language, the
/// percentage) against its 13 px, and the symbols (network, volume, battery, tray icons) against their 16 px. Both
/// follow the dock's height, not the app icons' size: the text is a third of it, a symbol's box 0.37 of it.
pub fn dock_side(dock: f32) -> (f32, f32) {
    (dock / 3.0 / 13.0, dock * 0.37 / 16.0)
}

/// Which of `sizes` is nearest to `v`.
pub fn nearest_size(sizes: &[u8], v: f32) -> usize {
    (0..sizes.len()).min_by(|&a, &b| (sizes[a] as f32 - v).abs().total_cmp(&(sizes[b] as f32 - v).abs())).unwrap_or(0)
}

pub fn glass_file() -> Option<PathBuf> {
    data_file("glass.txt")
}

/// %ProgramData%\WinRust\oxid-welcome.txt: the welcome page of Oxid's settings has been shown.
pub fn welcome_file() -> Option<PathBuf> {
    data_file("oxid-welcome.txt")
}

/// A first install: the welcome page was never shown and nothing has been chosen yet. Settings from before the page
/// existed count as chosen, so an update does not greet somebody who has been here for a while.
pub fn welcome_due() -> bool {
    welcome_due_of(welcome_file().is_some_and(|p| p.exists()), glass_file().is_some_and(|p| p.exists()))
}
pub fn welcome_due_of(shown: bool, chosen: bool) -> bool {
    !shown && !chosen
}

/// Remembers that the welcome page was shown.
pub fn welcome_seen() {
    if let Some(p) = welcome_file().filter(|p| !p.exists()) {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, "1");
    }
}

pub fn parse_glass(text: &str) -> GlassCfg {
    let mut c = GLASS_DEFAULT;
    for l in text.lines() {
        let Some((k, v)) = l.split_once('=') else { continue };
        let Ok(n) = v.trim().parse::<u32>() else { continue };
        let pct = n.min(100) as u8;
        match k.trim() {
            "liquid" => c.liquid = n != 0,
            "tint" => c.tint = pct,
            "clarity" => c.clarity = pct,
            "appearance" => c.appearance = n.min(2) as u8,
            "search" => c.search = n.min(2) as u8,
            "taskview" => c.taskview = n != 0,
            "bell" => c.bell = n != 0,
            "fill" => c.fill = n != 0,
            "float" => c.float = n != 0,
            "shelf" => c.shelf = n != 0,
            "icon" => c.icon = if n == 0 { 0 } else { n.clamp(20, 44) as u8 },
            "dock" => c.dock = if n == 0 { 0 } else { n.clamp(30, 56) as u8 },
            "favorites" => c.favorites = n != 0,
            "rows" => c.rows = n.clamp(1, 4) as u8,
            "dots" => c.dots = n != 0,
            "seconds" => c.seconds = n != 0,
            "font" => c.font = n.min(3) as u8,
            "round" => c.round = pct,
            "recent" => c.recent = n.min(12) as u8,
            "links" => c.links = n & ((1 << START_LINKS.len()) - 1),
            "store" => c.store = n != 0,
            "look" => c.look = n.min(10) as u8,
            "mostused" => c.mostused = n != 0,
            _ => {}
        }
    }
    c
}

pub fn glass_text(c: &GlassCfg) -> String {
    format!(
        "liquid={}\ntint={}\nclarity={}\nappearance={}\nsearch={}\ntaskview={}\nbell={}\nfill={}\nfloat={}\nshelf={}\nicon={}\ndock={}\nfavorites={}\nrows={}\ndots={}\nseconds={}\nfont={}\nround={}\nrecent={}\nlinks={}\nstore={}\nlook={}\nmostused={}\n",
        c.liquid as u8, c.tint, c.clarity, c.appearance, c.search, c.taskview as u8, c.bell as u8, c.fill as u8, c.float as u8, c.shelf as u8, c.icon, c.dock, c.favorites as u8, c.rows, c.dots as u8, c.seconds as u8, c.font, c.round, c.recent, c.links, c.store as u8, c.look, c.mostused as u8
    )
}

static DOCK_APPS: Cached<Vec<String>> = Cached::new("dock-apps.txt", Vec::new());

/// The apps (exe file names, lower case) that do the opposite of `GlassCfg::fill`: %ProgramData%\WinRust\dock-apps.txt,
/// one a line. Re-read once a second.
pub fn dock_apps() -> Vec<String> {
    DOCK_APPS.get(|t| t.map(|t| t.lines().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect()).unwrap_or_default())
}

pub fn set_dock_apps(apps: &[String]) {
    if write_file("dock-apps.txt", &apps.join("\n")).is_ok() {
        DOCK_APPS.store(apps.iter().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect());
    }
}

/// The apps on the dock as the bar last saw them ("exe file name<TAB>name" lines, written by the bar for the Glass
/// settings app, which offers them for `dock_apps`).
pub fn dock_seen() -> Vec<(String, String)> {
    read_file("dock-seen.txt").map(|t| t.lines().filter_map(|l| l.split_once('\t')).map(|(e, n)| (e.to_string(), n.to_string())).collect()).unwrap_or_default()
}

pub fn set_dock_seen(apps: &[(String, String)]) {
    let _ = write_file("dock-seen.txt", &apps.iter().map(|(e, n)| format!("{e}\t{n}")).collect::<Vec<_>>().join("\n"));
}

static GLASS: Cached<GlassCfg> = Cached::new("glass.txt", GLASS_DEFAULT);

/// The macOS style's glass is light (dark text on it): the appearance setting, or Windows' app theme when it follows it.
pub fn mac_light() -> bool {
    match glass_cfg().appearance {
        0 => true,
        1 => false,
        _ => {
            static V: AtomicU8 = AtomicU8::new(0);
            static AT: AtomicU64 = AtomicU64::new(0);
            if now_ms().saturating_sub(AT.load(Relaxed)) > 2000 {
                use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
                let w = |t: &str| t.encode_utf16().chain([0]).collect::<Vec<u16>>();
                let (mut v, mut n) = (0u32, 4u32);
                let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, w(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(), w("AppsUseLightTheme").as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut v as *mut u32 as _, &mut n) } == 0;
                let light = ok && v != 0;
                V.store(light as u8, Relaxed);
                AT.store(now_ms(), Relaxed);
            }
            V.load(Relaxed) != 0
        }
    }
}

/// The macOS style's light colours (light glass, dark text).
pub const MAC_LIGHT: Pal = Pal { bg: rgb(236, 238, 242), line: rgb(204, 206, 212), hover: rgb(224, 226, 231), active: rgb(212, 215, 221), accent: rgb(0, 122, 255), text: rgb(28, 28, 30), dim: rgb(98, 100, 108) };

/// The macOS style's settings, re-read once a second.
pub fn glass_cfg() -> GlassCfg {
    GLASS.get(|t| parse_glass(t.unwrap_or_default()))
}

/// Writes Oxid's `glass.txt` and refreshes the in-process cache.
pub fn save_glass(cfg: &GlassCfg) -> io::Result<()> {
    write_file("glass.txt", &glass_text(cfg))?;
    GLASS.store(*cfg);
    Ok(())
}

pub const COLOR_NAMES: [&str; 7] = ["bg", "line", "hover", "active", "accent", "text", "dim"];

static COLORS: Cached<[u32; 7]> = Cached::new("colors.txt", [u32::MAX; 7]); // COLORREF, u32::MAX = the style's own

fn read_colors() -> [u32; 7] {
    parse_colors(&read_file("colors.txt").unwrap_or_default())
}

/// `bg=RRGGBB` pairs, one per line or separated by `;` (colors.txt and the templates); unknown names and junk are skipped.
fn parse_colors(text: &str) -> [u32; 7] {
    let mut o = [u32::MAX; 7];
    for l in text.split(['\n', ';']) {
        if let Some((k, v)) = l.split_once('=') {
            if let (Some(i), Ok(v)) = (COLOR_NAMES.iter().position(|n| *n == k.trim()), u32::from_str_radix(v.trim(), 16)) {
                if v <= 0xFFFFFF { o[i] = rgb((v >> 16) as u8, (v >> 8) as u8, v as u8); }
            }
        }
    }
    o
}

fn colors_text(c: &[u32; 7], sep: &str) -> String {
    c.iter().enumerate().filter(|(_, v)| **v != u32::MAX).map(|(i, v)| format!("{}={:02X}{:02X}{:02X}{sep}", COLOR_NAMES[i], v & 255, (v >> 8) & 255, (v >> 16) & 255)).collect()
}

/// The user's colours (one per `COLOR_NAMES`, u32::MAX = not set), None when none is set. Re-read once a second.
pub fn custom_colors() -> Option<[u32; 7]> {
    if let Some(look) = windows_looks::active() {
        return look.colors.iter().any(|&v| v != u32::MAX).then_some(look.colors);
    }
    let c = COLORS.get(|t| parse_colors(t.unwrap_or_default()));
    c.iter().any(|v| *v != u32::MAX).then_some(c)
}

/// Sets colour `i` (COLORREF; None = back to the style's own) and tells the other WinRust windows to repaint.
pub fn try_set_custom_color(i: usize, c: Option<u32>) -> io::Result<()> {
    let mut cur = read_colors();
    cur[i] = c.unwrap_or(u32::MAX);
    save_colors(cur)
}

pub fn set_custom_color(i: usize, c: Option<u32>) {
    let _ = try_set_custom_color(i, c);
}

/// Back to the style's own colours and opacity.
pub fn try_reset_custom() -> io::Result<()> {
    save_colors([u32::MAX; 7])?;
    try_set_bar_opacity(100)
}

pub fn reset_custom() {
    let _ = try_reset_custom();
}

fn save_colors(c: [u32; 7]) -> io::Result<()> {
    let text = colors_text(&c, "\n");
    let f = data_file("colors.txt").ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ProgramData"))?;
    if !text.is_empty() || f.exists() {
        write_file("colors.txt", &text)?;
    }
    windows_looks::clear();
    COLORS.store(c);
    broadcast();
    Ok(())
}

static OPACITY: CachedU8 = CachedU8::new("bar-opacity.txt", 100);

/// How opaque the topbar's background is, percent (0..=100; 0 = only the icons and texts show). Re-read once a second.
pub fn bar_opacity() -> u8 {
    if let Some(look) = windows_looks::active() { return look.opacity; }
    OPACITY.get(|s| s.and_then(|s| s.trim().parse::<u8>().ok()).map_or(100, |v| v.min(100)))
}

pub fn try_set_bar_opacity(v: u8) -> io::Result<()> {
    let v = v.min(100);
    OPACITY.set(v, &v.to_string())?;
    windows_looks::clear(); // a manual change ends "Follow Windows"
    Ok(())
}

pub fn set_bar_opacity(v: u8) {
    let _ = try_set_bar_opacity(v);
}

/// A saved look (a "template"): the style, the user's colours and the bar's opacity. One per line of
/// %ProgramData%\WinRust\themes.txt: `name<TAB>style<TAB>opacity<TAB>bg=RRGGBB;text=RRGGBB;`.
#[derive(Clone, PartialEq, Debug)]
pub struct Theme {
    pub name: String,
    pub style: Style,
    pub colors: [u32; 7],
    pub opacity: u8,
}

impl Theme {
    fn line(&self) -> String {
        format!("{}\t{}\t{}\t{}", self.name.replace(['\t', '\r', '\n'], " "), self.style.name(), self.opacity, colors_text(&self.colors, ";"))
    }
    fn parse(l: &str) -> Option<Theme> {
        let mut f = l.trim_end_matches('\r').splitn(4, '\t');
        let name = f.next().filter(|n| !n.trim().is_empty())?.to_string();
        let style = Style::parse(f.next()?);
        let opacity = f.next()?.trim().parse::<u8>().ok()?.min(100);
        Some(Theme { name, style, colors: parse_colors(f.next().unwrap_or("")), opacity })
    }
    /// What is on screen now.
    pub fn current(name: &str) -> Theme {
        let colors = windows_looks::active().map_or_else(read_colors, |look| look.colors);
        Theme { name: name.into(), style: style(), colors, opacity: bar_opacity() }
    }
    /// Switches every WinRust window to this look.
    pub fn apply(&self) {
        set_bar_opacity(self.opacity);
        let _ = save_colors(self.colors);
        set_style(self.style);
    }
    /// A single-line code that carries this look, for chat or Discord.
    pub fn share_code(&self) -> String {
        format!("{LOOK_CODE_PREFIX}{}", b64url_encode(self.line().as_bytes()))
    }
    /// Reads a code made by `share_code`; whitespace and text around it (such as backticks) are ignored.
    pub fn from_share_code(code: &str) -> Option<Theme> {
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        let start = compact.find(LOOK_CODE_PREFIX)? + LOOK_CODE_PREFIX.len();
        let data: String = compact[start..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '/' | '=')).collect();
        let bytes = b64url_decode(&data)?;
        Theme::parse(std::str::from_utf8(&bytes).ok()?)
    }
}

const LOOK_CODE_PREFIX: &str = "WINRUST-LOOK-1:";
const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = ((chunk[0] as u32) << 16) | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8) | chunk.get(2).copied().unwrap_or(0) as u32;
        out.push(B64URL[((n >> 18) & 63) as usize] as char);
        out.push(B64URL[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64URL[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64URL[(n & 63) as usize] as char);
        }
    }
    out
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    };
    let bytes: Vec<u8> = s.bytes().filter(|&b| b != b'=').collect();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in bytes {
        acc = ((acc << 6) | val(b)?) & 0x00FF_FFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1u32 << bits) - 1;
        }
    }
    if bits > 0 && acc != 0 {
        return None; // leftover bits must be zero padding
    }
    Some(out)
}

/// The saved templates, oldest first.
pub fn themes() -> Vec<Theme> {
    // (a byte order mark, left by an editor or a script, is not a part of the first name)
    read_file("themes.txt").unwrap_or_default().trim_start_matches('\u{FEFF}').lines().filter_map(Theme::parse).collect()
}

pub fn save_themes(t: &[Theme]) {
    if write_file("themes.txt", &t.iter().map(|t| t.line() + "\n").collect::<String>()).is_ok() && windows_looks::reload() {
        broadcast();
    }
}

/// The saved looks as text: one look per line, the same lines `themes.txt` carries — what an export writes and
/// an import reads, so a file of looks travels between machines and stays openable in an editor.
pub fn themes_text(t: &[Theme]) -> String {
    t.iter().map(|t| t.line() + "\n").collect()
}

/// The looks a text carries: every line that parses as one, in order (comments and anything else are left out).
pub fn themes_from_text(text: &str) -> Vec<Theme> {
    text.trim_start_matches('\u{FEFF}').lines().filter_map(Theme::parse).collect()
}

/// Everything the bar settings window sets, back to how a fresh install looks (the saved templates stay).
pub fn reset_all() {
    set_side(Side::Bottom);
    set_bar_size(1);
    set_icon_size(60);
    set_autohide_mode(AutoHide::Off);
    set_floating(false);
    set_align_left(!crate::win11()); // as a fresh install on this Windows: left on 10, centered on 11
    TRAY_ALL.clear();
    set_start_left(false);
    set_alttab_per_monitor(false);
    Theme { name: String::new(), style: Style::Normal, colors: [u32::MAX; 7], opacity: 100 }.apply();
}

/// A raised surface (a card, a tile): pure white on the light style, a step up from the background on the dark ones.
pub fn card() -> u32 {
    if style().light() { rgb(255, 255, 255) } else { mix(pal().bg, pal().text, 0.06) }
}

/// Text and glyphs drawn on an accent fill.
pub fn on_accent() -> u32 {
    if style().light() || matches!(style(), Style::Ruby | Style::Mac) { rgb(255, 255, 255) } else { pal().bg }
}

/// `a` moved toward `b` by `t` (0..1), per channel.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        (x + (y - x) * t.clamp(0.0, 1.0)).round() as u32
    };
    ch(0) | ch(8) << 8 | ch(16) << 16
}

/// The White road background over `r`: faceted ivory triangles, a few of them traced in gold.
/// Does nothing in the other styles. Needs GDI+ started (GdiplusStartup) by the program.
///
/// # Safety
/// `dc` must be a valid device context for the whole call.
pub unsafe fn backdrop(dc: windows_sys::Win32::Graphics::Gdi::HDC, r: windows_sys::Win32::Foundation::RECT, scale: f32) {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    let s = style();
    let ruby = s == Style::Ruby;
    if !matches!(s, Style::Road | Style::Win98) && !ruby {
        return;
    }
    let mut g: *mut GpGraphics = std::ptr::null_mut();
    if unsafe { GdipCreateFromHDC(dc, &mut g) } != 0 || g.is_null() {
        return;
    }
    let argb = |c: u32, a: f32| ((a.clamp(0.0, 1.0) * 255.0) as u32) << 24 | (c & 255) << 16 | (c & 0xFF00) | (c >> 16 & 255);
    if ruby {
        // smooth: a vertical ruby gradient (lighter on top, near-black garnet below) and a soft gloss over the upper third
        let (x, y, w, h) = (r.left, r.top, (r.right - r.left).max(1), (r.bottom - r.top).max(1));
        unsafe {
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            let mut br: *mut GpLineGradient = std::ptr::null_mut();
            GdipCreateLineBrushI(&Point { X: x, Y: y }, &Point { X: x, Y: y + h }, argb(mix(pal().bg, rgb(150, 18, 42), 0.62), 1.0), argb(mix(pal().bg, rgb(0, 0, 0), 0.25), 1.0), WrapModeTileFlipXY, &mut br);
            GdipFillRectangleI(g, br as *mut GpBrush, x, y, w, h);
            GdipDeleteBrush(br as *mut GpBrush);
            let gh = (h / 3).max(1);
            GdipCreateLineBrushI(&Point { X: x, Y: y }, &Point { X: x, Y: y + gh }, argb(rgb(255, 255, 255), 0.09), argb(rgb(255, 255, 255), 0.0), WrapModeTileFlipXY, &mut br);
            GdipFillRectangleI(g, br as *mut GpBrush, x, y, w, gh);
            GdipDeleteBrush(br as *mut GpBrush);
            GdipDeleteGraphics(g);
        }
        return;
    }
    let (x0, y0, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
    let s = 58.0 * scale.max(0.5);
    let (cols, rows) = ((w / s) as i32 + 2, (h / (s * 0.866)) as i32 + 2);
    // a lattice of equilateral-ish triangles; each vertex nudged by a hash so the facets look cut by hand
    let pt = |i: i32, j: i32| {
        let (hx, hy) = (hash(i, j, 1) - 0.5, hash(i, j, 2) - 0.5);
        let off = if j & 1 == 1 { s * 0.5 } else { 0.0 };
        PointF { X: x0 + i as f32 * s - off + hx * s * 0.34, Y: y0 + j as f32 * s * 0.866 + hy * s * 0.3 - s * 0.4 }
    };
    let gold = pal().accent;
    unsafe {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let mut br: *mut GpSolidFill = std::ptr::null_mut();
        GdipCreateSolidFill(0, &mut br);
        let mut pen: *mut GpPen = std::ptr::null_mut();
        GdipCreatePen1(0, 1.0, UnitPixel, &mut pen);
        for j in 0..rows {
            for i in 0..cols {
                let (a, b, c, d) = if j & 1 == 0 { (pt(i, j), pt(i + 1, j), pt(i, j + 1), pt(i + 1, j + 1)) } else { (pt(i, j), pt(i + 1, j), pt(i + 1, j + 1), pt(i + 2, j + 1)) };
                for (k, tri) in [[a, b, c], [b, d, c]].iter().enumerate() {
                    let v = hash(i, j, 3 + k as u32);
                    // light from the top left: most facets near white, some a touch warmer or greyer
                    let shade = if v < 0.5 { mix(pal().bg, rgb(255, 255, 255), 0.25 + v) } else { mix(pal().bg, rgb(226, 214, 190), (v - 0.5) * 0.45) };
                    GdipSetSolidFillColor(br, argb(shade, 1.0));
                    GdipFillPolygon(g, br as *mut GpBrush, tri.as_ptr(), 3, FillModeAlternate);
                    // facet edges: a hairline of white; one triangle in nine traced in gold
                    let (edge, wd) = if hash(i, j, 7 + k as u32) > 0.84 { (argb(gold, 0.6), 1.0 * scale) } else { (argb(rgb(255, 255, 255), 0.7), 0.6) };
                    GdipSetPenColor(pen, edge);
                    GdipSetPenWidth(pen, wd);
                    GdipDrawPolygon(g, pen, tri.as_ptr(), 3);
                }
            }
        }
        GdipDeletePen(pen);
        GdipDeleteBrush(br as *mut GpBrush);
        GdipDeleteGraphics(g);
    }
}

/// 0..1 from a lattice point (stable between paints).
fn hash(i: i32, j: i32, salt: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x9E37_79B1) ^ (j as u32).wrapping_mul(0x85EB_CA77) ^ salt.wrapping_mul(0xC2B2_AE3D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

fn font_file(name: &str) -> bool {
    std::env::var_os("WINDIR").is_some_and(|w| PathBuf::from(w).join("Fonts").join(name).is_file())
}

/// Extracts the target font face from a Windows `FontSubstitutes` value (stripping any `,charset` suffix).
fn parse_font_substitute(raw: &str) -> Option<&str> {
    let face = raw.split(',').next().unwrap_or("").trim();
    (!face.is_empty() && !face.eq_ignore_ascii_case("Segoe UI")).then_some(face)
}

/// Custom system UI font configured by the user via `FontSubstitutes["Segoe UI"]`, if any.
/// Returned directly so GDI+, DirectWrite, and Windows 11's `Segoe UI Variable Text` path honor it too.
pub fn system_font_substitute() -> Option<&'static str> {
    static F: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let raw = crate::reg::get_text(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\FontSubstitutes", "Segoe UI")?;
        parse_font_substitute(&raw).map(str::to_string)
    })
    .as_deref()
}

static CUSTOM_FONT: Cached<Option<String>> = Cached::new("ui-font.txt", None);

/// Custom UI font explicitly chosen in WinRust Settings (%ProgramData%\WinRust\ui-font.txt), re-read once a second.
pub fn custom_ui_font() -> Option<String> {
    CUSTOM_FONT.get(|t| t.and_then(|s| parse_font_substitute(s).map(str::to_string)))
}

fn intern_face(face: &str) -> &'static str {
    static INTERNED: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut list = INTERNED.lock().unwrap();
    if let Some(&s) = list.iter().find(|&&s| s == face) {
        return s;
    }
    let leaked: &'static str = Box::leak(face.to_string().into_boxed_str());
    list.push(leaked);
    leaked
}

fn set_custom_ui_font_in(
    dir: Option<&Path>,
    font_cache: &Cached<Option<String>>,
    glass_cache: &Cached<GlassCfg>,
    face: &str,
) -> Result<(), String> {
    let clean = parse_font_substitute(face).map(str::to_string);
    let mut g = glass_cache.get_in(dir, |t| parse_glass(t.unwrap_or_default()));
    match &clean {
        Some(name) => write_file_in(dir, "ui-font.txt", name).map_err(|e| e.to_string())?,
        None => {
            if let Some(p) = dir.map(|d| d.join("ui-font.txt")) {
                match std::fs::remove_file(p) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
    }
    let next_font = match (&clean, g.font) {
        (Some(_), f) if f != 3 => Some(3),
        (None, 3) => Some(0),
        _ => None,
    };
    if let Some(f) = next_font {
        g.font = f;
        if write_file_in(dir, "glass.txt", &glass_text(&g)).is_ok() {
            glass_cache.store(g);
        }
    }
    font_cache.store(clean);
    Ok(())
}

/// Sets (or clears when empty) the custom UI font. When setting a custom font, also switches Oxid's font selector
/// to `3` ("Other") so both settings apps stay in sync, and broadcasts `msg()` for instant repaint.
pub fn set_custom_ui_font(face: &str) -> Result<(), String> {
    set_custom_ui_font_in(data_dir().as_deref(), &CUSTOM_FONT, &GLASS, face)?;
    broadcast();
    Ok(())
}

// The message font is a per-user setting. Changing it via SPI_SETNONCLIENTMETRICS does not
// create a machine-wide FontSubstitutes entry. Keep the Win32 call out of the paint path.
static WINDOWS_FACE: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

fn message_face(name: &[u16]) -> Option<String> {
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let name = String::from_utf16(&name[..end]).ok()?;
    let face = name.trim();
    // A vertical CJK face would rotate horizontal labels.
    (!face.is_empty() && !face.starts_with('@')).then(|| face.to_owned())
}

fn windows_message_face() -> Option<&'static str> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SystemParametersInfoW};
    let size = size_of::<NONCLIENTMETRICSW>() as u32;
    let mut metrics = NONCLIENTMETRICSW { cbSize: size, ..Default::default() };
    if unsafe { SystemParametersInfoW(SPI_GETNONCLIENTMETRICS, size, (&raw mut metrics).cast(), 0) } == 0 {
        return None;
    }
    message_face(&metrics.lfMessageFont.lfFaceName).as_deref().map(intern_face)
}

fn windows_face() -> &'static str {
    let mut face = WINDOWS_FACE.lock().unwrap_or_else(|e| e.into_inner());
    face.get_or_insert_with(|| system_font_substitute().or_else(windows_message_face).unwrap_or("Segoe UI"))
}

/// Keep explicit WinRust and FontSubstitutes overrides. Use the Windows message font otherwise,
/// retaining the variable face on Windows 11 for the stock Segoe UI setting.
pub fn sans_face() -> &'static str {
    if let Some(custom) = custom_ui_font() {
        return intern_face(&custom);
    }
    static VARIABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let face = windows_face();
    if face.eq_ignore_ascii_case("Segoe UI") && *VARIABLE.get_or_init(|| font_file("SegUIVar.ttf")) { "Segoe UI Variable Text" } else { face }
}

/// The macOS style's font: explicit WinRust Settings font when `font == 3` ("Other"), else Inter (the open-source
/// face closest to Apple's San Francisco) when it is installed, else the Windows sans.
pub fn mac_face() -> &'static str {
    if let Some(custom) = custom_ui_font() {
        return intern_face(&custom);
    }
    match glass_cfg().font {
        1 if font_file("SegUIVar.ttf") => return "Segoe UI Variable Text",
        1 => return sans_face(),
        2 => return windows_face(),
        _ => {}
    }
    if let Some(sub) = system_font_substitute() {
        return sub;
    }
    static F: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let user = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Fonts\InterVariable.ttf"));
        if font_file("InterVariable.ttf") || PRIVATE_INTER.load(Relaxed) || user.is_some_and(|p| p.is_file()) { "Inter Variable Text" } else { sans_face() }
    })
}

static PRIVATE_INTER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Loads the fonts that sit next to the program (InterVariable.ttf) for this process only; call before the first paint.
pub fn load_private_fonts() {
    use windows_sys::Win32::Graphics::Gdi::{AddFontResourceExW, FR_PRIVATE};
    let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)) else { return };
    let f = dir.join("InterVariable.ttf");
    if f.is_file() {
        let w: Vec<u16> = f.to_string_lossy().encode_utf16().chain([0]).collect();
        if unsafe { AddFontResourceExW(w.as_ptr(), FR_PRIVATE, std::ptr::null()) } > 0 {
            PRIVATE_INTER.store(true, Relaxed);
        }
    }
}

/// The UI font of the current style.
pub fn ui_face() -> &'static str {
    match style() {
        s if s.mono() => "Consolas",
        Style::Win98 => "Tahoma",
        Style::Mac => mac_face(),
        _ => sans_face(),
    }
}

/// Puts DWM's frosted glass behind `hwnd` (`tint` a COLORREF laid over the blur with `alpha` 0..255), or takes it off
/// (`alpha` None). GDI paints alpha 0, so DWM adds the painted colours onto the blur: black stays clear glass, white
/// text stays white. Undocumented (user32!SetWindowCompositionAttribute) but stable since Windows 10 1803; does nothing
/// where it is missing.
///
/// # Safety
/// `hwnd` must be a valid, live window handle for the duration of this call.
pub unsafe fn set_glass(hwnd: windows_sys::Win32::Foundation::HWND, tint: u32, alpha: Option<u8>) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    #[repr(C)]
    struct Accent { state: u32, flags: u32, color: u32, anim: u32 }
    #[repr(C)]
    struct Data { attr: u32, data: *mut Accent, size: usize }
    type Swca = unsafe extern "system" fn(windows_sys::Win32::Foundation::HWND, *mut Data) -> i32;
    let u: Vec<u16> = "user32.dll\0".encode_utf16().collect();
    let Some(f) = (unsafe { GetProcAddress(GetModuleHandleW(u.as_ptr()), c"SetWindowCompositionAttribute".as_ptr() as *const u8) }) else { return };
    let f: Swca = unsafe { std::mem::transmute(f) };
    // ACCENT_ENABLE_ACRYLICBLURBEHIND (4) takes an ABGR tint; ACCENT_DISABLED (0) takes the glass away
    let (r, g, b) = (tint & 255, (tint >> 8) & 255, (tint >> 16) & 255);
    let mut a = match alpha {
        Some(al) => Accent { state: 4, flags: 2, color: (al as u32) << 24 | b << 16 | g << 8 | r, anim: 0 },
        None => Accent { state: 0, flags: 0, color: 0, anim: 0 },
    };
    let mut d = Data { attr: 19 /* WCA_ACCENT_POLICY */, data: &mut a, size: std::mem::size_of::<Accent>() };
    unsafe { f(hwnd, &mut d) };
}

/// The icon font: Segoe Fluent Icons (Windows 11, same code points) or Segoe MDL2 Assets.
pub fn icon_face() -> &'static str {
    static F: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    F.get_or_init(|| if font_file("SegoeIcons.ttf") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" })
}

static SIZE: CachedU8 = CachedU8::new("bar-size.txt", 1);

/// Height class of the topbar: 0 small, 1 normal (default), 2 large, 3 very small (added last, so a saved size keeps its
/// meaning). Re-read once a second.
pub fn bar_size() -> u8 {
    SIZE.get(|s| s.and_then(|s| s.trim().parse::<u8>().ok()).filter(|v| *v <= 3).unwrap_or(1))
}

/// The bar sizes in the order the settings list them, smallest first.
pub const BAR_SIZES: [u8; 4] = [3, 0, 1, 2];

pub fn try_set_bar_size(v: u8) -> io::Result<()> {
    let v = v.min(3);
    SIZE.set(v, &v.to_string())
}

pub fn set_bar_size(v: u8) {
    let _ = try_set_bar_size(v);
}

static ICON_SIZE: CachedU8 = CachedU8::new("icon-size.txt", 60);

fn valid_icon_size(v: u8) -> Option<u8> {
    (50..=100).contains(&v).then_some(v).filter(|v| v % 10 == 0)
}

/// Icon size as a percentage of the original, 60 by default. Re-read once a second.
pub fn icon_size() -> u8 {
    ICON_SIZE.get(|s| s.and_then(|s| s.trim().parse::<u8>().ok()).and_then(valid_icon_size).unwrap_or(60))
}

pub fn try_set_icon_size(v: u8) -> io::Result<()> {
    let v = valid_icon_size(v).unwrap_or(60);
    ICON_SIZE.set(v, &v.to_string())
}

pub fn set_icon_size(v: u8) {
    let _ = try_set_icon_size(v);
}

static ALTTAB_MON: Flag = Flag::new("alttab-monitor.txt");

/// Alt+Tab lists only the windows of the monitor the active window is on (off unless the file says 1). Re-read once a second.
pub fn alttab_per_monitor() -> bool {
    ALTTAB_MON.get(|| false)
}

pub fn set_alttab_per_monitor(on: bool) {
    let _ = ALTTAB_MON.set(on);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_links_and_recent_apps_are_kept_in_the_settings_file() {
        let on: Vec<&str> = start_links(GLASS_DEFAULT.links).into_iter().map(|i| START_LINKS[i].2).collect();
        assert_eq!(on, ["File Explorer", "Downloads", "Documents", "Settings", "Microsoft Store", "Installed apps", "Terminal", "Task Manager"]);
        // a file from before these settings existed has them as a new install does
        let old = parse_glass("liquid=0\nappearance=1\n");
        assert_eq!((old.recent, old.links, old.store), (6, START_LINKS_DEFAULT, false));
        let mine = GlassCfg { recent: 8, links: 0b101, store: true, ..GLASS_DEFAULT };
        assert_eq!(parse_glass(&glass_text(&mine)), mine);
        // a bit past the table is dropped, the list switched off stays off
        assert_eq!(parse_glass("links=4294967295\n").links, (1 << START_LINKS.len()) - 1);
        assert_eq!(parse_glass("links=0\nrecent=99\n").links, 0);
        assert_eq!(parse_glass("recent=99\n").recent, 12);
        // the glass looks behind itself every other second unless told otherwise; never less often than every ten
        assert_eq!((old.look, parse_glass("look=0\n").look, parse_glass("look=1\n").look, parse_glass("look=60\n").look), (2, 0, 1, 10));
        assert_eq!(parse_glass(&glass_text(&GlassCfg { look: 5, ..GLASS_DEFAULT })).look, 5);
        // the most opened apps fill Start's grid unless switched off
        assert!(old.mostused && !parse_glass(&glass_text(&GlassCfg { mostused: false, ..GLASS_DEFAULT })).mostused);
    }


    #[test]
    fn names_round_trip_and_junk_is_normal() {
        for s in ALL {
            assert_eq!(Style::parse(s.name()), s);
        }
        assert_eq!(Style::parse(" Tiling\r\n"), Style::Tiling);
        assert_eq!(Style::parse(""), Style::Normal);
        assert_eq!(Style::parse("neon"), Style::Normal);
        assert_eq!(PALS.len(), ALL.len());
    }

    #[test]
    fn oxid_is_a_beta_style_with_a_legacy_alias() {
        assert_eq!(Style::parse(" Oxid "), Style::Mac);
        assert_eq!(Style::parse("MACOS"), Style::Mac);
        assert_eq!(Style::Mac.name(), "oxid");
        assert!(Style::Mac.beta());
        let index = ALL.iter().position(|&s| s == Style::Mac).unwrap();
        assert_eq!(PALS[index].accent, rgb(10, 132, 255));
    }

    #[test]
    fn windows_11_styles_have_light_and_dark_palettes() {
        assert_eq!(Style::parse("WIN11-LIGHT"), Style::Win11Light);
        assert_eq!(Style::parse("win11-dark"), Style::Win11Dark);
        assert!(Style::Win11Light.light());
        assert!(!Style::Win11Dark.light());
        assert!(!Style::Win11Light.square() && !Style::Win11Dark.square());
        assert!(!Style::Win11Light.beta() && !Style::Win11Dark.beta());
        assert_eq!(PALS[8].bg, rgb(243, 243, 243));
        assert_eq!(PALS[9].bg, rgb(32, 32, 32));
        assert_eq!(PALS[8].accent, rgb(0, 103, 192));
        assert_eq!(PALS[9].accent, rgb(96, 205, 255));
    }

    #[test]
    fn hash_is_stable_and_in_range() {
        assert_eq!(hash(3, 4, 1), hash(3, 4, 1));
        assert!((0..50).all(|i| (0.0..=1.0).contains(&hash(i, -i, 2))));
        assert_eq!(mix(rgb(0, 0, 0), rgb(200, 100, 50), 0.5), rgb(100, 50, 25));
    }

    #[test]
    fn theme_line_round_trips() {
        let mut c = [u32::MAX; 7];
        c[0] = rgb(1, 2, 3);
        c[4] = rgb(250, 128, 0);
        let t = Theme { name: "Ночь\tтест".into(), style: Style::Ruby, colors: c, opacity: 70 };
        let back = Theme::parse(&t.line()).unwrap();
        assert_eq!(back.name, "Ночь тест");
        assert_eq!((back.style, back.colors, back.opacity), (Style::Ruby, c, 70));
        assert_eq!(Theme::parse("a\tnormal\t150\t").unwrap().opacity, 100);
        assert!(Theme::parse("").is_none() && Theme::parse("x\tnormal").is_none());
        let mut one = [u32::MAX; 7];
        one[0] = rgb(1, 2, 3);
        assert_eq!(parse_colors("bg=010203\nzz=1;text=GG"), one);
    }

    #[test]
    fn a_file_of_looks_round_trips_through_text() {
        let mut c = [u32::MAX; 7];
        c[4] = rgb(250, 128, 0);
        let looks = vec![
            Theme { name: "Ночь".into(), style: Style::Ruby, colors: c, opacity: 70 },
            Theme { name: "Day".into(), style: Style::Win11Light, colors: [u32::MAX; 7], opacity: 100 },
        ];
        let text = themes_text(&looks);
        assert_eq!(themes_from_text(&text), looks);
        // a byte order mark, comments and junk lines change nothing; order is kept
        let marked = format!("\u{FEFF}# my looks\n{text}junk line\n");
        assert_eq!(themes_from_text(&marked), looks);
        assert!(themes_from_text("nothing here").is_empty() && themes_from_text("").is_empty());
    }

    #[test]
    fn theme_share_code_round_trips() {
        let mut c = [u32::MAX; 7];
        c[0] = rgb(1, 2, 3);
        c[6] = rgb(200, 100, 50);
        let t = Theme { name: "Ночь 🌙".into(), style: Style::Mac, colors: c, opacity: 70 };
        let code = t.share_code();
        assert!(code.starts_with("WINRUST-LOOK-1:") && !code.contains(char::is_whitespace));
        let back = Theme::from_share_code(&format!("```text\n{code}\n```\n")).unwrap();
        assert_eq!(back, t);
        assert!(Theme::from_share_code("WINRUST-LOOK-1:not-base64!").is_none());
        assert!(Theme::from_share_code("other").is_none());
        assert_eq!(b64url_encode(b"hello"), "aGVsbG8");
        assert_eq!(b64url_decode("aGVsbG8"), Some(b"hello".to_vec()));
        assert!(b64url_decode("a").is_none() && b64url_decode("a!").is_none());
    }

    #[test]
    fn side_parses_and_defaults_to_bottom() {
        assert_eq!(Side::parse(" Left
"), Side::Left);
        assert_eq!(Side::parse("right"), Side::Right);
        assert_eq!(Side::parse("TOP"), Side::Top);
        assert_eq!(Side::Top.name(), "top");
        assert_eq!(Side::parse(""), Side::Bottom);
        assert_eq!(Side::parse("unknown"), Side::Bottom);
    }

    #[test]
    fn icon_size_accepts_menu_choices_only() {
        assert_eq!(valid_icon_size(50), Some(50));
        assert_eq!(valid_icon_size(60), Some(60));
        assert_eq!(valid_icon_size(100), Some(100));
        assert_eq!(valid_icon_size(55), None);
        assert_eq!(valid_icon_size(0), None);
    }

    #[test]
    fn shared_files_and_option_tables_are_complete() {
        let mut seen = std::collections::HashSet::new();
        for &name in SHARED_FILES {
            assert!(seen.insert(name), "duplicate shared file {name}");
        }
        for required in ["icons.txt", "windows-looks.txt", "tray-all.txt", "alttab-monitor.txt", "style.txt", "colors.txt", "ui-font.txt"] {
            assert!(seen.contains(required), "missing shared file {required}");
        }
        assert!(ICON_SIZES.iter().all(|&v| valid_icon_size(v) == Some(v)));
        assert!(OPACITIES.iter().all(|&v| v <= 100));
        assert_eq!(SIDES.len(), 4);
        assert_eq!(AUTOHIDES.len(), 3);
    }

    #[test]
    fn cached_flag_and_u8_round_trip_invalidate_and_propagate_errors() {
        let dir = std::env::temp_dir().join(format!("winrust-style-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let flag = Flag::new("test-flag.txt");
        assert!(!flag.get_in(Some(&dir), || false));
        flag.set_in(Some(&dir), true).unwrap();
        assert!(flag.get_in(Some(&dir), || false));
        // Disk edit is cached until invalidated.
        std::fs::write(dir.join("test-flag.txt"), "0").unwrap();
        assert!(flag.get_in(Some(&dir), || false));
        flag.invalidate();
        assert!(!flag.get_in(Some(&dir), || false));
        // Missing root propagates error and leaves cached state untouched.
        assert!(flag.set_in(None, true).is_err());
        assert!(!flag.get_in(Some(&dir), || false));

        let num = CachedU8::new("test-num.txt", 60);
        assert_eq!(num.get_in(Some(&dir), |s| s.and_then(|v| v.trim().parse().ok()).unwrap_or(60)), 60);
        num.set_in(Some(&dir), 80, "80").unwrap();
        assert_eq!(num.get_in(Some(&dir), |s| s.and_then(|v| v.trim().parse().ok()).unwrap_or(60)), 80);
        std::fs::write(dir.join("test-num.txt"), "90").unwrap();
        assert_eq!(num.get_in(Some(&dir), |s| s.and_then(|v| v.trim().parse().ok()).unwrap_or(60)), 80);
        num.invalidate();
        assert_eq!(num.get_in(Some(&dir), |s| s.and_then(|v| v.trim().parse().ok()).unwrap_or(60)), 90);
        assert!(num.set_in(None, 50, "50").is_err());
        assert_eq!(num.get_in(Some(&dir), |s| s.and_then(|v| v.trim().parse().ok()).unwrap_or(60)), 90);

        assert!(is_writable_in(Some(&dir), "new-file.txt"));
        assert!(is_writable_in(Some(&dir), "test-flag.txt"));
        assert!(!is_writable_in(None, "test-flag.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn message_face_reads_horizontal_logfont_names_up_to_the_first_nul() {
        let face = |s: &str| message_face(&s.encode_utf16().collect::<Vec<_>>());
        assert_eq!(face("DejaVu Sans Mono\0old name").as_deref(), Some("DejaVu Sans Mono"));
        assert_eq!(face("微软雅黑").as_deref(), Some("微软雅黑"));
        assert_eq!(face("@微软雅黑"), None);
        assert_eq!(face(" \0stale"), None);
        assert_eq!(message_face(&[0xd800, 0]), None);
    }

    #[test]
    fn parse_font_substitute_handles_custom_names_and_defaults() {
        assert_eq!(parse_font_substitute(""), None);
        assert_eq!(parse_font_substitute("   "), None);
        assert_eq!(parse_font_substitute("Segoe UI"), None);
        assert_eq!(parse_font_substitute("segoe ui,0"), None);
        assert_eq!(parse_font_substitute("Pacifico"), Some("Pacifico"));
        assert_eq!(parse_font_substitute("  JetBrains Mono, 0 "), Some("JetBrains Mono"));
    }

    #[test]
    fn cached_and_custom_ui_font_sync_glass_and_leave_no_temp_files() {
        let dir = std::env::temp_dir().join(format!("winrust-style-font-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let font_cache = Cached::new("ui-font.txt", None);
        let glass_cache = Cached::new("glass.txt", GLASS_DEFAULT);

        set_custom_ui_font_in(Some(&dir), &font_cache, &glass_cache, "JetBrains Mono").unwrap();
        assert_eq!(font_cache.get_in(Some(&dir), |t| t.and_then(|s| parse_font_substitute(s).map(str::to_string))).as_deref(), Some("JetBrains Mono"));
        assert_eq!(glass_cache.get_in(Some(&dir), |t| parse_glass(t.unwrap_or_default())).font, 3);
        assert_eq!(std::fs::read_to_string(dir.join("ui-font.txt")).unwrap(), "JetBrains Mono");

        // Disk change is cached until invalidated.
        std::fs::write(dir.join("ui-font.txt"), "Fira Code").unwrap();
        assert_eq!(font_cache.get_in(Some(&dir), |t| t.and_then(|s| parse_font_substitute(s).map(str::to_string))).as_deref(), Some("JetBrains Mono"));
        font_cache.invalidate();
        assert_eq!(font_cache.get_in(Some(&dir), |t| t.and_then(|s| parse_font_substitute(s).map(str::to_string))).as_deref(), Some("Fira Code"));

        // Clearing removes ui-font.txt and resets glass.txt font 3 -> 0.
        set_custom_ui_font_in(Some(&dir), &font_cache, &glass_cache, "").unwrap();
        assert!(!dir.join("ui-font.txt").exists());
        assert_eq!(font_cache.get_in(Some(&dir), |t| t.and_then(|s| parse_font_substitute(s).map(str::to_string))), None);
        assert_eq!(glass_cache.get_in(Some(&dir), |t| parse_glass(t.unwrap_or_default())).font, 0);

        // Clearing when glass.txt already chose another built-in font (e.g. 1) keeps it intact.
        let mut custom_g = GLASS_DEFAULT;
        custom_g.font = 1;
        write_file_in(Some(&dir), "glass.txt", &glass_text(&custom_g)).unwrap();
        glass_cache.invalidate();
        write_file_in(Some(&dir), "ui-font.txt", "Inter").unwrap();
        set_custom_ui_font_in(Some(&dir), &font_cache, &glass_cache, "").unwrap();
        assert!(!dir.join("ui-font.txt").exists());
        assert_eq!(glass_cache.get_in(Some(&dir), |t| parse_glass(t.unwrap_or_default())).font, 1);

        // Atomic writes must leave no sibling .tmp files behind.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn keep_tmp_only_on_replace_move_errors() {
        use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_UNABLE_TO_MOVE_REPLACEMENT, ERROR_UNABLE_TO_MOVE_REPLACEMENT_2, ERROR_UNABLE_TO_REMOVE_REPLACED};
        assert!(keep_tmp_on_replace_error(&io::Error::from_raw_os_error(ERROR_UNABLE_TO_MOVE_REPLACEMENT as i32)));
        assert!(keep_tmp_on_replace_error(&io::Error::from_raw_os_error(ERROR_UNABLE_TO_MOVE_REPLACEMENT_2 as i32)));
        assert!(!keep_tmp_on_replace_error(&io::Error::from_raw_os_error(ERROR_UNABLE_TO_REMOVE_REPLACED as i32)));
        assert!(!keep_tmp_on_replace_error(&io::Error::from_raw_os_error(ERROR_SHARING_VIOLATION as i32)));
        assert!(!keep_tmp_on_replace_error(&io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32)));
    }
}
