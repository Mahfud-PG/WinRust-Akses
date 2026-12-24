//! topbar: the power button, its menus and the keys in front of the pins.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

pub(super) fn power_off_marker() -> PathBuf {
    appdata_file("topbar-no-power.txt")
}

/// The buttons of the pill; none when switched off in the bar's settings (#208), and the pill takes no room then.
pub(super) fn power_keys() -> Vec<i32> {
    static HIB: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    pill_keys(opt(Opt::Keyboard) != 0, power_shown(), *HIB.get_or_init(winrust_common::power::can_hibernate), opt(Opt::PowerOrder))
}

/// The pill's keys: `keyboard` adds the touch keyboard, `shown` the power buttons, `hibernate` the Hibernate button,
/// `order` the chosen power button order (see `OPTS`: 0 Restart, Hibernate, Shut down; 1 Restart, Shut down,
/// Hibernate; 2 Hibernate, Restart, Shut down; 3 Hibernate, Shut down, Restart; 4 Shut down, Hibernate, Restart;
/// 5 Shut down, Restart, Hibernate; unknown falls back to 0).
fn pill_keys(keyboard: bool, shown: bool, hibernate: bool, order: u32) -> Vec<i32> {
    let mut keys = Vec::new();
    if keyboard {
        keys.push(KEYB);
    }
    if shown {
        let preset: [i32; 3] = match order {
            1 => [POW_R, POW_S, POW_H],
            2 => [POW_H, POW_R, POW_S],
            3 => [POW_H, POW_S, POW_R],
            4 => [POW_S, POW_H, POW_R],
            5 => [POW_S, POW_R, POW_H],
            _ => [POW_R, POW_H, POW_S],
        };
        keys.extend(preset.into_iter().filter(|&k| hibernate || k != POW_H));
    }
    keys
}

/// The localized word on a power button, shared by the tooltip and the settings' "Power button order" choice.
pub(crate) fn power_name(key: i32) -> &'static str {
    match key {
        POW_R => t!("Перезагрузка", "Restart", ja: "再起動", pt: "Reiniciar", zh: "重启", es: "Reiniciar", de: "Neu starten", fr: "Redémarrer", tr: "Yeniden başlat", tw: "重新啟動"),
        POW_S => t!("Завершение работы", "Shut down", ja: "シャットダウン", pt: "Desligar", zh: "关机", es: "Apagar", de: "Herunterfahren", fr: "Arrêter", tr: "Bilgisayarı kapat", tw: "關機"),
        POW_H => t!("Гибернация", "Hibernate", ja: "休止状態", pt: "Hibernar", zh: "休眠", es: "Hibernar", de: "Ruhezustand", fr: "Veille prolongée", tr: "Hazırda beklet", tw: "休眠"),
        _ => "",
    }
}

/// Hibernate's glyph, shared by the pill and Start's power row: the clock (Segoe Fluent's power ring is half drawn).
pub(crate) fn hibernate_glyph() -> &'static str {
    "\u{E823}"
}

pub(crate) fn power_shown() -> bool {
    !power_off_marker().exists()
}

pub(crate) fn set_power_shown(on: bool) {
    let _ = if on { std::fs::remove_file(power_off_marker()) } else { std::fs::write(power_off_marker(), "1") };
}

/// The question that comes before a power action; `p` is the Start flyout's power index: 0 lock, 1 sleep, 2 restart,
/// 3 shut down, 4 hibernate.
pub(crate) fn power_question(p: u8) -> &'static str {
    match p {
        0 => t!("Заблокировать компьютер?", "Lock the computer?", ja: "コンピューターをロックしますか?", pt: "Bloquear o computador?", zh: "要锁定计算机吗？", es: "¿Bloquear el equipo?", de: "Computer sperren?", fr: "Verrouiller l’ordinateur ?", tr: "Bilgisayar kilitlensin mi?", tw: "要鎖定電腦嗎？", cs: "Zamknout počítač?", ko: "컴퓨터를 잠그시겠습니까?"),
        1 => t!("Перевести компьютер в спящий режим?", "Put the computer to sleep?", ja: "コンピューターをスリープにしますか?", pt: "Suspender o computador?", zh: "要让计算机睡眠吗？", es: "¿Suspender el equipo?", de: "Computer in den Energiesparmodus versetzen?", fr: "Mettre l’ordinateur en veille ?", tr: "Bilgisayar uyku moduna alınsın mı?", tw: "要讓電腦進入睡眠嗎？", cs: "Přepnout počítač do režimu spánku?", ko: "컴퓨터를 절전 모드로 전환하시겠습니까?"),
        2 => t!("Перезагрузить компьютер?", "Restart the computer?", ja: "コンピューターを再起動しますか?", pt: "Reiniciar o computador?", zh: "要重启计算机吗？", es: "¿Reiniciar el equipo?", de: "Computer neu starten?", fr: "Redémarrer l’ordinateur ?", tr: "Bilgisayar yeniden başlatılsın mı?", tw: "要重新啟動電腦嗎？", cs: "Restartovat počítač?", ko: "컴퓨터를 다시 시작하시겠습니까?"),
        3 => t!("Выключить компьютер?", "Shut down the computer?", ja: "コンピューターをシャットダウンしますか?", pt: "Desligar o computador?", zh: "要关闭计算机吗？", es: "¿Apagar el equipo?", de: "Computer herunterfahren?", fr: "Arrêter l’ordinateur ?", tr: "Bilgisayar kapatılsın mı?", tw: "要關閉電腦嗎？", cs: "Vypnout počítač?", ko: "컴퓨터를 종료하시겠습니까?"),
        _ => t!("Перевести компьютер в режим гибернации?", "Hibernate the computer?", ja: "コンピューターを休止状態にしますか?", pt: "Hibernar o computador?", zh: "要让计算机休眠吗？", es: "¿Hibernar el equipo?", de: "Computer in den Ruhezustand versetzen?", fr: "Mettre l’ordinateur en veille prolongée ?", tr: "Bilgisayar hazırda bekletilsin mi?", tw: "要讓電腦休眠嗎？", cs: "Přepnout počítač do režimu hibernace?", ko: "컴퓨터를 최대 절전 모드로 전환하시겠습니까?"),
    }
}

/// Action labels shared with the Start menu confirmation.
pub(crate) fn power_verb(p: u8) -> &'static str {
    match p {
        0 => t!("Заблокировать", "Lock", ja: "ロック", pt: "Bloquear", zh: "锁屏", es: "Bloquear", de: "Sperren", fr: "Verrouiller", tr: "Kilitle", tw: "鎖定", cs: "Zamknout", ko: "잠금"),
        1 => t!("Сон", "Sleep", ja: "スリープ", pt: "Suspender", zh: "睡眠", es: "Suspender", de: "Energie sparen", fr: "Veille", tr: "Uyku", tw: "睡眠", cs: "Uspat", ko: "절전"),
        2 => t!("Перезагрузить", "Restart", ja: "再起動", pt: "Reiniciar", zh: "重启", es: "Reiniciar", de: "Neu starten", fr: "Redémarrer", tr: "Yeniden başlat", tw: "重新啟動", cs: "Restartovat", ko: "다시 시작"),
        3 => t!("Выключить", "Shut down", ja: "シャットダウン", pt: "Desligar", zh: "关机", es: "Apagar", de: "Herunterfahren", fr: "Arrêter", tr: "Kapat", tw: "關機", cs: "Vypnout", ko: "종료"),
        _ => t!("Гибернация", "Hibernate", ja: "休止状態", pt: "Hibernar", zh: "休眠", es: "Hibernar", de: "Ruhezustand", fr: "Veille prolongée", tr: "Hazırda beklet", tw: "休眠", cs: "Hibernovat", ko: "최대 절전 모드"),
    }
}

pub(crate) fn power_cancel() -> &'static str {
    t!("Отмена", "Cancel", ja: "キャンセル", pt: "Cancelar", zh: "取消", es: "Cancelar", de: "Abbrechen", fr: "Annuler", tr: "İptal", tw: "取消", cs: "Zrušit", ko: "취소")
}

mod dialog;

/// Topbar, Win+X and the secondary power menus share the same modal prompt.
pub(crate) unsafe fn ask_power(p: u8) -> bool {
    dialog::confirm(p)
}

/// Restart, shut down or hibernate only when the selected key is still available.
pub(super) unsafe fn power_click(key: i32) {
    if !power_keys().contains(&key) {
        return;
    }
    if key == POW_H {
        if winrust_common::power::can_hibernate() && ask_power(4) {
            let _ = Command::new("shutdown.exe").arg("/h").creation_flags(NO_WINDOW).spawn();
        }
        return;
    }
    let (p, action) = match key {
        POW_R => (2, winrust_common::power::Action::Restart),
        POW_S => (3, winrust_common::power::Action::ShutDown),
        _ => return,
    };
    if ask_power(p) {
        let _ = action.run();
    }
}

/// Right click on Restart (#270): Windows' own startup options hold Safe Mode (three kinds) and "disable driver signature
/// enforcement" for one boot, so nothing in the boot configuration has to be changed and put back.
pub(crate) unsafe fn restart_menu(x: i32) {
    let items = vec![
        fly::MItem::new(t!("Особые варианты загрузки", "Advanced startup", ja: "起動オプション", pt: "Inicialização avançada", zh: "高级启动", es: "Inicio avanzado", de: "Erweiterter Start", fr: "Démarrage avancé", tr: "Gelişmiş başlangıç", tw: "進階啟動")),
        fly::MItem::new(t!("Настройки UEFI (BIOS)", "UEFI (BIOS) settings", ja: "UEFI (BIOS) 設定", pt: "Configurações UEFI (BIOS)", zh: "UEFI (BIOS) 设置", es: "Configuración de UEFI (BIOS)", de: "UEFI-/BIOS-Einstellungen", fr: "Paramètres UEFI (BIOS)", tr: "UEFI (BIOS) ayarları", tw: "UEFI (BIOS) 設定")),
    ];
    let sub = t!("Безопасный режим, отключение проверки драйверов", "Safe Mode, driver signature off", ja: "セーフ モード、ドライバー署名の無効化", pt: "Modo de segurança, assinatura de drivers", zh: "安全模式、禁用驱动签名", es: "Modo seguro, sin firma de controladores", de: "Abgesicherter Modus, Treibersignatur aus", fr: "Mode sans échec, signature des pilotes désactivée", tr: "Güvenli Mod, sürücü imzası kapalı", tw: "安全模式，停用驅動程式簽章");
    fly::menu(x, Some((null_mut(), "\u{E777}", t!("Перезагрузить в…", "Restart to…", ja: "再起動先…", pt: "Reiniciar em…", zh: "重启到…", es: "Reiniciar en…", de: "Neu starten in …", fr: "Redémarrer vers…", tr: "Şununla yeniden başlat…", tw: "重新啟動至…").to_string(), sub.to_string())), items, |i| {
        if !ask_power(2) {
            return; // both entries restart the PC
        }
        let args: &[&str] = if i == 0 { &["/r", "/o", "/t", "0"] } else { &["/r", "/fw", "/t", "0"] };
        let ok = Command::new("shutdown.exe").args(args).creation_flags(NO_WINDOW).status().is_ok_and(|s| s.success());
        if !ok {
            let t = t!("Windows отказала в такой перезагрузке (нужны UEFI и права администратора)", "Windows refused this restart (it needs UEFI and administrator rights)", ja: "この再起動は拒否されました (UEFI と管理者権限が必要です)", pt: "O Windows recusou (precisa de UEFI e direitos de administrador)", zh: "Windows 拒绝了此重启（需要 UEFI 和管理员权限）", es: "Windows rechazó este reinicio (necesita UEFI y permisos de administrador)", de: "Windows hat diesen Neustart verweigert (UEFI und Administratorrechte sind nötig)", fr: "Windows a refusé ce redémarrage (UEFI et des droits d’administrateur sont nécessaires)", tr: "Windows yeniden başlatmayı reddetti (UEFI ve yönetici izni gerekiyor)", tw: "Windows 拒絕此重新啟動（需要 UEFI 與系統管理員權限）");
            MessageBoxW(BAR.load(Relaxed) as HWND, wide(t).as_ptr(), wide("WinRust").as_ptr(), MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND);
        }
    });
}

/// Right-click on Start's Sleep button: Hibernate, when Windows has it switched on (#509; also in Win+X).
pub(crate) unsafe fn sleep_menu(x: i32) {
    if !winrust_common::power::can_hibernate() {
        return;
    }
    let items = vec![fly::MItem::new(t!("Гибернация", "Hibernate", ja: "休止状態", pt: "Hibernar", zh: "休眠", es: "Hibernar", de: "Ruhezustand", fr: "Mettre en veille prolongée", tr: "Hazırda beklet", tw: "休眠"))];
    fly::menu(x, None, items, |_| {
        if ask_power(4) {
            let _ = Command::new("shutdown").arg("/h").creation_flags(NO_WINDOW).spawn();
        }
    });
}

const EXPLORER_WAIT_TICKS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
struct SavedProc {
    exe: PathBuf,
    arg: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
enum CloseOutcome {
    Closed,
    RolledBack,
}

trait CloseEnv {
    fn explorer_ready(&mut self) -> bool;
    fn stop_overlay(&mut self) -> Vec<SavedProc>;
    fn release_host(&mut self);
    fn stop_desktop(&mut self) -> Vec<SavedProc>;
    fn start_explorer(&mut self) -> bool;
    fn sleep_tick(&mut self);
    fn cleanup_failed_explorer(&mut self);
    fn respawn(&mut self, procs: &[SavedProc]);
    fn restore_host(&mut self);
    fn close_window(&mut self);
}

fn close_bar_with(env: &mut impl CloseEnv, wait_ticks: usize) -> CloseOutcome {
    if env.explorer_ready() {
        let _ = env.stop_overlay();
        env.close_window();
        return CloseOutcome::Closed;
    }
    let overlay = env.stop_overlay();
    env.release_host();
    let desktop = env.stop_desktop();
    let mut ready = false;
    if env.start_explorer() {
        let mut hits = 0usize;
        for i in 0..wait_ticks {
            if env.explorer_ready() {
                hits += 1;
                if hits >= 2 || i + 1 == wait_ticks {
                    ready = true;
                    break;
                }
            } else {
                hits = 0;
            }
            if i + 1 < wait_ticks {
                env.sleep_tick();
            }
        }
    }
    if ready {
        env.close_window();
        CloseOutcome::Closed
    } else {
        env.cleanup_failed_explorer();
        env.respawn(&desktop);
        env.respawn(&overlay);
        env.restore_host();
        CloseOutcome::RolledBack
    }
}

fn wait_exit(pids: &[u32], max: std::time::Duration) {
    use windows_sys::Win32::System::Threading::{PROCESS_SYNCHRONIZE, WaitForSingleObject};
    let start = std::time::Instant::now();
    for &pid in pids {
        let left = max.saturating_sub(start.elapsed());
        if left.is_zero() {
            break;
        }
        unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !h.is_null() {
                WaitForSingleObject(h, left.as_millis() as u32);
                CloseHandle(h);
            }
        }
    }
}

fn stop_with_arg(exe: &str, arg: &'static str) -> Vec<SavedProc> {
    use winrust_common::proc;
    let pids: Vec<u32> = proc::pids(exe).into_iter().filter(|&p| proc::cmdline(p).is_some_and(|c| c.contains(arg))).collect();
    let mut saved: Vec<SavedProc> = Vec::new();
    for &p in &pids {
        if let Some(path) = proc::exe_path(p).map(PathBuf::from) {
            if !saved.iter().any(|s| s.exe.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy())) {
                saved.push(SavedProc { exe: path, arg });
            }
        }
        proc::kill(p);
    }
    wait_exit(&pids, std::time::Duration::from_secs(3));
    saved
}

struct RealCloseEnv {
    bar: HWND,
}

impl CloseEnv for RealCloseEnv {
    fn explorer_ready(&mut self) -> bool {
        winrust_common::settings::explorer_ready()
    }
    fn stop_overlay(&mut self) -> Vec<SavedProc> {
        stop_with_arg("rs-shell.exe", "--overlay")
    }
    fn release_host(&mut self) {
        unsafe { SendMessageW(self.bar, CLOSE_HOST, 0, 0); }
    }
    fn stop_desktop(&mut self) -> Vec<SavedProc> {
        stop_with_arg("rust-explorer.exe", "--desktop")
    }
    fn start_explorer(&mut self) -> bool {
        use winrust_common::{proc, settings};
        let mut stale = proc::pids("ShellAppRuntime.exe");
        stale.extend(proc::shell_explorers());
        stale.iter().copied().for_each(proc::kill);
        wait_exit(&stale, std::time::Duration::from_secs(3));
        settings::mark_autostart_done();
        proc::start_shell_explorer().is_ok()
    }
    fn sleep_tick(&mut self) {
        thread::sleep(std::time::Duration::from_millis(100));
    }
    fn cleanup_failed_explorer(&mut self) {
        use winrust_common::proc;
        let stale = proc::shell_explorers();
        stale.iter().copied().for_each(proc::kill);
        wait_exit(&stale, std::time::Duration::from_secs(2));
    }
    fn respawn(&mut self, procs: &[SavedProc]) {
        for p in procs {
            let _ = winrust_common::launch::executable_args(&p.exe, &[p.arg]);
        }
    }
    fn restore_host(&mut self) {
        CLOSING.store(false, std::sync::atomic::Ordering::Release);
        unsafe { SendMessageW(self.bar, CLOSE_HOST, 1, 0); }
    }
    fn close_window(&mut self) {
        unsafe { PostMessageW(self.bar, WM_CLOSE, 0, 0); }
    }
}

/// "Close the bar" (#302): releases our tray host and desktop so Explorer can take over the shell,
/// verifies Explorer is actually ready, and rolls back to WinRust if starting Explorer fails or times out.
pub(crate) fn close_bar() {
    if CLOSING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let bar = BAR.load(Relaxed);
    thread::spawn(move || {
        let mut env = RealCloseEnv { bar: bar as HWND };
        let _ = close_bar_with(&mut env, EXPLORER_WAIT_TICKS);
    });
}

/// Draws the power buttons; `cell(start, len)` is the button's rectangle along the bar.
pub(super) unsafe fn paint_power(dc: HDC, l: &Layout, hot: i32, f_glyph: HFONT, cell: impl Fn(i32, i32) -> RECT) {
    let pill = cell(l.power.0, l.power.1 - l.power.0);
    let button_font = if mac_dock() { f_glyph } else { navigation_font(cell(0, sc(32)), f_glyph) };
    if style().glass() {
        // the Oxid bar is glass: a solid pill hides the blur, so use the same soft hover wash as the other dock buttons (#1074)
        SelectObject(dc, button_font);
        for (i, &k) in power_keys().iter().enumerate() {
            let rc = cell(l.power.0 + i as i32 * sc(32), sc(32));
            let lit = hv(k, hot == k) * 0.1 + press_t(k) * 0.07;
            crate::mac::wash(dc, rc, lit, sc(8));
            text(dc, match k { POW_R => "\u{E777}", POW_S => "\u{E7E8}", POW_H => hibernate_glyph(), _ => "\u{E765}" }, rc, pal().text, DT_CENTER);
        }
        SelectObject(dc, f_glyph);
        return;
    }
    fill(dc, pill, mix(pal().bg, pal().hover, 0.6), sc(8));
    SelectObject(dc, button_font);
    for (i, &k) in power_keys().iter().enumerate() {
        let rc = cell(l.power.0 + i as i32 * sc(32), sc(32));
        glow(dc, k, hot == k, rc, mix(pal().bg, pal().hover, 0.6), mix(pal().hover, pal().accent, 0.35), sc(8));
        text(dc, match k { POW_R => "\u{E777}", POW_S => "\u{E7E8}", POW_H => hibernate_glyph(), _ => "\u{E765}" }, rc, pal().text, DT_CENTER);
    }
    SelectObject(dc, f_glyph);
}

/// The buttons that share the row with Start and the apps, without the hidden ones (#277).
pub(super) fn lead_keys() -> &'static [i32] {
    if mac_dock() {
        return &[]; // shortcut: no Recycle Bin button in the Oxid dock either, it needs a tile of its own there
    }
    // the wide search field takes four slots (#228)
    let search = match opt(Opt::NoSearch) {
        0 if opt(Opt::SearchPill) != 0 && !vert() => 4,
        0 => 1,
        _ => 0,
    };
    lead_row(search, opt(Opt::NoTaskView) == 0, opt(Opt::RecycleBin) != 0)
}

fn lead_row(search: usize, taskview: bool, trash: bool) -> &'static [i32] {
    const ALL: [i32; 6] = [SEARCH, SEARCH, SEARCH, SEARCH, TASKVIEW, TRASH];
    match (taskview, trash) {
        (true, true) => &ALL[4 - search..],
        (true, false) => &ALL[4 - search..5],
        (false, false) => &ALL[..search],
        (false, true) => [&[TRASH][..], &[SEARCH, TRASH], &[], &[], &[SEARCH, SEARCH, SEARCH, SEARCH, TRASH]][search],
    }
}

/// The gear, compressed buttons and power group can have three different slot sizes.
/// Each caller restores the original font before the next lookup.
unsafe fn navigation_font(cell: RECT, fallback: HFONT) -> HFONT {
    let Some(px) = crate::paint::navigation_px(cell) else { return fallback };
    thread_local! {
        static NAV_FONTS: Cell<[(u64, HFONT); 3]> = const { Cell::new([(0, null_mut()); 3]) };
    }
    let face = winrust_common::style::icon_face();
    let key = key_of((px, face));
    let cache = NAV_FONTS.get();
    if let Some((_, font)) = cache.iter().find(|(k, _)| *k == key) { return *font; }
    let font = CreateFontW(-px, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(face).as_ptr());
    if font.is_null() { return fallback; }
    let [first, second, (_, old)] = cache;
    NAV_FONTS.set([(key, font), first, second]);
    if !old.is_null() { DeleteObject(old); }
    font
}

/// The gear, Search, Task View and Recycle Bin; `cell(start, len)` is a button's rectangle along the bar.
pub(super) unsafe fn paint_lead(dc: HDC, l: &Layout, hot: i32, f_glyph: HFONT, cell: impl Fn(i32, i32) -> RECT) {
    let all = [
        (GEAR, (opt(Opt::NoGear) == 0).then_some(l.gear_x), sc(GEAR_X.1), "\u{E713}"),
        (SEARCH, l.lead_pos(SEARCH), l.bw, "\u{E721}"),
        (TASKVIEW, l.lead_pos(TASKVIEW), l.bw, "\u{E7C4}"),
        (TRASH, l.lead_pos(TRASH), l.bw, "\u{E74D}"),
    ];
    for (k, at, len, glyph) in all {
        let Some(at) = at else { continue };
        let slots = lead_keys().iter().filter(|&&x| x == k).count() as i32;
        let icon_cell = cell(at, if slots > 1 { sc(36) } else { len });
        SelectObject(dc, navigation_font(icon_cell, f_glyph));
        if slots > 1 {
            let rc = cell(at, slots * (l.bw + l.gap) - l.gap);
            glow(dc, k, hot == k, rc, mix(pal().bg, pal().hover, 0.7), pal().hover, sc(16));
            text(dc, glyph, icon_cell, pal().dim, DT_CENTER);
            SelectObject(dc, bar_fonts()[0]);
            let at = RECT { left: rc.left + sc(38), right: rc.right - sc(8), ..rc };
            match fly::typed().filter(|q| !q.is_empty()) {
                Some(q) => text(dc, &pill_text(&q), at, pal().text, DT_LEFT),
                None => text(dc, t!("Поиск", "Search", ja: "検索", pt: "Pesquisar", zh: "搜索", es: "Buscar", de: "Suche", fr: "Recherche", tr: "Ara", tw: "搜尋", ko: "검색"), at, pal().dim, DT_LEFT),
            }
            SelectObject(dc, f_glyph);
            continue;
        }
        glow(dc, k, hot == k, icon_cell, pal().bg, pal().hover, sc(8));
        text(dc, glyph, icon_cell, if hot == k { pal().text } else { mix(pal().dim, pal().text, 0.5) }, DT_CENTER);
        SelectObject(dc, f_glyph);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_icon_sizes_reach_every_button_and_tray() {
        // Settings are cached process-wide. Exercise the real drawing path without
        // overwriting any user preference or racing other tests.
        const CHILD: &str = "WINRUST_ICON_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let profile = std::env::temp_dir().join(format!("winrust-icon-test-{}", std::process::id()));
            let result = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "power::tests::taskbar_icon_sizes_reach_every_button_and_tray", "--nocapture"])
                .env(CHILD, "1").env("APPDATA", &profile).env("ProgramData", &profile)
                .env("WINRUST_STYLE", "win11-light").output().unwrap();
            assert!(result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "{}\n{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
            return;
        }
        let set = |k: Opt, v| opt_vals()[k as usize].store(v, Relaxed);
        set(Opt::RecycleBin, 1);
        set(Opt::NavigationIconPx, 24);
        set(Opt::TrayIconPx, 22);
        let client = RECT { left: 0, top: 0, right: 512, bottom: 56 };
        let width = |r: RECT| r.right - r.left;
        let tray = [width(tray::main_icon_bounds(client, 48)), width(tray::overflow_icon_bounds(0, 1))];
        unsafe {
            use windows_sys::Win32::Graphics::Gdi::GetPixel;
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, 512, 56);
            ReleaseDC(null_mut(), screen);
            assert!(!bitmap.is_null() && !dc.is_null());
            let old = SelectObject(dc, bitmap);
            let mut l = layout(1920);
            l.power = (304, 400);
            l.x0 = 80;
            l.bw = 48;
            l.gap = 4;
            let cell = |x, w| RECT { left: x, right: x + w, top: 4, bottom: 52 };
            let f = bar_fonts()[2];
            let prev = SelectObject(dc, f);
            let draw = |px| {
                set(Opt::NavigationIconPx, px);
                fill(dc, client, pal().bg, 0);
                paint_lead(dc, &l, NONE, f, cell);
                paint_power(dc, &l, NONE, f, cell);
                let span = |r: RECT| {
                    let bg = GetPixel(dc, r.left, 6);
                    let mut cols = (r.left..r.right).filter(|&x| (6..50).any(|y| GetPixel(dc, x, y) != bg));
                    let first = cols.next().expect("missing taskbar icon");
                    cols.next_back().unwrap_or(first) - first + 1
                };
                [span(cell(l.gear_x, GEAR_X.1)), span(cell(l.lead_pos(SEARCH).unwrap(), l.bw)),
                    span(cell(l.lead_pos(TASKVIEW).unwrap(), l.bw)), span(cell(l.lead_pos(TRASH).unwrap(), l.bw)),
                    span(cell(l.power.0 + 3, 26))]
            };
            let auto = draw(0);
            let fixed = draw(24);
            let reset = draw(0);
            SelectObject(dc, prev);
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            eprintln!("gear/search/task view/recycle bin/power: {auto:?} -> {fixed:?}, tray: {tray:?}");
            assert_eq!(auto, reset);
            assert!(fixed.into_iter().zip(auto).all(|(new, old)| new > old));
            assert_eq!(tray, [22, 22]);

            // The flyout has its own scale (1 here), independently of a 150% bar.
            SCALE.set(1.5);
            assert_eq!(tray::tray_px(), 22);
            assert_eq!(width(tray::main_icon_bounds(client, 48)), 33);
            assert_eq!(width(tray::overflow_icon_bounds(0, 1)), 22);
        }
    }

    struct FakeCloseEnv {
        ready_seq: Vec<bool>,
        ready_i: usize,
        start_ok: bool,
        overlay: Vec<SavedProc>,
        desktop: Vec<SavedProc>,
        log: Vec<String>,
    }

    impl FakeCloseEnv {
        fn new(ready_seq: Vec<bool>, start_ok: bool) -> Self {
            Self {
                ready_seq,
                ready_i: 0,
                start_ok,
                overlay: vec![SavedProc { exe: PathBuf::from(r"C:\Program Files\rust-explorer\rs-shell.exe"), arg: "--overlay" }],
                desktop: vec![SavedProc { exe: PathBuf::from(r"C:\Program Files\rust-explorer\rust-explorer.exe"), arg: "--desktop" }],
                log: vec![],
            }
        }
    }

    impl CloseEnv for FakeCloseEnv {
        fn explorer_ready(&mut self) -> bool {
            let v = self.ready_seq.get(self.ready_i).copied().unwrap_or_else(|| self.ready_seq.last().copied().unwrap_or(false));
            self.ready_i += 1;
            v
        }
        fn stop_overlay(&mut self) -> Vec<SavedProc> {
            self.log.push("stop_overlay".into());
            self.overlay.clone()
        }
        fn release_host(&mut self) {
            self.log.push("release_host".into());
        }
        fn stop_desktop(&mut self) -> Vec<SavedProc> {
            self.log.push("stop_desktop".into());
            self.desktop.clone()
        }
        fn start_explorer(&mut self) -> bool {
            self.log.push("start_explorer".into());
            self.start_ok
        }
        fn sleep_tick(&mut self) {
            self.log.push("sleep".into());
        }
        fn cleanup_failed_explorer(&mut self) {
            self.log.push("cleanup_failed_explorer".into());
        }
        fn respawn(&mut self, procs: &[SavedProc]) {
            for p in procs {
                self.log.push(format!("respawn:{}", p.arg));
            }
        }
        fn restore_host(&mut self) {
            self.log.push("restore_host".into());
        }
        fn close_window(&mut self) {
            self.log.push("close_window".into());
        }
    }

    #[test]
    fn every_power_action_has_its_own_question() {
        let qs: Vec<&str> = (0..=4).map(power_question).collect();
        assert!(qs.iter().all(|q| q.ends_with('?') || q.ends_with('？') || q.ends_with(" ?")), "{qs:?}");
        for (i, a) in qs.iter().enumerate() {
            assert!(qs.iter().skip(i + 1).all(|b| a != b), "two actions share a question: {qs:?}");
        }
    }

    #[test]
    fn closes_directly_when_explorer_is_already_ready() {
        let mut env = FakeCloseEnv::new(vec![true], true);
        assert_eq!(close_bar_with(&mut env, 5), CloseOutcome::Closed);
        assert_eq!(env.log, ["stop_overlay", "close_window"]);
    }

    #[test]
    fn hidden_native_taskbar_still_counts_as_ready_and_closes_directly() {
        // settings::explorer_ready() checks shell window + Shell_TrayWnd owner PID, not visibility.
        let mut env = FakeCloseEnv::new(vec![true], false);
        assert_eq!(close_bar_with(&mut env, 5), CloseOutcome::Closed);
        assert_eq!(env.log, ["stop_overlay", "close_window"]);
    }

    #[test]
    fn replace_explorer_releases_host_and_desktop_before_starting_explorer() {
        let mut env = FakeCloseEnv::new(vec![false, false, true, true], true);
        assert_eq!(close_bar_with(&mut env, 10), CloseOutcome::Closed);
        assert_eq!(env.log, ["stop_overlay", "release_host", "stop_desktop", "start_explorer", "sleep", "sleep", "close_window"]);
    }

    #[test]
    fn rolls_back_when_explorer_fails_to_start() {
        let mut env = FakeCloseEnv::new(vec![false], false);
        assert_eq!(close_bar_with(&mut env, 5), CloseOutcome::RolledBack);
        assert_eq!(env.log, ["stop_overlay", "release_host", "stop_desktop", "start_explorer", "cleanup_failed_explorer", "respawn:--desktop", "respawn:--overlay", "restore_host"]);
    }

    #[test]
    fn rolls_back_when_explorer_times_out() {
        let mut env = FakeCloseEnv::new(vec![false], true);
        assert_eq!(close_bar_with(&mut env, 3), CloseOutcome::RolledBack);
        assert_eq!(env.log, ["stop_overlay", "release_host", "stop_desktop", "start_explorer", "sleep", "sleep", "cleanup_failed_explorer", "respawn:--desktop", "respawn:--overlay", "restore_host"]);
    }

    #[test]
    fn find_other_ignores_host_hwnd_from_another_thread() {
        unsafe {
            let w = CreateWindowExW(WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(), WS_POPUP, -28000, -24900, 10, 10, null_mut(), null_mut(), GetModuleHandleW(null()), null());
            assert!(!w.is_null());
            let prev = HOST_HWND.swap(w as isize, Relaxed);
            let target = w as usize;
            let seen_by_other = thread::spawn(move || find_other("STATIC") as usize == target).join().unwrap();
            HOST_HWND.store(prev, Relaxed);
            DestroyWindow(w);
            assert!(!seen_by_other);
        }
    }

    #[test]
    fn pill_keys_follow_keyboard_shown_and_hibernate() {
        assert_eq!(pill_keys(true, true, true, 0), [KEYB, POW_R, POW_H, POW_S]);
        assert_eq!(pill_keys(true, true, false, 0), [KEYB, POW_R, POW_S]);
        assert_eq!(pill_keys(true, false, true, 0), [KEYB]);
        assert_eq!(pill_keys(true, false, false, 0), [KEYB]);
        assert_eq!(pill_keys(false, true, true, 0), [POW_R, POW_H, POW_S]);
        assert_eq!(pill_keys(false, true, false, 0), [POW_R, POW_S]);
        assert!(pill_keys(false, false, true, 0).is_empty());
        assert!(pill_keys(false, false, false, 0).is_empty());
    }

    #[test]
    fn pill_keys_follow_power_order() {
        let all = [
            [POW_R, POW_H, POW_S],
            [POW_R, POW_S, POW_H],
            [POW_H, POW_R, POW_S],
            [POW_H, POW_S, POW_R],
            [POW_S, POW_H, POW_R],
            [POW_S, POW_R, POW_H],
        ];
        for (i, want) in all.iter().enumerate() {
            let order = i as u32;
            assert_eq!(pill_keys(false, true, true, order), *want);
            assert_eq!(pill_keys(true, true, true, order), [KEYB, want[0], want[1], want[2]]);
            // with hibernation off the two left keep the preset's relative order
            let two = if i < 3 { [POW_R, POW_S] } else { [POW_S, POW_R] };
            assert_eq!(pill_keys(false, true, false, order), two);
            assert_eq!(pill_keys(true, true, false, order), [KEYB, two[0], two[1]]);
            assert_eq!(pill_keys(false, false, true, order), [] as [i32; 0]);
        }
        assert_eq!(pill_keys(false, true, true, 99), [POW_R, POW_H, POW_S]);
        assert_eq!(pill_keys(true, true, false, 99), [KEYB, POW_R, POW_S]);
        assert_eq!(pill_keys(true, true, true, u32::MAX), [KEYB, POW_R, POW_H, POW_S]);
    }

    #[test]
    fn hibernate_glyph_is_the_clock() {
        assert_eq!(hibernate_glyph(), "\u{E823}");
    }
}
