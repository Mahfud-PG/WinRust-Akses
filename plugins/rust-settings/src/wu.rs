//! Windows Update through the Windows Update Agent COM API (documented): look for updates, download and install them.
//! Searching and installing take minutes, so they run in a thread; the window shows `state()`. Installing needs administrator
//! rights (Windows says "access denied" otherwise, which is reported as such).
//! Like the Settings app, the updates Windows installs by itself ("Available updates") are kept apart from the optional
//! ones ("Optional updates": drivers, previews and the like), which are installed only when picked one by one (#335).
use std::sync::Mutex;
use windows::{
    Win32::System::{
        Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
        UpdateAgent::*,
    },
    core::{BSTR, Interface},
};

/// An update waiting to be installed.
#[derive(Clone)]
pub struct Found {
    pub id: String, // UpdateID: the same update after another search
    pub title: String,
    pub optional: bool,
    pub driver: bool,
}

#[derive(Clone, Default)]
pub struct State {
    pub busy: Option<String>,      // what is going on right now
    pub found: Option<Vec<Found>>, // the updates waiting; None: not looked yet
    pub picked: Vec<String>,       // the optional updates picked to install, by id
    pub note: String,              // the result of the last action
}

static STATE: Mutex<State> = Mutex::new(State { busy: None, found: None, picked: Vec::new(), note: String::new() });

pub fn state() -> State {
    STATE.lock().map(|s| s.clone()).unwrap_or_default()
}

fn with<T>(f: impl FnOnce(&mut State) -> T) {
    if let Ok(mut s) = STATE.lock() {
        f(&mut s);
    }
}

/// Picks an optional update to install, or unpicks it.
pub fn pick(id: &str) {
    with(|s| match s.picked.iter().position(|p| p == id) {
        Some(i) => _ = s.picked.remove(i),
        None => s.picked.push(id.to_string()),
    });
}

fn session() -> windows::core::Result<IUpdateSession> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER)
    }
}

fn search(s: &IUpdateSession) -> windows::core::Result<IUpdateCollection> {
    // no Type filter: drivers and firmware too, as Windows Update itself offers them (#100); they land among the optional ones
    unsafe { s.CreateUpdateSearcher()?.Search(&BSTR::from("IsInstalled=0 and IsHidden=0"))?.Updates() }
}

/// Optional: Windows would not install it by itself. It is not selected automatically (`AutoSelectOnWebSites`: driver
/// offers, previews) or is offered only to someone who browses for it (`IUpdate3::BrowseOnly`).
fn is_optional(u: &IUpdate) -> bool {
    unsafe {
        let browse_only = u.cast::<IUpdate3>().and_then(|u| u.BrowseOnly()).is_ok_and(|b| b.as_bool());
        browse_only || u.AutoSelectOnWebSites().is_ok_and(|b| !b.as_bool())
    }
}

fn describe(u: &IUpdate) -> Option<Found> {
    unsafe {
        Some(Found {
            id: u.Identity().ok()?.UpdateID().ok()?.to_string(),
            title: u.Title().ok()?.to_string(),
            optional: is_optional(u),
            driver: u.Type().is_ok_and(|t| t == utDriver),
        })
    }
}

fn list(c: &IUpdateCollection) -> Vec<Found> {
    unsafe { (0..c.Count().unwrap_or(0)).filter_map(|i| c.get_Item(i).ok()).filter_map(|u| describe(&u)).collect() }
}

/// How many updates Windows would install by itself.
pub fn available(found: &[Found]) -> usize {
    found.iter().filter(|f| !f.optional).count()
}

fn err_text(e: &windows::core::Error) -> String {
    if e.code().0 as u32 == 0x8007_0005 {
        t!("Нужны права администратора", "Administrator rights are needed", ja: "管理者権限が必要です", pt: "São necessários direitos de administrador", zh: "需要管理员权限", es: "Se necesitan permisos de administrador", de: "Administratorrechte sind erforderlich", fr: "Droits d’administrateur requis", tr: "Yönetici izni gerekiyor", tw: "需要系統管理員權限").into()
    } else {
        e.message()
    }
}

fn start(what: &str, done: impl FnOnce() + Send + 'static, job: impl FnOnce() -> String + Send + 'static) {
    let mut busy = true;
    with(|s| {
        busy = s.busy.is_some();
        if !busy {
            s.busy = Some(what.to_string());
        }
    });
    if busy {
        return;
    }
    std::thread::spawn(move || {
        let note = job();
        with(|s| (s.busy, s.note) = (None, note));
        done();
    });
}

/// Looks for updates.
pub fn check(done: impl FnOnce() + Send + 'static) {
    start(t!("Поиск обновлений…", "Checking for updates…", ja: "更新プログラムを確認しています…", pt: "Verificando atualizações…", zh: "正在检查更新…", es: "Buscando actualizaciones…", de: "Suche nach Updates …", fr: "Recherche de mises à jour…", tr: "Güncellemeler denetleniyor…", tw: "正在檢查更新…"), done, || match session().and_then(|s| search(&s)) {
        Ok(c) => {
            let t = list(&c);
            let n = available(&t);
            let note = if t.is_empty() {
                t!("Обновлений нет: установлены все", "You're up to date", ja: "最新の状態です", pt: "Você está atualizado", zh: "已安装所有更新", es: "Estás al día", de: "Sie sind auf dem neuesten Stand", fr: "Votre système est à jour", tr: "Her şey güncel", tw: "您的裝置已是最新狀態").into()
            } else {
                tf!("Найдено обновлений: {}", "Updates found: {}", ja: "見つかった更新プログラム: {}", pt: "Atualizações encontradas: {}", zh: "找到更新：{}", es: "Actualizaciones encontradas: {}", de: "Gefundene Updates: {}", fr: "Mises à jour trouvées : {}", tr: "Bulunan güncellemeler: {}", tw: "找到更新：{}", n) + &if n < t.len() { tf!(", необязательных: {}", ", optional: {}", ja: "、オプション: {}", pt: ", opcionais: {}", zh: "，可选：{}", tw: "，選用：{}", t.len() - n) } else { String::new() }
            };
            with(|s| {
                s.picked.retain(|p| t.iter().any(|f| f.optional && &f.id == p)); // a pick survives a new search
                s.found = Some(t);
            });
            note
        }
        Err(e) => tf!("Не удалось проверить: {}", "Could not check: {}", ja: "確認できませんでした: {}", pt: "Não foi possível verificar: {}", zh: "无法检查：{}", es: "No se pudo comprobar: {}", de: "Prüfung nicht möglich: {}", fr: "Impossible de rechercher les mises à jour : {}", tr: "Denetlenemedi: {}", tw: "無法檢查：{}", err_text(&e)),
    });
}

/// Shows an update's licence terms; they are accepted only by the user's "Yes".
fn agrees(title: &str, terms: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW};
    // shortcut: a message box cannot scroll, long terms are cut; a scrolling dialog if real updates need it
    let cut: String = terms.chars().take(2000).collect();
    let text = tf!("{cut}\n\nПринять условия лицензии и установить?", "{cut}\n\nAccept the licence terms and install?", ja: "{cut}\n\nライセンス条項に同意してインストールしますか?", pt: "{cut}\n\nAceitar os termos de licença e instalar?", zh: "{cut}\n\n接受许可条款并安装吗？", es: "{cut}\n\n¿Aceptar los términos de licencia e instalar?", de: "{cut}\n\nLizenzbedingungen akzeptieren und installieren?", fr: "{cut}\n\nAccepter les termes de la licence et installer ?", tr: "{cut}\n\nLisans koşulları kabul edilip yüklensin mi?", tw: "{cut}\n\n接受授權條款並安裝嗎？");
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let flags = MB_YESNO | MB_DEFBUTTON2 | MB_SETFOREGROUND | MB_TOPMOST;
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(&text).as_ptr(), wide(title).as_ptr(), flags) == IDYES }
}

/// Downloads and installs the updates Windows would install by itself (`picked` false), or the optional ones picked.
pub fn install(picked: bool, done: impl FnOnce() + Send + 'static) {
    let ids = state().picked;
    start(t!("Загрузка и установка обновлений…", "Downloading and installing updates…", ja: "更新プログラムをダウンロードしてインストールしています…", pt: "Baixando e instalando atualizações…", zh: "正在下载并安装更新…", es: "Descargando e instalando actualizaciones…", de: "Updates werden heruntergeladen und installiert …", fr: "Téléchargement et installation des mises à jour…", tr: "Güncellemeler indiriliyor ve yükleniyor…", tw: "正在下載並安裝更新…"), done, move || {
        let wanted = |f: &Found| if picked { f.optional && ids.contains(&f.id) } else { !f.optional };
        let mut done_ids = Vec::new();
        let mut run = || -> windows::core::Result<String> {
            unsafe {
                let s = session()?;
                let all = search(&s)?;
                let found: IUpdateCollection = CoCreateInstance(&UpdateCollection, None, CLSCTX_INPROC_SERVER)?;
                for i in 0..all.Count()? {
                    let u = all.get_Item(i)?;
                    if let Some(f) = describe(&u).filter(|f| wanted(f)) {
                        if !u.EulaAccepted()?.as_bool() {
                            if !agrees(&f.title, &u.EulaText()?.to_string()) {
                                continue;
                            }
                            u.AcceptEula()?;
                        }
                        found.Add(&u)?;
                        done_ids.push(f.id);
                    }
                }
                if found.Count()? == 0 {
                    return Ok(t!("Нечего устанавливать", "Nothing to install", ja: "インストールするものはありません", pt: "Nada para instalar", zh: "没有要安装的内容", tw: "沒有可安裝的項目").into());
                }
                let d = s.CreateUpdateDownloader()?;
                d.SetUpdates(&found)?;
                d.Download()?;
                let inst = s.CreateUpdateInstaller()?;
                inst.SetUpdates(&found)?;
                let r = inst.Install()?;
                // `done_ids` is in the order of `found`: keep only what really got installed
                let asked = done_ids.len();
                let mut i = 0;
                done_ids.retain(|_| {
                    let ok = r.GetUpdateResult(i).and_then(|u| u.ResultCode()).is_ok_and(|c| c == orcSucceeded);
                    i += 1;
                    ok
                });
                if done_ids.len() < asked {
                    return Ok(tf!("Не установлено обновлений: {} из {}", "{} of {} updates were not installed", ja: "{} / {} 件の更新プログラムをインストールできませんでした", pt: "{} de {} atualizações não foram instaladas", zh: "有 {} 个更新未安装（共 {} 个）", es: "No se instalaron {} de {} actualizaciones", de: "{} von {} Updates wurden nicht installiert", fr: "{} mises à jour sur {} n’ont pas été installées", tr: "{}/{} güncelleme yüklenemedi", tw: "有 {} 個更新未安裝（共 {} 個）", asked - done_ids.len(), asked));
                }
                Ok(if r.RebootRequired()?.as_bool() { t!("Установлено. Нужна перезагрузка", "Installed. Restart to finish", ja: "インストールしました。完了するには再起動してください", pt: "Instalado. Reinicie para concluir", zh: "安装完成，需要重启", es: "Instaladas. Reinicia para terminar", de: "Installiert. Neustart zum Abschließen", fr: "Installation terminée. Redémarrez pour terminer", tr: "Yüklendi. Tamamlamak için yeniden başlat", tw: "已安裝。請重新啟動以完成更新").into() } else { t!("Обновления установлены", "Updates installed", ja: "更新プログラムをインストールしました", pt: "Atualizações instaladas", zh: "更新已安装", es: "Actualizaciones instaladas", de: "Updates installiert", fr: "Mises à jour installées", tr: "Güncellemeler yüklendi", tw: "更新已安裝").into() })
            }
        };
        let r = run();
        match r {
            Ok(m) => {
                with(|s| {
                    if let Some(f) = s.found.as_mut() {
                        f.retain(|f| !done_ids.contains(&f.id));
                    }
                    s.picked.retain(|p| !done_ids.contains(p));
                });
                m
            }
            Err(e) => tf!("Не удалось установить: {}", "Could not install: {}", ja: "インストールできませんでした: {}", pt: "Não foi possível instalar: {}", zh: "无法安装：{}", es: "No se pudo instalar: {}", de: "Installation nicht möglich: {}", fr: "Impossible d’installer les mises à jour : {}", tr: "Yüklenemedi: {}", tw: "無法安裝：{}", err_text(&e)),
        }
    });
}
