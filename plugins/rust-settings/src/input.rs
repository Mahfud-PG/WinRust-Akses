//! rust-settings: clicks, navigation and running commands.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

pub(super) static MAIN: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The row under client y (device px), None above the rows or past the last one.
pub(super) fn row_at_scrolled(a: &App, y: i32) -> Option<usize> {
    let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;
    if y < p(ROWS_TOP - 8) {
        return None;
    }
    let rows = &a.pages.get(a.page)?.rows;
    row_at(y + p(a.scroll), p(ROWS_TOP), p(ROW_H), rows.len())
}

pub(super) fn click(x: i32, y: i32, cw: i32) -> Option<Act> {
    APP.with_borrow(|a| {
        let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;
        if a.home {
            return None; // tiles open on button release, see `release_tile`
        }
        let b = home::back_rect(cw, a.dpi);
        if x >= b.left && x < b.right && y >= b.top && y < b.bottom {
            return Some(Act::Home);
        }
        if a.page == SECURITY_PAGE && security::is_home() {
            return security::card_at(cw, a.dpi, a.scroll, x, y).map(Act::SecCard);
        }
        let rows = &a.pages.get(a.page)?.rows;
        match rows.get(row_at_scrolled(a, y)?)? {
            Row::Cycle(_, _, op) if listed(*op) => Some(Act::Pick(*op, row_at_scrolled(a, y)?)),
            Row::Cycle(_, _, op) => Some(Act::Do(*op)),
            Row::Slider(_, src) => {
                let (l, r) = track(cw, a.dpi);
                (x >= l - p(12) && x <= r + p(12)).then(|| Act::Volume(slider_value(x, l, r), *src))
            }
            Row::Item(_, _, cmd) => Some(Act::Cmd(cmd.clone())),
            Row::Arrange(_) => Some(Act::Arr(x, y)),
            Row::Styles(k) => Some(Act::Gallery(x, *k)),
            Row::Swatches(_) => Some(Act::Swatch(x)),
            Row::Preview(_) => None,
            Row::Toggle { key, name, on_when, default, .. } => {
                let on = is_on(sys::dword(HKEY_CURRENT_USER, key, name), *on_when, *default);
                Some(Act::Flip(key, name, if on { 1 - on_when } else { *on_when }))
            }
            Row::Wifi(n, _) => Some(Act::Wifi(n.clone())),
            Row::Menu(e) => Some(Act::Menu(e.clsid.clone(), !e.on)),
            Row::Optional(id, ..) => Some(Act::Cmd(Cmd::PickUpdate(id.clone()))),
            Row::Adapter(ad, _) => Some(Act::Adapter(ad.name.clone())),
            Row::Switch(_, _, op) => Some(Act::Do(*op)),
            Row::Info(..) | Row::Header(_) | Row::State(..) => None,
        }
    })
}

/// Ends the confirmation of a display change: `keep` saves the mode, otherwise the saved one comes back.
pub(super) unsafe fn finish_confirm(hwnd: HWND, keep: bool) {
    unsafe {
        KillTimer(hwnd, 1);
        APP.with_borrow_mut(|a| a.pending = 0);
        if keep {
            display::keep_scale();
        }
        match (keep, display::current()) {
            (true, Some(m)) => {
                display::apply(m, true);
            }
            _ => display::revert(),
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

/// The rows that act on a click (the others open a list, see `choose`).
pub(super) unsafe fn display_or_mute(_hwnd: HWND, op: Op) {
    match op {
        Op::Mute => audio::set_mute(false, !audio::muted(false).unwrap_or(false)),
        Op::MicMute => audio::set_mute(true, !audio::muted(true).unwrap_or(false)),
        Op::Primary => drop(display::make_primary()),
        Op::BarHere => {
            // the topbar reads the list once a second
            if let (Some(key), Some(on)) = (display::selected_key(), bar_here_on()) {
                let _ = winrust_common::bar_displays::set_hidden(&key, on);
            }
            bar_here_changed();
        }
        Op::Hdr => {
            if let Some(on) = display::hdr() {
                display::set_hdr(!on);
            }
        }
        Op::Bt => {
            if let Some(on) = bt::state().bt {
                bt::set_bluetooth(!on, ping);
            }
        }
        Op::Air => {
            if let Some(on) = bt::state().air {
                bt::set_airplane(!on, ping);
            }
        }
        Op::Hot => {
            if let Some(on) = hotspot::state().on {
                hotspot::set(!on, ping);
            }
        }
        Op::LiveScreen | Op::LiveVolume | Op::LiveSpeed | Op::LiveFit | Op::LivePause => live::change(op),
        Op::FwDomain | Op::FwPrivate | Op::FwPublic | Op::SmartScreen | Op::Pua | Op::EdgeSmartScreen | Op::EdgePua | Op::Cfa | Op::MemoryIntegrity => security::toggle(op),
        Op::HotName => unsafe { open_prompt(_hwnd, Prompt::HotName) },
        Op::HotPass => unsafe { open_prompt(_hwnd, Prompt::HotPass) },
        Op::Proxy => unsafe { open_prompt(_hwnd, Prompt::Proxy(false)) },
        Op::Pac => unsafe { open_prompt(_hwnd, Prompt::Proxy(true)) },
        Op::WinRustAutoUpdate => {
            if let Some(on) = winrust_autoupdate_on() {
                set_winrust_autoupdate(!on);
            }
        }
        _ => {}
    }
}

/// Asks the window (from any thread) to read the page again.
pub(super) fn ping() {
    unsafe { PostMessageW(MAIN.load(std::sync::atomic::Ordering::Relaxed) as HWND, WM_REFRESH, 0, 0) };
}

/// Shows `s` in the bottom bar and reads the page again (from any thread).
pub(super) fn note(s: String) {
    let b = Box::into_raw(Box::new(s));
    if unsafe { PostMessageW(MAIN.load(std::sync::atomic::Ordering::Relaxed) as HWND, WM_NOTE, 0, b as isize) } == 0 {
        drop(unsafe { Box::from_raw(b) });
    }
}

/// Reads the rows of the page on screen again (not while a list is open or something is being dragged). The rows are read
/// outside the borrow of the state: the Win32/COM calls that read them can run the window procedure (STA message pumping).
pub(super) unsafe fn refresh_page(hwnd: HWND) {
    unsafe {
        let (page, busy, mut apps) = APP.with_borrow_mut(|a| (a.page, a.pick.is_some() || a.drag.is_some() || a.arr.is_some(), a.apps.take()));
        let (rows, layout) = if busy { (None, None) } else { (dynamic(page, &mut apps), (page == 0).then(display::layout)) };
        APP.with_borrow_mut(|a| {
            a.apps = apps;
            if let Some(l) = layout {
                a.layout = l;
            }
            if let Some(rows) = rows {
                if let Some(p) = a.pages.get_mut(page) {
                    if page == SECURITY_PAGE {
                        p.title = security::page_title();
                    }
                    p.rows = rows;
                }
                a.hover = a.hover.filter(|&i| a.pages.get(a.page).is_some_and(|p| i < p.rows.len()));
            }
        });
        clamp_scroll(hwnd, 0);
        InvalidateRect(hwnd, null(), 0);
    }
}

/// Opens page `i` (the pages that change by themselves are read fresh).
pub(super) unsafe fn goto(hwnd: HWND, i: usize) {
    unsafe {
        a11y::clear();
        close_prompt(hwnd);
        let search = GetDlgItem(hwnd, APP_SEARCH);
        if !search.is_null() {
            SetFocus(hwnd);
            DestroyWindow(search);
        }
        APP.with_borrow_mut(|a| {
            (a.pick, a.armed, a.focus) = (None, None, None);
            (a.page, a.scroll, a.hover, a.home) = (i, 0, None, false);
            a.app_query.clear();
            if i == APPS_PAGE {
                a.apps = None; // read the programs again
            }
            if i == SECURITY_PAGE {
                security::close_view();
                security::forget();
            }
        });
        match i {
            APPS_PAGE => open_app_search(hwnd),
            NET_PAGE => {
                wifi::scan();
                hotspot::refresh(ping);
            }
            BT_PAGE => bt::refresh(ping),
            2 => {
                if ext::TEMP_BYTES.load(std::sync::atomic::Ordering::Relaxed) == u64::MAX {
                    ext::measure_temp(ping);
                }
                ext::measure_bin(ping);
            }
            _ => {}
        }
        home::FX.with_borrow_mut(|f| f.enter(None));
        refresh_page(hwnd);
    }
}

/// Grows tile `i` into its page.
pub(super) unsafe fn open_tile(hwnd: HWND, i: usize) {
    unsafe {
        goto(hwnd, i);
        home::FX.with_borrow_mut(|f| f.enter(Some((i, true))));
    }
}

/// The button came up: the tile it went down on opens, unless the pointer left it.
pub(super) unsafe fn release_tile(hwnd: HWND, lp: LPARAM) {
    unsafe {
        let Some(i) = home::FX.with_borrow_mut(|f| {
            let i = f.pressed;
            f.release();
            i
        }) else { return };
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        if tile_under(rc.right, (lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32) == Some(i) {
            open_tile(hwnd, i);
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

pub(super) fn tile_under(cw: i32, x: i32, y: i32) -> Option<usize> {
    APP.with_borrow(|a| if a.home { home::tile_at(a.pages.len(), cw, a.dpi, a.scroll, x, y) } else { None })
}

/// The page shrinks back into its tile (or returns from a Security sub-page to the card grid).
pub(super) unsafe fn go_home(hwnd: HWND) {
    unsafe {
        a11y::clear();
        if APP.with_borrow(|a| !a.home && a.page == SECURITY_PAGE) && !security::is_home() {
            security::close_view();
            APP.with_borrow_mut(|a| { (a.scroll, a.hover, a.armed) = (0, None, None); });
            refresh_page(hwnd);
            InvalidateRect(hwnd, null(), 0);
            return;
        }
        close_prompt(hwnd);
        let search = GetDlgItem(hwnd, APP_SEARCH);
        if !search.is_null() {
            SetFocus(hwnd);
            DestroyWindow(search);
        }
        let from = APP.with_borrow_mut(|a| {
            (a.pick, a.armed) = (None, None);
            (a.scroll, a.hover, a.home) = (0, None, true);
            a.app_query.clear();
            a.page
        });
        home::FX.with_borrow_mut(|f| f.enter(Some((from, false))));
        InvalidateRect(hwnd, null(), 0);
    }
}

pub(super) fn once_more(label: &str) -> bool {
    APP.with_borrow_mut(|a| {
        let again = a.armed.as_deref() == Some(label);
        a.armed = if again { None } else { Some(label.to_string()) };
        again
    })
}

/// What a click on an `Item` row does.
pub(super) unsafe fn run_cmd(hwnd: HWND, label: &str, cmd: Cmd) {
    unsafe {
        let say = |m: String| {
            APP.with_borrow_mut(|a| a.msg = Some(m));
            SetTimer(hwnd, MSG_TIMER, MSG_MS, None);
        };
        match cmd {
            // destructive ones need a second click on the same row
            Cmd::Uninstall(c, _) => {
                if once_more(label) {
                    say(if ext::uninstall(&c) { tf!("Запущено удаление «{}»", "Uninstalling \"{}\"", ja: "「{}」をアンインストールしています", pt: "Desinstalando \"{}\"", zh: "正在卸载“{}”", es: "Desinstalando «{}»", de: "„{}“ wird deinstalliert", fr: "Désinstallation de « {} »", tr: "\"{}\" kaldırılıyor", tw: "正在解除安裝「{}」", label) } else { tf!("Не удалось запустить удаление «{}»", "Could not start uninstalling \"{}\"", ja: "「{}」のアンインストールを開始できませんでした", pt: "Não foi possível iniciar a desinstalação de \"{}\"", zh: "无法开始卸载“{}”", es: "No se pudo iniciar la desinstalación de «{}»", de: "Deinstallation von „{}“ konnte nicht gestartet werden", fr: "Impossible de démarrer la désinstallation de « {} »", tr: "\"{}\" kaldırma işlemi başlatılamadı", tw: "無法開始解除安裝「{}」", label) });
                }
            }
            Cmd::Restore(path) => {
                if once_more(label) {
                    security::restore(path);
                }
            }
            Cmd::RemoveExclusion(path) => {
                if once_more(label) {
                    security::remove_exclusion(path);
                }
            }
            // never removes: a second click used to unpair the headset someone was trying to connect (#768)
            Cmd::BtDevice(id) => {
                if bt::state().paired.iter().any(|d| d.id == id && d.connected) {
                    bt::disconnect(id, label.to_string(), ping);
                } else {
                    bt::connect(id, label.to_string(), ping);
                }
            }
            c => {
                APP.with_borrow_mut(|a| a.armed = None);
                match c {
                    Cmd::Vpn(v) => {
                        let name = v.name.clone();
                        if v.on {
                            std::thread::spawn(move || {
                                ext::hang_up(&name);
                                note(tf!("VPN «{}» отключён", "VPN \"{}\" disconnected", ja: "VPN「{}」を切断しました", pt: "VPN \"{}\" desconectada", zh: "VPN“{}”已断开", es: "VPN «{}» desconectada", de: "VPN „{}“ getrennt", fr: "VPN « {} » déconnecté", tr: "VPN \"{}\" bağlantısı kesildi", tw: "VPN「{}」已中斷連線", name));
                            });
                        } else {
                            say(tf!("Подключение к «{}»…", "Connecting to \"{}\"…", ja: "「{}」に接続中…", pt: "Conectando a \"{}\"…", zh: "正在连接“{}”…", es: "Conectando a «{}»…", de: "Verbindung mit „{}“ wird hergestellt …", fr: "Connexion à « {} »…", tr: "\"{}\" ağına bağlanılıyor…", tw: "正在連線至「{}”…", name));
                            std::thread::spawn(move || note(ext::dial(&name, v.pbk.as_deref()).map_or_else(|e| e, |_| tf!("VPN «{}» подключён", "VPN \"{}\" connected", ja: "VPN「{}」に接続しました", pt: "VPN \"{}\" conectada", zh: "VPN“{}”已连接", es: "VPN «{}» conectada", de: "VPN „{}“ verbunden", fr: "VPN « {} » connecté", tr: "VPN \"{}\" bağlandı", tw: "VPN「{}」已連線", name))));
                        }
                    }
                    Cmd::CleanTemp => {
                        say(t!("Очистка…", "Cleaning…", ja: "クリーンアップ中…", pt: "Limpando…", zh: "正在清理…", es: "Limpiando…", de: "Bereinigung läuft …", fr: "Nettoyage…", tr: "Temizleniyor…", tw: "正在清理…").into());
                        ext::clean_temp(note);
                    }
                    Cmd::ResetColors => {
            look::reset_colors();
            InvalidateRect(hwnd, null(), 0);
        }
        Cmd::UiFont => {
            let cur = winrust_common::style::ui_face();
            if let Some(name) = pick_ui_font(hwnd, cur) {
                match winrust_common::style::set_custom_ui_font(&name) {
                    Ok(()) => {
                        sync_ui_font_row(hwnd);
                        say(tf!("Шрифт изменён: {}", "UI font changed: {}", tw: "介面字型已變更：{}", name));
                    }
                    Err(e) => say(e),
                }
            }
        }
        Cmd::ResetUiFont => {
            match winrust_common::style::set_custom_ui_font("") {
                Ok(()) => {
                    sync_ui_font_row(hwnd);
                    say(t!("Шрифт интерфейса сброшен", "UI font reset to default", tw: "介面字型已重設為預設值").into());
                }
                Err(e) => say(e),
            }
        }
        Cmd::Wallpaper => {
                        if sys::pick_wallpaper(hwnd).is_ok() {
                            winrust_common::live_wallpaper::off();
                            say(t!("Обои изменены", "Wallpaper changed", ja: "壁紙を変更しました", pt: "Plano de fundo alterado", es: "Fondo de pantalla cambiado", de: "Hintergrundbild geändert", fr: "Fond d’écran modifié", tr: "Duvar kâğıdı değiştirildi", tw: "桌布已變更").into());
                        }
                    }
                    Cmd::Video(v) => {
                        if let Err(e) = live::play(Some(&v.path)) {
                            say(e);
                        }
                    }
                    Cmd::AddVideo => {
                        if let Some(file) = sys::pick_file(hwnd, live::FILTER) {
                            match live::add(std::path::Path::new(&file)) {
                                Ok(()) => {
                                    APP.with_borrow_mut(|a| a.pages = pages()); // the list has a new row
                                    refresh_page(hwnd);
                                }
                                Err(e) => say(e),
                            }
                        }
                    }
                    Cmd::Engine => live::open_engine(),
                    Cmd::LiveOff => {
                        if let Err(e) = live::play(None) {
                            say(e);
                        }
                    }
                    Cmd::Defender(args) => security::defender(args.iter().map(|a| a.to_string()).collect()),
                    Cmd::ScanFolder => {
                        if let Some(folder) = sys::pick_folder(hwnd) {
                            security::defender(["-Scan", "-ScanType", "3", "-File"].iter().map(|a| a.to_string()).chain([folder]).collect());
                        }
                    }
                    Cmd::DefenderUri(uri) => security::open_uri(hwnd, uri),
                    Cmd::SecToggle(kind) => security::toggle_defender(hwnd, kind),
                    Cmd::AddExclusion => {
                        if let Some(folder) = sys::pick_folder(hwnd) {
                            security::add_exclusion(folder);
                        }
                    }
                    Cmd::DefaultApps(app, _) => default_apps::open(hwnd, &app),
                    Cmd::OpenShortcuts(tool) => {
                        if !winrust_common::shortcuts::open_tool(tool) {
                            if winrust_common::shortcuts::open_file_in_notepad() {
                                say(t!("rust-shortcuts не установлен — файл shortcuts.txt открыт в Блокноте.", "rust-shortcuts is not installed — opened shortcuts.txt in Notepad.", ja: "rust-shortcuts が未導入のため、shortcuts.txt をメモ帳で開きました。", pt: "rust-shortcuts não está instalado — shortcuts.txt aberto no Bloco de Notas.", zh: "未安装 rust-shortcuts，已用记事本打开 shortcuts.txt。", tw: "尚未安裝 rust-shortcuts，已用記事本開啟 shortcuts.txt。").into());
                            } else {
                                say(t!("Установите rust-shortcuts через установщик WinRust.", "Install rust-shortcuts from the WinRust setup.", ja: "WinRust セットアップから rust-shortcuts をインストールしてください。", pt: "Instale o rust-shortcuts pelo instalador da WinRust.", zh: "请先通过 WinRust 安装程序安装 rust-shortcuts。", tw: "請透過 WinRust 安裝程式安裝 rust-shortcuts。").into());
                            }
                        }
                    }
                    Cmd::EmptyBin => {
                        if ext::empty_bin(hwnd) {
                            say(t!("Корзина очищена", "Recycle Bin emptied", ja: "ごみ箱を空にしました", pt: "Lixeira esvaziada", zh: "回收站已清空", es: "Papelera de reciclaje vaciada", de: "Papierkorb geleert", fr: "Corbeille vidée", tr: "Geri Dönüşüm Kutusu boşaltıldı", tw: "資源回收筒已清空").into());
                        }
                    }
                    Cmd::BtPair(id) => {
                        say(t!("Сопряжение…", "Pairing…", ja: "ペアリング中…", pt: "Pareando…", zh: "正在配对…", es: "Emparejando…", de: "Koppeln …", fr: "Association…", tr: "Eşleştiriliyor…", tw: "正在配對…").into());
                        bt::pair(id, ping);
                    }
                    Cmd::BtScan => {
                        bt::scan(ping);
                        ping();
                    }
                    Cmd::BtFiles(arg) => {
                        if std::process::Command::new("fsquirt.exe").arg(arg).spawn().is_err() {
                            say(t!("Мастер передачи файлов Bluetooth (fsquirt.exe) не найден", "The Bluetooth file transfer wizard (fsquirt.exe) was not found", ja: "Bluetooth ファイル転送ウィザード (fsquirt.exe) が見つかりません", pt: "O assistente de transferência de arquivos Bluetooth (fsquirt.exe) não foi encontrado", zh: "找不到蓝牙文件传输向导（fsquirt.exe）", es: "No se encontró el asistente de transferencia de archivos Bluetooth (fsquirt.exe)", de: "Der Bluetooth-Dateiübertragungs-Assistent (fsquirt.exe) wurde nicht gefunden", fr: "L’assistant de transfert de fichiers Bluetooth (fsquirt.exe) est introuvable", tr: "Bluetooth dosya aktarım sihirbazı (fsquirt.exe) bulunamadı", tw: "找不到藍牙檔案傳輸精靈（fsquirt.exe）").into());
                        }
                    }
                    Cmd::WinRustUpdate => run_winrust("autoupdate now"),
                    Cmd::Check => {
                        wu::check(ping);
                        ping();
                    }
                    Cmd::AppsSort => {
                        BY_DATE.fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
                        ping();
                    }
                    Cmd::Install | Cmd::InstallPicked => {
                        wu::install(matches!(c, Cmd::InstallPicked), ping);
                        ping();
                    }
                    Cmd::PickUpdate(id) => wu::pick(&id),
                    Cmd::Uninstall(..) | Cmd::BtDevice(_) | Cmd::Restore(_) | Cmd::RemoveExclusion(_) => {}
                }
            }
        }
        refresh_page(hwnd);
    }
}

/// Updates cached fonts and the `UI font…` row label without rebuilding all pages.
pub(super) unsafe fn sync_ui_font_row(hwnd: HWND) {
    refresh_fonts();
    let face = winrust_common::style::ui_face().to_string();
    APP.with_borrow_mut(|a| {
        for p in &mut a.pages {
            for r in &mut p.rows {
                if let Row::Item(_, val, Cmd::UiFont) = r {
                    *val = face.clone();
                }
            }
        }
    });
    unsafe { InvalidateRect(hwnd, null(), 0) };
}
pub(super) unsafe fn clamp_scroll(hwnd: HWND, by: i32) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        APP.with_borrow_mut(|a| {
            let max = if a.home {
                home::home_max_scroll(a.pages.len(), rc.right, rc.bottom, a.dpi.max(1))
            } else if a.page == SECURITY_PAGE && security::is_home() {
                security::home_max_scroll(rc.right, rc.bottom, a.dpi.max(1))
            } else {
                max_scroll(a.pages.get(a.page).map_or(0, |p| p.rows.len()), rc.bottom * 96 / a.dpi.max(1))
            };
            a.scroll = (a.scroll + by).clamp(0, max);
        });
    }
}

/// Opens Windows' native font picker pre-seeded with `current` and returns the selected family name.
unsafe fn pick_ui_font(hwnd: HWND, current: &str) -> Option<String> {
    use windows_sys::Win32::{
        Graphics::Gdi::LOGFONTW,
        UI::Controls::Dialogs::{CF_INITTOLOGFONTSTRUCT, CF_SCREENFONTS, CHOOSEFONTW, ChooseFontW},
    };
    unsafe {
        let mut lf: LOGFONTW = std::mem::zeroed();
        lf.lfHeight = -16;
        lf.lfWeight = 400;
        for (dst, src) in lf.lfFaceName.iter_mut().zip(current.encode_utf16()) {
            *dst = src;
        }
        let mut cf: CHOOSEFONTW = std::mem::zeroed();
        cf.lStructSize = std::mem::size_of::<CHOOSEFONTW>() as u32;
        cf.hwndOwner = hwnd;
        cf.lpLogFont = &mut lf;
        cf.Flags = CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT;
        if ChooseFontW(&mut cf) == 0 {
            return None;
        }
        let end = lf.lfFaceName.iter().position(|&c| c == 0).unwrap_or(lf.lfFaceName.len());
        let name = String::from_utf16_lossy(&lf.lfFaceName[..end]).trim().to_string();
        (!name.is_empty()).then_some(name)
    }
}
