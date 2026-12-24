//! Bluetooth and airplane mode through Windows.Devices.Radios / Devices.Enumeration (no admin, no Settings app): the radio switch,
//! paired devices with their connection state, pairing a nearby device and removing a paired one. The WinRT calls wait, so they
//! run in a thread and leave their result in `STATE`, which the window reads on its next refresh.
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering::Relaxed},
};
use windows::{
    Devices::{
        Bluetooth::BluetoothDevice,
        Enumeration::{DeviceInformation, DevicePairingKinds, DevicePairingResultStatus, DeviceUnpairingResultStatus},
        Radios::{Radio, RadioKind, RadioState},
    },
    Foundation::TypedEventHandler,
    core::HSTRING,
};
use winrust_common::radios::switch;

#[derive(Clone, Debug, PartialEq)]
pub struct Dev {
    pub id: String,
    pub name: String,
    pub connected: bool,
}

#[derive(Default, Clone)]
pub struct State {
    pub bt: Option<bool>,        // a Bluetooth radio: on or off; None without one
    pub air: Option<bool>,       // every radio is off
    pub paired: Vec<Dev>,
    pub nearby: Vec<Dev>,
    pub scanning: bool,
    pub note: String,            // the outcome of the last pairing / removal
}

static STATE: Mutex<State> = Mutex::new(State { bt: None, air: None, paired: vec![], nearby: vec![], scanning: false, note: String::new() });
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn state() -> State {
    STATE.lock().map(|s| s.clone()).unwrap_or_default()
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.lock().ok().map(|mut s| f(&mut s))
}

fn radios() -> Vec<Radio> {
    let _ = Radio::RequestAccessAsync().and_then(|a| a.join());
    Radio::GetRadiosAsync().and_then(|a| a.join()).map(|v| v.into_iter().collect()).unwrap_or_default()
}

/// Radio and device lists, read again in a thread (one at a time); `done` runs afterwards (to repaint).
pub fn refresh(done: impl FnOnce() + Send + 'static) {
    if BUSY.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        let rs = radios();
        let bt: Vec<_> = rs.iter().filter(|r| r.Kind().is_ok_and(|k| k == RadioKind::Bluetooth)).collect();
        let bt_on = (!bt.is_empty()).then(|| bt.iter().any(|r| r.State().is_ok_and(|s| s == RadioState::On)));
        let air = (!rs.is_empty()).then(|| rs.iter().all(|r| r.State().is_ok_and(|s| s != RadioState::On)));
        let paired = if bt_on == Some(true) { list(true) } else { vec![] };
        with(|s| (s.bt, s.air, s.paired) = (bt_on, air, paired));
        BUSY.store(false, Relaxed);
        done();
    });
}

fn list(paired: bool) -> Vec<Dev> {
    let Ok(sel) = BluetoothDevice::GetDeviceSelectorFromPairingState(paired) else { return vec![] };
    let Ok(all) = DeviceInformation::FindAllAsyncAqsFilter(&sel).and_then(|a| a.join()) else { return vec![] };
    let mut out: Vec<Dev> = all
        .into_iter()
        .filter_map(|d| {
            let (id, name) = (d.Id().ok()?.to_string(), d.Name().ok()?.to_string());
            let connected = paired && BluetoothDevice::FromIdAsync(&HSTRING::from(&id)).and_then(|a| a.join()).and_then(|b| b.ConnectionStatus()).is_ok_and(|c| c.0 == 1);
            (!name.trim().is_empty()).then_some(Dev { id, name, connected })
        })
        .collect();
    out.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// Windows answers `Ok(DeniedByUser)` and leaves the radio alone when its "let apps control device radios" privacy setting is
/// off; the switch then has to say so, or the row just stays where it was with nothing explaining it (#933).
fn denied_note() -> String {
    t!("Windows не разрешает приложениям управлять радио: Параметры → Конфиденциальность → Радиомодули", "Windows does not let apps control radios: Settings → Privacy → Radios", ja: "Windows がアプリによる無線の操作を許可していません: 設定 → プライバシー → 無線", pt: "O Windows não permite que aplicativos controlem os rádios: Configurações → Privacidade → Rádios", zh: "Windows 不允许应用控制无线电：设置 → 隐私 → 无线电收发器", es: "Windows no permite que las aplicaciones controlen las radios: Configuración → Privacidad → Radios", de: "Windows lässt Apps die Funkgeräte nicht steuern: Einstellungen → Datenschutz → Funkgeräte", fr: "Windows n’autorise pas les applications à contrôler les radios : Paramètres → Confidentialité → Radios", tr: "Windows uygulamaların telsizleri denetlemesine izin vermiyor: Ayarlar → Gizlilik → Telsizler", tw: "Windows 不允許應用程式控制無線電：設定 → 隱私權 → 無線電").into()
}

/// Switches every radio of that kind (`None`: all radios, which is airplane mode) and re-reads the state.
pub fn set(kind: Option<RadioKind>, on: bool, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let state = if on { RadioState::On } else { RadioState::Off };
        let rs = radios();
        if switch(rs.iter().filter(|r| kind.is_none_or(|k| r.Kind().is_ok_and(|rk| rk == k))), state) == Some(false) {
            with(|s| s.note = denied_note());
        }
        BUSY.store(false, Relaxed);
        refresh(done);
    });
}

pub fn set_bluetooth(on: bool, done: impl FnOnce() + Send + 'static) {
    set(Some(RadioKind::Bluetooth), on, done);
}

pub fn set_airplane(on: bool, done: impl FnOnce() + Send + 'static) {
    // airplane mode: everything off; back from it: Wi-Fi and Bluetooth on (the radios that have a switch of their own)
    std::thread::spawn(move || {
        let state = if on { RadioState::Off } else { RadioState::On };
        let rs = radios();
        if switch(rs.iter().filter(|r| on || r.Kind().is_ok_and(|k| matches!(k, RadioKind::WiFi | RadioKind::Bluetooth))), state) == Some(false) {
            with(|s| s.note = denied_note());
        }
        BUSY.store(false, Relaxed);
        refresh(done);
    });
}

/// Looks for devices in range (it takes about ten seconds).
pub fn scan(done: impl FnOnce() + Send + 'static) {
    if with(|s| std::mem::replace(&mut s.scanning, true)) != Some(false) {
        return;
    }
    std::thread::spawn(move || {
        let found = list(false);
        with(|s| (s.nearby, s.scanning) = (found, false));
        done();
    });
}

fn pairing_text(code: i32) -> String {
    match DevicePairingResultStatus(code) {
        DevicePairingResultStatus::Paired => t!("Устройство подключено", "Device paired", ja: "デバイスをペアリングしました", pt: "Dispositivo pareado", zh: "设备已配对", es: "Dispositivo emparejado", de: "Gerät gekoppelt", fr: "Appareil associé", tr: "Cihaz eşleştirildi", tw: "裝置已配對").into(),
        DevicePairingResultStatus::AlreadyPaired => t!("Уже сопряжено", "Already paired", ja: "すでにペアリング済みです", pt: "Já pareado", zh: "已配对", es: "Ya está emparejado", de: "Bereits gekoppelt", fr: "Déjà associé", tr: "Zaten eşleştirilmiş", tw: "已配對").into(),
        DevicePairingResultStatus::AuthenticationFailure | DevicePairingResultStatus::AuthenticationNotAllowed => t!("Сопряжение отклонено устройством", "The device refused to pair", ja: "デバイスがペアリングを拒否しました", pt: "O dispositivo recusou o pareamento", zh: "设备拒绝配对", es: "El dispositivo rechazó el emparejamiento", de: "Das Gerät hat das Koppeln abgelehnt", fr: "L’appareil a refusé l’association", tr: "Cihaz eşleştirmeyi reddetti", tw: "裝置拒絕配對").into(),
        DevicePairingResultStatus::RequiredHandlerNotRegistered | DevicePairingResultStatus::RejectedByHandler => t!("Для этого устройства нужен ввод PIN: сопрягите его в параметрах Windows", "This device needs a PIN: pair it in Windows' own settings", ja: "このデバイスには PIN が必要です。Windows の設定でペアリングしてください", pt: "Este dispositivo precisa de um PIN: pareie-o nas configurações do próprio Windows", zh: "此设备需要 PIN：请在 Windows 设置中配对", es: "Este dispositivo necesita un PIN: emparéjalo desde la Configuración de Windows", de: "Dieses Gerät benötigt eine PIN: Koppeln Sie es in den Windows-Einstellungen", fr: "Cet appareil nécessite un code PIN : associez-le dans les paramètres de Windows", tr: "Bu cihaz PIN istiyor: Windows'un kendi ayarlarından eşleştir", tw: "此裝置需要 PIN 碼：請在 Windows 設定中進行配對").into(),
        _ => tf!("Не удалось сопрячь (код {})", "Could not pair (code {})", ja: "ペアリングできませんでした (コード {})", pt: "Não foi possível parear (código {})", zh: "无法配对（代码 {}）", es: "No se pudo emparejar (código {})", de: "Koppeln nicht möglich (Code {})", fr: "Impossible d’associer (code {})", tr: "Eşleştirilemedi (kod {})", tw: "無法配對（代碼 {}）", code),
    }
}

/// Asks whether the code the device shows is this one. Without the answer anyone's device in range could pose as it.
fn pin_matches(pin: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW};
    let text = tf!("PIN: {}\n\nТот же код показан на устройстве?", "PIN: {}\n\nDoes the device show the same code?", ja: "PIN: {}\n\nデバイスに同じコードが表示されていますか?", pt: "PIN: {}\n\nO dispositivo mostra o mesmo código?", zh: "PIN：{}\n\n设备上显示的是同一个代码吗？", es: "PIN: {}\n\n¿El dispositivo muestra el mismo código?", de: "PIN: {}\n\nZeigt das Gerät denselben Code?", fr: "PIN : {}\n\nL’appareil affiche-t-il le même code ?", tr: "PIN: {}\n\nCihaz aynı kodu gösteriyor mu?", tw: "PIN 碼：{}\n\n裝置上顯示的是同一組代碼嗎？", pin);
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let flags = MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_SETFOREGROUND | MB_TOPMOST;
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(&text).as_ptr(), wide("Bluetooth").as_ptr(), flags) == IDYES }
}

/// Pairs a device from `nearby`: a matching code is confirmed by the user, a PIN to type on the device is shown in the note;
/// a device that wants a PIN typed in here is reported.
pub fn pair(id: String, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let msg = (|| -> windows::core::Result<String> {
            let info = DeviceInformation::CreateFromIdAsync(&HSTRING::from(&id))?.join()?;
            let custom = info.Pairing()?.Custom()?;
            let declined = std::sync::Arc::new(AtomicBool::new(false));
            let no = declined.clone();
            custom.PairingRequested(&TypedEventHandler::new(move |_, args: windows::core::Ref<windows::Devices::Enumeration::DevicePairingRequestedEventArgs>| {
                if let Some(a) = args.as_ref() {
                    let kind = a.PairingKind()?;
                    if kind == DevicePairingKinds::ConfirmPinMatch {
                        if !pin_matches(&a.Pin().map(|p| p.to_string()).unwrap_or_default()) {
                            no.store(true, Relaxed);
                            return Ok(()); // not accepted: the pairing fails
                        }
                    } else if kind == DevicePairingKinds::DisplayPin {
                        let pin = a.Pin().map(|p| p.to_string()).unwrap_or_default();
                        with(|s| s.note = tf!("PIN: {}  (сравните с устройством)", "PIN: {}  (compare with the device)", ja: "PIN: {}  (デバイスと照合してください)", pt: "PIN: {}  (compare com o dispositivo)", zh: "PIN：{}（与设备比对）", es: "PIN: {}  (compáralo con el del dispositivo)", de: "PIN: {}  (mit dem Gerät vergleichen)", fr: "PIN : {}  (à comparer avec l’appareil)", tr: "PIN: {}  (cihazdakini karşılaştır)", tw: "PIN 碼：{}（請與裝置端比對）", pin));
                    }
                    a.Accept()?;
                }
                Ok(())
            }))?;
            let kinds = DevicePairingKinds::ConfirmOnly | DevicePairingKinds::DisplayPin | DevicePairingKinds::ConfirmPinMatch;
            let r = custom.PairAsync(kinds)?.join()?;
            if declined.load(Relaxed) {
                return Ok(t!("Сопряжение отменено", "Pairing cancelled", ja: "ペアリングをキャンセルしました", pt: "Pareamento cancelado", zh: "已取消配对", es: "Emparejamiento cancelado", de: "Koppeln abgebrochen", fr: "Association annulée", tr: "Eşleştirme iptal edildi", tw: "已取消配對").into());
            }
            Ok(pairing_text(r.Status()?.0))
        })()
        .unwrap_or_else(|e| tf!("Не удалось сопрячь: {}", "Could not pair: {}", ja: "ペアリングできませんでした: {}", pt: "Não foi possível parear: {}", zh: "无法配对：{}", es: "No se pudo emparejar: {}", de: "Koppeln nicht möglich: {}", fr: "Impossible d’associer : {}", tr: "Eşleştirilemedi: {}", tw: "無法配對：{}", e.message()));
        with(|s| s.note = msg);
        BUSY.store(false, Relaxed);
        refresh(|| {});
        done();
    });
}

fn format_mac(addr: u64) -> String {
    format!("{addr:012X}")
}

fn matches_bt_endpoint(dev_id: &str, label: &str, mac: &str, name: &str) -> bool {
    (!mac.is_empty() && dev_id.to_ascii_uppercase().contains(mac)) || (!name.is_empty() && label.contains(name))
}

/// Asks the Bluetooth audio driver to connect or disconnect a paired headset or speaker (#768):
/// matches every endpoint whose topology ID carries `mac` or whose friendly name contains `name`.
/// Returns how many accepted; 0 for a device without audio (a mouse, a keyboard: those connect by themselves).
unsafe fn audio_ks(mac: &str, name: &str, connect: bool) -> windows::core::Result<u32> {
    use windows::{
        Win32::{
            Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
            Media::{Audio::*, KernelStreaming::*},
            System::Com::*,
        },
        core::{GUID, Interface},
    };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let ends = all.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
        let mut done = 0;
        for i in 0..ends.GetCount()? {
            let one = (|| -> windows::core::Result<()> {
                let end = ends.Item(i)?;
                let label = end.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                let topology: IDeviceTopology = end.Activate(CLSCTX_ALL, None)?;
                let filter: IPart = topology.GetConnector(0)?.GetConnectedTo()?.cast()?;
                let id_pwstr = filter.GetTopologyObject()?.GetDeviceId()?;
                let dev_id = id_pwstr.to_string().unwrap_or_default();
                if !matches_bt_endpoint(&dev_id, &label, mac, name) {
                    CoTaskMemFree(Some(id_pwstr.0 as _));
                    return Err(windows::core::Error::empty());
                }
                let driver = all.GetDevice(id_pwstr);
                CoTaskMemFree(Some(id_pwstr.0 as _));
                let control: IKsControl = driver?.Activate(CLSCTX_ALL, None)?;
                let mut property = KSIDENTIFIER::default();
                property.Anonymous.Anonymous = KSIDENTIFIER_0_0 {
                    Set: GUID::from_u128(0x7fa06c40_b8f6_4c7e_8556_e8c33a12e54d), // KSPROPSETID_BtAudio
                    Id: if connect { 0 } else { 1 }, // KSPROPERTY_ONESHOT_RECONNECT / DISCONNECT
                    Flags: 1,                        // KSPROPERTY_TYPE_GET
                };
                let mut got = 0;
                control.KsProperty(&property, size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut got)
            })();
            done += one.is_ok() as u32;
        }
        Ok(done)
    }
}

fn toggle_connection(id: String, name: String, connect: bool, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let mac = BluetoothDevice::FromIdAsync(&HSTRING::from(&id))
            .and_then(|a| a.join())
            .and_then(|b| b.BluetoothAddress())
            .map(format_mac)
            .unwrap_or_default();
        let accepted = unsafe { audio_ks(&mac, &name, connect) }.unwrap_or(0) > 0;
        let msg = if accepted {
            if connect {
                tf!("Подключаю «{}»…", "Connecting \"{}\"…", ja: "「{}」に接続しています…", pt: "Conectando \"{}\"…", zh: "正在连接“{}”…", es: "Conectando «{}»…", de: "„{}“ wird verbunden …", fr: "Connexion de « {} »…", tr: "\"{}\" bağlanıyor…", tw: "正在連線「{}」…", name)
            } else {
                tf!("Отключаю «{}»…", "Disconnecting \"{}\"…", ja: "「{}」を切断しています…", pt: "Desconectando \"{}\"…", zh: "正在断开“{}”…", es: "Desconectando «{}»…", de: "„{}“ wird getrennt …", fr: "Déconnexion de « {} »…", tr: "\"{}\" bağlantısı kesiliyor…", tw: "正在中斷「{}」的連線…", name)
            }
        } else if connect {
            tf!("«{}» подключается сам, когда включён", "\"{}\" connects by itself when it is on", ja: "「{}」は電源が入っていると自動で接続されます", pt: "\"{}\" conecta sozinho quando está ligado", zh: "“{}”开启后会自行连接", es: "«{}» se conecta solo cuando está encendido", de: "„{}“ verbindet sich selbst, wenn eingeschaltet", fr: "« {} » se connecte seul lorsqu’il est allumé", tr: "\"{}\" açıkken kendisi bağlanır", tw: "「{}」開啟後會自行連線", name)
        } else {
            tf!("Не удалось отключить «{}»", "Could not disconnect \"{}\"", ja: "「{}」を切断できませんでした", pt: "Não foi possível desconectar \"{}\"", zh: "无法断开“{}”", es: "No se pudo desconectar «{}»", de: "„{}“ konnte nicht getrennt werden", fr: "Impossible de déconnecter « {} »", tr: "\"{}\" bağlantısı kesilemedi", tw: "無法中斷「{}」的連線", name)
        };
        with(|s| s.note = msg);
        if accepted {
            std::thread::sleep(std::time::Duration::from_secs(2)); // the link takes a moment: then the list updates
        }
        BUSY.store(false, Relaxed);
        refresh(|| {});
        done();
    });
}

pub fn connect(id: String, name: String, done: impl FnOnce() + Send + 'static) {
    toggle_connection(id, name, true, done);
}

pub fn disconnect(id: String, name: String, done: impl FnOnce() + Send + 'static) {
    toggle_connection(id, name, false, done);
}

/// Removes a paired device.
pub fn unpair(id: String, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let msg = (|| -> windows::core::Result<String> {
            let info = DeviceInformation::CreateFromIdAsync(&HSTRING::from(&id))?.join()?;
            let r = info.Pairing()?.UnpairAsync()?.join()?;
            Ok(if r.Status()? == DeviceUnpairingResultStatus::Unpaired { t!("Устройство удалено", "Device removed", ja: "デバイスを削除しました", pt: "Dispositivo removido", zh: "设备已移除", es: "Dispositivo quitado", de: "Gerät entfernt", fr: "Appareil supprimé", tr: "Cihaz kaldırıldı", tw: "裝置已移除").into() } else { tf!("Не удалось удалить (код {})", "Could not remove (code {})", ja: "削除できませんでした (コード {})", pt: "Não foi possível remover (código {})", zh: "无法移除（代码 {}）", es: "No se pudo quitar (código {})", de: "Entfernen nicht möglich (Code {})", fr: "Impossible de supprimer (code {})", tr: "Kaldırılamadı (kod {})", tw: "無法移除（代碼 {}）", r.Status()?.0) })
        })()
        .unwrap_or_else(|e| tf!("Не удалось удалить: {}", "Could not remove: {}", ja: "削除できませんでした: {}", pt: "Não foi possível remover: {}", zh: "无法移除：{}", es: "No se pudo quitar: {}", de: "Entfernen nicht möglich: {}", fr: "Impossible de supprimer : {}", tr: "Kaldırılamadı: {}", tw: "無法移除：{}", e.message()));
        with(|s| s.note = msg);
        BUSY.store(false, Relaxed);
        refresh(|| {});
        done();
    });
}

pub fn take_note() -> Option<String> {
    with(|s| std::mem::take(&mut s.note)).filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{format_mac, matches_bt_endpoint};

    #[test]
    fn formats_and_matches_bt_endpoint_by_mac_or_name() {
        let mac = format_mac(0x0011_2233_AABB);
        assert_eq!(mac, "00112233AABB");
        let topo = r"{2}.\\?\BTHENUM#{0000111e-0000-1000-8000-00805f9b34fb}_LOCALMFG&0002#7&1234&0&00112233aabb_C00000000#";
        assert!(matches_bt_endpoint(topo, "Renamed Headset", &mac, "Buds FE"));
        assert!(matches_bt_endpoint("other", "Speakers (Buds FE)", "FFEEDDCCBBAA", "Buds FE"));
        assert!(!matches_bt_endpoint("other", "Realtek Audio", &mac, "Buds FE"));
    }
}
