//! Эвристики «подозрительных» процессов. Это подсказки для внимания, а не антивирус:
//! совпадение с правилом не значит, что программа вредоносная (и наоборот).
use std::{
    collections::HashMap,
    ptr::{null, null_mut},
    sync::{mpsc, Arc, Mutex},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Reason {
    pub sev: u8, // 1 — низкая, 2 — средняя, 3 — высокая
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sig {
    Unknown,  // ещё проверяется или проверить нельзя
    Signed,   // действительная цифровая подпись
    Unsigned, // подписи нет
    Invalid,  // подпись есть, но недействительна или не вызывает доверия
}

pub fn label(sev: u8) -> &'static str {
    match sev {
        3 => t!("⚠ Высокая", "⚠ High", ja: "⚠ 高", pt: "⚠ Alta", zh: "⚠ 高", es: "⚠ Alta", de: "⚠ Hoch", fr: "⚠ Élevée", tr: "↑ Yüksek", tw: "⚠ 高"),
        2 => t!("▲ Средняя", "▲ Medium", ja: "▲ 中", pt: "▲ Média", zh: "▲ 中", es: "▲ Media", de: "▲ Mittel", fr: "▲ Moyenne", tr: "→ Orta", tw: "▲ 中"),
        1 => t!("● Низкая", "● Low", ja: "● 低", pt: "● Baixa", zh: "● 低", es: "● Baja", de: "● Niedrig", fr: "● Faible", tr: "↓ Düşük", tw: "● 低"),
        _ => "",
    }
}

pub fn sev_word(sev: u8) -> &'static str {
    match sev {
        3 => t!("Высокая", "High", ja: "高", pt: "Alta", zh: "高", es: "Alta", de: "Hoch", fr: "Élevée", tr: "Yüksek", tw: "高"),
        2 => t!("Средняя", "Medium", ja: "中", pt: "Média", zh: "中", es: "Media", de: "Mittel", fr: "Moyenne", tr: "Orta", tw: "中"),
        _ => t!("Низкая", "Low", ja: "低", pt: "Baixa", zh: "低", es: "Baja", de: "Niedrig", fr: "Faible", tr: "Düşük", tw: "低"),
    }
}

/// Системные процессы, под которые любят маскироваться вредоносные программы.
const SYSTEM_NAMES: [&str; 12] = [
    "svchost.exe", "lsass.exe", "csrss.exe", "winlogon.exe", "services.exe", "smss.exe", "wininit.exe", "spoolsv.exe", "taskhostw.exe",
    "dwm.exe", "explorer.exe", "conhost.exe",
];

/// Папки, откуда легитимные программы обычно не работают постоянно.
static RISKY_DIRS: std::sync::LazyLock<[(&'static str, &'static str); 4]> = std::sync::LazyLock::new(|| [
    (r"\temp\", t!("временной папки", "a temporary folder", ja: "一時フォルダー", pt: "uma pasta temporária", zh: "临时文件夹", es: "una carpeta temporal", de: "einem temporären Ordner", fr: "un dossier temporaire", tr: "geçici klasör", tw: "暫存資料夾")),
    (r"\downloads\", t!("папки «Загрузки»", "the Downloads folder", ja: "ダウンロード フォルダー", pt: "a pasta Downloads", zh: "下载文件夹", es: "la carpeta Descargas", de: "dem Ordner „Downloads“", fr: "le dossier Téléchargements", tr: "İndirilenler klasörü", tw: "下載資料夾")),
    (r"\$recycle.bin\", t!("корзины", "the Recycle Bin", ja: "ごみ箱", pt: "a Lixeira", zh: "回收站", es: "la Papelera de reciclaje", de: "dem Papierkorb", fr: "la Corbeille", tr: "Geri Dönüşüm Kutusu", tw: "資源回收筒")),
    (r"\users\public\", t!("общей папки Public", "the shared Public folder", ja: "共有の「パブリック」フォルダー", pt: "a pasta Público compartilhada", zh: "共享的公用文件夹", es: "la carpeta pública compartida", de: "dem gemeinsamen Ordner „Public“", fr: "le dossier public partagé", tr: "paylaşılan Ortak klasörü", tw: "共用的公用資料夾")),
]);

pub struct Facts<'a> {
    pub name: &'a str,
    pub exe: Option<&'a str>,
    pub parent: Option<&'a str>,
    pub exists: bool,
    pub sig: Sig,
    pub windir: &'a str,
}

fn short(p: &str) -> String {
    let n = p.chars().count();
    if n <= 70 { p.to_string() } else { format!("…{}", p.chars().skip(n - 68).collect::<String>()) }
}

pub fn assess(f: &Facts) -> Vec<Reason> {
    let mut out = vec![];
    let mut add = |sev: u8, text: String| out.push(Reason { sev, text });
    let name = f.name.to_lowercase();
    let parent = f.parent.map(str::to_lowercase);

    if let Some(exe) = f.exe {
        let e = exe.to_lowercase().replace('/', "\\");
        let in_windows = e.starts_with(&f.windir.to_lowercase());
        if SYSTEM_NAMES.contains(&name.as_str()) && !in_windows {
            add(3, tf!("Имя совпадает с системным процессом «{}», но файл лежит не в папке Windows: {}", "The name matches the system process '{}' but the file is not in the Windows folder: {}", ja: "名前がシステム プロセス '{}' と一致しますが、ファイルが Windows フォルダーにありません: {}", pt: "O nome coincide com o do processo do sistema '{}', mas o arquivo não está na pasta do Windows: {}", zh: "名称与系统进程「{}」相同，但文件不在 Windows 文件夹中：{}", es: "El nombre coincide con el proceso del sistema «{}», pero el archivo no está en la carpeta de Windows: {}", de: "Der Name entspricht dem Systemprozess „{}“, aber die Datei liegt nicht im Windows-Ordner: {}", fr: "Le nom correspond au processus système '{}', mais le fichier ne se trouve pas dans le dossier Windows : {}", tr: "Adı '{}' sistem işlemiyle aynı ama dosya Windows klasöründe değil: {}", tw: "名稱與系統處理程序「{}」相同，但檔案不在 Windows 資料夾中：{}", f.name, short(exe)));
        }
        if !f.exists {
            add(3, t!("Файла процесса нет на диске — его удалили после запуска (так ведёт себя вредоносный код, а иногда и установщики)", "The process file is gone from disk - it was deleted after launch (malware does this, and sometimes installers)", ja: "プロセスのファイルがディスクから消えています - 起動後に削除されました (マルウェアが行う手口で、インストーラーでも起こることがあります)", pt: "O arquivo do processo sumiu do disco - foi excluído após a execução (malware faz isso, e às vezes instaladores também)", zh: "该进程文件已从磁盘上消失——它在启动后被删除了（恶意软件常这样做，安装程序有时也会）", es: "El archivo del proceso ya no está en el disco: se eliminó después de iniciarse (lo hace el malware y, a veces, los instaladores)", de: "Die Prozessdatei ist nicht mehr auf dem Datenträger - sie wurde nach dem Start gelöscht (Schadsoftware tut das, manchmal auch Installationsprogramme)", fr: "Le fichier du processus a disparu du disque : il a été supprimé après le lancement (c’est le cas de certains logiciels malveillants et parfois des installeurs)", tr: "İşlem dosyası diskten kaybolmuş; açıldıktan sonra silinmiş (zararlı yazılımlar ve bazen kurucular bunu yapar)", tw: "該處理程序檔案已從磁碟消失——它在啟動後遭到刪除（惡意軟體常這樣做，安裝程式有時也會）").into());
        }
        let risky = RISKY_DIRS.iter().find(|(d, _)| e.contains(d));
        if let Some((_, what)) = risky {
            add(2, tf!("Запущен из {what}: {} — постоянные программы обычно стоят в Program Files или AppData\\Local\\Programs", "Started from {what}: {} - permanent programs usually live in Program Files or AppData\\Local\\Programs", ja: "{what}から起動されました: {} - 常駐するプログラムは通常 Program Files または AppData\\Local\\Programs にあります", pt: "Iniciado de {what}: {} - programas permanentes costumam ficar em Program Files ou AppData\\Local\\Programs", zh: "从{what}启动：{}——常驻程序通常位于 Program Files 或 AppData\\Local\\Programs", es: "Iniciado desde {what}: {}; los programas permanentes suelen estar en Program Files o AppData\\Local\\Programs", de: "Gestartet aus {what}: {} - dauerhaft installierte Programme liegen meist in Program Files oder AppData\\Local\\Programs", fr: "Lancé depuis {what} : {} — les programmes installés se trouvent généralement dans Program Files ou AppData\\Local\\Programs", tr: "{what} konumundan başladı: {} - kalıcı programlar genellikle Program Files veya AppData\\Local\\Programs altında bulunur", tw: "從{what}啟動：{}——常駐程式通常位於 Program Files 或 AppData\\Local\\Programs", short(exe)));
        }
        if !in_windows {
            match f.sig {
                Sig::Invalid => add(2, t!("Цифровая подпись файла недействительна или не вызывает доверия", "The file's digital signature is invalid or not trusted", ja: "ファイルのデジタル署名が無効、または信頼されていません", pt: "A assinatura digital do arquivo é inválida ou não é confiável", zh: "该文件的数字签名无效或不受信任", es: "La firma digital del archivo no es válida o no es de confianza", de: "Die digitale Signatur der Datei ist ungültig oder nicht vertrauenswürdig", fr: "La signature numérique du fichier est invalide ou non approuvée", tr: "Dosyanın dijital imzası geçersiz veya güvenilir değil", tw: "檔案的數位簽章無效或不受信任").into()),
                Sig::Unsigned if risky.is_some() => add(2, t!("Файл не подписан, а запущен из временной или пользовательской папки", "The file is unsigned and runs from a temporary or user folder", ja: "ファイルは署名されておらず、一時フォルダーまたはユーザー フォルダーから実行されています", pt: "O arquivo não é assinado e é executado de uma pasta temporária ou de usuário", zh: "该文件未签名，且从临时文件夹或用户文件夹运行", es: "El archivo no está firmado y se ejecuta desde una carpeta temporal o de usuario", de: "Die Datei ist nicht signiert und wird aus einem temporären oder Benutzerordner ausgeführt", fr: "Le fichier n’est pas signé et s’exécute depuis un dossier temporaire ou utilisateur", tr: "Dosya imzasız ve geçici ya da kullanıcı klasöründen çalışıyor", tw: "檔案未經簽署，且從暫存資料夾或使用者資料夾執行").into()),
                Sig::Unsigned => add(1, t!("Файл не имеет цифровой подписи (издатель не подтверждён) — для самописных и портативных программ это нормально", "The file has no digital signature (publisher not verified) - normal for home-made and portable programs", ja: "ファイルにデジタル署名がありません (発行元が未確認) - 自作やポータブル プログラムでは普通のことです", pt: "O arquivo não tem assinatura digital (editor não verificado) - normal para programas caseiros e portáteis", zh: "该文件没有数字签名（发布者未验证）——自制和便携程序属于正常情况", es: "El archivo no tiene firma digital (editor sin verificar); es normal en programas caseros y portables", de: "Die Datei hat keine digitale Signatur (Herausgeber nicht überprüft) - normal für selbstgeschriebene und portable Programme", fr: "Le fichier ne possède pas de signature numérique (éditeur non vérifié) — situation normale pour les programmes faits maison et portables", tr: "Dosyanın dijital imzası yok (yayıncı doğrulanmamış); kişisel ve taşınabilir programlarda normal olabilir", tw: "檔案沒有數位簽章（未驗證發行者）——自製或可攜式程式屬於正常情況").into()),
                _ => {}
            }
        }
    }
    match (name.as_str(), parent.as_deref()) {
        ("svchost.exe", Some(p)) if p != "services.exe" => add(3, tf!("svchost.exe запущен не службой services.exe, а процессом «{}»", "svchost.exe was started not by services.exe but by the process '{}'", ja: "svchost.exe は services.exe ではなくプロセス '{}' によって起動されました", pt: "O svchost.exe foi iniciado não pelo services.exe, mas pelo processo '{}'", zh: "svchost.exe 不是由 services.exe 启动的，而是由进程「{}」启动", es: "svchost.exe no lo inició services.exe sino el proceso «{}»", de: "svchost.exe wurde nicht von services.exe, sondern vom Prozess „{}“ gestartet", fr: "svchost.exe a été démarré par le processus '{}' au lieu de services.exe", tr: "svchost.exe, services.exe yerine '{}' işlemi tarafından başlatılmış", tw: "svchost.exe 並非由 services.exe 啟動，而是由處理程序「{}」啟動", f.parent.unwrap_or(""))),
        ("lsass.exe", Some(p)) if p != "wininit.exe" => add(3, tf!("lsass.exe запущен не wininit.exe, а процессом «{}»", "lsass.exe was started not by wininit.exe but by the process '{}'", ja: "lsass.exe は wininit.exe ではなくプロセス '{}' によって起動されました", pt: "O lsass.exe foi iniciado não pelo wininit.exe, mas pelo processo '{}'", zh: "lsass.exe 不是由 wininit.exe 启动的，而是由进程「{}」启动", es: "lsass.exe no lo inició wininit.exe sino el proceso «{}»", de: "lsass.exe wurde nicht von wininit.exe, sondern vom Prozess „{}“ gestartet", fr: "lsass.exe a été démarré par le processus '{}' au lieu de wininit.exe", tr: "lsass.exe, wininit.exe yerine '{}' işlemi tarafından başlatılmış", tw: "lsass.exe 並非由 wininit.exe 啟動，而是由處理程序「{}」啟動", f.parent.unwrap_or(""))),
        _ => {}
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.sev));
    out
}

/// Файл действительно отсутствует? Только ошибка «не найден»: отказ в доступе, занятость и прочие сбои — не повод считать файл удалённым.
pub fn file_missing(path: &str) -> bool {
    !path.is_empty() && matches!(std::fs::metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Проверка цифровой подписи файла (WinVerifyTrust, без обращения к сети).
pub fn verify(path: &str) -> Sig {
    use windows_sys::Win32::Security::WinTrust::*;
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut file = WINTRUST_FILE_INFO { cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: wide.as_ptr(), hFile: null_mut(), pgKnownSubject: null_mut() };
        let mut data: WINTRUST_DATA = std::mem::zeroed();
        data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
        data.dwUIChoice = WTD_UI_NONE;
        data.fdwRevocationChecks = WTD_REVOKE_NONE;
        data.dwUnionChoice = WTD_CHOICE_FILE;
        data.Anonymous.pFile = &mut file;
        data.dwStateAction = WTD_STATEACTION_VERIFY;
        data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let no_ui = -1isize as *mut core::ffi::c_void; // INVALID_HANDLE_VALUE: без окон
        let rc = WinVerifyTrust(no_ui, &mut action, &mut data as *mut _ as *mut core::ffi::c_void);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(no_ui, &mut action, &mut data as *mut _ as *mut core::ffi::c_void);
        let _ = null::<u8>();
        match rc as u32 {
            0 => Sig::Signed,
            0x800B0100 => Sig::Unsigned,         // TRUST_E_NOSIGNATURE
            0x800B0003 | 0x800B0001 => Sig::Unknown, // формат файла не поддерживает подпись / нет провайдера
            _ => Sig::Invalid,
        }
    }
}

/// Кэш проверок подписи: проверка идёт в фоновом потоке, чтобы не тормозить интерфейс.
pub struct SigCache {
    map: Arc<Mutex<HashMap<String, Sig>>>,
    tx: mpsc::Sender<String>,
}

impl SigCache {
    pub fn new() -> Self {
        let map = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = mpsc::channel::<String>();
        let m = map.clone();
        std::thread::spawn(move || {
            for p in rx {
                let s = verify(&p);
                if let Ok(mut g) = m.lock() {
                    g.insert(p, s);
                }
            }
        });
        Self { map, tx }
    }

    /// Сразу возвращает известный результат; для нового файла ставит проверку в очередь и отдаёт Unknown.
    pub fn get(&self, path: &str) -> Sig {
        let Ok(mut g) = self.map.lock() else { return Sig::Unknown };
        if let Some(s) = g.get(path) {
            return *s;
        }
        g.insert(path.to_string(), Sig::Unknown);
        let _ = self.tx.send(path.to_string());
        Sig::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts<'a>(name: &'a str, exe: &'a str, parent: Option<&'a str>, exists: bool, sig: Sig) -> Facts<'a> {
        Facts { name, exe: Some(exe), parent, exists, sig, windir: r"C:\Windows" }
    }
    fn sev(r: &[Reason]) -> u8 {
        r.iter().map(|x| x.sev).max().unwrap_or(0)
    }

    #[test]
    fn normal_programs_are_not_flagged() {
        let r = assess(&facts("chrome.exe", r"C:\Program Files\Google\Chrome\Application\chrome.exe", Some("explorer.exe"), true, Sig::Signed));
        assert!(r.is_empty());
        let r = assess(&facts("svchost.exe", r"C:\Windows\System32\svchost.exe", Some("services.exe"), true, Sig::Unknown));
        assert!(r.is_empty());
    }

    #[test]
    fn fake_system_process_is_high() {
        let r = assess(&facts("svchost.exe", r"C:\Users\me\AppData\Local\Temp\svchost.exe", Some("services.exe"), true, Sig::Unsigned));
        assert_eq!(sev(&r), 3);
        assert!(r.iter().any(|x| x.text.contains("совпадает с системным")));
        assert!(r.iter().any(|x| x.text.contains("временной папки")));
    }

    #[test]
    fn wrong_parent_and_deleted_file_are_high() {
        assert_eq!(sev(&assess(&facts("svchost.exe", r"C:\Windows\System32\svchost.exe", Some("cmd.exe"), true, Sig::Unknown))), 3);
        assert_eq!(sev(&assess(&facts("lsass.exe", r"C:\Windows\System32\lsass.exe", Some("services.exe"), true, Sig::Unknown))), 3);
        assert_eq!(sev(&assess(&facts("a.exe", r"C:\Tools\a.exe", None, false, Sig::Signed))), 3);
    }

    #[test]
    fn downloads_and_signature_levels() {
        assert_eq!(sev(&assess(&facts("x.exe", r"C:\Users\me\Downloads\x.exe", None, true, Sig::Signed))), 2);
        assert_eq!(sev(&assess(&facts("x.exe", r"C:\Users\me\Downloads\x.exe", None, true, Sig::Unsigned))), 2);
        assert_eq!(sev(&assess(&facts("tool.exe", r"C:\Tools\tool.exe", None, true, Sig::Unsigned))), 1);
        assert_eq!(sev(&assess(&facts("tool.exe", r"C:\Tools\tool.exe", None, true, Sig::Invalid))), 2);
        // системные файлы из Windows подпись не проверяем (каталожные подписи) — не флагуем
        assert!(assess(&facts("notepad.exe", r"C:\Windows\notepad.exe", None, true, Sig::Unsigned)).is_empty());
    }

    #[test]
    fn missing_means_not_found_only() {
        assert!(file_missing(r"C:\no\such\file.exe"));
        assert!(!file_missing(r"C:\Windows\System32\cmd.exe"));
        assert!(!file_missing(r"C:\Windows\System32\..\System32\cmd.exe")); // путь с «..» (как у Git bash)
        assert!(!file_missing("")); // пустой путь — «неизвестно», а не «удалён»
    }

    #[test]
    fn real_signature_check_runs() {
        // cmd.exe лежит в каталоге Windows (подпись каталожная) — главное, что вызов не падает и даёт определённый ответ
        let s = verify(r"C:\Windows\System32\cmd.exe");
        assert!(matches!(s, Sig::Signed | Sig::Unsigned | Sig::Invalid | Sig::Unknown));
        // несуществующий файл не должен считаться подписанным
        assert_ne!(verify(r"C:\no\such\file.exe"), Sig::Signed);
    }
}
