//! topbar: run (split out of main.rs; shares its items through `super::*`).
use super::*;

use i18n::shortcuts::{self as sc, Action};
pub(super) static WIN_ALONE: AtomicBool = AtomicBool::new(false);
pub(super) static REMOTE_FG: AtomicBool = AtomicBool::new(false);
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize};

const PROBE_TAG: usize = 0x5752_5442;
static TILE_KEY_DOWN: AtomicBool = AtomicBool::new(false);
static TILE_VK: AtomicU32 = AtomicU32::new(0);
static WIN_DOWN: AtomicU8 = AtomicU8::new(0); // LWin 1, RWin 2, from every event the hook sees
static SWALLOWED_WIN: AtomicU8 = AtomicU8::new(0); // LWin 1, RWin 2 swallowed at key-down when SendInput was blocked
static SWALLOWED_L: AtomicBool = AtomicBool::new(false);
static CHORD_NEEDS_E8: AtomicBool = AtomicBool::new(false);
static SENDINPUT_BLOCKED: AtomicBool = AtomicBool::new(false);
static SUPPRESS_STOCK_START_UNTIL: AtomicU64 = AtomicU64::new(0);
static WIN_HELD: AtomicU32 = AtomicU32::new(0); // Win+key still down: auto-repeat must not re-fire the action
static PREV_DESKTOP: AtomicUsize = AtomicUsize::new(usize::MAX);

thread_local! {
    static SWALLOWED_KEYS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SynthKey {
    Mask { tag: usize },
    Release { vk: u16, extended: bool },
}

static SYNTH: std::sync::OnceLock<Option<std::sync::mpsc::SyncSender<SynthKey>>> = std::sync::OnceLock::new();

/// Spawns the dedicated worker thread that runs `SendInput` off the `WH_KEYBOARD_LL` thread.
/// Called during startup via `update_remote_fg` before `SetWindowsHookExW` so `kb_hook` never spawns an OS thread
/// or calls `SendInput` synchronously, which deadlocks upstream hooks blocked in `CallNextHookEx` until `LowLevelHooksTimeout` (#1069).
fn init_synth() {
    SYNTH.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<SynthKey>(16);
        std::thread::Builder::new().name("kb-synth".into()).spawn(move || {
            for cmd in rx {
                let ok = unsafe {
                    match cmd {
                        SynthKey::Mask { tag } => tap_e8(tag),
                        SynthKey::Release { vk, extended } => masked_release(vk, extended),
                    }
                };
                if !ok {
                    SENDINPUT_BLOCKED.store(true, Relaxed);
                    if matches!(cmd, SynthKey::Release { .. }) {
                        unsafe { note_suppress(false) };
                    }
                } else if !matches!(cmd, SynthKey::Mask { tag: PROBE_TAG }) {
                    SENDINPUT_BLOCKED.store(false, Relaxed);
                }
            }
        }).ok().map(|_| tx)
    });
}

fn send_synth(tx: Option<&std::sync::mpsc::SyncSender<SynthKey>>, blocked: bool, cmd: SynthKey) -> bool {
    if blocked {
        return false;
    }
    tx.is_some_and(|tx| tx.try_send(cmd).is_ok())
}

fn queue_mask(tag: usize) -> bool {
    send_synth(SYNTH.get().and_then(Option::as_ref), SENDINPUT_BLOCKED.load(Relaxed), SynthKey::Mask { tag })
}

fn queue_release(vk: u16, extended: bool) -> bool {
    send_synth(SYNTH.get().and_then(Option::as_ref), SENDINPUT_BLOCKED.load(Relaxed), SynthKey::Release { vk, extended })
}

/// True when the foreground process rejects our `TOKEN_QUERY` (elevated under UIPI or protected anti-cheat),
/// meaning `SendInput` from this process will be blocked.
unsafe fn fg_blocks_synth(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{ERROR_ACCESS_DENIED, GetLastError},
        Security::TOKEN_QUERY,
        System::Threading::{OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if proc.is_null() {
        return GetLastError() == ERROR_ACCESS_DENIED;
    }
    let mut tok: HANDLE = null_mut();
    let ok = OpenProcessToken(proc, TOKEN_QUERY, &mut tok);
    let err = if ok == 0 { GetLastError() } else { 0 };
    CloseHandle(proc);
    if ok != 0 {
        CloseHandle(tok);
        false
    } else {
        err == ERROR_ACCESS_DENIED
    }
}

fn should_probe_win(fullscreen: bool, blocked: bool, already_down: bool) -> bool {
    !already_down && (fullscreen || blocked)
}

fn arm_suppress(now: u64, sent: bool, fullscreen: bool) -> u64 {
    if !sent || fullscreen { now.saturating_add(1200) } else { 0 }
}

pub(super) unsafe fn suppressing_stock_start() -> bool {
    now_ms() <= SUPPRESS_STOCK_START_UNTIL.load(Relaxed)
}

pub(super) unsafe fn is_stock_start(w: HWND) -> bool {
    !w.is_null() && exe_of(w).to_lowercase().ends_with("\\startmenuexperiencehost.exe")
}

pub(super) unsafe fn launcher_hwnd() -> HWND {
    let mut h: HWND = null_mut();
    EnumWindows(Some(find_launcher), &mut h as *mut _ as LPARAM);
    h
}

pub(super) unsafe fn allow_fg(w: HWND) {
    let mut pid = 0;
    GetWindowThreadProcessId(w, &mut pid);
    if pid != 0 {
        AllowSetForegroundWindow(pid);
    }
}

unsafe fn note_suppress(sent: bool) {
    let until = arm_suppress(now_ms(), sent, FULLSCREEN.load(Relaxed));
    if until > 0 {
        SUPPRESS_STOCK_START_UNTIL.store(until, Relaxed);
    }
}

/// A key between Win down and up, so Windows does not open its Start on the release. When SendInput is blocked (a protected
/// game in front) the Win release retries it, and a stock Start that opens anyway is pushed back behind ours.
unsafe fn suppress_start() {
    WIN_ALONE.store(false, Relaxed);
    let queued = queue_mask(0);
    if !queued {
        CHORD_NEEDS_E8.store(true, Relaxed);
    }
    note_suppress(queued);
}

/// The Win keys Windows still holds down although their release already went by.
fn stuck_win(seen: u8, system: u8) -> u8 {
    system & !seen
}

/// Tracks LWin (1) and RWin (2) from events the hook sees; Win+L clears them because the release goes to the Secure Desktop.
fn win_down_after(seen: u8, vk: u32, down: bool) -> u8 {
    if vk == b'L' as u32 && down && seen != 0 {
        return 0;
    }
    let bit = match vk as u16 { VK_LWIN => 1, VK_RWIN => 2, _ => return seen };
    if down { seen | bit } else { seen & !bit }
}

/// True when the foreground window is a remote desktop or VM session that owns Win / Alt+Tab keys (#771).
fn is_remote_desktop_window(class: &str, exe_file: &str) -> bool {
    if matches!(class, "#32770" | "#32768" | "tooltips_class32") {
        return false; // standard dialogs, menus, tooltips (e.g. mstsc's connection dialog)
    }
    if matches!(class, "TscShellContainerClass" | "TSSHELLWND" | "VMUIFrame" | "VMPlayerFrame") {
        return true;
    }
    let file = exe_file.to_ascii_lowercase();
    matches!(
        file.as_str(),
        "sunloginclient.exe"
            | "orayremote.exe"
            | "todesk.exe"
            | "anydesk.exe"
            | "rustdesk.exe"
            | "teamviewer.exe"
            | "parsecd.exe"
            | "moonlight.exe"
            | "vncviewer.exe"
            | "tvnviewer.exe"
            | "vmware-vmrc.exe"
            | "virtualboxvm.exe"
            | "vmconnect.exe"
            | "nxplayer.exe"
    ) || file.starts_with("qemu-system-")
}

/// Updates `REMOTE_FG` and `SENDINPUT_BLOCKED` on the UI thread so `kb_hook` never queries process or window state.
pub(super) unsafe fn update_remote_fg(fg: HWND) {
    init_synth();
    if fg.is_null() || IsWindowVisible(fg) == 0 || IsIconic(fg) != 0 {
        REMOTE_FG.store(false, Relaxed);
        SENDINPUT_BLOCKED.store(false, Relaxed);
        return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(fg, &mut pid);
    if pid == std::process::id() {
        REMOTE_FG.store(false, Relaxed);
        SENDINPUT_BLOCKED.store(false, Relaxed);
        return;
    }
    SENDINPUT_BLOCKED.store(fg_blocks_synth(pid), Relaxed);
    let mut cls = [0u16; 64];
    let n = GetClassNameW(fg, cls.as_mut_ptr(), 64).max(0) as usize;
    let class = String::from_utf16_lossy(&cls[..n]);
    let exe = exe_of(fg);
    let file = exe.rsplit('\\').next().unwrap_or("");
    REMOTE_FG.store(is_remote_desktop_window(&class, file), Relaxed);
}

/// (current index, desktop count) from the registry.
fn desktops() -> Option<(usize, usize)> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW};
    let key = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops");
    let get = |name: &str| -> Option<Vec<u8>> {
        let n = wide(name);
        let mut buf = vec![0u8; 1024];
        let mut len = buf.len() as u32;
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), n.as_ptr(), RRF_RT_REG_BINARY, null_mut(), buf.as_mut_ptr().cast(), &mut len) };
        (r == 0).then(|| { buf.truncate(len as usize); buf })
    };
    index_in(&get("VirtualDesktopIDs")?, &get("CurrentVirtualDesktop")?)
}

fn index_in(ids: &[u8], cur: &[u8]) -> Option<(usize, usize)> {
    let i = ids.as_chunks::<16>().0.iter().position(|c| c == cur)?;
    Some((i, ids.len() / 16))
}

/// Switches to virtual desktop `target` using Win+Ctrl+Left/Right (if `with_win` is false, Win is already held by the user).
/// shortcut: relies on Windows' own virtual desktop shortcuts being enabled.
fn switch_desktop(target: usize, with_win: bool) {
    let Some((cur, count)) = desktops() else { return };
    if target == cur || target >= count { return }
    PREV_DESKTOP.store(cur, Relaxed);
    let key = if target > cur { VK_RIGHT } else { VK_LEFT };
    let tap = |vk: u16, up: bool| key_input(vk, if up { KEYEVENTF_KEYUP } else { 0 }, 0);
    for _ in 0..cur.abs_diff(target) {
        if with_win {
            let seq = [tap(VK_LWIN, false), tap(VK_CONTROL, false), tap(key, false), tap(key, true), tap(VK_CONTROL, true), tap(0xE8, false), tap(0xE8, true), tap(VK_LWIN, true)];
            unsafe { SendInput(seq.len() as u32, seq.as_ptr(), size_of::<INPUT>() as i32) };
        } else {
            let seq = [tap(VK_CONTROL, false), tap(key, false), tap(key, true), tap(VK_CONTROL, true)];
            unsafe { SendInput(seq.len() as u32, seq.as_ptr(), size_of::<INPUT>() as i32) };
        }
    }
}

/// The Task View button's right-click menu while Explorer is the shell (#367, #294): one row per virtual desktop (the
/// current one marked, a click goes there), then a new desktop, closing this one and Task View, through Windows' own
/// shortcuts. Moving a window to another desktop is in Task View itself.
pub(crate) unsafe fn desktops_menu(x: i32) {
    let (cur, count) = desktops().map_or((0, 1), |(c, n)| (c, n.clamp(1, 9)));
    let mut items: Vec<fly::MItem> = (0..count)
        .map(|i| fly::MItem::new(tf!("Рабочий стол {}", "Desktop {}", ja: "デスクトップ {}", pt: "Área de trabalho {}", zh: "桌面 {}", es: "Escritorio {}", de: "Desktop {}", fr: "Bureau {}", tr: "Masaüstü {}", tw: "桌面 {}", ko: "데스크톱 {}", i + 1)).on(i == cur))
        .collect();
    items.push(fly::MItem::new(t!("Новый рабочий стол", "New desktop", ja: "新しいデスクトップ", pt: "Nova área de trabalho", zh: "新建桌面", es: "Nuevo escritorio", de: "Neuer Desktop", fr: "Nouveau bureau", tr: "Yeni masaüstü", tw: "新增桌面", ko: "새 데스크톱")).hint("Ctrl+Win+D").sep());
    if count > 1 {
        items.push(fly::MItem::new(t!("Закрыть этот рабочий стол", "Close this desktop", ja: "このデスクトップを閉じる", pt: "Fechar esta área de trabalho", zh: "关闭此桌面", es: "Cerrar este escritorio", de: "Diesen Desktop schließen", fr: "Fermer ce bureau", tr: "Bu masaüstünü kapat", tw: "關閉此桌面", ko: "이 데스크톱 닫기")).hint("Ctrl+Win+F4"));
    }
    items.push(fly::MItem::new(t!("Представление задач", "Task View", ja: "タスク ビュー", pt: "Visão de Tarefas", zh: "任务视图", es: "Vista de tareas", de: "Aktive Anwendungen", fr: "Affichage des tâches", tr: "Görev Görünümü", tw: "工作檢視", ko: "작업 보기")).hint("Win+Tab").sep());
    let title = t!("Рабочие столы", "Desktops", ja: "デスクトップ", pt: "Áreas de trabalho", zh: "桌面", es: "Escritorios", de: "Desktops", fr: "Bureaux", tr: "Masaüstleri", tw: "桌面", ko: "데스크톱");
    let sub = t!("Колесо мыши на кнопке тоже переключает", "The mouse wheel on the button switches too", ja: "ボタン上のホイールでも切り替え", pt: "A roda do mouse no botão também alterna", zh: "在按钮上滚动滚轮也可切换", es: "La rueda del ratón en el botón también cambia", de: "Das Mausrad auf der Schaltfläche wechselt auch", fr: "La molette sur le bouton change aussi de bureau", tr: "Düğme üzerinde fare tekerleği de geçiş yapar", tw: "在按鈕上捲動滾輪也可切換", ko: "버튼 위에서 마우스 휠로도 전환");
    fly::menu(x, Some((null_mut(), "\u{E7C4}", title.to_string(), sub.to_string())), items, move |i| match i {
        i if i < count => step_desktops(i as isize - cur as isize),
        i if i == count => keys(&[VK_CONTROL, VK_LWIN, b'D' as u16]),
        i if i == count + 1 && count > 1 => keys(&[VK_CONTROL, VK_LWIN, VK_F4]),
        _ => keys(&[VK_LWIN, VK_TAB]),
    });
}

/// Moves `by` virtual desktops to the right (left when negative) with Ctrl+Win+arrow, which needs Explorer.
pub(crate) unsafe fn step_desktops(by: isize) {
    for _ in 0..by.unsigned_abs() {
        keys(&[VK_CONTROL, VK_LWIN, if by > 0 { VK_RIGHT } else { VK_LEFT }]);
    }
}

/// The Windows "Run" box. `rundll32 shell32.dll,#61` cannot do it: ordinal 61 is RunFileDlg(hwnd, icon, dir, title,
/// prompt, flags) and rundll32 passes other arguments. Its own thread: the box runs a modal loop until closed.
pub(crate) fn run_dialog() {
    std::thread::spawn(|| unsafe {
        let sh = LoadLibraryW(wide("shell32.dll").as_ptr());
        if let Some(f) = GetProcAddress(sh, 61 as *const u8) {
            type RunFileDlg = unsafe extern "system" fn(HWND, HICON, *const u16, *const u16, *const u16, u32);
            std::mem::transmute::<_, RunFileDlg>(f)(null_mut(), null_mut(), null(), null(), null(), 0);
        }
    });
}

/// Win+R and the Start menu's "Run": rs-launcher's own Run mode when it runs (history, folder completion, the WinRust
/// look), else the Windows box.
pub(crate) unsafe fn run_box() {
    let h = launcher_hwnd();
    if h.is_null() {
        return run_dialog();
    }
    allow_fg(h); // the card must take the keyboard, or the typing goes to the window below
    PostMessageW(h, WM_HOTKEY, 2, 0); // id 2: Run mode (1 is its Alt+Space)
}

/// Win key on its own opens our Start. Runs on its own thread so a busy bar can never stall the system keyboard.
pub(crate) unsafe extern "system" fn kb_hook(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n >= 0 {
        let k = &*(l as *const KBDLLHOOKSTRUCT);
        let down0 = w == WM_KEYDOWN as usize || w == WM_SYSKEYDOWN as usize;
        // the settings window waits for the new screenshot hotkey
        if down0 && settings::record_key(k.vkCode) {
            WIN_ALONE.store(false, Relaxed); // Win+something: letting Win go must not open Start
            return 1;
        }
        // the island shows Caps Lock and the volume the moment the key goes down (the keys do their work as ever)
        if k.vkCode == VK_CAPITAL as u32 {
            static HELD: AtomicBool = AtomicBool::new(false); // a held key repeats, but switches only once
            if !down0 {
                HELD.store(false, Relaxed);
            } else if !HELD.swap(true, Relaxed) {
                island::keys(1);
            }
        } else if down0 && [VK_VOLUME_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE].iter().any(|&vk| k.vkCode == vk as u32) {
            island::keys(0);
        }
        // without explorer nobody handles the volume keys, and Surface's power + volume-up arrives as an injected Win+PrtSc
        // (the injected events are skipped below, so these two are taken before that check)
        if !EXPLORER_UP.load(Relaxed) {
            let vol = [(VK_VOLUME_UP, 0), (VK_VOLUME_DOWN, 1), (VK_VOLUME_MUTE, 2)].into_iter().find(|&(vk, _)| k.vkCode == vk as u32);
            if let Some((_, v)) = vol {
                if down0 {
                    crate::popups::request_vol_osd();
                    PostMessageW(BAR.load(Relaxed) as HWND, VOLKEY, v, 0);
                }
                return 1;
            }
            if k.vkCode == VK_SNAPSHOT as u32 && k.flags & LLKHF_INJECTED != 0 && !crate::snip::external_capture_running() {
                if down0 {
                    let alt = GetAsyncKeyState(VK_MENU as i32) < 0;
                    PostMessageW(BAR.load(Relaxed) as HWND, SNIP, if alt { 3 } else { 1 }, 0);
                }
                return 1;
            }
        }
        // A three-finger touchpad tap set to "Search" (the default) is injected by Windows as Win+Ctrl+Shift+F22. Our hook skips
        // injected keys below, so it opened Windows' own search and shell flyout over the bar. With rust-search running, the tap
        // opens our search card as Win+S does; the F22 is swallowed and an E8 stands in for it, so Win's release opens no Start.
        if k.vkCode == VK_F22 as u32 && k.flags & LLKHF_INJECTED != 0 {
            let held = |vk: u16| GetAsyncKeyState(vk as i32) < 0;
            if touchpad_search_tap(held(VK_LWIN) || held(VK_RWIN), held(VK_CONTROL), held(VK_SHIFT), held(VK_MENU)) {
                let h = FindWindowW(wide("rs_launcher").as_ptr(), null());
                if !h.is_null() {
                    if down0 {
                        queue_mask(0);
                        let mut pid = 0;
                        GetWindowThreadProcessId(h, &mut pid);
                        AllowSetForegroundWindow(pid);
                        PostMessageW(h, WM_HOTKEY, 1, 0); // id 1: search mode, like Win+S
                    }
                    return 1;
                }
            }
        }
        // Ignore our own SendInput capability probe so it never clears WIN_ALONE.
        if k.vkCode == 0xE8 && k.dwExtraInfo == PROBE_TAG {
            return CallNextHookEx(null_mut(), n, w, l);
        }
        // 0xE8 means "Win was used"
        if k.vkCode == 0xE8 && down0 {
            WIN_ALONE.store(false, Relaxed);
        }
        let prev_win = WIN_DOWN.load(Relaxed);
        let next_win = win_down_after(prev_win, k.vkCode, down0);
        if next_win != prev_win {
            WIN_DOWN.store(next_win, Relaxed);
            if k.vkCode == b'L' as u32 && down0 {
                WIN_ALONE.store(false, Relaxed); // Win+L release goes to the Secure Desktop
            }
        } else if !matches!(k.vkCode as u16, VK_LWIN | VK_RWIN) && down0 && k.flags & LLKHF_INJECTED == 0 {
            // a lost release leaves Win held: typing G then opened the Game Bar (#308)
            let sys = (GetAsyncKeyState(VK_LWIN as i32) < 0) as u8 | ((GetAsyncKeyState(VK_RWIN as i32) < 0) as u8) << 1;
            let stuck = stuck_win(next_win, sys);
            for (bit, vk) in [(1, VK_LWIN), (2, VK_RWIN)] {
                if stuck & bit != 0 {
                    queue_release(vk, true);
                }
            }
        }
        if k.flags & LLKHF_INJECTED == 0 {
            if !down0 && WIN_HELD.load(Relaxed) == k.vkCode {
                WIN_HELD.store(0, Relaxed); // also when Win was let go first
            }
            // the release of a key swallowed at key-down (SendInput blocked) is swallowed too
            if !down0 {
                if k.vkCode == b'L' as u32 && SWALLOWED_L.swap(false, Relaxed) {
                    return 1;
                }
                let swallowed_key = SWALLOWED_KEYS.with_borrow_mut(|keys| {
                    keys.iter().position(|&vk| vk == k.vkCode).map(|i| keys.swap_remove(i)).is_some()
                });
                if swallowed_key {
                    return 1;
                }
            }
            // Let remote desktop / VM clients handle Win, Win+<key>, and Alt+Tab themselves (#771).
            if REMOTE_FG.load(Relaxed) && !SWITCHING.load(Relaxed) {
                WIN_ALONE.store(false, Relaxed);
                return CallNextHookEx(null_mut(), n, w, l);
            }
            // Win+Shift+S is our own region clipper (also under Explorer); without explorer nobody opens the screen
            // capture either: PrtSc (when Windows is set to snip with it; otherwise it copies the screen by itself) does it here
            let held = |vk: u16| GetAsyncKeyState(vk as i32) < 0;
            // Win counts as held also when it was swallowed (SendInput blocked): Windows then never saw it go down
            let held_win = || held(VK_LWIN) || held(VK_RWIN) || WIN_DOWN.load(Relaxed) != 0;
            // Win+L while Win was swallowed: Windows never sees the chord, so lock here
            if k.vkCode == b'L' as u32 && down0 && SWALLOWED_WIN.load(Relaxed) != 0 && !held(VK_CONTROL) && !held(VK_MENU) && !held(VK_SHIFT) {
                if !SWALLOWED_L.swap(true, Relaxed) {
                    WIN_ALONE.store(false, Relaxed);
                    CHORD_NEEDS_E8.store(false, Relaxed);
                    WIN_DOWN.store(0, Relaxed);
                    let _ = Command::new("rundll32.exe").args(["user32.dll,LockWorkStation"]).creation_flags(NO_WINDOW).spawn();
                }
                return 1;
            }
            // the shortcuts are the configurable ones (rust-shortcuts); only the lock-free cached table is read here
            let cur = (if held(VK_MENU) || k.flags & LLKHF_ALTDOWN != 0 { sc::MOD_ALT } else { 0 })
                | (if held(VK_CONTROL) { sc::MOD_CONTROL } else { 0 })
                | (if held(VK_SHIFT) { sc::MOD_SHIFT } else { 0 })
                | (if held_win() { sc::MOD_WIN } else { 0 });
            let is = |a: Action| sc::cached(a).matches(cur, k.vkCode);
            // a key between Win/Alt down and up: no Start menu or window menu bar on release
            let eat_win = || {
                if cur & sc::MOD_WIN != 0 {
                    suppress_start();
                } else {
                    WIN_ALONE.store(false, Relaxed);
                    if cur & sc::MOD_ALT != 0 {
                        queue_mask(0);
                    }
                }
            };
            // Win+B: keyboard focus to the notification area (the tray), from any window, as in Windows
            if k.vkCode == b'B' as u32 && cur == sc::MOD_WIN {
                if down0 && WIN_HELD.swap(k.vkCode, Relaxed) != k.vkCode {
                    eat_win();
                    PostMessageW(BAR.load(Relaxed) as HWND, crate::kb::WM_KB_FROM_DESKTOP, 2, 0);
                }
                return 1;
            }
            // the tiling shortcut (default Ctrl+Alt+T) runs the same action as the bar settings window, once per key press
            if k.vkCode == TILE_VK.load(Relaxed) && !down0 && TILE_KEY_DOWN.swap(false, Relaxed) {
                return 1;
            }
            if down0 && is(Action::BarTile) {
                if !TILE_KEY_DOWN.swap(true, Relaxed) {
                    eat_win();
                    TILE_VK.store(k.vkCode, Relaxed);
                    PostMessageW(BAR.load(Relaxed) as HWND, TILE_WINDOWS, 0, 0);
                }
                return 1;
            }
            // Win+Shift+R: record the screen, or end the recording
            if crate::snip::records(opt(Opt::NoSnip) != 0, sc::cached(Action::BarRecord), cur, k.vkCode) {
                if down0 && WIN_HELD.swap(k.vkCode, Relaxed) != k.vkCode {
                    eat_win();
                    PostMessageW(BAR.load(Relaxed) as HWND, SNIP, 6, 0);
                }
                return 1;
            }
            let capture = crate::snip::owned(
                opt(Opt::NoSnip) != 0,
                crate::snip::external_capture_running(),
                EXPLORER_UP.load(Relaxed),
                opt(Opt::ShotAlways) != 0,
                sc::cached(Action::BarScreenshot),
                sc::cached(Action::BarSnip),
                cur,
                k.vkCode,
                down0,
            );
            // ShareX owns PrtSc while it runs (#1079); the process list is read only on that key press
            if let Some(capture) = capture.filter(|_| k.vkCode != VK_SNAPSHOT as u32 || !winrust_common::proc::list().iter().any(|(_, n)| n.eq_ignore_ascii_case("ShareX.exe"))) {
                if down0 && WIN_HELD.swap(k.vkCode, Relaxed) != k.vkCode {
                    if cur & sc::MOD_WIN != 0 {
                        // a key between Win down and up, so Windows does not open Start on release (the same key keeps a
                        // released Alt from opening the window's menu)
                        suppress_start();
                    } else {
                        WIN_ALONE.store(false, Relaxed);
                        if cur & sc::MOD_ALT != 0 {
                            // a key between Alt down and up, so Windows does not open the window's menu on release
                            queue_mask(0);
                        }
                    }
                    let wp = match capture {
                        crate::snip::Snip::Region => 0,
                        crate::snip::Snip::Screen => 1,
                        crate::snip::Snip::Window => 3,
                    };
                    PostMessageW(BAR.load(Relaxed) as HWND, SNIP, wp, 0);
                }
                return 1;
            }
            // Win+1..9: the n-th app button of the bar (Windows 11 taskbar behaviour)
            if (0x31..=0x39).contains(&k.vkCode) && held_win() && !held(VK_CONTROL) && !held(VK_MENU) && !held(VK_SHIFT) {
                if down0 {
                    suppress_start(); // a key between Win down and up: no Start menu on release
                    PostMessageW(BAR.load(Relaxed) as HWND, WIN_NUM, k.vkCode as usize - 0x31, 0);
                }
                return 1;
            }
            // Virtual desktop hotkeys (default Win+Ctrl+1..3 -> desktop 1..3, Win+` -> previous desktop)
            let desktop_id = [Action::Desktop1, Action::Desktop2, Action::Desktop3]
                .into_iter()
                .enumerate()
                .find_map(|(i, a)| is(a).then_some(i))
                .or_else(|| is(Action::DesktopPrev).then_some(usize::MAX));
            if let Some(id) = desktop_id {
                if !sc::is_modifier_vk(k.vkCode) {
                    if down0 && WIN_HELD.swap(k.vkCode, Relaxed) != k.vkCode {
                        eat_win();
                        let need_win = cur & sc::MOD_WIN == 0;
                        std::thread::spawn(move || switch_desktop(if id == usize::MAX { PREV_DESKTOP.load(Relaxed) } else { id }, need_win));
                    }
                    return 1;
                }
            }
            // Win+Space / Win+Shift+Space: without explorer nobody switches the keyboard layout (Alt+Shift still works, the
            // system handles that one itself). Our own Start in front: the system switcher's request never reaches the elevated
            // bar (UIPI drops it), so it is done here too (#105).
            if (!system_switcher() || own_foreground()) && k.vkCode == VK_SPACE as u32 && held_win() && !held(VK_CONTROL) && !held(VK_MENU) {
                if down0 {
                    suppress_start(); // a key between Win down and up: no Start menu on release
                    PostMessageW(BAR.load(Relaxed) as HWND, NEXT_LANG, held(VK_SHIFT) as usize, 0);
                }
                return 1;
            }
            // Open files / Show desktop / Open settings / Open terminal: handled in this elevated hook
            // (default Win+E / Win+D / Win+I / Win+T)
            if let Some(act) = match_shell_hook(&sc::cached_table(), cur, k.vkCode) {
                if !sc::is_modifier_vk(k.vkCode) {
                    let files_default = sc::cached(Action::ShellOpenFiles) == Action::ShellOpenFiles.default();
                    if owns_shell_hook(act, files_default, file_manager::replacement().is_some()) {
                        if down0 && WIN_HELD.swap(k.vkCode, Relaxed) != k.vkCode {
                            eat_win();
                            match act {
                                ShellHook::Files => { std::thread::spawn(|| unsafe { open(&wide(winrust_common::THIS_PC)); }); }
                                // Show desktop: the shortcut alone may be primary-only (setting read on each press)
                                ShellHook::Desktop => { std::thread::spawn(winrust_common::desktop::toggle_shortcut); }
                                ShellHook::Settings => { std::thread::spawn(|| winrust_common::settings::open("ms-settings:")); }
                                ShellHook::Terminal => { std::thread::spawn(|| unsafe { open_terminal(); }); }
                            }
                        }
                        return 1;
                    }
                }
            }
            // Win+R: always our Run box, also while Explorer runs (lent to Settings, or not replaced): its own box is the plain one
            if is(Action::SearchRun) {
                if down0 {
                    eat_win();
                    run_box();
                }
                return 1;
            }
            // Win+S / Win+Q: our search card when it runs (rust-search switches Windows' own search off, so they opened nothing)
            if is(Action::SearchWinS) || matches_win_q_fallback(&sc::cached_table(), cur, k.vkCode) {
                let h = launcher_hwnd();
                if !h.is_null() {
                    if down0 {
                        eat_win();
                        allow_fg(h);
                        PostMessageW(h, WM_HOTKEY, 1, 0); // id 1: search mode, like Win+S
                    }
                    return 1;
                }
            }
            // Win+V: clipboard history is Explorer's; without it, ours (#171)
            // (a shortcut of the user's own is ours also while Explorer runs: Explorer does not know it)
            if (!EXPLORER_UP.load(Relaxed) || sc::cached(Action::BarClip) != Action::BarClip.default()) && is(Action::BarClip) {
                if down0 {
                    eat_win();
                    PostMessageW(BAR.load(Relaxed) as HWND, WIN_V, 0, 0);
                }
                return 1;
            }
            // Win+. / Win+;: emoji picker is Explorer's; without it, ours (#581)
            // (a shortcut of the user's own is ours also while Explorer runs: Explorer does not know it)
            if matches_emoji_hook(&sc::cached_table(), cur, k.vkCode, EXPLORER_UP.load(Relaxed)) {
                if down0 {
                    eat_win();
                    PostMessageW(BAR.load(Relaxed) as HWND, WIN_EMOJI, 0, 0);
                }
                return 1;
            }
            // Win+arrows (snap, maximize, minimize; with Shift Left/Right: to the next monitor), Win+M, Win+Shift+M and Win+Home
            // are Explorer's; without it, ours (a shortcut of the user's own is ours also while Explorer runs).
            // Ctrl+Win+Left/Right stay Windows' own (virtual desktops, also sent by switch_desktop).
            if let Some((msg, wp, lp)) = match_window_mgmt_hook(&sc::cached_table(), cur, k.vkCode, EXPLORER_UP.load(Relaxed)) {
                // once per press: a held key must not throw the window across every slot
                if down0 && WIN_HELD.swap(k.vkCode, Relaxed) != k.vkCode {
                    eat_win();
                    PostMessageW(BAR.load(Relaxed) as HWND, msg, wp, lp);
                }
                return 1;
            }
            // Win+X: our power-user menu (the one Start's right click opens); Explorer's needs its own taskbar, which is hidden
            if is(Action::BarPowerMenu) {
                if down0 {
                    eat_win();
                    PostMessageW(BAR.load(Relaxed) as HWND, WIN_X, 0, 0);
                }
                return 1;
            }
            let down = w == WM_KEYDOWN as usize || w == WM_SYSKEYDOWN as usize;
            let bar = BAR.load(Relaxed) as HWND;
            // Alt+Tab: our own switcher. Without explorer Windows only flips to the next window blindly, and a fullscreen
            // game often takes the focus straight back.
            if k.vkCode == VK_TAB as u32 && k.flags & LLKHF_ALTDOWN != 0 && GetAsyncKeyState(VK_CONTROL as i32) >= 0 {
                if down {
                    SWITCHING.store(true, Relaxed);
                    PostMessageW(bar, ALT_TAB, (GetAsyncKeyState(VK_SHIFT as i32) < 0) as usize, 0);
                }
                return 1;
            }
            if SWITCHING.load(Relaxed) {
                if k.vkCode == VK_ESCAPE as u32 && down {
                    SWITCHING.store(false, Relaxed);
                    PostMessageW(bar, ALT_UP, 1, 0);
                    return 1;
                }
                // the switcher owns these keys while open (they must not reach the app behind it, #92)
                if matches!(k.vkCode as u16, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_DELETE | VK_RETURN) {
                    if down {
                        match k.vkCode as u16 {
                            VK_LEFT | VK_UP => { PostMessageW(bar, ALT_TAB, 1, 0); }
                            VK_RIGHT | VK_DOWN => { PostMessageW(bar, ALT_TAB, 0, 0); }
                            VK_DELETE => { PostMessageW(bar, ALT_UP, 2, 0); }
                            _ => {
                                // Enter: switch now; the Alt release afterwards must not open the menu bar
                                SWITCHING.store(false, Relaxed);
                                PostMessageW(bar, ALT_UP, 0, 0);
                                queue_mask(0);
                            }
                        }
                    }
                    return 1;
                }
                if matches!(k.vkCode as u16, VK_LMENU | VK_RMENU | VK_MENU) && !down {
                    SWITCHING.store(false, Relaxed);
                    // Swallow the real Alt release and send [0xE8, Alt-up] atomically off-hook so the real Alt-up
                    // cannot outrun the mask and open the target app's menu bar.
                    let queued = queue_release(k.vkCode as u16, k.vkCode as u16 == VK_RMENU);
                    PostMessageW(bar, ALT_UP, 0, 0);
                    if queued {
                        return 1;
                    }
                }
            }
            if k.vkCode == VK_LWIN as u32 || k.vkCode == VK_RWIN as u32 {
                let win_bit = if k.vkCode == VK_LWIN as u32 { 1 } else { 2 };
                if down {
                    let already_down = prev_win & win_bit != 0;
                    if !already_down {
                        // Clear any stale bit left behind by Win+L switching straight to the Secure Desktop.
                        SWALLOWED_WIN.fetch_and(!win_bit, Relaxed);
                        WIN_ALONE.store(true, Relaxed);
                    }
                    if SWALLOWED_WIN.load(Relaxed) & win_bit != 0 {
                        return 1;
                    }
                    // a protected game blocks SendInput: then no 0xE8 can keep the stock Start shut, so Win is swallowed
                    if should_probe_win(FULLSCREEN.load(Relaxed), SENDINPUT_BLOCKED.load(Relaxed), already_down) {
                        if SENDINPUT_BLOCKED.load(Relaxed) {
                            SWALLOWED_WIN.fetch_or(win_bit, Relaxed);
                            return 1;
                        }
                        queue_mask(PROBE_TAG);
                    }
                } else if SWALLOWED_WIN.fetch_and(!win_bit, Relaxed) & win_bit != 0 {
                    if WIN_ALONE.swap(false, Relaxed) {
                        note_suppress(false);
                        PostMessageW(BAR.load(Relaxed) as HWND, WIN_START, 0, 0);
                    }
                    CHORD_NEEDS_E8.store(false, Relaxed);
                    return 1;
                } else if WIN_ALONE.swap(false, Relaxed) {
                    // A lone Win *release* is what opens Windows' own Start. An E8 sent from here used to be queued behind
                    // the release already being dispatched, so the shell sometimes saw no other key in time and opened its
                    // Start on top of ours. Swallow the real release and hand the shell an E8 and then a synthetic Win-up:
                    // it sees a key between down and up (so no Start), and the synthetic up still clears the Win key for
                    // everything else (our own hook skips it: injected). A Win+key chord never reaches here: the key down
                    // clears WIN_ALONE before the release.
                    let queued = queue_release(k.vkCode as u16, true);
                    if queued {
                        note_suppress(true);
                        PostMessageW(BAR.load(Relaxed) as HWND, WIN_START, 0, 0);
                        return 1; // otherwise (UIPI/blocked, queue full, or worker unavailable) let the real release through without double Start
                    }
                    note_suppress(false);
                } else if CHORD_NEEDS_E8.swap(false, Relaxed) {
                    // If a chord's 0xE8 failed while a protected game had focus, try masked_release now that focus may have moved.
                    if queue_release(k.vkCode as u16, true) {
                        return 1;
                    }
                    note_suppress(false);
                }
            } else if down {
                WIN_ALONE.store(false, Relaxed); // Win+something else: a shortcut, not a Start press
                if SWALLOWED_WIN.load(Relaxed) != 0 && !sc::is_modifier_vk(k.vkCode) {
                    SWALLOWED_KEYS.with_borrow_mut(|keys| {
                        if !keys.contains(&k.vkCode) {
                            keys.push(k.vkCode);
                        }
                    });
                    return 1; // prevent unhandled Win+key (e.g. Win+Tab, Win+G) from leaking a bare key into the game
                }
            }
        }
    }
    CallNextHookEx(null_mut(), n, w, l)
}

/// The modifiers Windows holds around the F22 it injects for a three-finger tap set to "Search": exactly Win+Ctrl+Shift.
fn touchpad_search_tap(win: bool, ctrl: bool, shift: bool, alt: bool) -> bool {
    win && ctrl && shift && !alt
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShellHook { Files, Desktop, Settings, Terminal }

fn match_shell_hook(table: &i18n::shortcuts::Table, cur: u32, vk: u32) -> Option<ShellHook> {
    [
        (Action::ShellOpenFiles, ShellHook::Files),
        (Action::ShellShowDesktop, ShellHook::Desktop),
        (Action::ShellOpenSettings, ShellHook::Settings),
        (Action::ShellOpenTerminal, ShellHook::Terminal),
    ]
    .into_iter()
    .find_map(|(act, hook)| table[act as usize].matches(cur, vk).then_some(hook))
}

/// Default Win+E belongs to WinRust only while its file manager replaces Explorer. Otherwise leave the key
/// to Windows or to another file manager's integration (e.g. Arke, #1070); a user's own remap is still ours.
fn owns_shell_hook(act: ShellHook, files_default: bool, has_file_manager: bool) -> bool {
    act != ShellHook::Files || !files_default || has_file_manager
}

fn match_window_mgmt_hook(table: &i18n::shortcuts::Table, cur: u32, vk: u32, explorer_up: bool) -> Option<(u32, usize, isize)> {
    use i18n::shortcuts::Action;
    for (act, msg, wp, lp) in [
        (Action::BarSnapLeft, WIN_ARROW, 0, 0),
        (Action::BarSnapRight, WIN_ARROW, 1, 0),
        (Action::BarSnapUp, WIN_ARROW, 2, 0),
        (Action::BarSnapDown, WIN_ARROW, 3, 0),
        (Action::BarMoveLeftMonitor, WIN_ARROW, 0, 1),
        (Action::BarMoveRightMonitor, WIN_ARROW, 1, 1),
        (Action::BarMinimizeAll, WIN_MIN, 0, 0),
        (Action::BarRestoreAll, WIN_MIN, 1, 0),
        (Action::BarMinimizeOthers, WIN_MIN, 2, 0),
    ] {
        let configured = table[act as usize];
        if (!explorer_up || configured != act.default()) && configured.matches(cur, vk) {
            return Some((msg, wp, lp));
        }
    }
    None
}

fn matches_win_q_fallback(table: &i18n::shortcuts::Table, cur: u32, vk: u32) -> bool {
    use i18n::shortcuts::{self as sc, Action};
    vk == 0x51
        && cur == sc::MOD_WIN
        && table[Action::SearchWinS as usize] == Action::SearchWinS.default()
        && !sc::ALL.iter().any(|&a| a.global() && table[a as usize].matches(sc::MOD_WIN, 0x51))
}

fn matches_emoji_hook(table: &i18n::shortcuts::Table, cur: u32, vk: u32, explorer_up: bool) -> bool {
    use i18n::shortcuts::{self as sc, Action};
    let configured = table[Action::BarEmoji as usize];
    let is_default = configured == Action::BarEmoji.default();
    if (!explorer_up || !is_default) && configured.matches(cur, vk) {
        return true;
    }
    !explorer_up
        && is_default
        && cur == sc::MOD_WIN
        && vk == VK_OEM_1 as u32
        && !sc::ALL.iter().any(|&a| a.global() && table[a as usize].matches(sc::MOD_WIN, VK_OEM_1 as u32))
}

#[cfg(test)]
mod tests {
    use super::{arm_suppress, index_in, is_remote_desktop_window, should_probe_win, stuck_win, touchpad_search_tap, win_down_after};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LWIN, VK_RWIN};

    #[test]
    fn touchpad_search_tap_is_win_ctrl_shift_only() {
        assert!(touchpad_search_tap(true, true, true, false));
        assert!(!touchpad_search_tap(true, true, true, true));
        assert!(!touchpad_search_tap(false, true, true, false));
        assert!(!touchpad_search_tap(true, false, true, false));
        assert!(!touchpad_search_tap(true, true, false, false));
    }

    #[test]
    fn send_synth_is_nonblocking_and_respects_blocked_and_unavailable_states() {
        use super::{send_synth, SynthKey};
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let lwin = SynthKey::Release { vk: VK_LWIN, extended: true };
        let rwin = SynthKey::Release { vk: VK_RWIN, extended: true };
        assert!(!send_synth(None, false, lwin), "uninitialized worker falls back to real release");
        assert!(!send_synth(Some(&tx), true, lwin), "UIPI-blocked foreground falls back to real release");
        assert!(send_synth(Some(&tx), false, SynthKey::Mask { tag: 0 }));
        assert!(send_synth(Some(&tx), false, lwin));
        assert!(!send_synth(Some(&tx), false, rwin), "full channel must not block");
        assert_eq!(rx.recv().unwrap(), SynthKey::Mask { tag: 0 });
        assert_eq!(rx.recv().unwrap(), lwin);
        drop(rx);
        assert!(!send_synth(Some(&tx), false, lwin), "disconnected worker falls back to real release");
    }

    #[test]
    fn probe_skips_auto_repeat_and_normal_desktop() {
        assert!(!should_probe_win(false, false, false));
        assert!(!should_probe_win(true, true, true));
        assert!(should_probe_win(true, false, false));
        assert!(should_probe_win(false, true, false));
    }

    #[test]
    fn stock_start_suppress_window_arms_when_blocked_or_fullscreen() {
        assert_eq!(arm_suppress(1000, true, false), 0);
        assert_eq!(arm_suppress(1000, false, false), 2200);
        assert_eq!(arm_suppress(1000, true, true), 2200);
    }

    #[test]
    fn only_a_released_win_key_is_stuck() {
        assert_eq!(stuck_win(0, 1), 1);
        assert_eq!(stuck_win(1, 1), 0); // really held
        assert_eq!(stuck_win(2, 3), 1);
        assert_eq!(stuck_win(1, 0), 0); // Windows cannot say (an elevated app in front)
    }

    #[test]
    fn win_down_clears_on_release_and_win_l() {
        let m = win_down_after(0, VK_LWIN as u32, true);
        assert_eq!(m, 1);
        assert_eq!(win_down_after(m, b'E' as u32, true), 1);
        assert_eq!(win_down_after(m, b'L' as u32, true), 0); // Win+L goes to Secure Desktop
        assert_eq!(win_down_after(0, b'L' as u32, true), 0);
        let both = win_down_after(m, VK_RWIN as u32, true);
        assert_eq!(win_down_after(both, VK_LWIN as u32, false), 2);
    }

    #[test]
    fn finds_desktop_index() {
        let ids = [[1u8; 16], [2; 16], [3; 16]].concat();
        assert_eq!(index_in(&ids, &[2; 16]), Some((1, 3)));
        assert_eq!(index_in(&ids, &[9; 16]), None);
    }

    #[test]
    fn detects_remote_desktop_and_vm_windows_without_catching_dialogs_or_local_apps() {
        // Microsoft RDP (mstsc / msrdc): live session matches, connection dialog does not
        assert!(is_remote_desktop_window("TscShellContainerClass", "mstsc.exe"));
        assert!(is_remote_desktop_window("TscShellContainerClass", "msrdc.exe"));
        assert!(!is_remote_desktop_window("#32770", "mstsc.exe"));

        // Sunlogin and other remote desktop / VM clients (case-insensitive exe names)
        for (cls, exe) in [
            ("SunloginRemoteWnd", "SunloginClient.exe"),
            ("OrayWnd", "OrayRemote.exe"),
            ("ToDeskWnd", "ToDesk.exe"),
            ("AnyDeskWnd", "AnyDesk.exe"),
            ("FLUTTER_RUNNER_WIN32_WINDOW", "rustdesk.exe"),
            ("TV_CClientWindowClass", "TeamViewer.exe"),
            ("ParsecWnd", "parsecd.exe"),
            ("SDL_app", "Moonlight.exe"),
            ("VMUIFrame", "vmware.exe"),
            ("VMPlayerFrame", "vmplayer.exe"),
            ("QWidget", "VirtualBoxVM.exe"),
            ("HwndWrapper[vmconnect.exe]", "vmconnect.exe"),
            ("SDL_app", "qemu-system-x86_64.exe"),
        ] {
            assert!(is_remote_desktop_window(cls, exe), "expected match for {cls} / {exe}");
        }

        // Standard dialogs on remote clients and ordinary local apps stay local
        assert!(!is_remote_desktop_window("#32770", "SunloginClient.exe"));
        assert!(!is_remote_desktop_window("#32768", "ToDesk.exe"));
        assert!(!is_remote_desktop_window("Chrome_WidgetWin_1", "chrome.exe"));
        assert!(!is_remote_desktop_window("CabinetWClass", "explorer.exe"));
        assert!(!is_remote_desktop_window("QWidget", "obs64.exe"));
    }

    #[test]
    fn emoji_and_win_q_fallbacks_respect_remaps_and_disables() {
        use super::{matches_emoji_hook, matches_win_q_fallback, VK_OEM_1, VK_OEM_PERIOD};
        use crate::i18n::shortcuts::{self as sc, defaults, Action, Shortcut, MOD_CONTROL, MOD_SHIFT, MOD_WIN, NONE};
        let t = defaults();
        let dot = VK_OEM_PERIOD as u32;
        let semi = VK_OEM_1 as u32;

        // Defaults trigger when Explorer is down, defer to Explorer when up
        assert!(matches_emoji_hook(&t, MOD_WIN, dot, false));
        assert!(matches_emoji_hook(&t, MOD_WIN, semi, false));
        assert!(!matches_emoji_hook(&t, MOD_WIN, dot, true));
        assert!(!matches_emoji_hook(&t, MOD_WIN, semi, true));
        assert!(matches_win_q_fallback(&t, MOD_WIN, 0x51));

        // Remapping BarEmoji takes over even while Explorer runs, and stops Win+; fallback
        let mut custom = t;
        let alt_emoji = Shortcut::new(MOD_CONTROL | MOD_SHIFT, b'E' as u32);
        custom[Action::BarEmoji as usize] = alt_emoji;
        assert!(matches_emoji_hook(&custom, MOD_CONTROL | MOD_SHIFT, b'E' as u32, true));
        assert!(!matches_emoji_hook(&custom, MOD_WIN, dot, false));
        assert!(!matches_emoji_hook(&custom, MOD_WIN, semi, false));

        // Disabling BarEmoji disables both Win+. and Win+;
        let mut off = t;
        off[Action::BarEmoji as usize] = NONE;
        assert!(!matches_emoji_hook(&off, MOD_WIN, dot, false));
        assert!(!matches_emoji_hook(&off, MOD_WIN, semi, false));

        // Binding another global action to Win+; suppresses the Win+; fallback
        let mut semi_taken = t;
        semi_taken[Action::BarClip as usize] = Shortcut::new(MOD_WIN, semi);
        assert!(matches_emoji_hook(&semi_taken, MOD_WIN, dot, false));
        assert!(!matches_emoji_hook(&semi_taken, MOD_WIN, semi, false));

        // Disabling SearchWinS or binding another global action to Win+Q suppresses the fallback
        let mut search_off = t;
        search_off[Action::SearchWinS as usize] = NONE;
        assert!(!matches_win_q_fallback(&search_off, MOD_WIN, 0x51));
        let mut q_taken = t;
        q_taken[Action::BarClip as usize] = Shortcut::new(sc::MOD_WIN, 0x51);
        assert!(!matches_win_q_fallback(&q_taken, MOD_WIN, 0x51));
    }

    #[test]
    fn window_mgmt_hotkeys_follow_config_and_explorer_state() {
        use super::{match_window_mgmt_hook, VK_DOWN, VK_HOME, VK_LEFT, VK_RIGHT, VK_UP, WIN_ARROW, WIN_MIN};
        use crate::i18n::shortcuts::{defaults, Action, Shortcut, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, NONE};
        let t = defaults();
        let cases = [
            (Action::BarSnapLeft, MOD_WIN, VK_LEFT as u32, (WIN_ARROW, 0, 0)),
            (Action::BarSnapRight, MOD_WIN, VK_RIGHT as u32, (WIN_ARROW, 1, 0)),
            (Action::BarSnapUp, MOD_WIN, VK_UP as u32, (WIN_ARROW, 2, 0)),
            (Action::BarSnapDown, MOD_WIN, VK_DOWN as u32, (WIN_ARROW, 3, 0)),
            (Action::BarMoveLeftMonitor, MOD_WIN | MOD_SHIFT, VK_LEFT as u32, (WIN_ARROW, 0, 1)),
            (Action::BarMoveRightMonitor, MOD_WIN | MOD_SHIFT, VK_RIGHT as u32, (WIN_ARROW, 1, 1)),
            (Action::BarMinimizeAll, MOD_WIN, 0x4D, (WIN_MIN, 0, 0)),
            (Action::BarRestoreAll, MOD_WIN | MOD_SHIFT, 0x4D, (WIN_MIN, 1, 0)),
            (Action::BarMinimizeOthers, MOD_WIN, VK_HOME as u32, (WIN_MIN, 2, 0)),
        ];
        // All 9 defaults fire when Explorer is down and defer when Explorer is up
        for (act, mods, vk, expected) in cases {
            assert_eq!(match_window_mgmt_hook(&t, mods, vk, false), Some(expected), "{}", act.id());
            assert_eq!(match_window_mgmt_hook(&t, mods, vk, true), None, "{}", act.id());
        }
        // Ctrl+Win+Left/Right never match (preserved for Windows virtual desktops)
        assert_eq!(match_window_mgmt_hook(&t, MOD_WIN | MOD_CONTROL, VK_LEFT as u32, false), None);
        assert_eq!(match_window_mgmt_hook(&t, MOD_WIN | MOD_CONTROL, VK_RIGHT as u32, false), None);

        // Custom remap takes effect even when Explorer is up, and old default stops matching
        let mut custom = t;
        custom[Action::BarSnapLeft as usize] = Shortcut::new(MOD_ALT | MOD_WIN, 0x48); // Win+Alt+H
        assert_eq!(match_window_mgmt_hook(&custom, MOD_ALT | MOD_WIN, 0x48, true), Some((WIN_ARROW, 0, 0)));
        assert_eq!(match_window_mgmt_hook(&custom, MOD_WIN, VK_LEFT as u32, false), None);

        // NONE disables the shortcut even when Explorer is down
        let mut off = t;
        off[Action::BarMinimizeAll as usize] = NONE;
        assert_eq!(match_window_mgmt_hook(&off, MOD_WIN, 0x4D, false), None);
    }

    #[test]
    fn shell_hotkeys_follow_config_including_terminal() {
        use super::{match_shell_hook, ShellHook};
        use crate::i18n::shortcuts::{defaults, Action, Shortcut, MOD_ALT, MOD_CONTROL, MOD_WIN, NONE};
        let t = defaults();
        assert_eq!(match_shell_hook(&t, MOD_WIN, b'E' as u32), Some(ShellHook::Files));
        assert_eq!(match_shell_hook(&t, MOD_WIN, b'D' as u32), Some(ShellHook::Desktop));
        assert_eq!(match_shell_hook(&t, MOD_WIN, b'I' as u32), Some(ShellHook::Settings));
        assert_eq!(match_shell_hook(&t, MOD_WIN, b'T' as u32), Some(ShellHook::Terminal));
        assert_eq!(match_shell_hook(&t, MOD_WIN | MOD_ALT, b'T' as u32), None);
        assert_eq!(match_shell_hook(&t, MOD_CONTROL | MOD_ALT, b'T' as u32), None);

        let mut custom = t;
        custom[Action::ShellOpenTerminal as usize] = Shortcut::new(MOD_CONTROL | MOD_ALT, b'K' as u32);
        assert_eq!(match_shell_hook(&custom, MOD_CONTROL | MOD_ALT, b'K' as u32), Some(ShellHook::Terminal));
        assert_eq!(match_shell_hook(&custom, MOD_WIN, b'T' as u32), None);

        let mut off = t;
        off[Action::ShellOpenTerminal as usize] = NONE;
        assert_eq!(match_shell_hook(&off, MOD_WIN, b'T' as u32), None);

        use super::owns_shell_hook;
        assert!(owns_shell_hook(ShellHook::Files, false, false)); // a remapped shortcut is still ours
        assert!(owns_shell_hook(ShellHook::Files, true, true)); // WinRust's file manager handles it
        assert!(!owns_shell_hook(ShellHook::Files, true, false)); // default Win+E goes to Windows / Arke
        assert!(owns_shell_hook(ShellHook::Desktop, true, false));
        assert!(owns_shell_hook(ShellHook::Terminal, true, false));
    }

    #[test]
    fn show_desktop_shortcut_picks_primary_only_when_opted_in() {
        use super::{match_shell_hook, owns_shell_hook, ShellHook};
        use crate::i18n::shortcuts::{defaults, Action, Shortcut, MOD_CONTROL, MOD_SHIFT, MOD_WIN, NONE};
        use winrust_common::desktop::{shortcut_action, toggle, toggle_primary};
        let all: fn() = toggle;
        let primary: fn() = toggle_primary;
        // default Win+D and a user's remap both reach the Desktop hook, which the bar owns
        let t = defaults();
        let mut remap = t;
        remap[Action::ShellShowDesktop as usize] = Shortcut::new(MOD_CONTROL | MOD_SHIFT, b'M' as u32);
        for (table, cur, vk) in [(&t, MOD_WIN, b'D' as u32), (&remap, MOD_CONTROL | MOD_SHIFT, b'M' as u32)] {
            let hook = match_shell_hook(table, cur, vk);
            assert_eq!(hook, Some(ShellHook::Desktop));
            assert!(owns_shell_hook(hook.unwrap(), true, false));
        }
        assert_eq!(match_shell_hook(&remap, MOD_WIN, b'D' as u32), None); // remapped away: Win+D is not ours
        let mut off = t;
        off[Action::ShellShowDesktop as usize] = NONE;
        assert_eq!(match_shell_hook(&off, MOD_WIN, b'D' as u32), None);
        // the hook's worker dispatches through this selector: every monitor by default, the primary one when opted in
        assert!(std::ptr::fn_addr_eq(shortcut_action(false), all));
        assert!(std::ptr::fn_addr_eq(shortcut_action(true), primary));
        assert!(!std::ptr::fn_addr_eq(shortcut_action(false), primary));
        assert!(!std::ptr::fn_addr_eq(shortcut_action(true), all));
    }
}

// ---------- drawing ----------
