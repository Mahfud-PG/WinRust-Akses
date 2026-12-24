//! rust-settings: the Default apps page. Windows lets only the user change a default, so this page reads the current
//! handlers (UserChoiceLatest/UserChoice for each extension, and the Image File Execution Options redirects of wintools)
//! and opens Windows Settings on the app's own page, where one click makes it the default.

use super::*;
use winrust_common::assoc::{PV_APP, PV_EXTS, PV_PROG, WT_REPLACES, WT_TYPES};

/// True when `rel` is a file under Program Files, where the installer puts our tools.
fn installed(rel: &str) -> bool {
    std::path::PathBuf::from(std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into())).join(rel).is_file()
}

/// The ProgId the user picked for a type: UserChoiceLatest on newer Windows 11, else UserChoice.
fn choice(ext: &str) -> Option<String> {
    let base = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.{ext}");
    sys::string(HKEY_CURRENT_USER, &format!(r"{base}\UserChoiceLatest"), "ProgId").or_else(|| sys::string(HKEY_CURRENT_USER, &format!(r"{base}\UserChoice"), "ProgId"))
}

/// The Debugger value of a program redirected through Image File Execution Options.
fn debugger(exe: &str) -> Option<String> {
    sys::string(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\{exe}"), "Debugger")
}

/// The user's handler for `ext` is `prog`.
fn is_ours(prog: &str, choice: Option<&str>) -> bool {
    choice.is_some_and(|p| p.eq_ignore_ascii_case(prog))
}

/// The Debugger sends `exe` to wintools.
fn redirected(dbg: Option<&str>) -> bool {
    dbg.is_some_and(|d| d.to_ascii_lowercase().contains("wintools.exe"))
}

fn not_installed() -> String {
    t!("Не установлено", "Not installed", ja: "未インストール", pt: "Não instalado", zh: "未安装", es: "No instalado", de: "Nicht installiert", fr: "Non installé", tr: "Yüklenmedi", tw: "尚未安裝", ko: "설치되지 않음").into()
}

fn default_text() -> String {
    t!("По умолчанию", "Default", ja: "既定", pt: "Padrão", zh: "默认", es: "Predeterminada", de: "Standard", fr: "Par défaut", tr: "Varsayılan", tw: "預設", ko: "기본값").into()
}

fn other_app() -> String {
    t!("Другая программа", "Other app", ja: "別のアプリ", pt: "Outro aplicativo", zh: "其他应用", es: "Otra aplicación", de: "Andere App", fr: "Autre application", tr: "Başka uygulama", tw: "其他應用程式", ko: "다른 앱").into()
}

/// "Default", "Default for 4 of 6", "Other app" or "Not installed".
fn status_text(installed: bool, ours: usize, total: usize) -> String {
    if !installed {
        not_installed()
    } else if ours == total {
        default_text()
    } else if ours == 0 {
        other_app()
    } else {
        tf!("По умолчанию: {} из {}", "Default for {} of {}", ja: "既定: {} / {}", pt: "Padrão para {} de {}", zh: "已默认 {} / {} 项", es: "Predeterminada para {} de {}", de: "Standard für {} von {}", fr: "Par défaut pour {} sur {}", tr: "{} / {} için varsayılan", tw: "預設：{} / {} 項", ko: "{} / {}개 기본값", ours, total)
    }
}

/// The display name of a handler; its registered name stays the same in every language.
fn app_label(app: &str) -> String {
    match app {
        "WinRust Notepad" => t!("Блокнот WinRust", "WinRust Notepad", ja: "WinRust メモ帳", pt: "WinRust Bloco de Notas", zh: "WinRust 记事本", es: "WinRust Bloc de notas", de: "WinRust Editor", fr: "WinRust Bloc-notes", tr: "WinRust Not Defteri", tw: "WinRust 記事本", ko: "WinRust 메모장").into(),
        "WinRust Player" => t!("Плеер WinRust", "WinRust Player", ja: "WinRust プレーヤー", pt: "WinRust Reprodutor de Mídia", zh: "WinRust 媒体播放器", es: "WinRust Reproductor multimedia", de: "WinRust Medienwiedergabe", fr: "WinRust Lecteur multimédia", tr: "WinRust Medya Oynatıcı", tw: "WinRust 媒體播放器", ko: "WinRust 미디어 플레이어").into(),
        "WinRust Photo Viewer" => t!("Просмотр фотографий WinRust", "WinRust Photo Viewer", ja: "WinRust フォト ビューアー", pt: "WinRust Visualizador de Fotos", zh: "WinRust 照片查看器", es: "WinRust Visor de fotos", de: "WinRust Fotoanzeige", fr: "WinRust Visionneuse de photos", tr: "WinRust Fotoğraf Görüntüleyici", tw: "WinRust 相片檢視器", ko: "WinRust 사진 뷰어").into(),
        other => other.to_string(),
    }
}

/// Opens Windows Settings on the app's Default apps page. Direct: common::settings::open swaps rust-explorer's desktop
/// for Explorer, and security::open_uri only lets Defender links through.
pub(super) unsafe fn open(hwnd: HWND, app: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let (op, uri) = (wide("open"), wide(&winrust_common::settings::default_apps_uri(app)));
    unsafe { ShellExecuteW(hwnd, op.as_ptr(), uri.as_ptr(), null(), null(), SW_SHOWNORMAL) };
}

/// Every handler goes to the group it needs: needing setup first, then not installed, then already done.
pub(super) fn rows() -> Vec<Row> {
    let wt = installed(r"wintools\wintools.exe"); // WinRust Notepad, WinRust Player and the redirects
    let pv = installed(r"photoview\photoview.exe");
    let (mut todo, mut missing, mut good): (Vec<Row>, Vec<Row>, Vec<Row>) = (vec![], vec![], vec![]);
    let item = |label: String, status: String, app: Option<&'static str>, done: bool| match app {
        Some(a) => Row::Item(label, status, Cmd::DefaultApps(a.to_string(), done)),
        None => Row::State(label, status, if done { Tone::Good } else { Tone::Todo }),
    };
    let mut add = |label: String, status: String, is_installed: bool, done: bool, app: Option<&'static str>| {
        if !is_installed {
            missing.push(Row::State(label, status, Tone::Off));
        } else if done {
            good.push(item(label, status, app, true));
        } else {
            todo.push(item(label, status, app, false));
        }
    };
    let handlers = WT_TYPES.iter().map(|&(prog, app, _, _, exts)| (prog, app, wt, exts)).chain([(PV_PROG, PV_APP, pv, &PV_EXTS[..])]);
    for (prog, app, is_installed, exts) in handlers {
        let ours = exts.iter().filter(|e| is_ours(prog, choice(e).as_deref())).count();
        add(app_label(app), status_text(is_installed, ours, exts.len()), is_installed, ours == exts.len(), Some(app));
    }
    for exe in WT_REPLACES {
        let done = redirected(debugger(exe).as_deref());
        let status = if !wt { not_installed() } else if done { default_text() } else { other_app() };
        add(exe.to_string(), status, wt, done, None);
    }
    let mut rows = vec![
        Row::Header(t!("Нажмите на строку приложения WinRust, чтобы открыть её в параметрах Windows.", "Click a WinRust app row to open it in Windows Settings.", ja: "WinRust アプリの行をクリックすると Windows の設定で開きます。", pt: "Clique em uma linha de aplicativo WinRust para abri-la nas Configurações do Windows.", zh: "点击 WinRust 应用行可在 Windows 设置中打开。", es: "Haz clic en una fila de aplicación WinRust para abrirla en Configuración de Windows.", de: "Klicke auf eine Zeile einer WinRust-App, um sie in den Windows-Einstellungen zu öffnen.", fr: "Cliquez sur une application WinRust pour l’ouvrir dans les paramètres Windows.", tr: "Bir WinRust uygulama satırına tıklayarak Windows Ayarları'nda aç.", tw: "按一下 WinRust 應用程式列即可在 Windows 設定中開啟。", ko: "WinRust 앱 행을 클릭하면 Windows 설정에서 열립니다.").into()),
        Row::Header(t!("В списке приложений выбирайте wintools.exe для Блокнота и Плеера, а photoview.exe для просмотра фотографий.", "In the app list, choose wintools.exe for Notepad and Player, and photoview.exe for Photo Viewer.", ja: "アプリの一覧では、メモ帳とプレーヤーには wintools.exe、フォト ビューアーには photoview.exe を選んでください。", pt: "Na lista de aplicativos, escolha wintools.exe para Bloco de Notas e Reprodutor de Mídia, e photoview.exe para Visualizador de Fotos.", zh: "在应用列表中，记事本和播放器请选择 wintools.exe，照片查看器请选择 photoview.exe。", es: "En la lista de aplicaciones, elige wintools.exe para Bloc de notas y Reproductor multimedia, y photoview.exe para Visor de fotos.", de: "Wähle in der App-Liste für Editor und Medienwiedergabe wintools.exe und für Fotoanzeige photoview.exe.", fr: "Dans la liste des applications, choisissez wintools.exe pour Bloc-notes et Lecteur multimédia, et photoview.exe pour Visionneuse de photos.", tr: "Uygulama listesinde Not Defteri ve Medya Oynatıcı için wintools.exe, Fotoğraf Görüntüleyici için photoview.exe seç.", tw: "在應用程式清單中，記事本和媒體播放器請選擇 wintools.exe，相片檢視器請選擇 photoview.exe。", ko: "앱 목록에서 메모장과 미디어 플레이어에는 wintools.exe를, 사진 뷰어에는 photoview.exe를 선택하세요.").into()),
    ];
    if !todo.is_empty() {
        rows.push(Row::Header(tf!("Требуется настроить: {}", "Needs setup: {}", ja: "要設定: {}", pt: "Precisa de configuração: {}", zh: "需要设置：{}", es: "Falta configurar: {}", de: "Einrichtung nötig: {}", fr: "À configurer\u{00a0}: {}", tr: "Ayarlanması gereken: {}", tw: "需要設定：{}", ko: "설정 필요: {}", todo.len())));
        rows.extend(todo);
    }
    if !missing.is_empty() {
        rows.push(Row::Header(tf!("Не установлено: {}", "Not installed: {}", ja: "未インストール: {}", pt: "Não instalados: {}", zh: "未安装：{}", es: "No instalados: {}", de: "Nicht installiert: {}", fr: "Non installés\u{00a0}: {}", tr: "Yüklenmeyenler: {}", tw: "尚未安裝：{}", ko: "설치되지 않음: {}", missing.len())));
        rows.extend(missing);
    }
    if !good.is_empty() {
        rows.push(Row::Header(tf!("Уже настроено: {}", "Set up: {}", ja: "設定済み: {}", pt: "Configurados: {}", zh: "已设置：{}", es: "Configurados: {}", de: "Eingerichtet: {}", fr: "Configurés\u{00a0}: {}", tr: "Ayarlanmış: {}", tw: "已設定：{}", ko: "설정됨: {}", good.len())));
        rows.extend(good);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_matches_our_progid_in_any_case() {
        assert!(is_ours("WinRustText", Some("WinRustText")));
        assert!(is_ours("WinRustText", Some("winrusttext")));
        assert!(!is_ours("WinRustText", Some("AppX4ztfk9wxr86nxmzzq47px0nh0e58b8fw")));
        assert!(!is_ours("WinRustText", None));
    }

    #[test]
    fn debugger_counts_as_wintools_only_when_it_names_our_exe() {
        assert!(redirected(Some("\"C:\\Program Files\\wintools\\wintools.exe\"")));
        assert!(redirected(Some("\"C:\\Program Files\\wintools\\WINTOOLS.EXE\"")));
        assert!(!redirected(Some("\"C:\\Program Files\\other\\other.exe\"")));
        assert!(!redirected(None));
    }

    #[test]
    fn status_names_whether_our_app_is_the_default() {
        let partial = status_text(true, 4, 6);
        assert!(partial.contains('4') && partial.contains('6'));
        assert_eq!(status_text(true, 6, 6), default_text());
        assert_eq!(status_text(true, 0, 6), other_app());
        assert_eq!(status_text(false, 6, 6), not_installed()); // a missing tool is never "Default"
        assert_ne!(partial, default_text());
    }
}
