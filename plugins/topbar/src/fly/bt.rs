//! topbar flyouts: Bluetooth paired devices and connect / disconnect (#768).
//! (split out of fly.rs; shares its items through `super::*`).

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BtDev {
    pub id: String,
    pub name: String,
    pub mac: String,
    pub connected: bool,
}

pub(super) struct BtSnapshot {
    pub on: Option<bool>,
    pub devs: Vec<BtDev>,
}

pub(super) fn format_mac(addr: u64) -> String {
    format!("{addr:012X}")
}

pub(super) fn matches_bt_endpoint(dev_id: &str, label: &str, mac: &str, name: &str) -> bool {
    (!mac.is_empty() && dev_id.to_ascii_uppercase().contains(mac)) || (!name.is_empty() && endpoint_name(label).eq_ignore_ascii_case(name))
}

/// The device name in an endpoint label: "Speakers (2- Buds FE Stereo)" is "Buds FE". The whole name is compared,
/// so that "Buds" does not also connect "Buds FE".
fn endpoint_name(label: &str) -> &str {
    let inner = label.split_once('(').and_then(|(_, r)| r.strip_suffix(')')).unwrap_or(label);
    let inner = match inner.split_once("- ") {
        Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => inner,
    };
    [" Hands-Free AG Audio", " Hands-Free", " Stereo"].iter().find_map(|s| inner.strip_suffix(s)).unwrap_or(inner)
}

pub(super) fn is_bt_audio_topo(dev_id: &str) -> bool {
    let up = dev_id.to_ascii_uppercase();
    up.contains("BTHENUM") || up.contains("BTHHFENUM") || up.contains("BTHLE")
}

pub(super) fn bt_dev_connected(win32_connected: bool, mac: &str, name: &str, active_audio: &[(String, String)]) -> bool {
    win32_connected || active_audio.iter().any(|(dev_id, label)| matches_bt_endpoint(dev_id, label, mac, name))
}

/// Bluetooth panel rows in logical px: (top, bottom) per paired device (connected ones get taller cards),
/// y of the "Paired devices" label when disconnected ones are present, and the panel height.
pub(super) fn bt_rows_for(devs: &[BtDev]) -> (Vec<(i32, i32)>, Option<i32>, i32) {
    let (mut y, mut rows, mut label) = (64, Vec::with_capacity(devs.len()), None);
    for dev in devs {
        if dev.connected {
            rows.push((y, y + 60));
            y += 70;
        } else {
            if label.is_none() {
                label = Some(y);
                y += 26;
            }
            rows.push((y, y + 46));
            y += 46;
        }
    }
    (rows, label, y + if devs.is_empty() { 70 } else { 10 } + 44)
}

pub(super) fn bt_rows() -> (Vec<(i32, i32)>, Option<i32>, i32) {
    BT_DEVS.with_borrow(|d| bt_rows_for(d))
}

fn bt_api_available() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| unsafe {
        let h = windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide("bluetoothapis.dll").as_ptr());
        if !h.is_null() {
            windows_sys::Win32::Foundation::FreeLibrary(h);
            true
        } else {
            false
        }
    })
}

unsafe fn win32_bt_radio_on() -> bool {
    use windows_sys::Win32::Devices::Bluetooth::*;
    let params = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
    let mut radio = null_mut();
    let find = unsafe { BluetoothFindFirstRadio(&params, &mut radio) };
    if find.is_null() {
        return false;
    }
    if !radio.is_null() {
        unsafe { CloseHandle(radio); }
    }
    unsafe { BluetoothFindRadioClose(find); }
    true
}

unsafe fn active_bt_audio_endpoints() -> Vec<(String, String)> {
    use windows::Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::*,
        System::Com::*,
    };
    let mut out = Vec::new();
    let res = (|| -> windows::core::Result<()> {
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let ends = all.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)?;
            for i in 0..ends.GetCount()? {
                let _ = (|| -> windows::core::Result<()> {
                    let end = ends.Item(i)?;
                    let label = end.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                    let topology: IDeviceTopology = end.Activate(CLSCTX_ALL, None)?;
                    let filter: IPart = topology.GetConnector(0)?.GetConnectedTo()?.cast()?;
                    let id_pwstr = filter.GetTopologyObject()?.GetDeviceId()?;
                    let dev_id = id_pwstr.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(id_pwstr.0 as _));
                    if is_bt_audio_topo(&dev_id) {
                        out.push((dev_id, label));
                    }
                    Ok(())
                })();
            }
        }
        Ok(())
    })();
    let _ = res;
    out
}

/// Reads the Bluetooth radio state and paired devices using synchronous Win32 Bluetooth APIs
/// plus active Core Audio Bluetooth endpoints (avoids WinRT broker stalls when elevated).
/// Always called on a worker thread.
pub(super) fn read_bt() -> BtSnapshot {
    use windows_sys::Win32::Devices::Bluetooth::*;
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    if !bt_api_available() {
        return BtSnapshot { on: crate::quick::bluetooth(), devs: Vec::new() };
    }
    let radio_on = unsafe { win32_bt_radio_on() };
    if !radio_on {
        return BtSnapshot { on: crate::quick::bluetooth().map(|_| false), devs: Vec::new() };
    }
    let active_audio = unsafe { active_bt_audio_endpoints() };
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: 1,
        fReturnRemembered: 1,
        fReturnUnknown: 0,
        fReturnConnected: 1,
        fIssueInquiry: 0,
        cTimeoutMultiplier: 0,
        hRadio: null_mut(),
    };
    let mut info = BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
    let mut devs = Vec::new();
    let mut seen = HashSet::new();
    unsafe {
        let find = BluetoothFindFirstDevice(&params, &mut info);
        if !find.is_null() {
            loop {
                let name = wstr(&info.szName);
                let mac = format_mac(info.Address.Anonymous.ullLong);
                if !name.trim().is_empty() && seen.insert(mac.clone()) {
                    let connected = bt_dev_connected(info.fConnected != 0, &mac, &name, &active_audio);
                    devs.push(BtDev { id: mac.clone(), name, mac, connected });
                }
                if BluetoothFindNextDevice(find, &mut info) == 0 {
                    break;
                }
            }
            BluetoothFindDeviceClose(find);
        }
    }
    devs.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    devs.truncate(8);
    BtSnapshot { on: Some(true), devs }
}

/// Asks the Bluetooth audio driver to connect or disconnect a paired headset/speaker (#768):
/// matches every endpoint whose topology ID carries `mac` or whose friendly name contains `name`.
/// Returns how many driver filters accepted the property; 0 for devices without Bluetooth audio.
unsafe fn bt_audio_ks(mac: &str, name: &str, connect: bool) -> windows::core::Result<u32> {
    use windows::{
        Win32::{
            Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
            Media::{Audio::*, KernelStreaming::*},
            System::Com::*,
        },
        core::GUID,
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
                let matched = matches_bt_endpoint(&dev_id, &label, mac, name);
                if !matched {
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

pub(super) fn bt_toggle_conn(dev: BtDev, connect: bool) {
    let started = unsafe { now_ms() };
    BT_BUSY.set(Some((dev.id.clone(), connect, started)));
    NOTE.set(String::new());
    thread::spawn(move || {
        let count = unsafe { bt_audio_ks(&dev.mac, &dev.name, connect) }.unwrap_or(0);
        if count == 0 {
            let msg = if connect {
                tf!(
                    "«{}» подключается сам, когда включён",
                    "\"{}\" connects by itself when it is on",
                    ja: "「{}」は電源が入っていると自動で接続されます",
                    pt: "\"{}\" conecta sozinho quando está ligado",
                    zh: "“{}”开启后会自行连接",
                    es: "«{}» se conecta solo cuando está encendido",
                    de: "„{}“ verbindet sich selbst, wenn eingeschaltet",
                    fr: "« {} » se connecte seul lorsqu’il est allumé",
                    tr: "\"{}\" açıkken kendisi bağlanır",
                    tw: "「{}」開啟後會自行連線",
                    dev.name
                )
            } else {
                tf!(
                    "Не удалось отключить «{}»",
                    "Could not disconnect \"{}\"",
                    ja: "「{}」を切断できませんでした",
                    pt: "Não foi possível desconectar \"{}\"",
                    zh: "无法断开“{}”",
                    es: "No se pudo desconectar «{}»",
                    de: "„{}“ konnte nicht getrennt werden",
                    fr: "Impossible de déconnecter « {} »",
                    tr: "\"{}\" bağlantısı kesilemedi",
                    tw: "無法中斷「{}」的連線",
                    dev.name
                )
            };
            if let Ok(mut slot) = BT_NOTE.lock() {
                *slot = Some(msg);
            }
        } else {
            thread::sleep(std::time::Duration::from_secs(2));
        }
        bt_changed();
    });
}

#[cfg(test)]
mod tests {
    use super::{BtDev, bt_dev_connected, bt_rows_for, format_mac, is_bt_audio_topo, matches_bt_endpoint, read_bt};

    fn dev(id: &str, name: &str, connected: bool) -> BtDev {
        BtDev { id: id.into(), name: name.into(), mac: "00112233AABB".into(), connected }
    }

    #[test]
    fn formats_and_matches_bt_endpoint_by_mac_or_name() {
        let mac = format_mac(0x0011_2233_AABB);
        assert_eq!(mac, "00112233AABB");
        let topo = r"{2}.\\?\BTHENUM#{0000111e-0000-1000-8000-00805f9b34fb}_LOCALMFG&0002#7&1234&0&00112233aabb_C00000000#";
        assert!(matches_bt_endpoint(topo, "Renamed Headset", &mac, "Buds FE"));
        assert!(matches_bt_endpoint("other", "Speakers (Buds FE)", "FFEEDDCCBBAA", "Buds FE"));
        assert!(!matches_bt_endpoint("other", "Realtek Audio", &mac, "Buds FE"));
        assert!(matches_bt_endpoint("other", "Headset (2- Buds FE Hands-Free AG Audio)", "FFEEDDCCBBAA", "Buds FE"));
        assert!(!matches_bt_endpoint("other", "Speakers (Buds FE)", "FFEEDDCCBBAA", "Buds"));
    }

    #[test]
    fn bt_rows_layout_matches_connected_and_paired_sections() {
        let (empty, lbl, h) = bt_rows_for(&[]);
        assert!(empty.is_empty());
        assert_eq!(lbl, None);
        assert_eq!(h, 64 + 70 + 44);

        let (rows, lbl, h) = bt_rows_for(&[dev("1", "Buds", true), dev("2", "Speaker", false), dev("3", "Mouse", false)]);
        assert_eq!(rows, vec![(64, 124), (160, 206), (206, 252)]);
        assert_eq!(lbl, Some(134));
        assert_eq!(h, 252 + 10 + 44);
    }

    #[test]
    fn detects_connected_bt_from_win32_or_active_audio_endpoint() {
        let topo = r"{2}.\\?\BTHENUM#{0000110b-0000-1000-8000-00805f9b34fb}_LOCALMFG&0002#7&1234&0&2424b7951e95_C00000000#";
        assert!(is_bt_audio_topo(topo));
        assert!(is_bt_audio_topo(r"{2}.\\?\BTHHFENUM#BthHFPAudio#8&1234#"));
        assert!(is_bt_audio_topo(r"{2}.\\?\BTHLE#DEV_4BA0#"));
        assert!(!is_bt_audio_topo(r"{2}.\\?\HDAUDIO#FUNC_01#"));

        let active = vec![(topo.to_string(), "Headphones (Renamed)".to_string())];
        assert!(bt_dev_connected(true, "FFEEDDCCBBAA", "Mouse", &[]));
        assert!(bt_dev_connected(false, "2424B7951E95", "Anen's Buds FE", &active));
        assert!(bt_dev_connected(false, "FFEEDDCCBBAA", "Renamed", &active));
        assert!(!bt_dev_connected(false, "44CBAD2170B9", "Redmi Pad 2 Pro", &active));
    }

    #[test]
    #[ignore = "reads live Bluetooth hardware"]
    fn live_read_bt_lists_paired_devices() {
        let snap = read_bt();
        println!("on={:?} devs={:?}", snap.on, snap.devs);
    }
}
