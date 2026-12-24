//! topbar: lang (split out of main.rs; shares its items through `super::*`).
use super::*;
mod profile;
pub(crate) use profile::{current_name, has_icon, paint_language};

type Choice = (HKL, Option<profile::Profile>);

unsafe fn choices(own: bool) -> (Vec<Choice>, Choice) {
    let (layouts, app) = layouts();
    let current = if own { GetKeyboardLayout(0) } else { app };
    let active = profile::active(current);
    let mut list = Vec::new();
    for &k in &layouts {
        // Expand only a shared Chinese layout. Preserve distinct legacy HKLs.
        if k as usize & 0x3ff == LANG_CHINESE as usize
            && layouts.iter().filter(|&&h| h as u16 == k as u16).count() == 1
        {
            let tips = profile::enabled(k as u16);
            if !tips.is_empty() && (k != current || active.is_some_and(|a| tips.contains(&a))) {
                list.extend(tips.into_iter().map(|tip| (k, Some(tip))));
                continue;
            }
        }
        list.push((k, None));
    }
    let selected = if list.contains(&(current, active)) { active } else { None };
    (list, (current, selected))
}

thread_local! {
    pub(super) static LANG_TRY: Cell<(u32, usize, usize)> = const { Cell::new((0, 0, 0)) }; // (thread, layout before, layout asked for) of the last switch, checked by timer 7
}
use std::sync::mpsc;
use windows_sys::Win32::{System::{SystemServices::LANG_CHINESE, Threading::GetCurrentThreadId}, UI::Input::Ime::{IME_CMODE_NATIVE, ImmGetDefaultIMEWnd}};

/// The installed keyboard layouts and the one the app in front uses.
pub(crate) unsafe fn layouts() -> (Vec<HKL>, HKL) {
    let mut l: [HKL; 32] = [null_mut(); 32];
    let n = GetKeyboardLayoutList(32, l.as_mut_ptr()).clamp(0, 32) as usize;
    (l[..n].to_vec(), GetKeyboardLayout(GetWindowThreadProcessId(app_window(), null_mut())))
}

/// How an HKL points at a KLID: a direct 16-bit id (`%08X`), or a `Layout Id` to look up under Keyboard Layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KlidHint {
    Direct(u16),
    LayoutId(u16),
}

/// The KLID lookup key for an HKL's low 32 bits (no registry, no activation).
pub(crate) fn klid_hint(hkl: u32) -> KlidHint {
    let device = ((hkl >> 16) & 0xffff) as u16;
    let lang = (hkl & 0xffff) as u16;
    if device & 0xf000 == 0xf000 {
        KlidHint::LayoutId(device & 0x0fff)
    } else if device != 0 {
        KlidHint::Direct(device)
    } else {
        KlidHint::Direct(lang)
    }
}

fn klid_path(klid: &str) -> String {
    format!(r"HKLM\SYSTEM\CurrentControlSet\Control\Keyboard Layouts\{klid}")
}

/// KLID whose `Layout Id` matches `layout_id` (the 0xFxxx HKL form).
fn klid_by_layout_id(layout_id: u16) -> Option<String> {
    use windows_sys::Win32::System::Registry::*;
    unsafe {
        let mut k = null_mut();
        let path = wide(r"SYSTEM\CurrentControlSet\Control\Keyboard Layouts");
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &mut k) != 0 {
            return None;
        }
        let mut name = [0u16; 256];
        let mut i = 0u32;
        let found = loop {
            let mut nl = name.len() as u32;
            if RegEnumKeyExW(k, i, name.as_mut_ptr(), &mut nl, null_mut(), null_mut(), null_mut(), null_mut()) != 0 {
                break None;
            }
            let sub = String::from_utf16_lossy(&name[..nl as usize]);
            let lid = winrust_common::reg::get_text(&klid_path(&sub), "Layout Id").and_then(|s| u16::from_str_radix(s.trim(), 16).ok());
            if lid == Some(layout_id) {
                break Some(sub.to_ascii_uppercase());
            }
            i += 1;
        };
        RegCloseKey(k);
        found
    }
}

fn klid_of(hkl: u32) -> Option<String> {
    match klid_hint(hkl) {
        KlidHint::Direct(id) => Some(format!("{id:08X}")),
        KlidHint::LayoutId(id) => klid_by_layout_id(id),
    }
}

/// Localized keyboard name: `Layout Display Name` via SHLoadIndirectString, else English `Layout Text`.
fn layout_label(klid: &str) -> Option<String> {
    let path = klid_path(klid);
    if let Some(indirect) = winrust_common::reg::get_text(&path, "Layout Display Name").filter(|s| !s.is_empty()) {
        let mut buf = [0u16; 256];
        let src = wide(&indirect);
        if unsafe { SHLoadIndirectString(src.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, null()) } >= 0 {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..n]);
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    winrust_common::reg::get_text(&path, "Layout Text").filter(|s| !s.is_empty())
}

/// Short tag for the menu/bar: language abbrev for the default layout, else from the layout DLL
/// (`KBDROPR` → `ROP` for Romanian Programmers; language `ROM` alone was wrong).
pub(crate) fn layout_short(klid: &str, lang_short: &str) -> String {
    let variant = u16::from_str_radix(klid.get(..4).unwrap_or("0"), 16).unwrap_or(0);
    if variant == 0 {
        return lang_short.to_string();
    }
    let file = winrust_common::reg::get_text(&klid_path(klid), "Layout File").unwrap_or_default();
    let stem = file.rsplit(['\\', '/']).next().unwrap_or(&file);
    let stem = stem.strip_suffix(".dll").or_else(|| stem.strip_suffix(".DLL")).unwrap_or(stem);
    let body = stem.strip_prefix("KBD").or_else(|| stem.strip_prefix("kbd")).unwrap_or(stem);
    let tag: String = body.chars().take(3).collect::<String>().to_uppercase();
    if tag.len() >= 2 { tag } else { lang_short.to_string() }
}

fn lang_short_of(lang: u32) -> String {
    let mut b = [0u16; 16];
    let n = unsafe { GetLocaleInfoW(lang, 3, b.as_mut_ptr(), 16) }.max(1) as usize - 1; // LOCALE_SABBREVLANGNAME
    let s = String::from_utf16_lossy(&b[..n]).to_uppercase();
    if s == "ENU" { "ENG".into() } else { s }
}

/// Keyboard layout name and its short tag ("ROP", "ITA", …).
pub(crate) unsafe fn layout_names(k: HKL) -> (String, String) {
    let bits = k as usize as u32;
    let lang = bits & 0xffff;
    let lang_short = lang_short_of(lang);
    let get_lang_name = || {
        let mut b = [0u16; 96];
        let n = GetLocaleInfoW(lang, 2, b.as_mut_ptr(), 96).max(1) as usize - 1; // LOCALE_SLOCALIZEDDISPLAYNAME
        String::from_utf16_lossy(&b[..n])
    };
    match klid_of(bits) {
        Some(id) => {
            let name = layout_label(&id).unwrap_or_else(get_lang_name);
            let short = layout_short(&id, &lang_short);
            (name, short)
        }
        None => (get_lang_name(), lang_short),
    }
}

const MENU_PICK_TIMER: usize = 11;
const MENU_PICK_TIMEOUT_MS: u64 = 750;

#[derive(Clone, Copy)]
struct MenuTarget {
    app: HWND,
    thread: u32,
    process: u32,
}

impl MenuTarget {
    unsafe fn capture() -> Self {
        let app = app_window();
        let mut process = 0;
        let thread = GetWindowThreadProcessId(app, &mut process);
        Self { app, thread, process }
    }

    unsafe fn is_live(self) -> bool {
        let mut process = 0;
        self.thread != 0 && GetWindowThreadProcessId(self.app, &mut process) == self.thread && process == self.process
    }
}

#[derive(Clone, Copy)]
struct MenuPick {
    target: MenuTarget,
    layout: Choice,
    popup: HWND,
    start: u64,
}

thread_local! {
    static MENU_PICK: Cell<Option<MenuPick>> = const { Cell::new(None) };
}

unsafe fn stop_menu_pick(bar: HWND) {
    KillTimer(bar, MENU_PICK_TIMER);
    MENU_PICK.set(None);
}

/// The fading picker owns foreground until it is destroyed. An input-language request sent before the
/// original app regains its keyboard focus can briefly change its layout, then be undone on activation.
unsafe fn queue_menu_pick(bar: HWND, target: MenuTarget, layout: Choice) {
    stop_menu_pick(bar);
    let foreground = GetForegroundWindow();
    if !target.is_live() || (foreground != target.app && !own_foreground()) {
        return;
    }
    KillTimer(bar, 7); // an exact selection replaces any older right-click cycle fallback
    MENU_PICK.set(Some(MenuPick { target, layout, popup: foreground, start: now_ms() }));
    if SetTimer(bar, MENU_PICK_TIMER, 15, Some(menu_pick_tick)) == 0 {
        MENU_PICK.set(None);
    }
}

unsafe extern "system" fn menu_pick_tick(bar: HWND, _: u32, _: usize, _: u32) {
    let Some(pick) = MENU_PICK.get() else {
        stop_menu_pick(bar);
        return;
    };
    let fg = GetForegroundWindow();
    if now_ms().saturating_sub(pick.start) >= MENU_PICK_TIMEOUT_MS || !pick.target.is_live()
        || (!fg.is_null() && fg != pick.target.app && fg != pick.popup)
    {
        stop_menu_pick(bar);
        return;
    }
    if fg != pick.target.app {
        return;
    }
    let focus = focused_window(pick.target.thread, null_mut());
    if focus.is_null() || GetAncestor(focus, GA_ROOT) != pick.target.app {
        return; // Windows has not restored the editor's actual focus yet
    }
    stop_menu_pick(bar);
    // Unlike right click, an arbitrary Win+Space fallback would select the wrong row.
    if let Some(tip) = pick.layout.1 {
        tip.activate();
    } else {
        PostMessageW(focus, WM_INPUTLANGCHANGEREQUEST, 0, pick.layout.0 as isize);
    }
    refresh_lang();
}

/// The input language picker above the language button.
pub(crate) unsafe fn lang_menu(bar: HWND) {
    let target = MenuTarget::capture();
    let (list, cur) = choices(false);
    let mut items: Vec<fly::MItem> = list.iter().map(|&k| {
        let (name, short) = k.1.map_or_else(|| layout_names(k.0), |tip| (tip.name(), String::new()));
        fly::MItem::new(name).on(k == cur).hint(short)
    }).collect();
    items.push(fly::MItem::new(t!("Параметры клавиатуры", "Keyboard settings", ja: "キーボード設定", pt: "Configurações do teclado", zh: "键盘设置", es: "Configuración del teclado", fr: "Paramètres du clavier", tw: "鍵盤設定")).sep());
    let head = (null_mut(), "\u{E775}", t!("Язык ввода", "Input language", ja: "入力言語", pt: "Idioma de entrada", zh: "输入语言", es: "Idioma de entrada", de: "Eingabesprache", fr: "Langue de saisie", tr: "Giriş dili", tw: "輸入語言").to_string(), t!("Win+Пробел — следующий", "Win+Space — next one", ja: "Win+Space — 次の言語", pt: "Win+Espaço — o próximo", zh: "Win+Space — 下一个", es: "Win+Espacio — el siguiente", de: "Win+Leertaste — nächste", fr: "Win+Espace — suivante", tr: "Win+Space - sonraki dil", tw: "Win+Space — 下一個").to_string());
    fly::menu(tip_cx(&bar_layout(bar), LANG), Some(head), items, move |i| match list.get(i) {
        Some(&k) => queue_menu_pick(bar, target, k),
        None if winrust_common::settings::explorer_shell() => open(&wide("ms-settings:keyboard-advanced")),
        // without Explorer the page needs the shell borrowed and could open a file window instead (#328): the classic
        // input languages dialog needs no shell
        None => { let _ = Command::new("rundll32.exe").args(["shell32.dll,Control_RunDLL", "input.dll,,{C07337D3-DB2C-4D0B-9A93-B722A6C106E2}"]).spawn(); }
    });
}

/// The window in front is one of the bar's own (Start, a flyout).
pub(crate) unsafe fn own_foreground() -> bool {
    let mut pid = 0u32;
    GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
    pid == std::process::id()
}

/// The next layout (or the previous one with `back`, Win+Shift+Space) for the app in front.
pub(crate) unsafe fn next_lang(bar: HWND, back: bool) {
    let own = own_foreground(); // our Start in front: switch this thread (app_window() is the app behind it)
    let (l, cur) = choices(own);
    if l.len() < 2 {
        return; // one layout: nothing to switch to
    }
    let i = l.iter().position(|&k| k == cur);
    let n = l.len();
    let (next, tip) = l[match (i, back) { (Some(i), false) => (i + 1) % n, (Some(i), true) => (i + n - 1) % n, (None, _) => 0 }];
    if let Some(tip) = tip {
        KillTimer(bar, 7);
        tip.activate();
        refresh_lang();
    } else if own {
        ActivateKeyboardLayout(next, 0);
        refresh_lang();
    } else {
        set_lang(bar, next);
    }
}

unsafe fn focused_window(tid: u32, fallback: HWND) -> HWND {
    let mut gi: GUITHREADINFO = zeroed();
    gi.cbSize = size_of::<GUITHREADINFO>() as u32;
    if GetGUIThreadInfo(tid, &mut gi) != 0 && !gi.hwndFocus.is_null() { gi.hwndFocus } else { fallback }
}

unsafe fn lang_target() -> HWND {
    let app = app_window();
    let mut pid = 0;
    let thread = GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
    // The native Run dialog has its own thread; menus on the bar thread keep the app's input state.
    let tid = if pid != std::process::id() || thread != GetCurrentThreadId() || fly::has_text_input() { 0 } else { GetWindowThreadProcessId(app, null_mut()) };
    focused_window(tid, app)
}

fn update_language_label(result: &(isize, isize, Option<String>)) -> bool {
    let source = (result.0, result.1);
    match &result.2 {
        Some(label) => {
            LANG_SOURCE.set(Some(source));
            if LANG_LABEL.with_borrow(|shown| shown == label) {
                return false;
            }
            LANG_LABEL.set(label.clone());
            true
        }
        None if LANG_SOURCE.get() == Some(source) => false,
        None => {
            LANG_SOURCE.set(None);
            if LANG_LABEL.with_borrow(|shown| shown == "—") {
                return false;
            }
            LANG_LABEL.set("—".into());
            true
        }
    }
}

/// Asks the app in front to switch to layout `next` (the bar's own thread cannot change another app's language).
pub(crate) unsafe fn set_lang(bar: HWND, next: HKL) {
    let w = app_window();
    let tid = GetWindowThreadProcessId(w, null_mut());
    let cur = GetKeyboardLayout(tid);
    let target = focused_window(tid, w);
    PostMessageW(target, WM_INPUTLANGCHANGEREQUEST, 0, next as isize);
    LANG_TRY.set((tid, cur as usize, next as usize));
    SetTimer(bar, 7, 250, None);
}

const IMC_GETCONVERSIONMODE: WPARAM = 1;
const IMC_GETOPENSTATUS: WPARAM = 5;

fn chinese_mode(query: impl Fn(WPARAM) -> Option<usize>) -> Option<&'static str> {
    if query(IMC_GETOPENSTATUS)? == 0 {
        return Some("英");
    }
    let conversion = query(IMC_GETCONVERSIONMODE)?;
    Some(if conversion & IME_CMODE_NATIVE as usize != 0 { "中" } else { "英" })
}

unsafe fn lang_name(target: HWND, layout: HKL) -> Option<String> {
    if layout as usize & 0x3ff == LANG_CHINESE as usize { // PRIMARYLANGID
        let ime = ImmGetDefaultIMEWnd(target);
        if !ime.is_null() && let Some(label) = chinese_mode(|command| {
            let mut reply = 0;
            (SendMessageTimeoutW(ime, WM_IME_CONTROL, command, 0, SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT, 50, &mut reply) != 0).then_some(reply)
        }) {
            return Some(label.into());
        }
        return None;
    }
    Some(layout_names(layout).1)
}

static LANG_WORK: Mutex<Option<mpsc::Sender<isize>>> = Mutex::new(None);
static LANG_RESULT: Mutex<Option<(isize, isize, Option<String>)>> = Mutex::new(None);
static LANG_BUSY: AtomicBool = AtomicBool::new(false);

pub(crate) unsafe fn init(bar: HWND) {
    let (tx, rx) = mpsc::channel();
    LANG_WORK.lock().unwrap().replace(tx);
    let bar = bar as isize;
    thread::spawn(move || {
        while let Ok(target) = rx.recv() {
            let target = target as HWND;
            let layout = GetKeyboardLayout(GetWindowThreadProcessId(target, null_mut()));
            let label = lang_name(target, layout);
            LANG_RESULT.lock().unwrap().replace((target as isize, layout as isize, label));
            if PostMessageW(bar as HWND, LANG_READY, 0, 0) == 0 {
                LANG_BUSY.store(false, Relaxed);
            }
        }
    });
}

pub(crate) unsafe fn stop() {
    LANG_WORK.lock().unwrap().take();
}

pub(crate) unsafe fn refresh_lang() {
    if LANG_BUSY.swap(true, Relaxed) {
        return;
    }
    if LANG_WORK.lock().unwrap().as_ref().is_none_or(|tx| tx.send(lang_target() as isize).is_err()) {
        LANG_BUSY.store(false, Relaxed);
    }
}

pub(crate) unsafe fn lang_ready(bar: HWND) {
    LANG_BUSY.store(false, Relaxed);
    let Some(result) = LANG_RESULT.lock().unwrap().take() else {
        refresh_lang();
        return;
    };
    let target = lang_target();
    let layout = GetKeyboardLayout(GetWindowThreadProcessId(target, null_mut()));
    let source = (result.0, result.1);
    if source != (target as isize, layout as isize) {
        refresh_lang();
        return;
    }
    let changed = profile::update(layout);
    if changed { LANG_SOURCE.set(None); }
    if update_language_label(&result) || changed {
        InvalidateRect(bar, null(), 0);
    }
}

thread_local! {
    pub(crate) static LANG_LABEL: RefCell<String> = const { RefCell::new(String::new()) };
    static LANG_SOURCE: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
    pub(crate) static SIG: Cell<(u64, u32)> = const { Cell::new((0, 0)) }; // (hash of the last painted state, ticks since the last repaint)
}

#[cfg(test)]
mod tests {
    use super::{KlidHint, klid_hint, layout_short};

    #[test]
    fn klid_hint_uses_layout_half_not_only_language() {
        assert_eq!(klid_hint(0x0409_0409), KlidHint::Direct(0x0409));
        assert_eq!(klid_hint(0x0000_0410), KlidHint::Direct(0x0410));
        // US-International style: device id in the high word carries a Layout Id
        assert_eq!(klid_hint(0xf001_0409), KlidHint::LayoutId(0x0001));
        assert_eq!(klid_hint(0xf00a_0410), KlidHint::LayoutId(0x000a));
        // substituted layout id in HIWORD (e.g. another keyboard under Italian)
        assert_eq!(klid_hint(0x0418_0410), KlidHint::Direct(0x0418));
    }

    #[test]
    fn layout_short_uses_rop_for_romanian_programmers() {
        // primary layout keeps the language tag; variant layouts use the KBD* DLL stem (KBDROPR → ROP)
        assert_eq!(layout_short("00000418", "ROM"), "ROM");
        assert_eq!(layout_short("00020418", "ROM"), "ROP");
        assert_eq!(layout_short("00010418", "ROM"), "ROS");
        assert_eq!(layout_short("00000410", "ITA"), "ITA");
    }
}

#[test]
fn chinese_ime_mode_follows_conversion() {
    let label = |open, conversion| chinese_mode(|command| match command {
        IMC_GETOPENSTATUS => Some(open),
        IMC_GETCONVERSIONMODE => conversion,
        _ => unreachable!(),
    });
    assert_eq!(label(1, Some(0x401)), Some("中"));
    assert_eq!(label(1, Some(0x400)), Some("英"));
    assert_eq!(label(1, Some(0)), Some("英"));
    assert_eq!(label(0, None), Some("英"));
    assert_eq!(label(1, None), None);
}

#[test]
fn language_label_keeps_only_its_source_on_timeout() {
    assert!(update_language_label(&(1, 42, Some("中".into()))));
    assert_eq!(LANG_SOURCE.get(), Some((1, 42)));
    assert!(!update_language_label(&(1, 42, None)));
    assert_eq!(LANG_LABEL.with_borrow(|shown| shown.clone()), "中");
    assert!(update_language_label(&(2, 42, None)));
    assert_eq!(LANG_LABEL.with_borrow(|shown| shown.clone()), "—");
    assert_eq!(LANG_SOURCE.get(), None);
    assert!(!update_language_label(&(2, 42, None)));
    assert!(update_language_label(&(1, 43, Some("英".into()))));
    assert!(update_language_label(&(1, 42, None)));
    assert_eq!(LANG_LABEL.with_borrow(|shown| shown.clone()), "—");
}
