//! topbar flyouts: context menus and the output device list.
//! (split out of fly.rs; shares its items through `super::*`).

use super::*;

/// The right-click menu's items for a network: (label, what it does: 0 connect, 1 disconnect, 2 forget, 3 known networks).
pub(super) fn ctx_items(ssid: &str) -> Vec<(&'static str, u8)> {
    NETS.with_borrow(|n| {
        let Some(n) = n.iter().find(|n| n.ssid == ssid) else { return vec![] };
        let mut v = vec![if n.connected { (t!("Отключиться", "Disconnect", ja: "切断", pt: "Desconectar", zh: "断开连接", es: "Desconectar", de: "Trennen", fr: "Déconnecter", tr: "Bağlantıyı kes", tw: "中斷連線"), 1) } else { (t!("Подключиться", "Connect", ja: "接続", pt: "Conectar", zh: "连接", es: "Conectar", de: "Verbinden", fr: "Connecter", tr: "Bağlan", tw: "連線"), 0) }];
        if n.profile.is_some() {
            v.push((t!("Забыть сеть", "Forget network", ja: "ネットワークを削除", pt: "Esquecer rede", zh: "忘记网络", es: "Olvidar red", de: "Netzwerk entfernen", fr: "Oublier le réseau", tr: "Ağı unut", tw: "忘記網路"), 2));
        }
        v.push((t!("Известные сети…", "Known networks…", ja: "既知のネットワーク…", pt: "Redes conhecidas…", zh: "已知网络…", es: "Redes conocidas…", de: "Bekannte Netzwerke …", fr: "Réseaux connus…", tr: "Bilinen ağlar…", tw: "已知網路…"), 3));
        v
    })
}

pub(super) fn ctx_rects() -> Vec<(RECT, Act)> {
    CTX.with_borrow(|c| match c {
        Some((ssid, x, y, _)) => (0..ctx_items(ssid).len() as i32).map(|j| (RECT { left: x + sc(6), top: y + sc(6 + CTX_ROW * j), right: x + sc(CTX_W - 6), bottom: y + sc(6 + CTX_ROW * (j + 1)) }, Act::Ctx(j as u8))).collect(),
        None => vec![],
    })
}

pub(super) fn r(l: i32, t: i32, rr: i32, b: i32) -> RECT {
    RECT { left: sc(l), top: sc(t), right: sc(rr), bottom: sc(b) }
}

/// The tile's corner button: Wi-Fi's network list, the settings pages of Bluetooth and the hotspot, the night light's
/// strengths (WinRust Settings' own filter only: Windows' night light has one).
pub(super) fn more(tile: u8) -> Option<Act> {
    match tile {
        0 => Some(Act::WifiMore),
        1 => Some(Act::BtMore),
        6 => Some(Act::Settings("ms-settings:network-mobilehotspot")),
        7 if crate::quick::night_strengths() => Some(Act::NightMenu),
        9 => Some(Act::VpnApp),
        _ => None,
    }
}

/// Start's power buttons, left to right: lock, sleep, hibernate (where the PC can), restart, shut down.
pub(super) fn power_order() -> &'static [u8] {
    static HIB: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *HIB.get_or_init(winrust_common::power::can_hibernate) { &[0, 1, 4, 2, 3] } else { &[0, 1, 2, 3] }
}

/// A power button's icon and what it is called.
pub(crate) fn power_face(p: u8) -> (&'static str, &'static str) {
    match p {
        0 => ("\u{E72E}", t!("Заблокировать", "Lock", ja: "ロック", pt: "Bloquear", zh: "锁定", tw: "鎖定")),
        1 => ("\u{E708}", t!("Сон", "Sleep", ja: "スリープ", pt: "Suspender", zh: "睡眠", tw: "睡眠")),
        2 => ("\u{E777}", t!("Перезагрузка", "Restart", ja: "再起動", pt: "Reiniciar", zh: "重启", tw: "重新啟動")),
        3 => ("\u{E7E8}", t!("Завершение работы", "Shut down", ja: "シャットダウン", pt: "Desligar", zh: "关机", tw: "關機")),
        // the pill's clock glyph: Segoe Fluent's power ring is half drawn, so both places share the clock
        _ => (crate::hibernate_glyph(), t!("Гибернация", "Hibernate", ja: "休止状態", pt: "Hibernar", zh: "休眠", tw: "休眠")),
    }
}

/// Menu flyout above the bar, centered on screen x `cx`. `pick` gets the index of the chosen item (not called on cancel).
/// A right click while a menu is open replaces it.
pub fn menu(cx: i32, head: Option<(HICON, &'static str, String, String)>, items: Vec<MItem>, pick: impl FnOnce(usize) + 'static) {
    MENU_ADD.set((0, MENU_ADD.get().0));
    if is_open(Kind::Menu) {
        close_now();
    }
    MITEMS.set(items);
    MHEAD.set(head);
    MHEAD_ACT.set(None);
    MPICK.set(Some(Box::new(pick)));
    MCLOSE.set(None);
    MKEYS.set((String::new(), Vec::new()));
    MENU_X.set(cx); // center x along a horizontal bar, center y along a side bar
    toggle(Kind::Menu);
}

pub(super) fn pick_menu(i: usize) {
    let pick = MPICK.take();
    close();
    MCLOSE.take();
    MHEAD_ACT.take();
    if let Some(pick) = pick { pick(i); }
}

/// What the × of a closable row of the menu just opened does: gets that row's index. The menu closes, nothing is picked.
pub fn menu_closer(close: impl FnOnce(usize) + 'static) {
    MCLOSE.set(Some(Box::new(close)));
}

/// What clicking the header of the menu just opened does (nothing unless set). The menu closes immediately, nothing is picked.
pub fn menu_header(act: impl FnOnce() + 'static) {
    MHEAD_ACT.set(Some(Box::new(act)));
}

pub(super) fn menu_head_rect(w: i32) -> RECT {
    r(6, 6, w - 6, MHEAD_H)
}

/// The × of a closable menu row, at its right end (logical px; the row runs from `t` to `b`).
pub(super) fn close_box(w: i32, t: i32, b: i32) -> RECT {
    let s = (b - t - 8).clamp(14, 28);
    r(w - 12 - s, (t + b - s) / 2, w - 12, (t + b + s) / 2)
}

/// Letters that pick an item of the menu just opened, by its index ("" = none, two letters = typed one after the other).
pub fn menu_keys(keys: Vec<&'static str>) {
    // shown after the name: the letters were there but nothing told which (#321)
    MITEMS.with_borrow_mut(|items| {
        for (it, k) in items.iter_mut().zip(&keys).filter(|(_, k)| !k.is_empty()) {
            it.label += &format!(" ({})", k.to_uppercase());
        }
    });
    MKEYS.set((String::new(), keys));
}

/// (top, bottom) of each menu item in logical px, and the panel height.
pub(super) fn menu_rows() -> (Vec<(i32, i32)>, i32) {
    let mut y = if MHEAD.with_borrow(|h| h.is_some()) { mhead_h() + 9 } else { 6 };
    // a long menu on a small or scaled screen gets lower rows instead of running off it
    let row = MITEMS.with_borrow(|m| {
        let (heads, seps) = (m.iter().filter(|i| i.head).count() as i32, m.iter().filter(|i| i.sep).count() as i32);
        let room = (unsafe { GetSystemMetrics(SM_CYSCREEN) } - bar_h() - sc(24)) * 100 / sc(100).max(1);
        ((room - y - 6 - MCAPTION * heads - 9 * seps) / (m.len() as i32 - heads).max(1)).clamp(22, mrow())
    });
    let rows = MITEMS.with_borrow(|m| {
        m.iter()
            .map(|it| {
                if it.sep {
                    y += 9;
                }
                let h = if it.head { MCAPTION } else { row };
                y += h;
                (y - h, y)
            })
            .collect()
    });
    (rows, y + 6)
}

/// Height of a section caption row (logical px).
const MCAPTION: i32 = 28;

/// Makes the next menu `add` logical px wider than the usual width (long jump list tasks).
pub fn widen_next_menu(add: i32) {
    MENU_ADD.set((add, MENU_ADD.get().1));
}
/// What an item of the bar's menu is called (the same words the bar's settings page shows for it).
pub(crate) fn bar_menu_label(i: crate::barmenu::Item, op: u8) -> String {
    use crate::barmenu::Item as B;
    match i {
        B::Cascade => t!("Окна каскадом", "Cascade windows", ja: "重ねて表示", pt: "Janelas em cascata", zh: "层叠窗口", es: "Mostrar ventanas en cascada", de: "Fenster überlappen", fr: "Fenêtres en cascade", tr: "Pencereleri basamakla", tw: "層疊顯示視窗", ko: "계단식으로 창 배열").to_string(),
        B::Stacked => t!("Окна стопкой", "Show windows stacked", ja: "上下に並べて表示", pt: "Mostrar janelas empilhadas", zh: "堆叠显示窗口", es: "Mostrar ventanas apiladas", de: "Fenster stapeln", fr: "Afficher les fenêtres empilées", tr: "Pencereleri yığın yap", tw: "堆疊顯示視窗", ko: "창 쌓기").to_string(),
        B::SideBySide => t!("Окна рядом", "Show windows side by side", ja: "横に並べて表示", pt: "Mostrar janelas lado a lado", zh: "并排显示窗口", es: "Mostrar ventanas en paralelo", de: "Fenster nebeneinander anzeigen", fr: "Afficher les fenêtres côte à côte", tr: "Pencereleri yan yana göster", tw: "並排顯示視窗", ko: "창 나란히 배열").to_string(),
        B::ShowDesktop => t!("Показать рабочий стол", "Show the desktop", ja: "デスクトップの表示", pt: "Mostrar a área de trabalho", zh: "显示桌面", es: "Mostrar el escritorio", de: "Desktop anzeigen", fr: "Afficher le Bureau", tr: "Masaüstünü göster", tw: "顯示桌面", ko: "바탕 화면 보이기").to_string(),
        B::TaskMgr => t!("Диспетчер задач", "Task Manager", ja: "タスク マネージャー", pt: "Gerenciador de Tarefas", zh: "任务管理器", es: "Administrador de tareas", de: "Task-Manager", fr: "Gestionnaire des tâches", tr: "Görev Yöneticisi", tw: "工作管理員").to_string(),
        B::Lock => t!("Заблокировать панель", "Lock the taskbar", ja: "タスク バーをロック", pt: "Bloquear a barra de tarefas", zh: "锁定任务栏", es: "Bloquear la barra de tareas", de: "Taskleiste fixieren", fr: "Verrouiller la barre des tâches", tr: "Görev çubuğunu kilitle", tw: "鎖定工作列", ko: "작업 표시줄 잠금").to_string(),
        B::BarSettings => t!("Настройки панели", "Bar settings", ja: "バーの設定", pt: "Configurações da barra", zh: "任务栏设置", es: "Configuración de la barra", de: "Leisteneinstellungen", fr: "Paramètres de la barre", tr: "Çubuk ayarları", tw: "工作列設定", ko: "작업 표시줄 설정").to_string(),
        B::WinSettings => t!("Параметры Windows", "Windows Settings", ja: "Windows の設定", pt: "Configurações do Windows", zh: "Windows 设置", es: "Configuración de Windows", de: "Windows-Einstellungen", fr: "Paramètres Windows", tr: "Windows Ayarları", tw: "Windows 設定").to_string(),
        B::Personalization => t!("Персонализация", "Personalization", ja: "個人用設定", pt: "Personalização", zh: "个性化", es: "Personalización", de: "Personalisierung", fr: "Personnalisation", tr: "Kişiselleştirme", tw: "個人化", ko: "개인 설정").to_string(),
        B::DiskCleaner => t!("Чистильщик диска", "Disk Cleaner", ja: "ディスク クリーナー", pt: "Limpador de Disco", zh: "磁盘清理", es: "Limpiador de disco", de: "Datenträgerbereinigung", fr: "Nettoyage de disque", tr: "Disk Temizleyici", tw: "磁碟清理工具").to_string(),
        B::Hardware => t!("Безопасное извлечение устройств", "Safely remove hardware", ja: "ハードウェアの安全な取り外し", pt: "Remover hardware com segurança", zh: "安全删除硬件", es: "Quitar hardware de forma segura", de: "Hardware sicher entfernen", fr: "Retirer le périphérique en toute sécurité", tr: "Donanımı güvenle kaldır", tw: "安全地移除硬體").to_string(),
        B::Opacity => tf!("Прозрачность панели: {} % (сменить)", "Bar opacity: {} % (next)", ja: "バーの不透明度: {} % (次へ)", pt: "Opacidade da barra: {} % (próxima)", zh: "任务栏不透明度：{} %（切换）", tw: "工作列不透明度：{} %（切換）", op),
        B::Oxid => t!("Настройки Oxid", "Oxid settings", ja: "Oxid の設定", pt: "Configurações do Oxid", zh: "Oxid 设置", tw: "Oxid 設定").to_string(),
        B::Purge => t!("Удалить мусор Windows (необратимо)", "Remove Windows junk (irreversible)", ja: "Windows の不要なものを削除 (元に戻せません)", pt: "Remover lixo do Windows (irreversível)", zh: "删除 Windows 垃圾文件（不可恢复）", es: "Quitar la basura de Windows (irreversible)", de: "Windows-Ballast entfernen (nicht umkehrbar)", fr: "Supprimer les éléments superflus de Windows (irréversible)", tr: "Windows kalıntılarını sil (geri alınamaz)", tw: "移除 Windows 內建應用程式（無法復原）").to_string(),
        B::CloseBar => t!("Закрыть панель", "Close the bar", ja: "バーを閉じる", pt: "Fechar a barra", zh: "关闭任务栏", es: "Cerrar la barra", de: "Leiste schließen", fr: "Fermer la barre", tr: "Çubuğu kapat", tw: "關閉工作列").to_string(),
    }
}

/// Whether an item of the bar's menu has something to stand for on this bar (the settings' editor asks the
/// same, so its picture and the menu cannot disagree).
pub(crate) fn available(i: crate::barmenu::Item) -> bool {
    use crate::barmenu::Item as B;
    match i {
        // Oxid's own settings (a program next to the bar), an item of the same menu on the macOS style
        B::Oxid => std::env::current_exe().ok().map(|p| p.with_file_name("oxid-settings.exe")).is_some_and(|p| p.exists()) && crate::mac(),
        B::Purge => crate::purge_installed(),
        B::Opacity => !crate::mac(),
        _ => true,
    }
}

/// The keyboard hint of an item of the bar's menu, shown at its right end ("" = none).
pub(crate) fn bar_menu_hint(i: crate::barmenu::Item) -> &'static str {
    use crate::barmenu::Item as B;
    match i {
        B::WinSettings => "Win+I",
        B::ShowDesktop => "Win+D",
        B::TaskMgr => "Ctrl+Shift+Esc",
        _ => "",
    }
}

/// Right-click menu of an empty spot of the bar: the items the user chose, in the order they chose (barmenu.rs),
/// with the dividers they put between them. Every row the bar had is still in the catalog — what shows, and
/// where, is the user's now, and the Windows 10 arrangements (cascade, stacked, side by side, show the desktop,
/// lock) are new rows of the same menu. The last arrangement offers its undo first, like Windows 10's menu does.
pub fn context_menu(x: i32) {
    use crate::barmenu::Item as B;
    let op = i18n::style::bar_opacity();
    let mut items: Vec<MItem> = Vec::new();
    let mut ids: Vec<Option<B>> = Vec::new();
    if let Some(kind) = crate::arrange::undo_kind() {
        items.push(MItem::new(match kind {
            B::Cascade => tf!("Отменить «Окна каскадом»", "Undo Cascade windows", ja: "「重ねて表示」を元に戻す", pt: "Desfazer Janelas em cascata", zh: "撤销层叠窗口", es: "Deshacer Mostrar ventanas en cascada", de: "Fenster überlappen rückgängig machen", fr: "Annuler Fenêtres en cascade", tr: "Pencereleri basamakla geri al", tw: "復原層疊顯示視窗"),
            B::Stacked => tf!("Отменить «Окна стопкой»", "Undo Show windows stacked", ja: "「上下に並べて表示」を元に戻す", pt: "Desfazer Mostrar janelas empilhadas", zh: "撤销堆叠显示窗口", es: "Deshacer Mostrar ventanas apiladas", de: "Fenster stapeln rückgängig machen", fr: "Annuler Afficher les fenêtres empilées", tr: "Pencereleri yığın yap geri al", tw: "復原堆疊顯示視窗"),
            _ => tf!("Отменить «Окна рядом»", "Undo Show windows side by side", ja: "「横に並べて表示」を元に戻す", pt: "Desfazer Mostrar janelas lado a lado", zh: "撤销并排显示窗口", es: "Deshacer Mostrar ventanas en paralelo", de: "Fenster nebeneinander anzeigen rückgängig machen", fr: "Annuler Afficher les fenêtres côte à côte", tr: "Pencereleri yan yana göster geri al", tw: "復原並排顯示視窗"),
        }));
        ids.push(None);
    }
    for (i, sep) in crate::barmenu::shown(&crate::barmenu::order(), available) {
        let mut it = MItem::new(bar_menu_label(i, op));
        if matches!(i, B::Lock) {
            it = it.on(crate::arrange::locked());
        }
        if sep {
            it = it.sep();
        }
        if crate::opt(Opt::NoMenuHints) == 0 {
            if matches!(i, B::WinSettings) {
                // the shortcut that opens Windows' settings is configurable (rust-shortcuts): show the user's binding,
                // "Win+I" only while it is untouched — the fixed menu on main did the same. Bar menu's own switch
                // (Keyboard shortcuts in the menu) can keep the whole lot off the menu
                let k = i18n::shortcuts::get(i18n::shortcuts::Action::ShellOpenSettings);
                it = if k.is_none() { it.hint(bar_menu_hint(i)) } else { it.hint(k.format()) };
            } else if !bar_menu_hint(i).is_empty() {
                it = it.hint(bar_menu_hint(i));
            }
        }
        if matches!(i, B::CloseBar) {
            it = it.danger();
        }
        items.push(it);
        ids.push(Some(i));
    }
    menu(x, None, items, move |i| unsafe {
        match ids.get(i).copied().flatten() {
            None => crate::arrange::undo(), // the undo row at the top
            Some(B::Cascade) => crate::arrange::arrange(B::Cascade),
            Some(B::Stacked) => crate::arrange::arrange(B::Stacked),
            Some(B::SideBySide) => crate::arrange::arrange(B::SideBySide),
            Some(B::ShowDesktop) => winrust_common::desktop::toggle(),
            // with rtaskmgr-win32 installed this is our task manager; a full path because explorer.exe does not search PATH
            Some(B::TaskMgr) => open(&wide(&format!(r"{}\System32\taskmgr.exe", std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())))),
            Some(B::Lock) => crate::arrange::set_locked(!crate::arrange::locked()),
            Some(B::BarSettings) => crate::bar_settings(),
            Some(B::WinSettings) => open(&wide("ms-settings:")),
            Some(B::Personalization) => open(&wide("ms-settings:personalization")),
            Some(B::DiskCleaner) => open_cleaner(),
            // Explorer's tray icon is gone with its taskbar; this is the dialog behind it (#303)
            Some(B::Hardware) => _ = Command::new("rundll32.exe").args(["shell32.dll,Control_RunDLL", "hotplug.dll"]).spawn(),
            Some(B::Opacity) => {
                let steps = i18n::style::OPACITIES;
                let next = steps.iter().position(|&v| v == op).map_or(0, |k| (k + 1) % steps.len());
                i18n::style::set_bar_opacity(steps[next]);
                crate::settings::relook(false);
            }
            Some(B::Oxid) => {
                let glass = std::env::current_exe().ok().map(|p| p.with_file_name("oxid-settings.exe")).filter(|p| p.exists());
                if let Some(exe) = glass.as_ref() {
                    let _ = winrust_common::launch::executable_args(exe, &[]); // as the session user when the bar runs elevated
                }
            }
            Some(B::Purge) => crate::open_purge(),
            Some(B::CloseBar) => crate::close_bar(), // quits the bar, brings the Windows taskbar back
        }
    });
}

pub(crate) fn admin_label() -> &'static str {
    t!("Запуск от имени администратора", "Run as administrator", ja: "管理者として実行", pt: "Executar como administrador", zh: "以管理员身份运行", es: "Ejecutar como administrador", de: "Als Administrator ausführen", fr: "Exécuter en tant qu’administrateur", tr: "Yönetici olarak çalıştır", tw: "以系統管理員身分執行", ko: "관리자 권한으로 실행")
}

/// Right-click menu of a Start app: open, open as administrator, show the shortcut's folder.
pub(super) unsafe fn app_menu(hw: HWND, i: usize, x: i32, y: i32) {
    if let Some(&ai) = filtered().get(i) {
        app_menu_of(hw, ai, x, y);
    }
}

/// Validates a user-pinned path before allowing elevated `runas` from topbar: must be in the discovered Start catalog
/// or canonicalize to an existing local (non-UNC) file so a tampered `%APPDATA%\topbar-start.txt` cannot elevate arbitrary targets.
fn safe_admin_target(path: &str) -> Option<(Vec<u16>, String)> {
    if lock_apps().iter().any(|a| a.path_str.eq_ignore_ascii_case(path)) {
        return Some((wide(path), path.to_string()));
    }
    if path.starts_with("shell:") || path.starts_with(r"\\") {
        return None;
    }
    let canon = std::fs::canonicalize(path).ok()?;
    if !canon.is_file() {
        return None;
    }
    let s = canon.to_string_lossy().into_owned();
    let clean = s.strip_prefix(r"\\?\").unwrap_or(&s);
    if clean.starts_with(r"UNC\") || clean.starts_with(r"\\") {
        return None;
    }
    Some((wide(clean), clean.to_string()))
}

/// The same menu for the app `ai` of APPS: a row of the list, or a tile of the favourites over it (macOS style).
pub(super) unsafe fn app_menu_of(hw: HWND, ai: usize, x: i32, y: i32) {
    let Some(lnk) = lock_apps().get(ai).map(|a| a.path.clone()) else { return };
    let path = wstr(&lnk);
    if path.starts_with(GROUP) {
        return;
    }
    app_menu_path_inner(hw, &path, Some(ai), x, y);
}

/// Right-click menu for any Start app path (Pinned Start Apps or Pinned Group members).
pub(super) unsafe fn app_menu_path(hw: HWND, path: &str, x: i32, y: i32) {
    if path.starts_with(GROUP) {
        return;
    }
    app_menu_path_inner(hw, path, None, x, y);
}

unsafe fn app_menu_path_inner(hw: HWND, path: &str, app_idx: Option<usize>, x: i32, y: i32) {
    let m = CreatePopupMenu();
    if m.is_null() {
        return;
    }
    let file = !path.starts_with("shell:");
    let admin = safe_admin_target(path).and_then(|(w, s)| admin::Launcher::for_app(w, &s));
    let pin_label = if start_pinned(path) { t!("Убрать из Пуска", "Remove from Start", ja: "スタートから削除", pt: "Remover do Iniciar", zh: "从开始菜单移除", es: "Quitar de Inicio", de: "Aus Start entfernen", fr: "Retirer de Démarrer", tr: "Başlat'tan kaldır", tw: "從開始功能表移除") } else { t!("Добавить в Пуск", "Add to Start", ja: "スタートに追加", pt: "Adicionar ao Iniciar", zh: "添加到开始菜单", es: "Agregar a Inicio", de: "Zu Start hinzufügen", fr: "Ajouter à Démarrer", tr: "Başlat'a ekle", tw: "新增至開始功能表", ko: "시작 메뉴에 추가") };
    let menu = [
        (1, t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开", es: "Abrir", de: "Öffnen", fr: "Ouvrir", tr: "Aç", tw: "開啟", ko: "열기")),
        (2, admin_label()),
        (3, t!("Расположение файла", "Open file location", ja: "ファイルの場所を開く", pt: "Abrir local do arquivo", zh: "打开文件所在位置", es: "Abrir ubicación del archivo", de: "Dateispeicherort öffnen", fr: "Ouvrir l’emplacement du fichier", tr: "Dosya konumunu aç", tw: "開啟檔案位置")),
        (4, pin_label),
    ];
    for (id, label) in menu {
        if file || id != 3 {
            let flags = if id == 2 && admin.is_none() { MF_GRAYED } else { MF_STRING };
            AppendMenuW(m, flags, id, wide(label).as_ptr());
        }
    }
    let mut pt = POINT { x, y };
    ClientToScreen(hw, &mut pt);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hw, null());
    DestroyMenu(m);
    match cmd {
        1 => {
            // by path: the app list may have been reloaded while the menu was open, so the old index can be another app
            let at = app_idx.and_then(|_| lock_apps().iter().position(|a| a.path_str.eq_ignore_ascii_case(path)));
            if let Some(ai) = at {
                run_act(Act::Fav(ai), zeroed(), 0); // opens it and closes Start
            } else {
                launch_path(path);
                close();
            }
            return;
        }
        2 => {
            if let Some(admin) = admin { admin.launch(); }
            return;
        }
        3 => {
            winrust_common::reveal(path);
        }
        4 => {
            start_toggle(path);
            return; // stay open, the list just changed
        }
        _ => return,
    }
    close();
}

pub(super) fn output_title() -> &'static str {
    t!("Вывод звука", "Audio output", ja: "音声出力", pt: "Saída de áudio", zh: "音频输出", tw: "音訊輸出")
}

pub(super) fn output_items(devices: &[winrust_common::audio::Dev]) -> Vec<MItem> {
    devices.iter().enumerate().map(|(i, dev)| {
        // Prefix duplicates so the number survives truncation on a narrow menu.
        let same = |d: &&winrust_common::audio::Dev| d.name == dev.name;
        let label = if devices.iter().filter(same).nth(1).is_some() {
            format!("{}. {}", devices[..i].iter().filter(same).count() + 1, dev.name)
        } else {
            dev.name.clone()
        };
        MItem::new(label).on(dev.default)
    }).collect()
}

/// The sound outputs to pick from. `back`: opened from the quick settings, which return once a device is picked.
pub(crate) unsafe fn output_menu(back: bool) {
    use winrust_common::audio;
    let devices = audio::devices(false);
    if devices.is_empty() {
        let msg = t!("Нет доступных устройств вывода", "No audio outputs available", ja: "使用可能な出力デバイスがありません", pt: "Nenhuma saída disponível", zh: "没有可用的音频输出设备", tw: "沒有可用的音訊輸出裝置");
        MessageBoxW(FH.get(), wide(msg).as_ptr(), wide(output_title()).as_ptr(), MB_OK | MB_ICONINFORMATION);
        return;
    }
    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    MENU_ADD.set((if devices.iter().any(|d| d.name.chars().count() > 26) { 80 } else { 0 }, 0));
    let head = (null_mut(), "\u{E767}", output_title().into(), String::new());
    // Keep the original IDs even if a headset disconnects while the menu is open.
    menu(if vert() { pt.y } else { pt.x }, Some(head), output_items(&devices), move |i| {
        let Some(dev) = devices.get(i) else { return };
        let current = audio::default_device(false).and_then(|d| audio::dev_id(&d));
        if current.as_ref() != Some(&dev.id) && !audio::set_default(&dev.id) {
            let msg = t!("Не удалось сменить устройство вывода", "Could not switch audio output", ja: "音声出力を切り替えられませんでした", pt: "Não foi possível trocar a saída de áudio", zh: "切换音频输出失败，请检查设备连接", tw: "無法切換音訊輸出裝置");
            MessageBoxW(null_mut(), wide(msg).as_ptr(), wide(output_title()).as_ptr(), MB_OK | MB_ICONWARNING);
        }
        if back {
            toggle(Kind::Quick);
        }
    });
}
