//! One place for every configurable keyboard shortcut of the WinRust programs.
//!
//! The choices live in %APPDATA%\WinRust\shortcuts.txt (`id = Ctrl+Alt+T`, only the lines that differ from the defaults;
//! `none` disables a shortcut). Programs read them through `get` (re-reads the file at most once a second) or, inside a
//! low-level keyboard hook where no file access is allowed, through `cached`. A change broadcasts `msg()`: every program
//! calls `reload()` and re-registers what it registered.
//!
//! Intentionally outside `shortcuts.txt`:
//! - Standard Windows clipboard, selection, and dialog keys (`Ctrl+C`/`X`/`V`/`A`, `Ctrl+Insert`/`Shift+Insert`, `Esc`,
//!   `Enter`, `Tab`, arrows, `PgUp`/`PgDn`, `Home`/`End`, `Apps`, `Shift+F10`, `Shift+Delete`, `Ctrl+Enter`/`Ctrl+Shift+Enter`,
//!   date-group folding).
//! - OS shell and multi-key preset families (lone `Win` Start, `Alt+Tab` switcher, `Win+Space`/`Win+Shift+Space` layout,
//!   `Win+1..9` bar apps, `CapsLock`/volume OSD, `Alt+PrtSc`/`Win+PrtSc` companions when `BarScreenshot` is default `PrtSc`,
//!   Explorer `Ctrl+Shift+1..4`/`6` view-size and desktop-scale presets).
//! - Guarded secondary fallbacks (`Win+Q` for `SearchWinS`, `Win+;` for `BarEmoji`, Explorer `Ctrl+N`/`Ctrl+D`/`F3`/`F4`/`Alt+D`/
//!   `Alt+Up`, PhotoView `Space`/`PgDn`/`Backspace`/`PgUp`/`0`) that yield when overridden or disabled.
//! - Excluded tools: `wintools`, `rust-settings`, `rust-shortcuts`, `rust-search` user mod hotkeys/hotstrings,
//!   and non-interactive utilities (`ReShell`, `debloat`, `purge`, `rs-du`, `rs-wallpaper`, `oxid-settings`).
use crate::t;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT},
    WindowsAndMessaging::{ChangeWindowMessageFilterEx, HWND_BROADCAST, MSGFLT_ALLOW, PostMessageW, RegisterWindowMessageW},
};

/// RegisterHotKey modifier bits.
pub const MOD_ALT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Shortcut {
    pub mods: u32,
    pub vk: u32,
}

/// A disabled shortcut.
pub const NONE: Shortcut = Shortcut { mods: 0, vk: 0 };

const fn sc(mods: u32, vk: u32) -> Shortcut {
    Shortcut { mods, vk }
}

/// (name, virtual key) of the keys that are not a letter, a digit or F1..F24.
const KEYS: [(&str, u32); 36] = [
    ("Space", 0x20), ("Enter", 0x0D), ("Tab", 0x09), ("Esc", 0x1B), ("Backspace", 0x08), ("Delete", 0x2E), ("Insert", 0x2D),
    ("Home", 0x24), ("End", 0x23), ("PgUp", 0x21), ("PgDn", 0x22), ("Up", 0x26), ("Down", 0x28), ("Left", 0x25), ("Right", 0x27),
    ("Apps", 0x5D), ("PrtSc", 0x2C), ("Num*", 0x6A), ("Num+", 0x6B), ("Num-", 0x6D), ("Num.", 0x6E), ("Num/", 0x6F),
    ("`", 0xC0), ("-", 0xBD), ("=", 0xBB), ("[", 0xDB), ("]", 0xDD), ("\\", 0xDC), (";", 0xBA), ("'", 0xDE), (",", 0xBC), (".", 0xBE),
    ("/", 0xBF), ("Menu", 0x5D), ("Escape", 0x1B), ("Del", 0x2E),
];

fn key_vk(k: &str) -> Option<u32> {
    let l = k.to_ascii_lowercase();
    let b = l.as_bytes();
    if b.len() == 1 && b[0].is_ascii_alphanumeric() {
        return Some(b[0].to_ascii_uppercase() as u32);
    }
    if let Some(n) = l.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x6F + n);
    }
    if let Some(n) = l.strip_prefix("num").and_then(|n| n.parse::<u32>().ok()).filter(|n| *n <= 9) {
        return Some(0x60 + n);
    }
    if let Some(hex) = l.strip_prefix("0x") {
        return u32::from_str_radix(hex, 16).ok().filter(|&v| (1..=0xFE).contains(&v) && !is_modifier_vk(v));
    }
    match l.as_str() {
        "bksp" => return Some(0x08),
        "ins" => return Some(0x2D),
        "pageup" => return Some(0x21),
        "pagedown" => return Some(0x22),
        "printscreen" => return Some(0x2C),
        _ => {}
    }
    KEYS.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|&(_, v)| v)
}

fn vk_name(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        _ => KEYS.iter().find(|&&(_, v)| v == vk).map_or_else(|| format!("0x{vk:X}"), |&(n, _)| n.to_string()),
    }
}

pub fn is_modifier_vk(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

impl Shortcut {
    pub const fn new(mods: u32, vk: u32) -> Self {
        Shortcut { mods: mods & 0xF, vk }
    }
    pub const fn is_none(self) -> bool {
        self.vk == 0
    }
    pub const fn pack(self) -> u32 {
        ((self.mods & 0xF) << 16) | (self.vk & 0xFFFF)
    }
    pub const fn unpack(v: u32) -> Self {
        Shortcut { mods: (v >> 16) & 0xF, vk: v & 0xFFFF }
    }
    pub fn matches(self, mods: u32, vk: u32) -> bool {
        !self.is_none() && self.mods == (mods & 0xF) && self.vk == vk
    }
    /// Whether a global hotkey may be this: a bare letter would be taken from every program.
    pub fn valid_global(self) -> bool {
        self.is_none() || self.mods != 0 || matches!(self.vk, 0x2C | 0x70..=0x87)
    }
    /// "Win+Shift+S" -> Some; "none" -> Some(NONE). A bare key is refused when `global`.
    pub fn parse(s: &str, global: bool) -> Option<Shortcut> {
        let s = s.trim();
        if matches!(s.to_ascii_lowercase().as_str(), "none" | "off" | "-") {
            return Some(NONE);
        }
        let (mut mods, mut vk) = (0, None);
        let mut rest = s;
        loop {
            // split at the next '+' that is not the key itself ("Num+", "Ctrl++")
            let cut = rest.char_indices().find(|&(i, c)| c == '+' && i > 0 && !rest[..i].eq_ignore_ascii_case("num"));
            let (part, tail) = match cut {
                Some((i, _)) if i + 1 < rest.len() => (rest[..i].trim(), Some(&rest[i + 1..])),
                _ => (rest.trim(), None),
            };
            match part.to_ascii_lowercase().as_str() {
                "win" => mods |= MOD_WIN,
                "ctrl" | "control" => mods |= MOD_CONTROL,
                "alt" => mods |= MOD_ALT,
                "shift" => mods |= MOD_SHIFT,
                _ if vk.is_none() => vk = Some(key_vk(part)?),
                _ => return None,
            }
            match tail {
                Some(t) => rest = t,
                None => break,
            }
        }
        let r = Shortcut::new(mods, vk?);
        (!global || r.valid_global()).then_some(r)
    }
    /// Key names in order: `["Win", "Shift", "S"]`.
    pub fn parts(self) -> Vec<String> {
        if self.is_none() {
            return vec![];
        }
        let mut v = vec![];
        for (m, n) in [(MOD_WIN, "Win"), (MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift")] {
            if self.mods & m != 0 {
                v.push(n.to_string());
            }
        }
        v.push(vk_name(self.vk));
        v
    }
    /// The file form: "Win+Shift+S", or "none".
    pub fn format(self) -> String {
        if self.is_none() { "none".into() } else { self.parts().join("+") }
    }
    pub fn display(self) -> String {
        if self.is_none() { t!("Отключено", "Disabled", ja: "無効", pt: "Desativado", zh: "已禁用", tw: "已停用").to_string() } else { self.format() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Search,
    Topbar,
    Explorer,
    TaskMgr,
    PhotoView,
    WizTree,
}

pub const TOOLS: [Tool; 6] = [Tool::Search, Tool::Topbar, Tool::Explorer, Tool::TaskMgr, Tool::PhotoView, Tool::WizTree];

fn pf(rel: &str) -> bool {
    std::env::var_os("ProgramFiles").is_some_and(|p| PathBuf::from(p).join(rel).is_file())
}

fn user_bin(exe: &str) -> bool {
    std::env::var_os("LOCALAPPDATA").is_some_and(|p| PathBuf::from(p).join(r"plugin-launcher\bin").join(exe).is_file())
}

impl Tool {
    pub fn id(self) -> &'static str {
        match self {
            Tool::Search => "rust-search",
            Tool::Topbar => "topbar",
            Tool::Explorer => "rust-explorer",
            Tool::TaskMgr => "rtaskmgr-win32",
            Tool::PhotoView => "photoview",
            Tool::WizTree => "wiztree",
        }
    }
    pub fn from_id(s: &str) -> Option<Tool> {
        TOOLS.into_iter().find(|t| t.id().eq_ignore_ascii_case(s.trim()))
    }
    pub fn name(self) -> &'static str {
        match self {
            Tool::Search => t!("Поиск (rust-search)", "Search (rust-search)", ja: "検索 (rust-search)", pt: "Pesquisa (rust-search)", zh: "文件搜索 (rust-search)", tw: "檔案搜尋 (rust-search)"),
            Tool::Topbar => t!("Панель и рабочий стол (topbar)", "Bar and desktop (topbar)", ja: "バーとデスクトップ (topbar)", pt: "Barra e área de trabalho (topbar)", zh: "任务栏与桌面 (topbar)", tw: "工作列與桌面 (topbar)"),
            Tool::Explorer => t!("Файловый менеджер (rust-explorer)", "File manager (rust-explorer)", ja: "ファイルマネージャー (rust-explorer)", pt: "Gerenciador de arquivos (rust-explorer)", zh: "文件管理器 (rust-explorer)", tw: "檔案管理員 (rust-explorer)"),
            Tool::TaskMgr => t!("Диспетчер задач (rtaskmgr)", "Task manager (rtaskmgr)", ja: "タスクマネージャー (rtaskmgr)", pt: "Gerenciador de tarefas (rtaskmgr)", zh: "任务管理器 (rtaskmgr)", tw: "工作管理員 (rtaskmgr)"),
            Tool::PhotoView => t!("Просмотр фото (photoview)", "Photo viewer (photoview)", ja: "フォトビューアー (photoview)", pt: "Visualizador de fotos (photoview)", zh: "图片查看器 (photoview)", tw: "相片檢視器 (photoview)"),
            Tool::WizTree => t!("Анализ диска (wiztree)", "Disk analysis (wiztree)", ja: "ディスク分析 (wiztree)", pt: "Análise de disco (wiztree)", zh: "磁盘分析 (wiztree)", tw: "磁碟分析 (wiztree)"),
        }
    }
    pub fn glyph(self) -> &'static str {
        match self {
            Tool::Search => "\u{E721}",
            Tool::Topbar => "\u{E700}",
            Tool::Explorer => "\u{E8B7}",
            Tool::TaskMgr => "\u{E9D9}",
            Tool::PhotoView => "\u{E91B}",
            Tool::WizTree => "\u{EDA2}",
        }
    }
    /// COLORREF, the same as the installer's tiles.
    pub fn color(self) -> u32 {
        let c = |r: u32, g: u32, b: u32| r | g << 8 | b << 16;
        match self {
            Tool::Search => c(10, 132, 255),
            Tool::Topbar => c(94, 92, 230),
            Tool::Explorer => c(255, 159, 10),
            Tool::TaskMgr => c(48, 209, 88),
            Tool::PhotoView => c(255, 55, 95),
            Tool::WizTree => c(191, 90, 242),
        }
    }
    pub fn is_installed(self) -> bool {
        match self {
            Tool::Search => pf(r"rs-search\rs.exe") || pf(r"rs-search\rs-launcher.exe"),
            Tool::Topbar => pf(r"topbar\topbar.exe") || user_bin("topbar.exe") || !crate::proc::pids("topbar.exe").is_empty(),
            Tool::Explorer => pf(r"rust-explorer\rust-explorer.exe") || pf(r"winrust-files\rs-files.exe") || user_bin("rust-explorer.exe"),
            Tool::TaskMgr => pf(r"rtaskmgr\rtaskmgr-win32.exe"),
            Tool::PhotoView => pf(r"photoview\photoview.exe"),
            Tool::WizTree => {
                pf(r"winrust-disk\wiztree.exe")
                    || std::env::var_os("ProgramFiles")
                        .map(|p| PathBuf::from(p).join(r"wiztree\wiztree.exe"))
                        .is_some_and(|p| p.is_file() && std::fs::read(p).is_ok_and(|b| b.windows(12).any(|w| w == b"WinRust Disk")))
            }
        }
    }
}

macro_rules! actions {
    ($( $v:ident, $id:literal, $tool:ident, $global:literal, ($m:expr, $k:expr), ($ru:literal, $en:literal, $ja:literal, $pt:literal, $zh:literal, $tw:literal); )*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr(usize)]
        pub enum Action { $($v),* }
        pub const ALL: [Action; [$(Action::$v),*].len()] = [$(Action::$v),*];
        impl Action {
            pub fn id(self) -> &'static str { match self { $(Action::$v => $id),* } }
            pub fn tool(self) -> Tool { match self { $(Action::$v => Tool::$tool),* } }
            /// A system-wide hotkey (else it works in the program's window only).
            pub fn global(self) -> bool { match self { $(Action::$v => $global),* } }
            pub fn default(self) -> Shortcut { match self { $(Action::$v => sc($m, $k)),* } }
            pub fn label(self) -> &'static str { match self { $(Action::$v => t!($ru, $en, ja: $ja, pt: $pt, zh: $zh, tw: $tw)),* } }
        }
    };
}

use {MOD_ALT as A, MOD_CONTROL as C, MOD_SHIFT as S, MOD_WIN as W};

actions! {
    SearchOpen, "search.open", Search, true, (A, 0x20), ("Открыть поиск", "Open search", "検索を開く", "Abrir pesquisa", "打开文件搜索", "開啟檔案搜尋");
    SearchWinS, "search.win_s", Search, true, (W, 0x53), ("Поиск (второй вариант)", "Open search (alternative)", "検索を開く（予備）", "Abrir pesquisa (alternativa)", "打开搜索（备用）", "開啟搜尋（備用）");
    SearchRun, "search.run", Search, true, (W, 0x52), ("Окно «Выполнить»", "Open Run", "「ファイル名を指定して実行」を開く", "Abrir Executar", "打开运行框", "開啟「執行」視窗");
    ShellOpenFiles, "shell.open_files", Topbar, true, (W, 0x45), ("Открыть файловый менеджер", "Open the file manager", "ファイルマネージャーを開く", "Abrir gerenciador de arquivos", "打开文件管理器", "開啟檔案管理員");
    ShellShowDesktop, "shell.show_desktop", Topbar, true, (W, 0x44), ("Показать рабочий стол", "Show the desktop", "デスクトップを表示", "Mostrar área de trabalho", "显示桌面", "顯示桌面");
    ShellOpenSettings, "shell.open_settings", Topbar, true, (W, 0x49), ("Открыть параметры", "Open settings", "設定を開く", "Abrir configurações", "打开设置", "開啟設定");
    ShellOpenTerminal, "shell.open_terminal", Topbar, true, (W, 0x54), ("Открыть терминал", "Open terminal", "ターミナルを開く", "Abrir terminal", "打开终端", "開啟終端機");
    BarScreenshot, "topbar.screenshot", Topbar, true, (0, 0x2C), ("Снимок экрана", "Screenshot", "スクリーンショット", "Captura de tela", "屏幕截图", "螢幕擷取畫面");
    BarSnip, "topbar.snip", Topbar, true, (W | S, 0x53), ("Снимок области экрана", "Screen region snip", "画面の領域切り取り", "Captura de área da tela", "区域截图", "區域螢幕擷取");
    BarRecord, "topbar.record", Topbar, true, (W | S, 0x52), ("Запись экрана", "Screen recording", "画面録画", "Gravação de tela", "屏幕录制", "螢幕錄製");
    BarClip, "topbar.clipboard", Topbar, true, (W, 0x56), ("История буфера обмена", "Clipboard history", "クリップボード履歴", "Histórico da área de transferência", "剪贴板历史", "剪貼簿歷程記錄");
    BarEmoji, "topbar.emoji", Topbar, true, (W, 0xBE), ("Панель эмодзи", "Emoji picker", "絵文字ピッカー", "Seletor de emojis", "表情符号面板", "表情符號面板");
    BarPowerMenu, "topbar.power_menu", Topbar, true, (W, 0x58), ("Меню опытного пользователя", "Power-user menu", "パワーユーザーメニュー", "Menu avançado", "高级用户菜单", "進階使用者選單");
    BarTile, "topbar.tile", Topbar, true, (W | A, 0x54), ("Разложить окна плиткой", "Tile the open windows", "開いているウィンドウを並べる", "Organizar janelas lado a lado", "平铺打开的窗口", "並排開啟的視窗");
    BarSnapLeft, "topbar.snap_left", Topbar, true, (W, 0x25), ("Закрепить окно слева", "Snap window left", "ウィンドウを左にスナップ", "Ajustar janela à esquerda", "将窗口贴靠到左侧", "將視窗貼齊左側");
    BarSnapRight, "topbar.snap_right", Topbar, true, (W, 0x27), ("Закрепить окно справа", "Snap window right", "ウィンドウを右にスナップ", "Ajustar janela à direita", "将窗口贴靠到右侧", "將視窗貼齊右側");
    BarSnapUp, "topbar.snap_up", Topbar, true, (W, 0x26), ("Развернуть / вверх", "Snap window up / maximize", "ウィンドウを上にスナップ / 最大化", "Ajustar janela acima / maximizar", "将窗口贴靠到上方 / 最大化", "將視窗貼齊上方 / 最大化");
    BarSnapDown, "topbar.snap_down", Topbar, true, (W, 0x28), ("Свернуть / вниз", "Snap window down / minimize", "ウィンドウを下にスナップ / 最小化", "Ajustar janela abaixo / minimizar", "将窗口贴靠到下方 / 最小化", "將視窗貼齊下方 / 最小化");
    BarMoveLeftMonitor, "topbar.move_monitor_left", Topbar, true, (W | S, 0x25), ("Переместить окно на левый монитор", "Move window to left monitor", "ウィンドウを左のモニターへ移動", "Mover janela para o monitor à esquerda", "将窗口移至左侧显示器", "將視窗移至左側顯示器");
    BarMoveRightMonitor, "topbar.move_monitor_right", Topbar, true, (W | S, 0x27), ("Переместить окно на правый монитор", "Move window to right monitor", "ウィンドウを右のモニターへ移動", "Mover janela para o monitor à direita", "将窗口移至右侧显示器", "將視窗移至右側顯示器");
    BarMinimizeAll, "topbar.minimize_all", Topbar, true, (W, 0x4D), ("Свернуть все окна", "Minimize all windows", "すべてのウィンドウを最小化", "Minimizar todas as janelas", "最小化所有窗口", "最小化所有視窗");
    BarRestoreAll, "topbar.restore_all", Topbar, true, (W | S, 0x4D), ("Восстановить свёрнутые окна", "Restore minimized windows", "最小化したウィンドウを元に戻す", "Restaurar janelas minimizadas", "还原已最小化的窗口", "還原已最小化的視窗");
    BarMinimizeOthers, "topbar.minimize_others", Topbar, true, (W, 0x24), ("Свернуть остальные окна", "Minimize all other windows", "他のすべてのウィンドウを最小化", "Minimizar todas as outras janelas", "最小化其他所有窗口", "最小化其他所有視窗");
    Desktop1, "shell.desktop_1", Topbar, true, (W | C, 0x31), ("Рабочий стол 1", "Switch to desktop 1", "デスクトップ 1 に切り替え", "Ir para área de trabalho 1", "切换到桌面 1", "切換至桌面 1");
    Desktop2, "shell.desktop_2", Topbar, true, (W | C, 0x32), ("Рабочий стол 2", "Switch to desktop 2", "デスクトップ 2 に切り替え", "Ir para área de trabalho 2", "切换到桌面 2", "切換至桌面 2");
    Desktop3, "shell.desktop_3", Topbar, true, (W | C, 0x33), ("Рабочий стол 3", "Switch to desktop 3", "デスクトップ 3 に切り替え", "Ir para área de trabalho 3", "切换到桌面 3", "切換至桌面 3");
    DesktopPrev, "shell.desktop_prev", Topbar, true, (W, 0xC0), ("Предыдущий рабочий стол", "Previous desktop", "前のデスクトップ", "Área de trabalho anterior", "上一个桌面", "上一個桌面");
    ExplorerNewTab, "explorer.new_tab", Explorer, false, (C, 0x54), ("Новая вкладка", "New tab", "新しいタブ", "Nova aba", "新建标签页", "新增分頁");
    ExplorerCloseTab, "explorer.close_tab", Explorer, false, (C, 0x57), ("Закрыть вкладку", "Close tab", "タブを閉じる", "Fechar aba", "关闭标签页", "關閉分頁");
    ExplorerNextTab, "explorer.next_tab", Explorer, false, (C, 0x09), ("Следующая вкладка", "Next tab", "次のタブ", "Próxima aba", "下一个标签页", "下一個分頁");
    ExplorerNewFolder, "explorer.new_folder", Explorer, false, (C | S, 0x4E), ("Новая папка", "New folder", "新しいフォルダー", "Nova pasta", "新建文件夹", "新增資料夾");
    ExplorerSearch, "explorer.search", Explorer, false, (C, 0x46), ("Поиск в папке", "Search", "検索", "Pesquisar", "搜索", "搜尋");
    ExplorerAddress, "explorer.address", Explorer, false, (C, 0x4C), ("Адресная строка", "Address bar", "アドレスバー", "Barra de endereços", "地址栏", "位址列");
    ExplorerToggleHidden, "explorer.toggle_hidden", Explorer, false, (C, 0x48), ("Скрытые файлы", "Hidden files", "隠しファイル", "Arquivos ocultos", "显示/隐藏隐藏文件", "顯示/隱藏隱藏檔案");
    ExplorerToggleView, "explorer.toggle_view", Explorer, false, (C, 0x4D), ("Список / эскизы", "List / thumbnails", "一覧 / サムネイル", "Lista / miniaturas", "列表/缩略图视图", "清單 / 縮圖");
    ExplorerRename, "explorer.rename", Explorer, false, (0, 0x71), ("Переименовать", "Rename", "名前の変更", "Renomear", "重命名", "重新命名");
    ExplorerDelete, "explorer.delete", Explorer, false, (0, 0x2E), ("Удалить", "Delete", "削除", "Excluir", "删除", "刪除");
    ExplorerUndo, "explorer.undo", Explorer, false, (C, 0x5A), ("Отменить действие", "Undo", "元に戻す", "Desfazer", "撤销", "復原");
    ExplorerRedo, "explorer.redo", Explorer, false, (C, 0x59), ("Повторить действие", "Redo", "やり直す", "Refazer", "重做", "重做");
    ExplorerCopyPath, "explorer.copy_path", Explorer, false, (C | S, 0x43), ("Копировать путь", "Copy path", "パスをコピー", "Copiar caminho", "复制路径", "複製路徑");
    ExplorerPasteShortcut, "explorer.paste_shortcut", Explorer, false, (C | S, 0x56), ("Вставить ярлык", "Paste shortcut", "ショートカットの貼り付け", "Colar atalho", "粘贴快捷方式", "貼上捷徑");
    ExplorerRefresh, "explorer.refresh", Explorer, false, (0, 0x74), ("Обновить", "Refresh", "更新", "Atualizar", "刷新", "重新整理");
    ExplorerQuickLook, "explorer.quick_look", Explorer, false, (0, 0x20), ("Быстрый просмотр", "Quick look", "クイックルック", "Visualização rápida", "快速预览", "快速預覽");
    ExplorerParent, "explorer.parent", Explorer, false, (A, 0x26), ("На уровень вверх", "Up one folder", "上のフォルダーへ", "Subir uma pasta", "返回上级文件夹", "移至上一層資料夾");
    ExplorerBack, "explorer.back", Explorer, false, (A, 0x25), ("Назад", "Back", "戻る", "Voltar", "后退", "上一頁");
    ExplorerForward, "explorer.forward", Explorer, false, (A, 0x27), ("Вперёд", "Forward", "進む", "Avançar", "前进", "下一頁");
    ExplorerProperties, "explorer.properties", Explorer, false, (A, 0x0D), ("Свойства", "Properties", "プロパティ", "Propriedades", "属性", "內容");
    ExplorerFullscreen, "explorer.fullscreen", Explorer, false, (0, 0x7A), ("Во весь экран", "Fullscreen", "全画面表示", "Tela cheia", "全屏", "全螢幕");
    TaskmgrToggle, "taskmgr.toggle", TaskMgr, true, (C | A, 0x54), ("Показать диспетчер задач", "Show the task manager", "タスクマネージャーを表示", "Mostrar gerenciador de tarefas", "唤起任务管理器", "顯示工作管理員");
    TaskmgrSearch, "taskmgr.search", TaskMgr, false, (C, 0x46), ("Поиск процесса", "Search", "プロセス検索", "Pesquisar processo", "搜索进程", "搜尋處理程序");
    TaskmgrEndTask, "taskmgr.end_task", TaskMgr, false, (0, 0x2E), ("Снять задачу", "End task", "タスクの終了", "Finalizar tarefa", "结束任务", "結束工作");
    TaskmgrRefresh, "taskmgr.refresh", TaskMgr, false, (0, 0x74), ("Обновить", "Refresh", "更新", "Atualizar", "刷新", "重新整理");
    PhotoNext, "photoview.next", PhotoView, false, (0, 0x27), ("Следующее фото", "Next picture", "次の画像", "Próxima foto", "下一张", "下一張相片");
    PhotoPrev, "photoview.prev", PhotoView, false, (0, 0x25), ("Предыдущее фото", "Previous picture", "前の画像", "Foto anterior", "上一张", "上一張相片");
    PhotoFirst, "photoview.first", PhotoView, false, (0, 0x24), ("Первое фото", "First picture", "最初の画像", "Primeira foto", "第一张", "第一張相片");
    PhotoLast, "photoview.last", PhotoView, false, (0, 0x23), ("Последнее фото", "Last picture", "最後の画像", "Última foto", "最后一张", "最後一張相片");
    PhotoActualSize, "photoview.actual_size", PhotoView, false, (0, 0x31), ("Реальный размер", "Actual size", "実際のサイズ", "Tamanho real", "实际大小", "實際大小");
    PhotoFit, "photoview.fit", PhotoView, false, (0, 0x46), ("По размеру окна", "Fit to window", "ウィンドウに合わせる", "Ajustar à janela", "适应窗口", "符合視窗大小");
    PhotoRotateCw, "photoview.rotate_cw", PhotoView, false, (0, 0x52), ("Повернуть по часовой", "Rotate clockwise", "右に回転", "Girar no sentido horário", "顺时针旋转", "順時針旋轉");
    PhotoRotateCcw, "photoview.rotate_ccw", PhotoView, false, (S, 0x52), ("Повернуть против часовой", "Rotate counter-clockwise", "左に回転", "Girar no sentido anti-horário", "逆时针旋转", "逆時針旋轉");
    PhotoDelete, "photoview.delete", PhotoView, false, (0, 0x2E), ("Удалить фото", "Delete the picture", "画像を削除", "Excluir foto", "删除图片", "刪除相片");
    DiskUp, "wiztree.up", WizTree, false, (0, 0x08), ("На уровень вверх", "Up one level", "上の階層へ", "Subir um nível", "返回上级", "移至上一層");
    DiskRefresh, "wiztree.refresh", WizTree, false, (0, 0x74), ("Сканировать заново", "Rescan", "再スキャン", "Examinar novamente", "重新扫描", "重新掃描");
    DiskNextDrive, "wiztree.next_drive", WizTree, false, (0, 0x09), ("Следующий диск", "Next drive", "次のドライブ", "Próxima unidade", "下一个驱动器", "下一個磁碟機");
}

pub type Table = [Shortcut; ALL.len()];

pub fn defaults() -> Table {
    ALL.map(Action::default)
}

/// The defaults with the lines of `text` laid over them. Junk lines and impossible combinations are skipped.
pub fn parse_table(text: &str) -> Table {
    let mut t = defaults();
    for l in text.lines() {
        let l = l.trim().trim_start_matches('\u{FEFF}');
        if l.starts_with('#') {
            continue;
        }
        let Some((id, v)) = l.split_once('=') else { continue };
        if let Some(a) = ALL.into_iter().find(|a| a.id() == id.trim()) {
            if let Some(s) = Shortcut::parse(v, a.global()) {
                t[a as usize] = s;
            }
        }
    }
    t
}

/// Commented reference of every shortcut, used when opening `shortcuts.txt` directly in an editor.
pub fn template_text(t: &Table) -> String {
    let mut out = String::from(
        "# WinRust keyboard shortcuts\n\
         # Remove the leading '#' on a line to set a shortcut, or set it to 'none' to disable.\n\
         # Example: search.open = Ctrl+Space\n",
    );
    for tool in TOOLS {
        out.push_str(&format!("\n# [{}]\n", tool.id()));
        for &act in &ALL {
            if act.tool() == tool {
                out.push_str(&format!("# {} = {}\n", act.id(), t[act as usize].format()));
            }
        }
    }
    out
}

/// Only what differs from the defaults.
pub fn format_table(t: &Table) -> String {
    ALL.into_iter().filter(|a| t[*a as usize] != a.default()).map(|a| format!("{} = {}\n", a.id(), t[a as usize].format())).collect()
}

/// The shortcut that `sc` for `act` would collide with: another one on the same key that can fire at the same time
/// (a global one, or one of the same program).
pub fn conflict_for(act: Action, s: Shortcut, t: &Table, only_installed: bool) -> Option<Action> {
    if s.is_none() {
        return None;
    }
    ALL.into_iter().find(|&o| o != act && t[o as usize] == s && (act.global() || o.global() || act.tool() == o.tool()) && (!only_installed || o.tool().is_installed()))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn file() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WINRUST_SHORTCUTS") {
        return Some(p.into());
    }
    std::env::var_os("APPDATA").or_else(|| std::env::var_os("ProgramData")).map(|p| PathBuf::from(p).join("WinRust").join("shortcuts.txt"))
}

fn legacy_launcher_file() -> Option<PathBuf> {
    if std::env::var_os("WINRUST_SHORTCUTS").is_some() {
        return None;
    }
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("launcher-hotkey.txt"))
}

/// Migrates `%APPDATA%\launcher-hotkey.txt` (including `off`) into `shortcuts.txt` once, then removes the old file.
fn migrate_legacy_launcher_hotkey(shortcuts_path: &std::path::Path, legacy_path: &std::path::Path) {
    if !legacy_path.is_file() {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(legacy_path) else { return };
    let val = raw.trim().trim_start_matches('\u{FEFF}').trim();
    let existing = std::fs::read_to_string(shortcuts_path).unwrap_or_default();
    let has_explicit = existing.lines().any(|l| {
        let l = l.trim().trim_start_matches('\u{FEFF}');
        !l.starts_with('#')
            && l.split_once('=')
                .is_some_and(|(id, v)| id.trim() == Action::SearchOpen.id() && Shortcut::parse(v, Action::SearchOpen.global()).is_some())
    });
    if has_explicit {
        let _ = std::fs::remove_file(legacy_path);
        return;
    }
    if let Some(sc) = Shortcut::parse(val, Action::SearchOpen.global()) {
        let mut t = parse_table(&existing);
        t[Action::SearchOpen as usize] = sc;
        let out = format_table(&t);
        if !out.is_empty() && write_atomic(shortcuts_path, &out).is_err() {
            return;
        }
    }
    let _ = std::fs::remove_file(legacy_path);
}

static TABLE: [AtomicU32; ALL.len()] = [const { AtomicU32::new(u32::MAX) }; ALL.len()];
static READ_AT: AtomicU64 = AtomicU64::new(0);

fn store(t: &Table) {
    for (a, s) in TABLE.iter().zip(t) {
        a.store(s.pack(), Relaxed);
    }
    READ_AT.store(now_ms(), Relaxed);
}

/// Reads the file again now.
pub fn reload() {
    if let (Some(f), Some(leg)) = (file(), legacy_launcher_file()) {
        migrate_legacy_launcher_hotkey(&f, &leg);
    }
    store(&parse_table(&file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default()));
}

/// No file access: for hook callbacks. The defaults until the first `reload`/`get`.
pub fn cached(a: Action) -> Shortcut {
    match TABLE[a as usize].load(Relaxed) {
        u32::MAX => a.default(),
        v => Shortcut::unpack(v),
    }
}

/// Snapshot of cached shortcuts without touching the filesystem (safe inside a low-level keyboard hook).
pub fn cached_table() -> Table {
    ALL.map(cached)
}

/// The current shortcut; the file is read again at most once a second, so a program that missed the broadcast follows too.
pub fn get(a: Action) -> Shortcut {
    if TABLE[0].load(Relaxed) == u32::MAX || now_ms().saturating_sub(READ_AT.load(Relaxed)) > 1000 {
        reload();
    }
    cached(a)
}

pub fn snapshot() -> Table {
    get(ALL[0]);
    ALL.map(cached)
}

/// The "shortcuts changed" broadcast message.
pub fn msg() -> u32 {
    static M: AtomicU32 = AtomicU32::new(0);
    match M.load(Relaxed) {
        0 => {
            let n: Vec<u16> = "WinRustShortcutsChanged\0".encode_utf16().collect();
            let m = unsafe { RegisterWindowMessageW(n.as_ptr()) };
            M.store(m, Relaxed);
            m
        }
        m => m,
    }
}

/// Lets an elevated window receive the broadcast of an unelevated settings program (UIPI would drop it).
pub fn allow_broadcast(hwnd: *mut core::ffi::c_void) {
    if !hwnd.is_null() {
        unsafe { ChangeWindowMessageFilterEx(hwnd, msg(), MSGFLT_ALLOW, std::ptr::null_mut()) };
    }
}

fn write_atomic(path: &std::path::Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("shortcuts.txt");
    let tmp = path.with_file_name(format!("{name}.tmp.{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

fn save(t: &Table) -> Result<(), String> {
    let f = file().ok_or("no APPDATA")?;
    let text = format_table(t);
    if text.is_empty() {
        let _ = std::fs::remove_file(&f);
    } else {
        write_atomic(&f, &text)?;
    }
    store(t);
    unsafe { PostMessageW(HWND_BROADCAST, msg(), 0, 0) };
    Ok(())
}

pub fn set(a: Action, s: Shortcut) -> Result<(), String> {
    let mut t = snapshot();
    t[a as usize] = s;
    save(&t)
}

pub fn reset_tool(tool: Tool) -> Result<(), String> {
    let mut t = snapshot();
    ALL.into_iter().filter(|a| a.tool() == tool).for_each(|a| t[a as usize] = a.default());
    save(&t)
}

pub fn reset_all() -> Result<(), String> {
    save(&defaults())
}

/// Win / Ctrl / Alt / Shift held now, as seen by the thread's message queue (for a window's key messages).
pub fn current_mods() -> u32 {
    let down = |vk: u16| unsafe { GetKeyState(vk as i32) } < 0;
    (if down(VK_MENU) { MOD_ALT } else { 0 })
        | (if down(VK_CONTROL) { MOD_CONTROL } else { 0 })
        | (if down(VK_SHIFT) { MOD_SHIFT } else { 0 })
        | (if down(VK_LWIN) || down(VK_RWIN) { MOD_WIN } else { 0 })
}

/// rust-shortcuts.exe: where the installer puts it, else next to this program (a development build).
pub fn tool_exe() -> Option<PathBuf> {
    let installed = std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join(r"rust-shortcuts\rust-shortcuts.exe"));
    let beside = std::env::current_exe().ok().map(|e| e.with_file_name("rust-shortcuts.exe"));
    [installed, beside].into_iter().flatten().find(|p| p.is_file())
}

/// Opens the shortcut settings, on the page of `tool` (a tool id) when given. With the user's normal rights.
pub fn open_tool(tool: Option<&str>) -> bool {
    let Some(exe) = tool_exe() else { return false };
    match tool {
        None => crate::launch::program(&exe.to_string_lossy()),
        Some(t) => crate::launch::executable_args(&exe, &[t]),
    }
}

/// Opens `shortcuts.txt` in Notepad with normal user rights, seeding a commented reference if missing or empty.
pub fn open_file_in_notepad() -> bool {
    let Some(f) = file() else { return false };
    let need_seed = match std::fs::read_to_string(&f) {
        Ok(s) => s.trim().is_empty(),
        Err(_) => true,
    };
    if need_seed && write_atomic(&f, &template_text(&snapshot())).is_err() {
        return false;
    }
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let notepad = PathBuf::from(root).join(r"System32\notepad.exe");
    let arg = f.to_string_lossy();
    crate::launch::executable_args(&notepad, &[&arg])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats() {
        assert_eq!(Shortcut::parse("Win+Shift+S", true), Some(sc(W | S, 0x53)));
        assert_eq!(Shortcut::parse("ctrl+alt+t", true), Some(sc(C | A, 0x54)));
        assert_eq!(Shortcut::parse("Win+`", true), Some(sc(W, 0xC0)));
        assert_eq!(Shortcut::parse("Ctrl+Num+", false), Some(sc(C, 0x6B)));
        assert_eq!(Shortcut::parse("F5", false), Some(sc(0, 0x74)));
        assert_eq!(Shortcut::parse("PrtSc", true), Some(sc(0, 0x2C)));
        assert_eq!(Shortcut::parse("PrintScreen", true), Some(sc(0, 0x2C)));
        assert_eq!(sc(0, 0x2C).format(), "PrtSc");
        assert_eq!(Shortcut::parse("none", true), Some(NONE));
        assert_eq!(Shortcut::parse("Q", true), None, "a bare letter cannot be global");
        assert_eq!(Shortcut::parse("Q", false), Some(sc(0, 0x51)));
        assert_eq!(Shortcut::parse("Ctrl+Shift", false), None);
        assert_eq!(Shortcut::parse("A+B", false), None);
        assert_eq!(sc(C, 0xE2).format(), "Ctrl+0xE2");
        assert_eq!(Shortcut::parse("Ctrl+0xE2", false), Some(sc(C, 0xE2)));
        assert_eq!(Shortcut::parse("0x10", false), None);
        for a in ALL {
            let d = a.default();
            assert_eq!(Shortcut::parse(&d.format(), a.global()), Some(d), "{}", a.id());
            assert_eq!(Shortcut::unpack(d.pack()), d);
        }
        assert_eq!(sc(W | S, 0x53).format(), "Win+Shift+S");
    }

    #[test]
    fn table_keeps_only_changes() {
        assert_eq!(format_table(&defaults()), "");
        let mut t = defaults();
        t[Action::BarTile as usize] = sc(C | S, 0x54);
        t[Action::DiskUp as usize] = NONE;
        let text = format_table(&t);
        assert_eq!(text, "topbar.tile = Ctrl+Shift+T\nwiztree.up = none\n");
        assert_eq!(parse_table(&text), t);
        assert_eq!(parse_table("# c\nbogus = x\ntopbar.tile = Q\nwiztree.up = F9\n")[Action::DiskUp as usize], sc(0, 0x78));
        assert_eq!(parse_table("topbar.tile = Q")[Action::BarTile as usize], Action::BarTile.default(), "bare letter refused for a global one");
    }

    #[test]
    fn ids_are_unique_and_conflicts_are_scoped() {
        let mut ids: Vec<_> = ALL.iter().map(|a| a.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ALL.len());
        let t = defaults();
        // No two actions conflict by default
        for a in ALL {
            assert_eq!(conflict_for(a, a.default(), &t, false), None, "{}", a.id());
        }
        // F5 is refresh in three programs, which never run in one window
        assert_eq!(conflict_for(Action::DiskRefresh, sc(0, 0x74), &t, false), None);
        // Assigning BarTile's global Win+Alt+T to TaskmgrToggle is detected as a conflict
        assert_eq!(conflict_for(Action::TaskmgrToggle, sc(W | A, 0x54), &t, false), Some(Action::BarTile));
        assert_eq!(conflict_for(Action::ExplorerRename, sc(0, 0x74), &t, false), Some(Action::ExplorerRefresh));
    }

    #[test]
    fn write_atomic_handles_bare_and_nested_paths() {
        let base = std::env::temp_dir().join(format!("winrust-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let nested = base.join("sub").join("shortcuts.txt");
        write_atomic(&nested, "search.open = Ctrl+Space\n").unwrap();
        assert_eq!(std::fs::read_to_string(&nested).unwrap(), "search.open = Ctrl+Space\n");
        // Overwrite atomically
        write_atomic(&nested, "search.open = Alt+Space\n").unwrap();
        assert_eq!(std::fs::read_to_string(&nested).unwrap(), "search.open = Alt+Space\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn migrates_legacy_launcher_hotkey_once() {
        let base = std::env::temp_dir().join(format!("winrust-hotkey-mig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let shortcuts = base.join("WinRust").join("shortcuts.txt");
        let legacy = base.join("launcher-hotkey.txt");

        // 1. "off" (with BOM/whitespace/case) migrates to "none" and deletes the legacy file
        std::fs::write(&legacy, "\u{FEFF} OFF \r\n").unwrap();
        migrate_legacy_launcher_hotkey(&shortcuts, &legacy);
        assert!(!legacy.exists());
        let text = std::fs::read_to_string(&shortcuts).unwrap();
        assert_eq!(parse_table(&text)[Action::SearchOpen as usize], NONE);

        // 2. Resetting to defaults removes shortcuts.txt; a second reload keeps the default
        std::fs::remove_file(&shortcuts).unwrap();
        migrate_legacy_launcher_hotkey(&shortcuts, &legacy);
        assert!(!shortcuts.exists());
        assert_eq!(parse_table("")[Action::SearchOpen as usize], Action::SearchOpen.default());

        // 3. Custom combo migrates and preserves other existing shortcuts in shortcuts.txt
        std::fs::create_dir_all(shortcuts.parent().unwrap()).unwrap();
        std::fs::write(&shortcuts, "topbar.tile = Ctrl+Shift+T\n").unwrap();
        std::fs::write(&legacy, "Ctrl+Alt+Space\n").unwrap();
        migrate_legacy_launcher_hotkey(&shortcuts, &legacy);
        assert!(!legacy.exists());
        let t = parse_table(&std::fs::read_to_string(&shortcuts).unwrap());
        assert_eq!(t[Action::SearchOpen as usize], sc(C | A, 0x20));
        assert_eq!(t[Action::BarTile as usize], sc(C | S, 0x54));

        // 4. An explicit search.open in shortcuts.txt is not overwritten by launcher-hotkey.txt
        std::fs::write(&shortcuts, "search.open = Win+Q\n").unwrap();
        std::fs::write(&legacy, "off\n").unwrap();
        migrate_legacy_launcher_hotkey(&shortcuts, &legacy);
        assert!(!legacy.exists());
        let t = parse_table(&std::fs::read_to_string(&shortcuts).unwrap());
        assert_eq!(t[Action::SearchOpen as usize], sc(W, 0x51));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn template_lists_all_actions_and_parses_to_defaults() {
        let txt = template_text(&defaults());
        for a in ALL {
            assert!(txt.contains(a.id()), "missing {}", a.id());
        }
        assert_eq!(parse_table(&txt), defaults());
        let edited = format!("{txt}\nsearch.open = Ctrl+Space\n");
        assert_eq!(parse_table(&edited)[Action::SearchOpen as usize], sc(C, 0x20));
    }
}
