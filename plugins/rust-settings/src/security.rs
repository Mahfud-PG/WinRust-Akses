//! The Security page: a "Security at a glance" card grid plus focused sub-pages backed by Security Center,
//! Defender WMI (`root\Microsoft\Windows\Defender`), DeviceGuard WMI (`root\Microsoft\Windows\DeviceGuard`),
//! `INetFwPolicy2` COM, and the registry. Documented Win32/COM/WMI/registry calls only (no shell, no `reg.exe`, no PowerShell).
//! Settings locked by Windows Tamper Protection (or without a direct API) open the matching `windowsdefender://` page.
use super::*;
use std::{
    ffi::c_void,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
};

static BUSY: AtomicBool = AtomicBool::new(false);
/// The threat history; None until it is read (again).
static THREATS: Mutex<Option<Vec<Threat>>> = Mutex::new(None);
static READING: AtomicBool = AtomicBool::new(false);
/// Cached Defender status & preferences; None until read on a background thread.
static DEF: Mutex<Option<DefState>> = Mutex::new(None);
static DEF_READING: AtomicBool = AtomicBool::new(false);
/// Running Memory integrity (HVCI) state from `Win32_DeviceGuard` (fallback: initial registry state captured once).
static HVCI_RUNNING: OnceLock<Option<bool>> = OnceLock::new();
static HVCI_BOOT_FALLBACK: OnceLock<Option<bool>> = OnceLock::new();
thread_local! { static VIEW: std::cell::Cell<SecView> = const { std::cell::Cell::new(SecView::Home) }; }

const NO_WINDOW: u32 = 0x0800_0000;
const DEFENDER: &str = r"SOFTWARE\Microsoft\Windows Defender";
const FW_BASE: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy";
const EXPLORER_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer";
const SYSTEM_POL: &str = r"SOFTWARE\Policies\Microsoft\Windows\System";
const EDGE_KEY: &str = r"Software\Microsoft\Edge";
const EDGE_POL: &str = r"SOFTWARE\Policies\Microsoft\Edge";
const HVCI_KEY: &str = r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity";
const LSA_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Lsa";
const DEFENDER_NS: &str = r"root\Microsoft\Windows\Defender";
const DEVICE_GUARD_NS: &str = r"root\Microsoft\Windows\DeviceGuard";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecView {
    Home,
    Threats,
    Firewall,
    AppBrowser,
    Device,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardTarget {
    View(SecView),
    Uri(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Badge {
    None,
    Ok,
    Warn,
}

pub(super) struct CardInfo {
    pub(super) title: String,
    pub(super) sub: String,
    badge: Badge,
    target: CardTarget,
}

#[derive(Debug, Clone, Default)]
struct DefState {
    available: bool,
    tamper: bool,
    realtime: Option<bool>,
    behavior: Option<bool>,
    ioav: Option<bool>,
    script: Option<bool>,
    maps: Option<u8>,    // 0 off, 1 basic, 2 advanced
    samples: Option<u8>, // 0 prompt, 1 safe, 2 never, 3 all
    pua: Option<u8>,     // 0 off, 1 on, 2 audit
    cfa: Option<u8>,     // 0 off, 1 on, 2 audit
    version: Option<String>,
    exclusions: Option<Vec<String>>,
}

#[derive(Debug, PartialEq)]
struct Threat {
    name: String,
    date: String,
    action: String,
    quarantined: bool,
    path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SecOp {
    Firewall { profile: u8, on: bool }, // 1 domain, 2 private, 4 public
    SmartScreen(bool),
    MemoryIntegrity(bool),
    MpBool { prop: &'static str, value: bool },
    MpU8 { prop: &'static str, value: u8 },
    AddExclusion(String),
    RemoveExclusion(String),
}

pub(super) fn is_home() -> bool {
    VIEW.get() == SecView::Home
}

pub(super) fn close_view() {
    VIEW.set(SecView::Home);
}

pub(super) fn page_title() -> String {
    match VIEW.get() {
        SecView::Home => t!("Безопасность", "Security at a glance", ja: "セキュリティの概要", pt: "Segurança em detalhes", zh: "安全概览", es: "Seguridad de un vistazo", de: "Sicherheit auf einen Blick", fr: "Sécurité en un coup d’œil", tr: "Bir bakışta güvenlik", tw: "安全性概覽", ko: "한눈에 보는 보안").into(),
        SecView::Threats => t!("Защита от вирусов и угроз", "Virus & threat protection", ja: "ウイルスと脅威の防止", pt: "Proteção contra vírus e ameaças", zh: "病毒和威胁防护", es: "Protección contra virus y amenazas", de: "Viren- & Bedrohungsschutz", fr: "Protection contre les virus et menaces", tr: "Virüs ve tehdit koruması", tw: "病毒與威脅防護", ko: "바이러스 및 위협 방지").into(),
        SecView::Firewall => t!("Брандмауэр и защита сети", "Firewall & network protection", ja: "ファイアウォールとネットワーク保護", pt: "Firewall e proteção de rede", zh: "防火墙和网络保护", es: "Firewall y protección de red", de: "Firewall & Netzwerkschutz", fr: "Pare-feu et protection réseau", tr: "Güvenlik duvarı ve ağ koruması", tw: "防火牆與網路防護", ko: "방화벽 및 네트워크 보호").into(),
        SecView::AppBrowser => t!("Управление приложениями и браузером", "App & browser control", ja: "アプリとブラウザー コントロール", pt: "Controle de aplicativos e navegador", zh: "应用和浏览器控制", es: "Control de aplicaciones y navegador", de: "App- & Browsersteuerung", fr: "Contrôle des applications et du navigateur", tr: "Uygulama ve tarayıcı denetimi", tw: "應用程式與瀏覽器控制", ko: "앱 및 브라우저 컨트롤").into(),
        SecView::Device => t!("Безопасность устройства", "Device security", ja: "デバイス セキュリティ", pt: "Segurança do dispositivo", zh: "设备安全性", es: "Seguridad del dispositivo", de: "Gerätesicherheit", fr: "Sécurité de l’appareil", tr: "Cihaz güvenliği", tw: "裝置安全性", ko: "장치 보안").into(),
        SecView::History => t!("Журнал защиты", "Protection history", ja: "保護の履歴", pt: "Histórico de proteção", zh: "保护历史记录", es: "Historial de protección", de: "Schutzverlauf", fr: "Historique de protection", tr: "Koruma geçmişi", tw: "保護歷程記錄", ko: "보호 기록").into(),
    }
}

fn mp_bool_prop(key: &str) -> Option<&'static str> {
    match key {
        "realtime" => Some("DisableRealtimeMonitoring"),
        "behavior" => Some("DisableBehaviorMonitoring"),
        "ioav" => Some("DisableIOAVProtection"),
        "script" => Some("DisableScriptScanning"),
        _ => None,
    }
}

fn mp_bool_key(prop: &str) -> Option<&'static str> {
    match prop {
        "DisableRealtimeMonitoring" => Some("realtime"),
        "DisableBehaviorMonitoring" => Some("behavior"),
        "DisableIOAVProtection" => Some("ioav"),
        "DisableScriptScanning" => Some("script"),
        _ => None,
    }
}

fn mp_u8_spec(key: &str) -> Option<(&'static str, u8)> {
    match key {
        "pua" => Some(("PUAProtection", 2)),
        "cfa" => Some(("EnableControlledFolderAccess", 2)),
        "maps" => Some(("MAPSReporting", 2)),
        "samples" => Some(("SubmitSamplesConsent", 3)),
        _ => None,
    }
}

fn mp_u8_key(prop: &str) -> Option<&'static str> {
    match prop {
        "PUAProtection" => Some("pua"),
        "EnableControlledFolderAccess" => Some("cfa"),
        "MAPSReporting" => Some("maps"),
        "SubmitSamplesConsent" => Some("samples"),
        _ => None,
    }
}

fn valid_exclusion(p: &str) -> bool {
    let t = p.trim();
    !t.is_empty() && t.len() <= 512 && !t.chars().any(|c| c.is_control())
}

fn parse_op(args: &[String]) -> Option<SecOp> {
    let bit = |s: &str| match s { "0" => Some(false), "1" => Some(true), _ => None };
    match args {
        [cmd, prof, val] if cmd == "fw" => {
            let profile: u8 = prof.parse().ok().filter(|p| matches!(p, 1 | 2 | 4))?;
            Some(SecOp::Firewall { profile, on: bit(val)? })
        }
        [cmd, val] if cmd == "smartscreen" => Some(SecOp::SmartScreen(bit(val)?)),
        [cmd, val] if cmd == "hvci" => Some(SecOp::MemoryIntegrity(bit(val)?)),
        [cmd, key, val] if cmd == "mp-bool" => Some(SecOp::MpBool { prop: mp_bool_prop(key)?, value: bit(val)? }),
        [cmd, key, val] if cmd == "mp-u8" => {
            let (prop, max) = mp_u8_spec(key)?;
            let value: u8 = val.parse().ok().filter(|&v| v <= max)?;
            Some(SecOp::MpU8 { prop, value })
        }
        [cmd, path] if cmd == "excl-add" && valid_exclusion(path) => Some(SecOp::AddExclusion(path.trim().to_string())),
        [cmd, path] if cmd == "excl-rm" && valid_exclusion(path) => Some(SecOp::RemoveExclusion(path.trim().to_string())),
        _ => None,
    }
}

fn encode_op(op: &SecOp) -> Vec<String> {
    let b = |x: bool| if x { "1" } else { "0" }.to_string();
    match op {
        SecOp::Firewall { profile, on } => vec!["--sec".into(), "fw".into(), profile.to_string(), b(*on)],
        SecOp::SmartScreen(on) => vec!["--sec".into(), "smartscreen".into(), b(*on)],
        SecOp::MemoryIntegrity(on) => vec!["--sec".into(), "hvci".into(), b(*on)],
        SecOp::MpBool { prop, value } => vec!["--sec".into(), "mp-bool".into(), mp_bool_key(prop).unwrap_or("").into(), b(*value)],
        SecOp::MpU8 { prop, value } => vec!["--sec".into(), "mp-u8".into(), mp_u8_key(prop).unwrap_or("").into(), value.to_string()],
        SecOp::AddExclusion(p) => vec!["--sec".into(), "excl-add".into(), p.clone()],
        SecOp::RemoveExclusion(p) => vec!["--sec".into(), "excl-rm".into(), p.clone()],
    }
}

/// Quotes one argument for Windows `CommandLineToArgvW` (escapes backslashes before quotes and before the closing quote).
fn quote_win_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"' | '\n' | '\r')) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut bs = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => bs += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', bs * 2 + 1));
                out.push('"');
                bs = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', bs));
                out.push(ch);
                bs = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', bs * 2));
    out.push('"');
    out
}

fn is_defender_uri(uri: &str) -> bool {
    uri.starts_with("windowsdefender://")
}

/// True when `Win32_DeviceGuard.SecurityServicesRunning` includes service code `2` (HVCI / Memory integrity).
fn is_hvci_running_services(services: &[i32]) -> bool {
    services.contains(&2)
}

/// True when the configured Memory integrity registry state differs from the currently running boot state.
fn hvci_needs_restart(reg_on: Option<bool>, running_on: Option<bool>) -> bool {
    matches!((reg_on, running_on), (Some(r), Some(run)) if r != run)
}

/// Entry point for elevated helper calls: `rust-settings.exe --sec ...`.
/// Returns process exit code: 0 ok, 1 refused/failed, 2 invalid arguments.
pub(super) fn run_cli(args: &[String]) -> i32 {
    let Some(op) = parse_op(args) else { return 2 };
    if apply_op(&op) { 0 } else { 1 }
}

/// True when this process runs with an elevated administrator token.
fn is_admin() -> bool {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut tok: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
            return false;
        }
        let (mut elev, mut len) = (TOKEN_ELEVATION { TokenIsElevated: 0 }, 0u32);
        let ok = GetTokenInformation(tok, TokenElevation, &mut elev as *mut _ as *mut c_void, size_of::<TOKEN_ELEVATION>() as u32, &mut len) != 0;
        CloseHandle(tok);
        ok && elev.TokenIsElevated != 0
    }
}

/// Sets a Windows Firewall profile through the documented `INetFwPolicy2` COM interface.
fn set_firewall_profile(profile: u8, on: bool) -> bool {
    use windows::{
        Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
        core::{GUID, Interface},
    };
    // CLSID_NetFwPolicy2 and IID_INetFwPolicy2 from Windows SDK netfw.h (frozen since Vista).
    const CLSID_NET_FW_POLICY2: GUID = GUID::from_u128(0xE2B3_C97F_6AE1_41AC_817A_F6F9_2166_D7DD);
    const IID_INET_FW_POLICY2: GUID = GUID::from_u128(0x9832_5047_C671_4174_8D81_DEFC_D3F0_3186);
    if !matches!(profile, 1 | 2 | 4) {
        return false;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let raw: *mut c_void = match CoCreateInstance::<_, windows::core::IUnknown>(&CLSID_NET_FW_POLICY2, None, CLSCTX_INPROC_SERVER) {
            Ok(unk) => {
                let mut ppv: *mut c_void = std::ptr::null_mut();
                if unk.query(&IID_INET_FW_POLICY2, &mut ppv).is_err() || ppv.is_null() {
                    return false;
                }
                ppv
            }
            Err(_) => return false,
        };
        // Vtable: [0..2] IUnknown, [3..6] IDispatch, [7] get_CurrentProfileTypes, [8] get_FirewallEnabled, [9] put_FirewallEnabled.
        let vtbl = *(raw as *const *const *const c_void);
        let put_enabled: unsafe extern "system" fn(*mut c_void, i32, i16) -> i32 = std::mem::transmute(*vtbl.add(9));
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtbl.add(2));
        let hr = put_enabled(raw, profile as i32, if on { -1 } else { 0 });
        release(raw);
        hr >= 0
    }
}

fn wmi_connect_ns(ns: &str) -> Option<windows::Win32::System::Wmi::IWbemServices> {
    use windows::{
        Win32::System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE},
            Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
            Wmi::{IWbemLocator, WbemLocator},
        },
        core::BSTR,
    };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let svc = loc.ConnectServer(&BSTR::from(ns), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None).ok()?;
        CoSetProxyBlanket(&svc, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE).ok()?;
        Some(svc)
    }
}

fn wmi_first(svc: &windows::Win32::System::Wmi::IWbemServices, wql: &str) -> Option<windows::Win32::System::Wmi::IWbemClassObject> {
    use windows::{
        Win32::System::Wmi::{IEnumWbemClassObject, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE},
        core::BSTR,
    };
    unsafe {
        let e: IEnumWbemClassObject = svc.ExecQuery(&BSTR::from("WQL"), &BSTR::from(wql), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None).ok()?;
        let mut objs = [None];
        let mut n = 0;
        let _ = e.Next(WBEM_INFINITE, &mut objs, &mut n);
        objs[0].take()
    }
}

fn wmi_get(o: &windows::Win32::System::Wmi::IWbemClassObject, prop: &str) -> Option<windows::Win32::System::Variant::VARIANT> {
    use windows::Win32::System::Variant::VARIANT;
    let mut v = VARIANT::default();
    unsafe { o.Get(&windows::core::HSTRING::from(prop), 0, &mut v, None, None).ok().map(|_| v) }
}

fn wmi_bool(o: &windows::Win32::System::Wmi::IWbemClassObject, prop: &str) -> Option<bool> {
    use windows::Win32::System::Variant::{VARIANT_NOVALUEPROP, VT_BOOL, VT_EMPTY, VT_NULL, VariantChangeType};
    let v = wmi_get(o, prop)?;
    if matches!(v.vt(), VT_EMPTY | VT_NULL) {
        return None;
    }
    let mut out = windows::Win32::System::Variant::VARIANT::default();
    unsafe {
        VariantChangeType(&mut out, &v, VARIANT_NOVALUEPROP, VT_BOOL).ok()?;
        Some(out.Anonymous.Anonymous.Anonymous.boolVal.as_bool())
    }
}

fn wmi_u8(o: &windows::Win32::System::Wmi::IWbemClassObject, prop: &str) -> Option<u8> {
    use windows::Win32::System::Variant::{VARIANT_NOVALUEPROP, VT_EMPTY, VT_I8, VT_NULL, VariantChangeType};
    let v = wmi_get(o, prop)?;
    if matches!(v.vt(), VT_EMPTY | VT_NULL) {
        return None;
    }
    let mut out = windows::Win32::System::Variant::VARIANT::default();
    unsafe {
        VariantChangeType(&mut out, &v, VARIANT_NOVALUEPROP, VT_I8).ok()?;
        u8::try_from(out.Anonymous.Anonymous.Anonymous.llVal).ok()
    }
}

fn wmi_str(o: &windows::Win32::System::Wmi::IWbemClassObject, prop: &str) -> Option<String> {
    use windows::Win32::System::Variant::{VARIANT_NOVALUEPROP, VT_BSTR, VT_EMPTY, VT_NULL, VariantChangeType};
    let v = wmi_get(o, prop)?;
    if matches!(v.vt(), VT_EMPTY | VT_NULL) {
        return None;
    }
    let mut out = windows::Win32::System::Variant::VARIANT::default();
    unsafe {
        VariantChangeType(&mut out, &v, VARIANT_NOVALUEPROP, VT_BSTR).ok()?;
        let s = String::from_utf16(&out.Anonymous.Anonymous.Anonymous.bstrVal).ok()?;
        (!s.is_empty()).then_some(s)
    }
}

fn wmi_i32_list(o: &windows::Win32::System::Wmi::IWbemClassObject, prop: &str) -> Option<Vec<i32>> {
    use windows::Win32::System::{
        Ole::{SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound},
        Variant::{VT_ARRAY, VT_I4, VT_UI4},
    };
    let v = wmi_get(o, prop)?;
    let vt = v.vt();
    if vt != (VT_ARRAY | VT_I4) && vt != (VT_ARRAY | VT_UI4) {
        return None;
    }
    unsafe {
        let sa = v.Anonymous.Anonymous.Anonymous.parray;
        if sa.is_null() {
            return Some(vec![]);
        }
        let lo = SafeArrayGetLBound(sa, 1).ok()?;
        let hi = SafeArrayGetUBound(sa, 1).ok()?;
        let mut out = Vec::new();
        for i in lo..=hi {
            let mut val = 0i32;
            if SafeArrayGetElement(sa, &i, &mut val as *mut _ as *mut c_void).is_ok() {
                out.push(val);
            }
        }
        Some(out)
    }
}

fn wmi_str_list(o: &windows::Win32::System::Wmi::IWbemClassObject, prop: &str) -> Option<Vec<String>> {
    use windows::{
        Win32::System::{
            Ole::{SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound},
            Variant::{VT_ARRAY, VT_BSTR},
        },
        core::BSTR,
    };
    let v = wmi_get(o, prop)?;
    if v.vt() != (VT_ARRAY | VT_BSTR) {
        return None;
    }
    unsafe {
        let sa = v.Anonymous.Anonymous.Anonymous.parray;
        if sa.is_null() {
            return Some(vec![]);
        }
        let lo = SafeArrayGetLBound(sa, 1).ok()?;
        let hi = SafeArrayGetUBound(sa, 1).ok()?;
        let mut out = Vec::new();
        for i in lo..=hi {
            let mut raw = BSTR::new();
            if SafeArrayGetElement(sa, &i, &mut raw as *mut _ as *mut c_void).is_ok() {
                let s = raw.to_string();
                if s.starts_with("N/A:") {
                    return None; // Defender masks exclusions for non-admin callers
                }
                if !s.is_empty() {
                    out.push(s);
                }
            }
        }
        Some(out)
    }
}

fn wmi_exec_mp(method: &str, prop: &str, val: windows::Win32::System::Variant::VARIANT) -> bool {
    use windows::{
        Win32::System::Wmi::IWbemClassObject,
        core::{BSTR, HSTRING},
    };
    let Some(svc) = wmi_connect_ns(DEFENDER_NS) else { return false };
    unsafe {
        let mut cls: Option<IWbemClassObject> = None;
        if svc.GetObject(&BSTR::from("MSFT_MpPreference"), Default::default(), None, Some(&mut cls), None).is_err() {
            return false;
        }
        let Some(cls) = cls else { return false };
        let mut in_sig: Option<IWbemClassObject> = None;
        if cls.GetMethod(&HSTRING::from(method), 0, &mut in_sig, std::ptr::null_mut()).is_err() {
            return false;
        }
        let Some(in_sig) = in_sig else { return false };
        let Ok(in_inst) = in_sig.SpawnInstance(0) else { return false };
        if in_inst.Put(&HSTRING::from(prop), 0, &val, 0).is_err() {
            return false;
        }
        let mut out: Option<IWbemClassObject> = None;
        if svc.ExecMethod(&BSTR::from("MSFT_MpPreference"), &BSTR::from(method), Default::default(), None, &in_inst, Some(&mut out), None).is_err() {
            return false;
        }
        // Defender returns S_OK on COM even when Tamper Protection or policy refuses the change: check ReturnValue.
        out.is_some_and(|o| wmi_u8(&o, "ReturnValue") == Some(0))
    }
}

fn wmi_set_mp_bool(prop: &str, value: bool) -> bool {
    use windows::Win32::System::Variant::{VARIANT, VT_BOOL};
    let mut v = VARIANT::default();
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_BOOL;
        inner.Anonymous.boolVal = value.into();
    }
    wmi_exec_mp("Set", prop, v)
}

fn wmi_set_mp_u8(prop: &str, value: u8) -> bool {
    use windows::Win32::System::Variant::{VARIANT, VT_UI1};
    let mut v = VARIANT::default();
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_UI1;
        inner.Anonymous.bVal = value;
    }
    wmi_exec_mp("Set", prop, v)
}

fn wmi_mp_exclusion(add: bool, path: &str) -> bool {
    use windows::{
        Win32::System::{
            Ole::{SafeArrayCreateVector, SafeArrayPutElement},
            Variant::{VARIANT, VT_ARRAY, VT_BSTR},
        },
        core::BSTR,
    };
    unsafe {
        let sa = SafeArrayCreateVector(VT_BSTR, 0, 1);
        if sa.is_null() {
            return false;
        }
        let b = BSTR::from(path);
        let raw = b.into_raw();
        let idx = 0i32;
        let put = SafeArrayPutElement(sa, &idx, raw as *const c_void);
        drop(BSTR::from_raw(raw));
        if put.is_err() {
            let _ = windows::Win32::System::Ole::SafeArrayDestroy(sa);
            return false;
        }
        let mut v = VARIANT::default();
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_ARRAY | VT_BSTR;
        inner.Anonymous.parray = sa; // VARIANT::drop calls VariantClear, freeing the SAFEARRAY
        wmi_exec_mp(if add { "Add" } else { "Remove" }, "ExclusionPath", v)
    }
}

/// Turning it back on restores the level it had: "RequireAdmin" or "Block" are stricter than "Warn".
fn set_smartscreen(on: bool) -> bool {
    const SAVED: &str = r"SOFTWARE\WinRust\rust-settings";
    let level = if on {
        sys::string(HKEY_LOCAL_MACHINE, SAVED, "SmartScreenBefore").filter(|v| !v.is_empty() && v != "Off").unwrap_or_else(|| "Warn".into())
    } else {
        if let Some(now) = sys::string(HKEY_LOCAL_MACHINE, EXPLORER_KEY, "SmartScreenEnabled").filter(|v| v != "Off") {
            sys::set_hklm_string(SAVED, "SmartScreenBefore", &now);
        }
        "Off".into()
    };
    sys::set_hklm_string(EXPLORER_KEY, "SmartScreenEnabled", &level)
}

fn apply_op(op: &SecOp) -> bool {
    match op {
        SecOp::Firewall { profile, on } => set_firewall_profile(*profile, *on),
        SecOp::SmartScreen(on) => set_smartscreen(*on),
        SecOp::MemoryIntegrity(on) => sys::set_hklm_dword(HVCI_KEY, "Enabled", u32::from(*on)),
        SecOp::MpBool { prop, value } => wmi_set_mp_bool(prop, *value),
        SecOp::MpU8 { prop, value } => wmi_set_mp_u8(prop, *value),
        SecOp::AddExclusion(path) => wmi_mp_exclusion(true, path),
        SecOp::RemoveExclusion(path) => wmi_mp_exclusion(false, path),
    }
}

fn dispatch_op(op: SecOp, ok_msg: String, blocked_msg: String) {
    std::thread::spawn(move || {
        let ok = if is_admin() {
            Some(apply_op(&op))
        } else {
            run_elevated(&op)
        };
        forget();
        match ok {
            Some(true) => note(ok_msg),
            Some(false) => note(blocked_msg),
            None => note(t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消", ko: "취소됨").into()),
        }
    });
}

/// Runs `rust-settings.exe --sec ...` elevated via UAC. Returns None if cancelled by user, Some(success) otherwise.
fn run_elevated(op: &SecOp) -> Option<bool> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError},
        System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
        UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
    };
    let me = std::env::current_exe().ok()?;
    let args = encode_op(op).into_iter().map(|a| quote_win_arg(&a)).collect::<Vec<_>>().join(" ");
    let (verb, exe, params) = (wide("runas"), wide(&me.to_string_lossy()), wide(&args));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    (info.lpVerb, info.lpFile, info.lpParameters) = (verb.as_ptr(), exe.as_ptr(), params.as_ptr());
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            return (GetLastError() != ERROR_CANCELLED).then_some(false);
        }
        if info.hProcess.is_null() {
            return Some(false);
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        Some(code == 0)
    }
}

fn read_defender() {
    if DEF_READING.swap(true, SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let mut st = DefState::default();
        if let Some(svc) = wmi_connect_ns(DEFENDER_NS) {
            if let Some(cs) = wmi_first(&svc, "SELECT IsTamperProtected, RealTimeProtectionEnabled, BehaviorMonitorEnabled, IoavProtectionEnabled, AntivirusSignatureVersion FROM MSFT_MpComputerStatus") {
                st.available = true;
                st.tamper = wmi_bool(&cs, "IsTamperProtected").unwrap_or(false);
                st.realtime = wmi_bool(&cs, "RealTimeProtectionEnabled");
                st.behavior = wmi_bool(&cs, "BehaviorMonitorEnabled");
                st.ioav = wmi_bool(&cs, "IoavProtectionEnabled");
                st.version = wmi_str(&cs, "AntivirusSignatureVersion");
            }
            if let Some(pr) = wmi_first(&svc, "SELECT DisableRealtimeMonitoring, DisableBehaviorMonitoring, DisableIOAVProtection, DisableScriptScanning, MAPSReporting, SubmitSamplesConsent, PUAProtection, EnableControlledFolderAccess, ExclusionPath FROM MSFT_MpPreference") {
                st.available = true;
                if st.realtime.is_none() { st.realtime = wmi_bool(&pr, "DisableRealtimeMonitoring").map(|off| !off); }
                if st.behavior.is_none() { st.behavior = wmi_bool(&pr, "DisableBehaviorMonitoring").map(|off| !off); }
                if st.ioav.is_none() { st.ioav = wmi_bool(&pr, "DisableIOAVProtection").map(|off| !off); }
                st.script = wmi_bool(&pr, "DisableScriptScanning").map(|off| !off);
                st.maps = wmi_u8(&pr, "MAPSReporting");
                st.samples = wmi_u8(&pr, "SubmitSamplesConsent");
                st.pua = wmi_u8(&pr, "PUAProtection");
                st.cfa = wmi_u8(&pr, "EnableControlledFolderAccess");
                st.exclusions = wmi_str_list(&pr, "ExclusionPath");
            }
        }
        // Read live running HVCI state once (does not change until reboot).
        let _ = HVCI_RUNNING.get_or_init(|| {
            let dg = wmi_connect_ns(DEVICE_GUARD_NS)?;
            let obj = wmi_first(&dg, "SELECT SecurityServicesRunning FROM Win32_DeviceGuard")?;
            wmi_i32_list(&obj, "SecurityServicesRunning").map(|list| is_hvci_running_services(&list))
        });
        *DEF.lock().unwrap() = Some(st);
        DEF_READING.store(false, SeqCst);
        ping();
    });
}

fn def_snapshot() -> Option<DefState> {
    DEF.lock().unwrap().clone()
}

/// The newest detections out of `wevtutil ... /f:xml` (newest event first; one detection logs several events).
fn parse(xml: &str) -> Vec<Threat> {
    let (mut seen, mut out) = (vec![], vec![]);
    for event in xml.split("<Event ").skip(1) {
        let data = |name: &str| {
            let start = format!("<Data Name='{name}'>");
            let v = event.split_once(&start).and_then(|x| x.1.split_once("</Data>")).map_or("", |x| x.0);
            v.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
        };
        let id = data("Detection ID");
        if id.is_empty() || seen.contains(&id) || out.len() == 8 {
            continue;
        }
        seen.push(id);
        let date: String = data("Detection Time").chars().take(10).collect();
        let path = data("Path");
        // one detection may list several things ("file:_a; process:_..."): the first is the file
        let first = path.split("; ").next().unwrap_or("");
        out.push(Threat { name: data("Threat Name"), date, action: data("Action Name"), quarantined: data("Action ID") == "2", path: first.split_once(":_").map_or(first, |x| x.1).to_string() });
    }
    out
}

fn read_threats() {
    if READING.swap(true, SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        use std::os::windows::process::CommandExt;
        let exe = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join(r"System32\wevtutil.exe");
        let args = ["qe", "Microsoft-Windows-Windows Defender/Operational", "/q:*[System[(EventID=1116 or EventID=1117)]]", "/c:100", "/rd:true", "/f:xml", "/uni:true"];
        let xml = std::process::Command::new(exe).args(args).creation_flags(NO_WINDOW).output().map_or_else(|_| vec![], |o| o.stdout);
        let wide: Vec<u16> = xml.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        *THREATS.lock().unwrap() = Some(parse(&String::from_utf16_lossy(&wide)));
        READING.store(false, SeqCst);
        ping();
    });
}

/// The next look at the page reads Defender state and threat history again.
pub(super) fn forget() {
    *THREATS.lock().unwrap() = None;
    *DEF.lock().unwrap() = None;
}

#[repr(C)]
#[derive(Default)]
struct TpmInfo {
    struct_version: u32,
    tpm_version: u32,
    interface: u32,
    revision: u32,
}

#[link(name = "tbs")]
unsafe extern "system" {
    fn Tbsi_GetDeviceInfo(size: u32, info: *mut TpmInfo) -> u32;
}

fn tpm() -> Option<&'static str> {
    let mut i = TpmInfo::default();
    (unsafe { Tbsi_GetDeviceInfo(size_of::<TpmInfo>() as u32, &mut i) } == 0).then_some(if i.tpm_version == 2 { "2.0" } else { "1.2" })
}

#[link(name = "wscapi")]
unsafe extern "system" {
    fn WscGetSecurityProviderHealth(providers: u32, health: *mut i32) -> i32;
}

/// wscapi.dll exists (Windows Server has none). It is delay-loaded, so calling into a missing one would end the process.
fn security_center() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| !unsafe { LoadLibraryExW(windows_sys::w!("wscapi.dll"), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) }.is_null())
}

/// 1 = firewall, 4 = antivirus; the Security Center counts third-party products too.
fn health_code(provider: u32) -> Option<i32> {
    let mut h = -1;
    let result = if security_center() { unsafe { WscGetSecurityProviderHealth(provider, &mut h) } } else { -1 };
    (result == 0).then_some(h)
}

fn health(provider: u32) -> String {
    match health_code(provider) {
        Some(0) => t!("В порядке", "OK", ja: "正常", pt: "OK", zh: "正常", es: "Correcto", de: "In Ordnung", fr: "OK", tr: "Sorun yok", tw: "正常", ko: "정상").into(),
        Some(_) => t!("Требует внимания", "Needs attention", ja: "要確認", pt: "Requer atenção", zh: "需要注意", es: "Requiere atención", de: "Aufmerksamkeit erforderlich", fr: "Attention requise", tr: "Dikkat gerekiyor", tw: "需要注意", ko: "확인 필요").into(),
        None => t!("Неизвестно", "Unknown", ja: "不明", pt: "Desconhecido", zh: "未知", es: "Desconocido", de: "Unbekannt", fr: "Inconnu", tr: "Bilinmiyor", tw: "未知", ko: "알 수 없음").into(),
    }
}

fn fw_state(subkey: &str) -> Option<bool> {
    sys::dword(HKEY_LOCAL_MACHINE, &format!(r"{FW_BASE}\{subkey}"), "EnableFirewall").map(|v| v != 0)
}

pub(super) fn fw_domain() -> Option<bool> { fw_state("DomainProfile") }
pub(super) fn fw_private() -> Option<bool> { fw_state("StandardProfile") }
pub(super) fn fw_public() -> Option<bool> { fw_state("PublicProfile") }

pub(super) fn smartscreen_on() -> Option<bool> {
    if sys::dword(HKEY_LOCAL_MACHINE, SYSTEM_POL, "EnableSmartScreen") == Some(0) {
        return Some(false);
    }
    Some(sys::string(HKEY_LOCAL_MACHINE, EXPLORER_KEY, "SmartScreenEnabled").is_none_or(|v| v != "Off"))
}

pub(super) fn edge_smartscreen_on() -> Option<bool> {
    if sys::dword(HKEY_LOCAL_MACHINE, EDGE_POL, "SmartScreenEnabled") == Some(0) {
        return Some(false);
    }
    Some(sys::dword(HKEY_CURRENT_USER, EDGE_KEY, "SmartScreenEnabled") != Some(0))
}

pub(super) fn edge_pua_on() -> Option<bool> {
    if sys::dword(HKEY_LOCAL_MACHINE, EDGE_POL, "SmartScreenPuaEnabled") == Some(0) {
        return Some(false);
    }
    Some(sys::dword(HKEY_CURRENT_USER, EDGE_KEY, "SmartScreenPuaEnabled") != Some(0))
}

pub(super) fn pua_on() -> Option<bool> {
    def_snapshot().filter(|d| d.available).and_then(|d| d.pua).map(|v| v != 0)
}

pub(super) fn cfa_on() -> Option<bool> {
    def_snapshot().filter(|d| d.available).and_then(|d| d.cfa).map(|v| v == 1)
}

/// Configured Memory integrity state (missing `Enabled` means Off so users can still turn it On).
pub(super) fn hvci_on() -> Option<bool> {
    let val = Some(sys::dword(HKEY_LOCAL_MACHINE, HVCI_KEY, "Enabled") == Some(1));
    let _ = HVCI_BOOT_FALLBACK.get_or_init(|| val);
    val
}

fn hvci_running() -> Option<bool> {
    HVCI_RUNNING.get().copied().flatten().or_else(|| HVCI_BOOT_FALLBACK.get().copied().flatten())
}

pub(super) fn open_uri(hwnd: HWND, uri: &str) {
    if !is_defender_uri(uri) {
        return;
    }
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    unsafe { ShellExecuteW(hwnd, wide("open").as_ptr(), wide(uri).as_ptr(), null(), null(), SW_SHOWNORMAL) };
}

fn blocked_text() -> String {
    t!("Заблокировано политикой или защитой от подделки", "Blocked by policy or Tamper Protection", ja: "ポリシーまたは改ざん防止でブロックされました", pt: "Bloqueado por política ou proteção contra violação", zh: "被策略或篡改防护阻止", es: "Bloqueado por directiva o protección contra alteraciones", de: "Durch Richtlinie oder Manipulationsschutz blockiert", fr: "Bloqué par une stratégie ou la protection contre les falsifications", tr: "İlke veya kurcalama koruması tarafından engellendi", tw: "已遭原則或竄改防護封鎖", ko: "정책 또는 변조 방지로 차단됨").into()
}

pub(super) fn toggle(op: Op) {
    let applied = t!("Применено", "Applied", ja: "適用しました", pt: "Aplicado", zh: "已应用", es: "Aplicado", de: "Übernommen", fr: "Appliqué", tr: "Uygulandı", tw: "已套用", ko: "적용됨").to_string();
    match op {
        Op::FwDomain => if let Some(on) = fw_domain() { dispatch_op(SecOp::Firewall { profile: 1, on: !on }, applied, blocked_text()); },
        Op::FwPrivate => if let Some(on) = fw_private() { dispatch_op(SecOp::Firewall { profile: 2, on: !on }, applied, blocked_text()); },
        Op::FwPublic => if let Some(on) = fw_public() { dispatch_op(SecOp::Firewall { profile: 4, on: !on }, applied, blocked_text()); },
        Op::SmartScreen => {
            if sys::dword(HKEY_LOCAL_MACHINE, SYSTEM_POL, "EnableSmartScreen") == Some(0) {
                note(blocked_text());
            } else if let Some(on) = smartscreen_on() {
                dispatch_op(SecOp::SmartScreen(!on), applied, blocked_text());
            }
        }
        Op::Pua => if let Some(on) = pua_on() { dispatch_op(SecOp::MpU8 { prop: "PUAProtection", value: u8::from(!on) }, applied, blocked_text()); },
        Op::Cfa => if let Some(on) = cfa_on() { dispatch_op(SecOp::MpU8 { prop: "EnableControlledFolderAccess", value: u8::from(!on) }, applied, blocked_text()); },
        Op::MemoryIntegrity => {
            if let Some(on) = hvci_on() {
                let target = !on;
                let msg = if hvci_needs_restart(Some(target), hvci_running()) {
                    t!("Применено — требуется перезагрузка", "Applied — restart required", ja: "適用しました — 再起動が必要です", pt: "Aplicado — reinicialização necessária", zh: "已应用 — 需要重启", es: "Aplicado — es necesario reiniciar", de: "Übernommen — Neustart erforderlich", fr: "Appliqué — redémarrage requis", tr: "Uygulandı — yeniden başlatma gerekiyor", tw: "已套用 — 需要重新啟動", ko: "적용됨 — 다시 시작 필요").into()
                } else {
                    t!("Применено — перезагрузка не требуется", "Applied — no restart needed", ja: "適用しました — 再起動は不要です", pt: "Aplicado — não precisa reiniciar", zh: "已应用 — 无需重启", es: "Aplicado — no es necesario reiniciar", de: "Übernommen — kein Neustart nötig", fr: "Appliqué — aucun redémarrage requis", tr: "Uygulandı — yeniden başlatma gerekmiyor", tw: "已套用 — 無需重新啟動", ko: "적용됨 — 다시 시작 불필요").into()
                };
                dispatch_op(SecOp::MemoryIntegrity(target), msg, blocked_text());
            }
        }
        Op::EdgeSmartScreen => {
            if sys::dword(HKEY_LOCAL_MACHINE, EDGE_POL, "SmartScreenEnabled") == Some(0) {
                note(blocked_text());
            } else if let Some(on) = edge_smartscreen_on() {
                let ok = sys::set_hkcu_dword(EDGE_KEY, "SmartScreenEnabled", u32::from(!on));
                note(if ok { applied } else { blocked_text() });
            }
        }
        Op::EdgePua => {
            if sys::dword(HKEY_LOCAL_MACHINE, EDGE_POL, "SmartScreenPuaEnabled") == Some(0) {
                note(blocked_text());
            } else if let Some(on) = edge_pua_on() {
                let ok = sys::set_hkcu_dword(EDGE_KEY, "SmartScreenPuaEnabled", u32::from(!on));
                note(if ok { applied } else { blocked_text() });
            }
        }
        _ => {}
    }
}

pub(super) fn toggle_defender(hwnd: HWND, kind: &str) {
    let Some(def) = def_snapshot().filter(|d| d.available) else {
        return open_uri(hwnd, "windowsdefender://threatsettings/");
    };
    if def.tamper {
        note(t!("Защита от подделки включена: откройте Безопасность Windows", "Tamper Protection is on: change it in Windows Security", ja: "改ざん防止がオンです: Windows セキュリティで変更してください", pt: "Proteção contra violação ativa: altere no Segurança do Windows", zh: "篡改防护已开启：请在 Windows 安全中心中更改", es: "Protección contra alteraciones activada: cámbialo en Seguridad de Windows", de: "Manipulationsschutz ist aktiv: in Windows-Sicherheit ändern", fr: "Protection contre les falsifications active : modifiez-la dans Sécurité Windows", tr: "Kurcalama koruması açık: Windows Güvenliği'nde değiştir", tw: "竄改防護已開啟：請在 Windows 安全性中變更", ko: "변조 방지가 켜져 있음: Windows 보안에서 변경하세요").into());
        return open_uri(hwnd, "windowsdefender://threatsettings/");
    }
    let applied = t!("Применено", "Applied", ja: "適用しました", pt: "Aplicado", zh: "已应用", es: "Aplicado", de: "Übernommen", fr: "Appliqué", tr: "Uygulandı", tw: "已套用", ko: "적용됨").to_string();
    let op = match kind {
        "realtime" => def.realtime.map(|on| SecOp::MpBool { prop: "DisableRealtimeMonitoring", value: on }),
        "behavior" => def.behavior.map(|on| SecOp::MpBool { prop: "DisableBehaviorMonitoring", value: on }),
        "ioav" => def.ioav.map(|on| SecOp::MpBool { prop: "DisableIOAVProtection", value: on }),
        "script" => def.script.map(|on| SecOp::MpBool { prop: "DisableScriptScanning", value: on }),
        "maps" => def.maps.map(|v| SecOp::MpU8 { prop: "MAPSReporting", value: match v { 0 => 2, _ => 0 } }),
        "samples" => def.samples.map(|v| SecOp::MpU8 { prop: "SubmitSamplesConsent", value: match v { 1 | 3 => 2, _ => 1 } }),
        _ => None,
    };
    if let Some(op) = op {
        dispatch_op(op, applied, blocked_text());
    } else {
        open_uri(hwnd, "windowsdefender://threatsettings/");
    }
}

pub(super) fn add_exclusion(path: String) {
    if !valid_exclusion(&path) {
        return;
    }
    dispatch_op(
        SecOp::AddExclusion(path),
        t!("Исключение добавлено", "Exclusion added", ja: "除外を追加しました", pt: "Exclusão adicionada", zh: "已添加排除项", es: "Exclusión añadida", de: "Ausschluss hinzugefügt", fr: "Exclusion ajoutée", tr: "Dışlama eklendi", tw: "已新增排除項目", ko: "제외 항목이 추가됨").into(),
        blocked_text(),
    );
}

pub(super) fn remove_exclusion(path: String) {
    if !valid_exclusion(&path) {
        return;
    }
    dispatch_op(
        SecOp::RemoveExclusion(path),
        t!("Исключение удалено", "Exclusion removed", ja: "除外を削除しました", pt: "Exclusão removida", zh: "已移除排除项", es: "Exclusión eliminada", de: "Ausschluss entfernt", fr: "Exclusion supprimée", tr: "Dışlama kaldırıldı", tw: "已移除排除項目", ko: "제외 항목이 제거됨").into(),
        blocked_text(),
    );
}

// ---------- "Security at a glance" card grid ----------

fn recent_detections_text(n: usize) -> String {
    match n {
        0 => t!("Недавних угроз не найдено.", "No recent detections.", ja: "最近の検出はありません。", pt: "Nenhuma detecção recente.", zh: "没有最近的检测。", es: "No hay detecciones recientes.", de: "Keine aktuellen Erkennungen.", fr: "Aucune détection récente.", tr: "Yakın zamanda algılama yok.", tw: "沒有近期的偵測項目。", ko: "최근 탐지 항목이 없습니다.").to_string(),
        1 => t!("1 недавняя запись.", "1 recent detection.", ja: "最近の検出: 1 件。", pt: "1 detecção recente.", zh: "最近 1 条检测。", es: "1 detección reciente.", de: "1 aktuelle Erkennung.", fr: "1 détection récente.", tr: "1 yakın algılama.", tw: "近期 1 筆偵測。", ko: "최근 탐지 1건.").to_string(),
        n => tf!("Недавних записей: {}.", "{} recent detections.", ja: "最近の検出: {} 件。", pt: "{} detecções recentes.", zh: "最近 {} 条检测。", es: "{} detecciones recientes.", de: "{} aktuelle Erkennungen.", fr: "{} détections récentes.", tr: "{} yakın algılama.", tw: "近期 {} 筆偵測。", ko: "최근 탐지 {}건.", n),
    }
}

pub(super) fn cards() -> Vec<CardInfo> {
    if def_snapshot().is_none() {
        read_defender();
    }
    if THREATS.lock().unwrap().is_none() {
        read_threats();
    }
    let def = def_snapshot().unwrap_or_default();
    let av_ok = health_code(4).is_none_or(|c| c == 0) && def.realtime.unwrap_or(true);
    let fw_all = [fw_domain(), fw_private(), fw_public()];
    let fw_ok = health_code(1).is_none_or(|c| c == 0) && fw_all.iter().all(|x| *x != Some(false));
    let ss_on = smartscreen_on() != Some(false);
    let pua_enabled = pua_on();
    let edge_on = edge_smartscreen_on() != Some(false);
    let app_ok = ss_on && edge_on && pua_enabled != Some(false);
    let app_sub = if !ss_on {
        t!("SmartScreen для приложений выключен.", "SmartScreen for apps is off.", ja: "アプリの SmartScreen がオフです。", pt: "O SmartScreen para aplicativos está desativado.", zh: "应用 SmartScreen 已关闭。", es: "SmartScreen para aplicaciones está desactivado.", de: "SmartScreen für Apps ist aus.", fr: "SmartScreen pour les applications est désactivé.", tr: "Uygulamalar için SmartScreen kapalı.", tw: "應用程式的 SmartScreen 已關閉。", ko: "앱 SmartScreen이 꺼져 있습니다.")
    } else if !edge_on {
        t!("SmartScreen для Microsoft Edge выключен.", "SmartScreen for Microsoft Edge is off.", ja: "Microsoft Edge の SmartScreen がオフです。", pt: "O SmartScreen para Microsoft Edge está desativado.", zh: "Microsoft Edge 的 SmartScreen 已关闭。", es: "SmartScreen para Microsoft Edge está desactivado.", de: "SmartScreen für Microsoft Edge ist aus.", fr: "SmartScreen pour Microsoft Edge est désactivé.", tr: "Microsoft Edge için SmartScreen kapalı.", tw: "Microsoft Edge 的 SmartScreen 已關閉。", ko: "Microsoft Edge SmartScreen이 꺼져 있습니다.")
    } else if pua_enabled == Some(false) {
        t!("Блокировка нежелательных приложений выключена.", "Potentially unwanted app blocking is off.", ja: "PUA ブロックがオフです。", pt: "Bloqueio de apps indesejados desativado.", zh: "潜在不需要的应用阻止已关闭。", es: "Bloqueo de apps no deseadas desactivado.", de: "PUA-Blockierung ist aus.", fr: "Blocage des apps indésirables désactivé.", tr: "PUA engelleme kapalı.", tw: "PUA 封鎖已關閉。", ko: "PUA 차단이 꺼져 있습니다.")
    } else {
        t!("Действия не требуются.", "No action needed.", ja: "対応は不要です。", pt: "Nenhuma ação necessária.", zh: "无需操作。", es: "No se requiere ninguna acción.", de: "Keine Aktion erforderlich.", fr: "Aucune action requise.", tr: "İşlem gerekmiyor.", tw: "不需要執行任何動作。", ko: "필요한 작업이 없습니다.")
    };
    let hvci_restart = hvci_needs_restart(hvci_on(), hvci_running());
    let sec_boot = sys::dword(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\SecureBoot\State", "UEFISecureBootEnabled") == Some(1);
    let dev_badge = if hvci_restart || hvci_on() == Some(false) { Badge::Warn } else if sec_boot { Badge::Ok } else { Badge::None };
    let dev_sub = if hvci_restart {
        t!("Требуется перезагрузка для целостности памяти.", "Restart required for Memory integrity.", ja: "メモリ整合性の変更には再起動が必要です。", pt: "Reinicialização necessária para Integridade da memória.", zh: "内存完整性更改需要重启。", es: "Se requiere reiniciar para Integridad de memoria.", de: "Neustart für Speicherintegrität erforderlich.", fr: "Redémarrage requis pour l’intégrité de la mémoire.", tr: "Bellek bütünlüğü için yeniden başlatma gerekiyor.", tw: "記憶體完整性需要重新啟動。", ko: "메모리 무결성을 위해 다시 시작이 필요합니다.")
    } else {
        t!("Состояние и параметры аппаратной защиты.", "View status and hardware security.", ja: "ハードウェア セキュリティの状態を表示・管理します。", pt: "Ver status e segurança de hardware.", zh: "查看和管理硬件安全功能。", es: "Ver estado y seguridad de hardware.", de: "Hardware-Sicherheitsfunktionen verwalten.", fr: "Afficher et gérer la sécurité matérielle.", tr: "Donanım güvenliği özelliklerini yönetin.", tw: "檢視與管理硬體安全性功能。", ko: "하드웨어 보안 상태를 확인하고 관리합니다.")
    };
    let threats = THREATS.lock().unwrap();
    let (hist_badge, hist_sub) = match threats.as_ref() {
        Some(list) if list.is_empty() => (Badge::Ok, recent_detections_text(0)),
        Some(list) => (Badge::Warn, recent_detections_text(list.len())),
        None => (Badge::None, t!("Просмотр последних действий и рекомендаций.", "View latest protection actions.", ja: "最新の保護操作と推奨事項を表示します。", pt: "Ver as ações de proteção mais recentes.", zh: "查看最新的保护操作。", es: "Ver las últimas acciones de protección.", de: "Letzte Schutzaktionen anzeigen.", fr: "Voir les dernières actions de protection.", tr: "Son koruma işlemlerini görüntüle.", tw: "檢視最新的防護動作。", ko: "최신 보호 작업을 확인합니다.").to_string()),
    };
    let ok_sub = t!("Действия не требуются.", "No action needed.", ja: "対応は不要です。", pt: "Nenhuma ação necessária.", zh: "无需操作。", es: "No se requiere ninguna acción.", de: "Keine Aktion erforderlich.", fr: "Aucune action requise.", tr: "İşlem gerekmiyor.", tw: "不需要執行任何動作。", ko: "필요한 작업이 없습니다.");
    vec![
        CardInfo {
            title: t!("Защита от вирусов и угроз", "Virus & threat protection", ja: "ウイルスと脅威の防止", pt: "Proteção contra vírus e ameaças", zh: "病毒和威胁防护", es: "Protección contra virus y amenazas", de: "Viren- & Bedrohungsschutz", fr: "Protection contre les virus et menaces", tr: "Virüs ve tehdit koruması", tw: "病毒與威脅防護", ko: "바이러스 및 위협 방지").into(),
            sub: if av_ok { ok_sub } else { t!("Защита требует внимания.", "Action needed.", ja: "対応が必要です。", pt: "Ação necessária.", zh: "需要操作。", es: "Se requiere una acción.", de: "Aktion erforderlich.", fr: "Action requise.", tr: "İşlem gerekiyor.", tw: "需要執行動作。", ko: "조치가 필요합니다.") }.into(),
            badge: if av_ok { Badge::Ok } else { Badge::Warn },
            target: CardTarget::View(SecView::Threats),
        },
        CardInfo {
            title: t!("Защита учётных записей", "Account protection", ja: "アカウントの保護", pt: "Proteção de conta", zh: "帐户保护", es: "Protección de cuentas", de: "Kontoschutz", fr: "Protection du compte", tr: "Hesap koruması", tw: "帳戶保護", ko: "계정 보호").into(),
            sub: t!("Управление входом и защитой учётной записи.", "Manage sign-in and account security.", ja: "サインインとアカウントのセキュリティを管理します。", pt: "Gerencie o login e a segurança da conta.", zh: "管理登录和帐户安全。", es: "Administra el inicio de sesión y la cuenta.", de: "Anmeldung und Kontosicherheit verwalten.", fr: "Gérez la connexion et la sécurité du compte.", tr: "Oturum açma ve hesap güvenliğini yönetin.", tw: "管理登入與帳戶安全性。", ko: "로그인 및 계정 보안을 관리합니다.").into(),
            badge: Badge::None,
            target: CardTarget::Uri("windowsdefender://account/"),
        },
        CardInfo {
            title: t!("Брандмауэр и защита сети", "Firewall & network protection", ja: "ファイアウォールとネットワーク保護", pt: "Firewall e proteção de rede", zh: "防火墙和网络保护", es: "Firewall y protección de red", de: "Firewall & Netzwerkschutz", fr: "Pare-feu et protection réseau", tr: "Güvenlik duvarı ve ağ koruması", tw: "防火牆與網路防護", ko: "방화벽 및 네트워크 보호").into(),
            sub: if fw_ok { ok_sub } else { t!("Один или несколько профилей выключены.", "One or more profiles are off.", ja: "1 つ以上のプロファイルがオフです。", pt: "Um ou mais perfis estão desativados.", zh: "一个或多个配置文件已关闭。", es: "Uno o más perfiles están desactivados.", de: "Ein oder mehrere Profile sind aus.", fr: "Un ou plusieurs profils sont désactivés.", tr: "Bir veya daha fazla profil kapalı.", tw: "有一或多個設定檔已關閉。", ko: "하나 이상의 프로필이 꺼져 있습니다.") }.into(),
            badge: if fw_ok { Badge::Ok } else { Badge::Warn },
            target: CardTarget::View(SecView::Firewall),
        },
        CardInfo {
            title: t!("Управление приложениями и браузером", "App & browser control", ja: "アプリとブラウザー コントロール", pt: "Controle de aplicativos e navegador", zh: "应用和浏览器控制", es: "Control de aplicaciones y navegador", de: "App- & Browsersteuerung", fr: "Contrôle des applications et du navigateur", tr: "Uygulama ve tarayıcı denetimi", tw: "應用程式與瀏覽器控制", ko: "앱 및 브라우저 컨트롤").into(),
            sub: app_sub.into(),
            badge: if app_ok { Badge::Ok } else { Badge::Warn },
            target: CardTarget::View(SecView::AppBrowser),
        },
        CardInfo {
            title: t!("Безопасность устройства", "Device security", ja: "デバイス セキュリティ", pt: "Segurança do dispositivo", zh: "设备安全性", es: "Seguridad del dispositivo", de: "Gerätesicherheit", fr: "Sécurité de l’appareil", tr: "Cihaz güvenliği", tw: "裝置安全性", ko: "장치 보안").into(),
            sub: dev_sub.into(),
            badge: dev_badge,
            target: CardTarget::View(SecView::Device),
        },
        CardInfo {
            title: t!("Производительность и работоспособность", "Device performance & health", ja: "デバイスのパフォーマンスと正常性", pt: "Desempenho e integridade", zh: "设备性能和运行状况", es: "Rendimiento y estado del dispositivo", de: "Geräteleistung & -integrität", fr: "Performances et intégrité", tr: "Cihaz performansı ve sağlığı", tw: "裝置效能與健康情況", ko: "장치 성능 및 상태").into(),
            sub: t!("Проверка состояния устройства и обновлений.", "Check device health and updates.", ja: "デバイスの状態と更新プログラムを確認します。", pt: "Verifique a integridade e atualizações.", zh: "检查设备运行状况和更新。", es: "Comprueba el estado y las actualizaciones.", de: "Gerätezustand und Updates prüfen.", fr: "Vérifiez l’état et les mises à jour.", tr: "Cihaz sağlığını ve güncellemeleri kontrol edin.", tw: "檢查裝置健康情況與更新。", ko: "장치 상태 및 업데이트를 확인합니다.").into(),
            badge: Badge::None,
            target: CardTarget::Uri("windowsdefender://perfhealth/"),
        },
        CardInfo {
            title: t!("Параметры семьи", "Family options", ja: "ファミリーのオプション", pt: "Opções da família", zh: "家庭选项", es: "Opciones de familia", de: "Familienoptionen", fr: "Options de famille", tr: "Aile seçenekleri", tw: "家庭選項", ko: "가족 옵션").into(),
            sub: t!("Настройка использования устройств семьёй.", "Manage how your family uses devices.", ja: "家族のデバイス利用を管理します。", pt: "Gerencie o uso dos dispositivos da família.", zh: "管理家庭使用设备的方式。", es: "Administra el uso de dispositivos en familia.", de: "Gerätenutzung der Familie verwalten.", fr: "Gérez l’utilisation familiale des appareils.", tr: "Ailenizin cihaz kullanımını yönetin.", tw: "管理家人使用裝置的方式。", ko: "가족의 장치 사용을 관리합니다.").into(),
            badge: Badge::None,
            target: CardTarget::Uri("windowsdefender://family/"),
        },
        CardInfo {
            title: t!("Журнал защиты", "Protection history", ja: "保護の履歴", pt: "Histórico de proteção", zh: "保护历史记录", es: "Historial de protección", de: "Schutzverlauf", fr: "Historique de protection", tr: "Koruma geçmişi", tw: "保護歷程記錄", ko: "보호 기록").into(),
            sub: hist_sub,
            badge: hist_badge,
            target: CardTarget::View(SecView::History),
        },
    ]
}

const CARD_TOP: i32 = 128;
const CARD_H: i32 = 176;
const CARD_GAP: i32 = 14;

fn grid_cols(cw_logical: i32) -> usize {
    if cw_logical >= 760 { 4 } else { 2 }
}

pub(super) fn card_rect(idx: usize, cw: i32, dpi: i32, scroll: i32) -> RECT {
    let p = |v: i32| v * dpi / 96;
    let cw_l = cw * 96 / dpi.max(1);
    let cols = grid_cols(cw_l);
    let area_w = (cw - p(64)).min(p(COL_MAX)).max(p(320));
    let start_x = (cw - area_w) / 2;
    let gap = p(CARD_GAP);
    let card_w = (area_w - gap * (cols as i32 - 1)) / cols as i32;
    let card_h = p(CARD_H);
    let top0 = p(CARD_TOP - scroll);
    let (c, row) = ((idx % cols) as i32, (idx / cols) as i32);
    let left = start_x + c * (card_w + gap);
    let top = top0 + row * (card_h + gap);
    RECT { left, top, right: left + card_w, bottom: top + card_h }
}

pub(super) fn home_max_scroll(cw: i32, ch: i32, dpi: i32) -> i32 {
    let cw_l = cw * 96 / dpi.max(1);
    let ch_l = ch * 96 / dpi.max(1);
    let cols = grid_cols(cw_l);
    let rows_n = 8usize.div_ceil(cols) as i32;
    let content_h = CARD_TOP + rows_n * CARD_H + (rows_n - 1) * CARD_GAP + 28;
    (content_h - ch_l).max(0)
}

pub(super) fn card_at(cw: i32, dpi: i32, scroll: i32, x: i32, y: i32) -> Option<usize> {
    let top_clip = (ROWS_TOP - 8) * dpi / 96;
    if y < top_clip {
        return None;
    }
    (0..8).find(|&i| {
        let r = card_rect(i, cw, dpi, scroll);
        x >= r.left && x < r.right && y >= r.top && y < r.bottom
    })
}

pub(super) fn click_card(hwnd: HWND, idx: usize) -> bool {
    let list = cards();
    let Some(c) = list.get(idx) else { return false };
    match c.target {
        CardTarget::View(v) => {
            VIEW.set(v);
            true
        }
        CardTarget::Uri(uri) => {
            open_uri(hwnd, uri);
            false
        }
    }
}

unsafe fn stroke_round(dc: HDC, r: RECT, color: u32, width: f32, d: i32) {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    let mut g = null_mut();
    unsafe {
        if GdipCreateFromHDC(dc, &mut g) != Ok || g.is_null() {
            return;
        }
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let d = (d as f32).min(w).min(h).max(0.0);
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        if d > 0.5 {
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
        } else {
            GdipAddPathRectangle(path, x, y, w, h);
        }
        let mut pen = null_mut();
        let argb = 0xFF00_0000 | (color & 255) << 16 | (color & 0xFF00) | (color >> 16 & 255);
        if GdipCreatePen1(argb, width, UnitPixel, &mut pen) == Ok && !pen.is_null() {
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeletePath(path);
        GdipDeleteGraphics(g);
    }
}

thread_local! {
    static CARD_TITLE_FONT: std::cell::Cell<(i32, bool, isize)> = const { std::cell::Cell::new((0, false, 0)) };
}

fn card_title_font(dpi: i32, mono: bool) -> isize {
    CARD_TITLE_FONT.with(|cell| {
        let (d, m, f) = cell.get();
        if f != 0 && d == dpi && m == mono {
            return f;
        }
        if f != 0 {
            unsafe { DeleteObject(f as _) };
        }
        let face = winrust_common::style::ui_face();
        let nf = unsafe { CreateFontW(-((13.5 * dpi as f32 / 96.0).round() as i32), 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, wide(face).as_ptr()) as isize };
        cell.set((dpi, mono, nf));
        nf
    })
}

fn gdip_argb(color: u32) -> u32 {
    0xFF00_0000 | (color & 255) << 16 | (color & 0xFF00) | (color >> 16 & 255)
}

unsafe fn make_round_pen(color: u32, width: f32) -> *mut windows_sys::Win32::Graphics::GdiPlus::GpPen {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    let mut pen = null_mut();
    unsafe {
        if GdipCreatePen1(gdip_argb(color), width, UnitPixel, &mut pen) == Ok && !pen.is_null() {
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapRound);
            GdipSetPenLineJoin(pen, LineJoinRound);
        }
    }
    pen
}

unsafe fn fill_disc(g: *mut windows_sys::Win32::Graphics::GdiPlus::GpGraphics, cx: f32, cy: f32, rad: f32, color: u32) {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    unsafe {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        GdipAddPathArc(path, cx - rad, cy - rad, rad * 2.0, rad * 2.0, 0.0, 360.0);
        GdipClosePathFigure(path);
        let mut br = null_mut();
        if GdipCreateSolidFill(gdip_argb(color), &mut br) == Ok && !br.is_null() {
            GdipFillPath(g, br as *mut GpBrush, path);
            GdipDeleteBrush(br as *mut GpBrush);
        }
        GdipDeletePath(path);
    }
}

unsafe fn stroke_arc(g: *mut windows_sys::Win32::Graphics::GdiPlus::GpGraphics, pen: *mut windows_sys::Win32::Graphics::GdiPlus::GpPen, cx: f32, cy: f32, rad: f32, start_deg: f32, sweep_deg: f32, closed: bool) {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    unsafe {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        GdipAddPathArc(path, cx - rad, cy - rad, rad * 2.0, rad * 2.0, start_deg, sweep_deg);
        if closed {
            GdipClosePathFigure(path);
        }
        GdipDrawPath(g, pen, path);
        GdipDeletePath(path);
    }
}

unsafe fn stroke_round_box(g: *mut windows_sys::Win32::Graphics::GdiPlus::GpGraphics, pen: *mut windows_sys::Win32::Graphics::GdiPlus::GpPen, x: f32, y: f32, w: f32, h: f32, d: f32) {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    unsafe {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        let d = d.min(w).min(h).max(0.5);
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        GdipDrawPath(g, pen, path);
        GdipDeletePath(path);
    }
}

unsafe fn stroke_poly(g: *mut windows_sys::Win32::Graphics::GdiPlus::GpGraphics, pen: *mut windows_sys::Win32::Graphics::GdiPlus::GpPen, pts: &[(f32, f32)], closed: bool) {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    if pts.len() < 2 {
        return;
    }
    unsafe {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        for w in pts.windows(2) {
            GdipAddPathLine(path, w[0].0, w[0].1, w[1].0, w[1].1);
        }
        if closed {
            GdipClosePathFigure(path);
        }
        GdipDrawPath(g, pen, path);
        GdipDeletePath(path);
    }
}

/// Crisp 38x38 vector card icon on a 24x24 grid + concentric vector status badge and corner hint.
unsafe fn draw_card_art(dc: HDC, r: RECT, idx: usize, badge: Badge, is_ext: bool, dpi: i32, bg: u32, icon_color: u32, hint_color: u32) {
    use windows_sys::Win32::Graphics::GdiPlus::*;
    let mut g = null_mut();
    unsafe {
        if GdipCreateFromHDC(dc, &mut g) != Ok || g.is_null() {
            return;
        }
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);

        let s = dpi as f32 / 96.0;
        let ox = r.left as f32 + 16.0 * s;
        let oy = r.top as f32 + 16.0 * s;
        let k = (42.0 / 24.0) * s;
        let ax = |u: f32| ox + u * k;
        let ay = |v: f32| oy + v * k;

        let pen = make_round_pen(icon_color, 2.0 * s);
        if !pen.is_null() {
            match idx {
                0 => {
                    // Shield outline
                    let mut p = null_mut();
                    GdipCreatePath(FillModeAlternate, &mut p);
                    GdipAddPathLine(p, ax(12.0), ay(2.4), ax(19.6), ay(5.4));
                    GdipAddPathLine(p, ax(19.6), ay(5.4), ax(19.6), ay(11.3));
                    GdipAddPathBezier(p, ax(19.6), ay(11.3), ax(19.6), ay(16.1), ax(16.3), ay(19.5), ax(12.0), ay(21.5));
                    GdipAddPathBezier(p, ax(12.0), ay(21.5), ax(7.7), ay(19.5), ax(4.4), ay(16.1), ax(4.4), ay(11.3));
                    GdipAddPathLine(p, ax(4.4), ay(11.3), ax(4.4), ay(5.4));
                    GdipClosePathFigure(p);
                    GdipDrawPath(g, pen, p);
                    GdipDeletePath(p);
                }
                1 => {
                    // Person head + rounded shoulder capsule
                    stroke_arc(g, pen, ax(12.0), ay(7.2), 3.5 * k, 0.0, 360.0, true);
                    let mut p = null_mut();
                    GdipCreatePath(FillModeAlternate, &mut p);
                    GdipAddPathBezier(p, ax(4.8), ay(18.2), ax(4.8), ay(14.7), ax(7.7), ay(13.2), ax(12.0), ay(13.2));
                    GdipAddPathBezier(p, ax(12.0), ay(13.2), ax(16.3), ay(13.2), ax(19.2), ay(14.7), ax(19.2), ay(18.2));
                    GdipAddPathBezier(p, ax(19.2), ay(18.2), ax(19.2), ay(19.7), ax(17.8), ay(20.3), ax(12.0), ay(20.3));
                    GdipAddPathBezier(p, ax(12.0), ay(20.3), ax(6.2), ay(20.3), ax(4.8), ay(19.7), ax(4.8), ay(18.2));
                    GdipClosePathFigure(p);
                    GdipDrawPath(g, pen, p);
                    GdipDeletePath(p);
                }
                2 => {
                    // Firewall radio tower & symmetric waves
                    fill_disc(g, ax(12.0), ay(10.5), 1.55 * k, icon_color);
                    stroke_poly(g, pen, &[(ax(12.0), ay(12.3)), (ax(12.0), ay(20.6))], false);
                    stroke_arc(g, pen, ax(12.0), ay(10.5), 4.6 * k, 138.0, 84.0, false);
                    stroke_arc(g, pen, ax(12.0), ay(10.5), 4.6 * k, -42.0, 84.0, false);
                    stroke_arc(g, pen, ax(12.0), ay(10.5), 8.2 * k, 138.0, 84.0, false);
                    stroke_arc(g, pen, ax(12.0), ay(10.5), 8.2 * k, -42.0, 84.0, false);
                }
                3 => {
                    // App & browser window
                    stroke_round_box(g, pen, ax(3.4), ay(3.8), 17.2 * k, 16.4 * k, 4.8 * k);
                    stroke_poly(g, pen, &[(ax(3.6), ay(8.8)), (ax(20.4), ay(8.8))], false);
                }
                4 => {
                    // Laptop
                    stroke_round_box(g, pen, ax(4.0), ay(5.0), 16.0 * k, 10.8 * k, 3.0 * k);
                    stroke_poly(g, pen, &[(ax(2.0), ay(19.0)), (ax(22.0), ay(19.0))], false);
                }
                5 => {
                    // Heart + ECG pulse
                    let mut top_h = null_mut();
                    GdipCreatePath(FillModeAlternate, &mut top_h);
                    GdipAddPathBezier(top_h, ax(3.8), ay(9.8), ax(3.4), ay(6.0), ax(7.8), ay(3.6), ax(12.0), ay(7.0));
                    GdipAddPathBezier(top_h, ax(12.0), ay(7.0), ax(16.2), ay(3.6), ax(20.6), ay(6.0), ax(20.2), ay(9.8));
                    GdipAddPathBezier(top_h, ax(20.2), ay(9.8), ax(20.0), ay(11.0), ax(19.6), ay(11.8), ax(19.2), ay(12.2));
                    GdipDrawPath(g, pen, top_h);
                    GdipDeletePath(top_h);

                    let mut bot_h = null_mut();
                    GdipCreatePath(FillModeAlternate, &mut bot_h);
                    GdipAddPathBezier(bot_h, ax(5.4), ay(14.2), ax(7.2), ay(16.4), ax(9.6), ay(18.4), ax(12.0), ay(20.3));
                    GdipAddPathBezier(bot_h, ax(12.0), ay(20.3), ax(14.4), ay(18.4), ax(16.8), ay(16.4), ax(18.6), ay(14.2));
                    GdipDrawPath(g, pen, bot_h);
                    GdipDeletePath(bot_h);

                    stroke_poly(g, pen, &[
                        (ax(3.0), ay(12.2)),
                        (ax(8.3), ay(12.2)),
                        (ax(10.1), ay(8.8)),
                        (ax(12.3), ay(15.6)),
                        (ax(14.1), ay(12.2)),
                        (ax(19.2), ay(12.2)),
                    ], false);
                }
                6 => {
                    // Family group (triangular 3-person cluster: back-left, back-right, front-center)
                    stroke_arc(g, pen, ax(7.2), ay(5.8), 2.1 * k, 0.0, 360.0, true);
                    let mut pl = null_mut();
                    GdipCreatePath(FillModeAlternate, &mut pl);
                    GdipAddPathBezier(pl, ax(5.8), ay(14.0), ax(3.4), ay(14.0), ax(2.8), ay(13.2), ax(2.8), ay(12.2));
                    GdipAddPathBezier(pl, ax(2.8), ay(12.2), ax(2.8), ay(10.3), ax(4.6), ay(9.4), ax(7.2), ay(9.4));
                    GdipAddPathBezier(pl, ax(7.2), ay(9.4), ax(8.0), ay(9.4), ax(8.7), ay(9.5), ax(9.2), ay(9.8));
                    GdipDrawPath(g, pen, pl);
                    GdipDeletePath(pl);

                    stroke_arc(g, pen, ax(17.0), ay(7.6), 2.2 * k, 0.0, 360.0, true);
                    let mut pr = null_mut();
                    GdipCreatePath(FillModeAlternate, &mut pr);
                    GdipAddPathBezier(pr, ax(14.8), ay(11.6), ax(15.5), ay(11.3), ax(16.2), ay(11.2), ax(17.0), ay(11.2));
                    GdipAddPathBezier(pr, ax(17.0), ay(11.2), ax(19.6), ay(11.2), ax(21.2), ay(12.3), ax(21.2), ay(14.5));
                    GdipAddPathBezier(pr, ax(21.2), ay(14.5), ax(21.2), ay(15.5), ax(20.2), ay(15.9), ax(17.4), ay(15.9));
                    GdipDrawPath(g, pen, pr);
                    GdipDeletePath(pr);

                    stroke_arc(g, pen, ax(11.2), ay(11.8), 2.5 * k, 0.0, 360.0, true);
                    let mut pf = null_mut();
                    GdipCreatePath(FillModeAlternate, &mut pf);
                    GdipAddPathBezier(pf, ax(6.0), ay(19.2), ax(6.0), ay(16.6), ax(8.1), ay(15.5), ax(11.2), ay(15.5));
                    GdipAddPathBezier(pf, ax(11.2), ay(15.5), ax(14.3), ay(15.5), ax(16.4), ay(16.6), ax(16.4), ay(19.2));
                    GdipAddPathBezier(pf, ax(16.4), ay(19.2), ax(16.4), ay(20.2), ax(15.2), ay(20.6), ax(11.2), ay(20.6));
                    GdipAddPathBezier(pf, ax(11.2), ay(20.6), ax(7.2), ay(20.6), ax(6.0), ay(20.2), ax(6.0), ay(19.2));
                    GdipClosePathFigure(pf);
                    GdipDrawPath(g, pen, pf);
                    GdipDeletePath(pf);
                }
                _ => {
                    // Protection history (counter-clockwise arrow + clock hands)
                    stroke_arc(g, pen, ax(12.4), ay(12.2), 7.8 * k, 206.0, 304.0, false);
                    stroke_poly(g, pen, &[(ax(5.4), ay(4.5)), (ax(5.4), ay(8.8)), (ax(9.7), ay(8.8))], false);
                    stroke_poly(g, pen, &[(ax(12.4), ay(7.8)), (ax(12.4), ay(12.2)), (ax(15.6), ay(14.0))], false);
                }
            }
            GdipDeletePen(pen);
        }

        // Status badge (16x16 logical px vs 42x42 icon) snapped to pixel grid for dead-center symmetry
        let cx = (r.left as f32 + 50.0 * s).round();
        let cy = (r.top as f32 + 50.0 * s).round();
        let badge_r = (8.0 * s).round();
        let ring_r = badge_r + (2.2 * s).round().max(2.0);
        match badge {
            Badge::Ok => {
                fill_disc(g, cx, cy, ring_r, bg);
                fill_disc(g, cx, cy, badge_r, rgb(46, 176, 67));
                let wpen = make_round_pen(rgb(255, 255, 255), 1.85 * s);
                if !wpen.is_null() {
                    stroke_poly(g, wpen, &[
                        (cx - 3.1 * s, cy + 0.1 * s),
                        (cx - 0.8 * s, cy + 2.4 * s),
                        (cx + 3.3 * s, cy - 2.1 * s),
                    ], false);
                    GdipDeletePen(wpen);
                }
            }
            Badge::Warn => {
                fill_disc(g, cx, cy, ring_r, bg);
                fill_disc(g, cx, cy, badge_r, rgb(240, 180, 16));
                let dpen = make_round_pen(rgb(20, 20, 20), 1.85 * s);
                if !dpen.is_null() {
                    stroke_poly(g, dpen, &[(cx, cy - 3.65 * s), (cx, cy + 0.05 * s)], false);
                    GdipDeletePen(dpen);
                }
                fill_disc(g, cx, cy + 2.95 * s, 1.0 * s, rgb(20, 20, 20));
            }
            Badge::None => {}
        }

        // Bottom-right corner vector hint (chevron `>` or open-external `↗`)
        let hx = (r.right as f32 - 19.0 * s).round();
        let hy = (r.bottom as f32 - 18.0 * s).round();
        let hpen = make_round_pen(hint_color, 1.55 * s);
        if !hpen.is_null() {
            if is_ext {
                stroke_poly(g, hpen, &[
                    (hx - 0.8 * s, hy - 4.5 * s),
                    (hx - 4.8 * s, hy - 4.5 * s),
                    (hx - 4.8 * s, hy + 4.8 * s),
                    (hx + 4.5 * s, hy + 4.8 * s),
                    (hx + 4.5 * s, hy + 0.8 * s),
                ], false);
                stroke_poly(g, hpen, &[(hx - 0.4 * s, hy + 0.4 * s), (hx + 4.8 * s, hy - 4.8 * s)], false);
                stroke_poly(g, hpen, &[
                    (hx + 1.0 * s, hy - 4.8 * s),
                    (hx + 4.8 * s, hy - 4.8 * s),
                    (hx + 4.8 * s, hy - 1.0 * s),
                ], false);
            } else {
                stroke_poly(g, hpen, &[
                    (hx - 2.2 * s, hy - 4.4 * s),
                    (hx + 2.2 * s, hy),
                    (hx - 2.2 * s, hy + 4.4 * s),
                ], false);
            }
            GdipDeletePen(hpen);
        }

        GdipDeleteGraphics(g);
    }
}

pub(super) unsafe fn paint_home(dc: HDC, a: &App, t: &Theme, cw: i32, ch: i32) {
    let p = |v: i32| v * a.dpi / 96;
    let rd = |v: i32| if t.square { 0 } else { p(v) };
    let [_body, title, _icon, small, _section, icon_s] = a.fonts;
    let card_title = card_title_font(a.dpi, a.mono);
    let (cl, cr) = col(cw, a.dpi);
    let lit = home::FX.with_borrow_mut(|f| f.back());
    let b = home::back_rect(cw, a.dpi);
    unsafe {
        shape(dc, b, mix(t.card, t.fg, 0.12 * lit), rd(40));
        let nudge = (p(3) as f32 * lit) as i32;
        text(dc, icon_s, "\u{E72B}", RECT { left: b.left - nudge, right: b.right - nudge, ..b }, t.fg, DT_CENTER);
        let (ix, iy, is) = title_icon(cw, a.dpi);
        let whole = home::FX.with_borrow_mut(|f| f.morph()).map_or(1.0, |(_, k, _)| ((k - 0.6) / 0.4).max(0.0));
        home::icon(dc, SECURITY_PAGE, ix, iy, is, whole, 0.0, t.square.then_some(t.accent));
        text(dc, title, &page_title(), RECT { left: cl + p(100), top: p(18), right: cr, bottom: p(66) }, t.fg, DT_LEFT);
        let sub = t!("Состояние безопасности и работоспособности устройства.", "See what's happening with the security and health of your device.", ja: "デバイスのセキュリティと正常性の状態を確認できます。", pt: "Veja a segurança e integridade do seu dispositivo.", zh: "查看设备的安全性和运行状况。", es: "Consulta la seguridad y el estado de tu dispositivo.", de: "Sicherheits- und Integritätsstatus Ihres Geräts.", fr: "Consultez la sécurité et l’état de votre appareil.", tr: "Cihazınızın güvenlik ve sağlık durumunu görün.", tw: "查看裝置的安全性與健康情況。", ko: "장치의 보안 및 상태를 확인하세요.");
        text(dc, small, sub, RECT { left: cl, top: p(78), right: cr, bottom: p(106) }, t.dim, DT_LEFT);

        let saved = SaveDC(dc);
        IntersectClipRect(dc, 0, p(114), cw, ch);
        let glyph_blue = if winrust_common::style::style().light() { rgb(0, 120, 212) } else { rgb(76, 194, 255) };
        let card_idle = mix(t.card, t.fg, 0.018);
        let card_hot = mix(t.card, t.fg, 0.065);
        let border_idle = mix(t.card, t.fg, 0.095);
        let sub_fg = mix(t.dim, t.fg, 0.12);
        let hint_idle = mix(t.dim, t.fg, 0.48);
        let list = cards();
        for (i, c) in list.iter().enumerate() {
            let r = card_rect(i, cw, a.dpi, a.scroll);
            let hot = a.hover == Some(i);
            let bg = if hot { card_hot } else { card_idle };
            let border = if hot { t.accent } else { border_idle };
            shape(dc, r, bg, rd(22));
            stroke_round(dc, r, border, if hot { 1.5 } else { 1.0 }, rd(22));

            draw_card_art(dc, r, i, c.badge, matches!(c.target, CardTarget::Uri(_)), a.dpi, bg, glyph_blue, if hot { t.accent } else { hint_idle });

            // Title (13.5px Semibold, fixed 2-line slot so every subtitle aligns horizontally across the row)
            let mut tr = RECT { left: r.left + p(16), top: r.top + p(70), right: r.right - p(14), bottom: r.top + p(113) };
            SelectObject(dc, card_title as _);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(dc, t.fg);
            DrawTextW(dc, wide(&c.title).as_ptr(), -1, &mut tr, DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS);

            // Subtitle (aligned baseline across row, wrapped cleanly)
            let mut sr = RECT { left: r.left + p(16), top: r.top + p(115), right: r.right - p(28), bottom: r.bottom - p(16) };
            SelectObject(dc, small as _);
            SetTextColor(dc, sub_fg);
            DrawTextW(dc, wide(&c.sub).as_ptr(), -1, &mut sr, DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS);
        }
        RestoreDC(dc, saved);
    }
}

// ---------- Sub-page rows ----------

fn on_label(x: bool) -> String {
    if x {
        t!("Вкл.", "On", ja: "オン", pt: "Ativado", zh: "开", es: "Activado", de: "Ein", fr: "Activé", tr: "Açık", tw: "開啟", ko: "켜짐")
    } else {
        t!("Выкл.", "Off", ja: "オフ", pt: "Desativado", zh: "关", es: "Desactivado", de: "Aus", fr: "Désactivé", tr: "Kapalı", tw: "關閉", ko: "꺼짐")
    }.into()
}

pub(super) fn rows() -> Vec<Row> {
    let def_opt = def_snapshot();
    if def_opt.is_none() {
        read_defender();
    }
    let def = def_opt.unwrap_or_default();
    let open_win = t!("В Безопасности Windows", "In Windows Security", ja: "Windows セキュリティで", pt: "No Segurança do Windows", zh: "在 Windows 安全中心", es: "En Seguridad de Windows", de: "In Windows-Sicherheit", fr: "Dans Sécurité Windows", tr: "Windows Güvenliği'nde", tw: "在 Windows 安全性中", ko: "Windows 보안에서");
    let unknown = t!("Неизвестно", "Unknown", ja: "不明", pt: "Desconhecido", zh: "未知", es: "Desconocido", de: "Unbekannt", fr: "Inconnu", tr: "Bilinmiyor", tw: "未知", ko: "알 수 없음");

    match VIEW.get() {
        SecView::Home => vec![],
        SecView::Threats => {
            let realtime_off = sys::dword(HKEY_LOCAL_MACHINE, &format!(r"{DEFENDER}\Real-Time Protection"), "DisableRealtimeMonitoring") == Some(1);
            let version = def.version.clone()
                .or_else(|| sys::string(HKEY_LOCAL_MACHINE, &format!(r"{DEFENDER}\Signature Updates"), "AVSignatureVersion"))
                .unwrap_or_else(|| unknown.into());
            let busy = |idle: &str| if BUSY.load(SeqCst) { t!("Выполняется…", "Working…", ja: "実行中…", pt: "Em andamento…", zh: "正在进行…", es: "En curso…", de: "Läuft …", fr: "En cours…", tr: "Sürüyor…", tw: "進行中…", ko: "진행 중…").to_string() } else { idle.to_string() };
            let tamper_tag = t!("Защита от подделки", "Tamper Protection", ja: "改ざん防止", pt: "Proteção contra violação", zh: "篡改防护", es: "Protección contra alteraciones", de: "Manipulationsschutz", fr: "Protection contre les falsifications", tr: "Kurcalama koruması", tw: "竄改防護", ko: "변조 방지");
            let mp_val = |v: Option<bool>| match (v, def.tamper) {
                (Some(x), true) => format!("{}  ·  {tamper_tag}", on_label(x)),
                (Some(x), false) => on_label(x),
                (None, _) => unknown.into(),
            };
            let maps_val = match (def.maps, def.tamper) {
                (Some(0), true) => format!("{}  ·  {tamper_tag}", on_label(false)),
                (Some(0), false) => on_label(false),
                (Some(_), true) => format!("{}  ·  {tamper_tag}", on_label(true)),
                (Some(1), false) => t!("Базовая", "Basic", ja: "基本", pt: "Básica", zh: "基本", es: "Básica", de: "Einfach", fr: "De base", tr: "Temel", tw: "基本", ko: "기본").into(),
                (Some(_), false) => t!("Расширенная", "Advanced", ja: "詳細", pt: "Avançada", zh: "高级", es: "Avanzada", de: "Erweitert", fr: "Avancée", tr: "Gelişmiş", tw: "進階", ko: "고급").into(),
                (None, _) => unknown.into(),
            };
            let samples_val = match (def.samples, def.tamper) {
                (Some(2), true) => format!("{}  ·  {tamper_tag}", on_label(false)),
                (Some(2), false) => on_label(false),
                (Some(0), false) => t!("Всегда спрашивать", "Always prompt", ja: "常に確認", pt: "Sempre perguntar", zh: "始终提示", es: "Preguntar siempre", de: "Immer fragen", fr: "Toujours demander", tr: "Her zaman sor", tw: "一律提示", ko: "항상 묻기").into(),
                (Some(_), true) => format!("{}  ·  {tamper_tag}", on_label(true)),
                (Some(_), false) => on_label(true),
                (None, _) => unknown.into(),
            };
            let rt_val = if def.available { mp_val(def.realtime) } else { on_label(!realtime_off) };
            let mut rows = vec![
                Row::Header(t!("Защита", "Protection", ja: "保護", pt: "Proteção", zh: "保护", es: "Protección", de: "Schutz", fr: "Protection", tr: "Koruma", tw: "保護", ko: "보호").into()),
                Row::Info(t!("Антивирус", "Antivirus", ja: "ウイルス対策", pt: "Antivírus", zh: "防病毒", es: "Antivirus", de: "Virenschutz", fr: "Antivirus", tr: "Virüsten koruma", tw: "防毒", ko: "바이러스 백신").into(), health(4)),
                Row::Info(t!("Версия вирусных баз", "Virus definitions", ja: "ウイルス定義", pt: "Definições de vírus", zh: "病毒定义版本", es: "Definiciones de virus", de: "Virendefinitionen", fr: "Définitions de virus", tr: "Virüs tanımları", tw: "病毒定義", ko: "바이러스 정의").into(), version),
                Row::Item(t!("Защита от подделки", "Tamper Protection", ja: "改ざん防止", pt: "Proteção contra violação", zh: "篡改防护", es: "Protección contra alteraciones", de: "Manipulationsschutz", fr: "Protection contre les falsifications", tr: "Kurcalama koruması", tw: "竄改防護", ko: "변조 방지").into(), if def.available { format!("{}  ·  {open_win}", on_label(def.tamper)) } else { open_win.into() }, Cmd::DefenderUri("windowsdefender://threatsettings/")),
                Row::Item(t!("Защита в реальном времени", "Real-time protection", ja: "リアルタイム保護", pt: "Proteção em tempo real", zh: "实时保护", es: "Protección en tiempo real", de: "Echtzeitschutz", fr: "Protection en temps réel", tr: "Gerçek zamanlı koruma", tw: "即時保護", ko: "실시간 보호").into(), rt_val, Cmd::SecToggle("realtime")),
                Row::Item(t!("Облачная защита", "Cloud-delivered protection", ja: "クラウド提供の保護", pt: "Proteção fornecida pela nuvem", zh: "云提供的保护", es: "Protección en la nube", de: "Cloudbasierter Schutz", fr: "Protection dans le cloud", tr: "Bulut tabanlı koruma", tw: "雲端提供的保護", ko: "클라우드 전송 보호").into(), maps_val, Cmd::SecToggle("maps")),
                Row::Item(t!("Автоматическая отправка образцов", "Automatic sample submission", ja: "サンプルの自動送信", pt: "Envio automático de amostras", zh: "自动提交样本", es: "Envío automático de muestras", de: "Automatische Übermittlung von Beispielen", fr: "Envoi automatique d’échantillons", tr: "Otomatik örnek gönderimi", tw: "自動提交範例", ko: "자동 샘플 전송").into(), samples_val, Cmd::SecToggle("samples")),
                Row::Item(t!("Мониторинг поведения", "Behavior monitoring", ja: "動作監視", pt: "Monitoramento de comportamento", zh: "行为监控", es: "Supervisión de comportamiento", de: "Verhaltensüberwachung", fr: "Surveillance comportementale", tr: "Davranış izleme", tw: "行為監視", ko: "동작 모니터링").into(), mp_val(def.behavior), Cmd::SecToggle("behavior")),
                Row::Item(t!("Проверка загружаемых файлов", "Scan downloaded files (IOAV)", ja: "ダウンロード ファイルのスキャン", pt: "Verificar arquivos baixados", zh: "扫描下载的文件", es: "Examinar archivos descargados", de: "Downloads prüfen (IOAV)", fr: "Analyser les fichiers téléchargés", tr: "İndirilen dosyaları tara", tw: "掃描下載的檔案", ko: "다운로드한 파일 검사").into(), mp_val(def.ioav), Cmd::SecToggle("ioav")),
                Row::Item(t!("Проверка скриптов", "Script scanning", ja: "スクリプトのスキャン", pt: "Verificação de scripts", zh: "脚本扫描", es: "Análisis de scripts", de: "Skriptprüfung", fr: "Analyse des scripts", tr: "Betik taraması", tw: "指令碼掃描", ko: "스크립트 검사").into(), mp_val(def.script), Cmd::SecToggle("script")),

                Row::Header(t!("Действия", "Actions", ja: "操作", pt: "Ações", zh: "操作", es: "Acciones", de: "Aktionen", fr: "Actions", tr: "İşlemler", tw: "動作", ko: "작업").into()),
                Row::Item(t!("Быстрая проверка", "Quick scan", ja: "クイック スキャン", pt: "Verificação rápida", zh: "快速扫描", es: "Examen rápido", de: "Schnellüberprüfung", fr: "Analyse rapide", tr: "Hızlı tarama", tw: "快速掃描", ko: "빠른 검사").into(), busy(""), Cmd::Defender(&["-Scan", "-ScanType", "1"])),
                Row::Item(t!("Полная проверка", "Full scan", ja: "フル スキャン", pt: "Verificação completa", zh: "全面扫描", es: "Examen completo", de: "Vollständige Überprüfung", fr: "Analyse complète", tr: "Tam tarama", tw: "完整掃描", ko: "전체 검사").into(), busy(t!("Может идти часами", "Can take hours", ja: "数時間かかることがあります", pt: "Pode levar horas", zh: "可能需要数小时", es: "Puede tardar horas", de: "Kann Stunden dauern", fr: "Peut durer des heures", tr: "Saatler sürebilir", tw: "可能需要數小時", ko: "몇 시간이 걸릴 수 있음")), Cmd::Defender(&["-Scan", "-ScanType", "2"])),
                Row::Item(t!("Проверить папку…", "Scan a folder…", ja: "フォルダーをスキャン…", pt: "Verificar uma pasta…", zh: "扫描文件夹…", es: "Examinar una carpeta…", de: "Ordner überprüfen …", fr: "Analyser un dossier…", tr: "Klasör tara…", tw: "掃描資料夾…", ko: "폴더 검사…").into(), busy(""), Cmd::ScanFolder),
                Row::Item(t!("Обновить вирусные базы", "Update virus definitions", ja: "ウイルス定義を更新", pt: "Atualizar definições de vírus", zh: "更新病毒定义", es: "Actualizar definiciones de virus", de: "Virendefinitionen aktualisieren", fr: "Mettre à jour les définitions", tr: "Virüs tanımlarını güncelle", tw: "更新病毒定義", ko: "바이러스 정의 업데이트").into(), busy(""), Cmd::Defender(&["-SignatureUpdate"])),

                Row::Header(t!("Защита от программ-вымогателей и исключения", "Ransomware & exclusions", ja: "ランサムウェア対策と除外", pt: "Ransomware e exclusões", zh: "勒索软件防护和排除项", es: "Ransomware y exclusiones", de: "Ransomware & Ausschlüsse", fr: "Rançongiciels et exclusions", tr: "Fidye yazılımı ve dışlamalar", tw: "勒索軟體與排除項目", ko: "랜섬웨어 및 제외").into()),
                Row::Switch(t!("Контролируемый доступ к папкам", "Controlled folder access", ja: "コントロールされたフォルダー アクセス", pt: "Acesso controlado a pastas", zh: "受控文件夹访问", es: "Acceso controlado a carpetas", de: "Überwachter Ordnerzugriff", fr: "Accès contrôlé aux dossiers", tr: "Denetimli klasör erişimi", tw: "受控資料夾存取", ko: "제어된 폴더 액세스").into(), cfa_on, Op::Cfa),
                Row::Item(t!("Добавить папку в исключения…", "Add folder exclusion…", ja: "除外フォルダーを追加…", pt: "Adicionar pasta às exclusões…", zh: "添加文件夹排除项…", es: "Añadir carpeta a exclusiones…", de: "Ordnerausschluss hinzufügen …", fr: "Ajouter une exclusion de dossier…", tr: "Klasör dışlaması ekle…", tw: "新增資料夾排除項目…", ko: "폴더 제외 추가…").into(), String::new(), Cmd::AddExclusion),
            ];
            match &def.exclusions {
                Some(list) if list.is_empty() => rows.push(Row::Info(t!("Исключений нет", "No folder exclusions", ja: "除外フォルダーはありません", pt: "Sem exclusões de pasta", zh: "无文件夹排除项", es: "Sin exclusiones de carpeta", de: "Keine Ordnerausschlüsse", fr: "Aucune exclusion de dossier", tr: "Klasör dışlaması yok", tw: "沒有資料夾排除項目", ko: "폴더 제외 항목 없음").into(), String::new())),
                Some(list) => {
                    for p in list.iter().take(12) {
                        rows.push(Row::Item(p.clone(), t!("Удалить", "Remove", ja: "削除", pt: "Remover", zh: "移除", es: "Quitar", de: "Entfernen", fr: "Supprimer", tr: "Kaldır", tw: "移除", ko: "제거").into(), Cmd::RemoveExclusion(p.clone())));
                    }
                }
                None if def.available && !is_admin() => {
                    rows.push(Row::Info(t!("Список исключений", "Saved exclusions", ja: "保存済みの除外", pt: "Exclusões salvas", zh: "已保存的排除项", es: "Exclusiones guardadas", de: "Gespeicherte Ausschlüsse", fr: "Exclusions enregistrées", tr: "Kayıtlı dışlamalar", tw: "已儲存的排除項目", ko: "저장된 제외 항목").into(), t!("Нужны права администратора", "Administrator required", ja: "管理者権限が必要です", pt: "Requer administrador", zh: "需要管理员权限", es: "Requiere administrador", de: "Administrator erforderlich", fr: "Administrateur requis", tr: "Yönetici gerekiyor", tw: "需要系統管理員權限", ko: "관리자 권한 필요").into()));
                }
                None => {}
            }
            rows.push(Row::Item(t!("Управление исключениями…", "Manage exclusions…", ja: "除外の管理…", pt: "Gerenciar exclusões…", zh: "管理排除项…", es: "Administrar exclusiones…", de: "Ausschlüsse verwalten …", fr: "Gérer les exclusions…", tr: "Dışlamaları yönet…", tw: "管理排除項目…", ko: "제외 관리…").into(), open_win.into(), Cmd::DefenderUri("windowsdefender://exclusions/")));
            rows.push(Row::Item(t!("Защита от вымогателей…", "Ransomware protection…", ja: "ランサムウェアの防止…", pt: "Proteção contra ransomware…", zh: "勒索软件防护…", es: "Protección contra ransomware…", de: "Ransomware-Schutz …", fr: "Protection contre les rançongiciels…", tr: "Fidye yazılımı koruması…", tw: "勒索軟體防護…", ko: "랜섬웨어 방지…").into(), open_win.into(), Cmd::DefenderUri("windowsdefender://ransomwareprotection/")));
            rows
        }
        SecView::Firewall => vec![
            Row::Header(t!("Профили сети", "Network profiles", ja: "ネットワーク プロファイル", pt: "Perfis de rede", zh: "网络配置文件", es: "Perfiles de red", de: "Netzwerkprofile", fr: "Profils réseau", tr: "Ağ profilleri", tw: "網路設定檔", ko: "네트워크 프로필").into()),
            Row::Info(t!("Состояние", "Status", ja: "状態", pt: "Status", zh: "状态", es: "Estado", de: "Status", fr: "État", tr: "Durum", tw: "狀態", ko: "상태").into(), health(1)),
            Row::Switch(t!("Сеть домена", "Domain network", ja: "ドメイン ネットワーク", pt: "Rede de domínio", zh: "域网络", es: "Red de dominio", de: "Domänennetzwerk", fr: "Réseau de domaine", tr: "Etki alanı ağı", tw: "網域網路", ko: "도메인 네트워크").into(), fw_domain, Op::FwDomain),
            Row::Switch(t!("Частная сеть", "Private network", ja: "プライベート ネットワーク", pt: "Rede privada", zh: "专用网络", es: "Red privada", de: "Privates Netzwerk", fr: "Réseau privé", tr: "Özel ağ", tw: "私人網路", ko: "개인 네트워크").into(), fw_private, Op::FwPrivate),
            Row::Switch(t!("Общедоступная сеть", "Public network", ja: "パブリック ネットワーク", pt: "Rede pública", zh: "公用网络", es: "Red pública", de: "Öffentliches Netzwerk", fr: "Réseau public", tr: "Ortak ağ", tw: "公用網路", ko: "공용 네트워크").into(), fw_public, Op::FwPublic),
            Row::Header(t!("Дополнительно", "More options", ja: "詳細オプション", pt: "Mais opções", zh: "更多选项", es: "Más opciones", de: "Weitere Optionen", fr: "Plus d’options", tr: "Diğer seçenekler", tw: "更多選項", ko: "추가 옵션").into()),
            Row::Item(t!("Параметры брандмауэра…", "Firewall settings…", ja: "ファイアウォール設定…", pt: "Configurações do firewall…", zh: "防火墙设置…", es: "Configuración del firewall…", de: "Firewalleinstellungen …", fr: "Paramètres du pare-feu…", tr: "Güvenlik duvarı ayarları…", tw: "防火牆設定…", ko: "방화벽 설정…").into(), open_win.into(), Cmd::DefenderUri("windowsdefender://network/")),
        ],
        SecView::AppBrowser => vec![
            Row::Header(t!("Репутация и защита от нежелательных программ", "Reputation-based protection", ja: "評価ベースの保護", pt: "Proteção baseada em reputação", zh: "基于声誉的保护", es: "Protección basada en reputación", de: "Reputationsbasierter Schutz", fr: "Protection basée sur la réputation", tr: "İtibar tabanlı koruma", tw: "信譽評等式防護", ko: "평판 기반 보호").into()),
            Row::Switch(t!("SmartScreen (приложения и файлы)", "SmartScreen (apps and files)", ja: "SmartScreen (アプリとファイル)", pt: "SmartScreen (aplicativos e arquivos)", zh: "SmartScreen（应用和文件）", es: "SmartScreen (aplicaciones y archivos)", de: "SmartScreen (Apps & Dateien)", fr: "SmartScreen (applications et fichiers)", tr: "SmartScreen (uygulamalar ve dosyalar)", tw: "SmartScreen（應用程式與檔案）", ko: "SmartScreen(앱 및 파일)").into(), smartscreen_on, Op::SmartScreen),
            Row::Switch(t!("Блокировка нежелательных приложений (PUA)", "Block potentially unwanted apps (PUA)", ja: "望ましくない可能性のあるアプリ (PUA)", pt: "Bloquear apps potencialmente indesejados (PUA)", zh: "阻止潜在不需要的应用 (PUA)", es: "Bloquear apps no deseadas (PUA)", de: "Unerwünschte Apps blockieren (PUA)", fr: "Bloquer les applications indésirables (PUA)", tr: "İstenmeyebilecek uygulamaları engelle (PUA)", tw: "封鎖潛在不需要的應用程式 (PUA)", ko: "사용자 동의 없이 설치되는 앱 차단(PUA)").into(), pua_on, Op::Pua),
            Row::Switch("SmartScreen (Microsoft Edge)".into(), edge_smartscreen_on, Op::EdgeSmartScreen),
            Row::Switch("SmartScreen PUA (Microsoft Edge)".into(), edge_pua_on, Op::EdgePua),
            Row::Header(t!("Дополнительно", "More options", ja: "詳細オプション", pt: "Mais opções", zh: "更多选项", es: "Más opciones", de: "Weitere Optionen", fr: "Plus d’options", tr: "Diğer seçenekler", tw: "更多選項", ko: "추가 옵션").into()),
            Row::Item(t!("Интеллектуальное управление приложениями…", "Smart App Control…", ja: "スマート アプリ コントロール…", pt: "Controle Inteligente de Aplicativos…", zh: "智能应用控制…", es: "Control inteligente de aplicaciones…", de: "Intelligente App-Steuerung …", fr: "Contrôle intelligent des applications…", tr: "Akıllı Uygulama Denetimi…", tw: "智慧應用程式控制…", ko: "스마트 앱 제어…").into(), open_win.into(), Cmd::DefenderUri("windowsdefender://smartapp/")),
            Row::Item(t!("Защита от эксплойтов…", "Exploit protection…", ja: "エクスプロイト保護…", pt: "Proteção contra explorações…", zh: "漏洞利用防护…", es: "Protección contra vulnerabilidades…", de: "Exploit-Schutz …", fr: "Protection contre les exploits…", tr: "Açık koruması…", tw: "弱點防護…", ko: "악용 방지…").into(), open_win.into(), Cmd::DefenderUri("windowsdefender://exploitprotection/")),
            Row::Item(t!("Репутация и браузер…", "Reputation-based protection…", ja: "評価ベースの保護…", pt: "Proteção baseada em reputação…", zh: "基于声誉的保护…", es: "Protección basada en reputación…", de: "Reputationsbasierter Schutz …", fr: "Protection basée sur la réputation…", tr: "İtibar tabanlı koruma…", tw: "信譽評等式防護…", ko: "평판 기반 보호…").into(), open_win.into(), Cmd::DefenderUri("windowsdefender://smartscreenpua/")),
        ],
        SecView::Device => {
            let needs_restart = hvci_needs_restart(hvci_on(), hvci_running());
            let hvci_label = if needs_restart {
                t!("Целостность памяти (нужна перезагрузка)", "Memory integrity (restart required)", ja: "メモリ整合性 (要再起動)", pt: "Integridade da memória (requer reinício)", zh: "内存完整性（需要重启）", es: "Integridad de memoria (requiere reinicio)", de: "Speicherintegrität (Neustart erforderlich)", fr: "Intégrité de la mémoire (redémarrage requis)", tr: "Bellek bütünlüğü (yeniden başlatma gerekir)", tw: "記憶體完整性（需要重新啟動）", ko: "메모리 무결성(다시 시작 필요)")
            } else {
                t!("Целостность памяти", "Memory integrity", ja: "メモリ整合性", pt: "Integridade da memória", zh: "内存完整性", es: "Integridad de memoria", de: "Speicherintegrität", fr: "Intégrité de la mémoire", tr: "Bellek bütünlüğü", tw: "記憶體完整性", ko: "메모리 무결성")
            };
            let lsa = sys::dword(HKEY_LOCAL_MACHINE, LSA_KEY, "RunAsPPL").is_some_and(|v| v != 0);
            let sec_boot = sys::dword(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\SecureBoot\State", "UEFISecureBootEnabled") == Some(1);
            vec![
                Row::Header(t!("Изоляция ядра", "Core isolation", ja: "コア分離", pt: "Isolamento de núcleo", zh: "内核隔离", es: "Aislamiento del núcleo", de: "Kernisolierung", fr: "Isolation du noyau", tr: "Çekirdek yalıtımı", tw: "核心隔離", ko: "코어 격리").into()),
                Row::Switch(hvci_label.into(), hvci_on, Op::MemoryIntegrity),
                Row::Info(t!("Защита LSA", "LSA protection", ja: "LSA 保護", pt: "Proteção LSA", zh: "LSA 保护", es: "Protección LSA", de: "LSA-Schutz", fr: "Protection LSA", tr: "LSA koruması", tw: "LSA 保護", ko: "LSA 보호").into(), on_label(lsa)),
                Row::Header(t!("Аппаратная защита", "Hardware security", ja: "ハードウェア セキュリティ", pt: "Segurança de hardware", zh: "硬件安全", es: "Seguridad de hardware", de: "Hardware-Sicherheit", fr: "Sécurité matérielle", tr: "Donanım güvenliği", tw: "硬體安全性", ko: "하드웨어 보안").into()),
                Row::Info(t!("Безопасная загрузка", "Secure Boot", ja: "セキュア ブート", pt: "Inicialização segura", zh: "安全启动", es: "Arranque seguro", de: "Sicherer Start", fr: "Démarrage sécurisé", tr: "Güvenli Önyükleme", tw: "安全開機", ko: "보안 부팅").into(), on_label(sec_boot)),
                Row::Info("TPM".into(), tpm().map_or_else(|| t!("Нет", "None", ja: "なし", pt: "Ausente", zh: "无", es: "No hay", de: "Keins", fr: "Absent", tr: "Yok", tw: "無", ko: "없음").into(), String::from)),
                Row::Header(t!("Дополнительно", "More options", ja: "詳細オプション", pt: "Mais opções", zh: "更多选项", es: "Más opciones", de: "Weitere Optionen", fr: "Plus d’options", tr: "Diğer seçenekler", tw: "更多選項", ko: "추가 옵션").into()),
                Row::Item(t!("Изоляция ядра и безопасность устройства…", "Core isolation & device security…", ja: "コア分離とデバイス セキュリティ…", pt: "Isolamento de núcleo e segurança…", zh: "内核隔离与设备安全…", es: "Aislamiento del núcleo y seguridad…", de: "Kernisolierung & Gerätesicherheit …", fr: "Isolation du noyau et sécurité…", tr: "Çekirdek yalıtımı ve cihaz güvenliği…", tw: "核心隔離與裝置安全性…", ko: "코어 격리 및 장치 보안…").into(), open_win.into(), Cmd::DefenderUri("windowsdefender://coreisolation/")),
            ]
        }
        SecView::History => {
            let mut rows = vec![
                Row::Item(t!("Открыть полный журнал защиты…", "Open full protection history…", ja: "完全な保護の履歴を開く…", pt: "Abrir histórico completo…", zh: "打开完整保护历史记录…", es: "Abrir historial completo…", de: "Vollständigen Schutzverlauf öffnen …", fr: "Ouvrir l’historique complet…", tr: "Tam koruma geçmişini aç…", tw: "開啟完整保護歷程記錄…", ko: "전체 보호 기록 열기…").into(), open_win.into(), Cmd::DefenderUri("windowsdefender://history")),
                Row::Header(t!("Недавние обнаружения", "Recent detections", ja: "最近の検出", pt: "Detecções recentes", zh: "最近的检测", es: "Detecciones recientes", de: "Aktuelle Erkennungen", fr: "Détections récentes", tr: "Son algılamalar", tw: "近期的偵測", ko: "최근 탐지").into()),
            ];
            match &*THREATS.lock().unwrap() {
                Some(list) if list.is_empty() => rows.push(Row::Info(t!("Угроз не было", "No threats found", ja: "脅威はありません", pt: "Nenhuma ameaça", zh: "没有发现威胁", es: "Sin amenazas", de: "Keine Bedrohungen", fr: "Aucune menace", tr: "Tehdit yok", tw: "沒有發現威脅", ko: "위협 없음").into(), String::new())),
                Some(list) => {
                    for th in list {
                        let value = format!("{}  ·  {}", th.date, th.action);
                        rows.push(if th.quarantined {
                            let file = th.path.rsplit('\\').next().unwrap_or("");
                            Row::Item(format!("{}  ·  {file}", th.name), value, Cmd::Restore(th.path.clone()))
                        } else {
                            Row::Info(th.name.clone(), value)
                        });
                        let skip = th.path.chars().count().saturating_sub(70);
                        let tail: String = th.path.chars().skip(skip).collect();
                        rows.push(Row::Info(String::new(), if skip > 0 { format!("…{tail}") } else { tail }));
                    }
                }
                None => {
                    read_threats();
                    rows.push(Row::Info(t!("Читаю журнал…", "Reading the log…", ja: "ログを読み込み中…", pt: "Lendo o registro…", zh: "正在读取日志…", es: "Leyendo el registro…", de: "Protokoll wird gelesen …", fr: "Lecture du journal…", tr: "Günlük okunuyor…", tw: "正在讀取記錄…", ko: "로그를 읽는 중…").into(), String::new()));
                }
            }
            rows
        }
    }
}

/// Puts a quarantined file back. Defender allows that to an administrator only, so this asks through UAC.
pub(super) fn restore(path: String) {
    std::thread::spawn(move || {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{INFINITE, WaitForSingleObject},
            UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        };
        let exe = std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join(r"Windows Defender\MpCmdRun.exe");
        let (verb, exe, args) = (wide("runas"), wide(&exe.to_string_lossy()), wide(&format!("-Restore -FilePath {}", quote_win_arg(&path))));
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        (info.lpVerb, info.lpFile, info.lpParameters) = (verb.as_ptr(), exe.as_ptr(), args.as_ptr());
        unsafe {
            if ShellExecuteExW(&mut info) != 0 && !info.hProcess.is_null() {
                WaitForSingleObject(info.hProcess, INFINITE);
                CloseHandle(info.hProcess);
            }
        }
        forget();
        note(if std::path::Path::new(&path).is_file() { t!("Файл восстановлен", "File restored", ja: "ファイルを復元しました", pt: "Arquivo restaurado", zh: "文件已还原", es: "Archivo restaurado", de: "Datei wiederhergestellt", fr: "Fichier restauré", tr: "Dosya geri yüklendi", tw: "檔案已還原", ko: "파일을 복원했습니다") } else { t!("Не восстановлено: отменено или файла уже нет в карантине", "Not restored: cancelled, or the file is no longer in quarantine", ja: "復元できませんでした: キャンセルされたか、検疫にありません", pt: "Não restaurado: cancelado ou o arquivo não está mais na quarentena", zh: "未还原：已取消，或文件已不在隔离区", es: "No restaurado: cancelado o el archivo ya no está en cuarentena", de: "Nicht wiederhergestellt: abgebrochen oder nicht mehr in Quarantäne", fr: "Non restauré : annulé ou fichier absent de la quarantaine", tr: "Geri yüklenmedi: iptal edildi veya dosya artık karantinada değil", tw: "未還原：已取消，或檔案已不在隔離區", ko: "복원하지 못했습니다: 취소했거나 격리 저장소에 없습니다") }.into());
    });
}

/// Runs MpCmdRun in the background, one at a time, and says in the bottom bar how it ended.
pub(super) fn defender(args: Vec<String>) {
    if BUSY.swap(true, SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        use std::os::windows::process::CommandExt;
        let exe = std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join(r"Windows Defender\MpCmdRun.exe");
        let ok = std::process::Command::new(exe).args(&args).creation_flags(NO_WINDOW).status().is_ok_and(|s| s.success());
        BUSY.store(false, SeqCst);
        forget();
        note(match (ok, args[0].as_str()) {
            (true, "-Scan") => t!("Готово: угроз не найдено", "Done: no threats found", ja: "完了: 脅威は見つかりませんでした", pt: "Concluído: nenhuma ameaça encontrada", zh: "完成：未发现威胁", es: "Listo: no se encontraron amenazas", de: "Fertig: keine Bedrohungen gefunden", fr: "Terminé : aucune menace détectée", tr: "Tamamlandı: tehdit bulunamadı", tw: "完成：未發現威脅", ko: "완료: 위협이 없습니다"),
            (true, _) => t!("Вирусные базы обновлены", "Virus definitions updated", ja: "ウイルス定義を更新しました", pt: "Definições de vírus atualizadas", zh: "病毒定义已更新", es: "Definiciones de virus actualizadas", de: "Virendefinitionen aktualisiert", fr: "Définitions de virus à jour", tr: "Virüs tanımları güncellendi", tw: "病毒定義已更新", ko: "바이러스 정의를 업데이트했습니다"),
            (false, _) => t!("Не получилось или найдены угрозы: откройте окно защиты", "Failed or threats found: open the protection window", ja: "失敗したか脅威が見つかりました: 保護の画面を開いてください", pt: "Falhou ou há ameaças: abra a janela de proteção", zh: "失败或发现威胁：请打开保护窗口", es: "Error o amenazas: abre la ventana de protección", de: "Fehlgeschlagen oder Bedrohungen gefunden: Schutzfenster öffnen", fr: "Échec ou menaces détectées : ouvrez la fenêtre de protection", tr: "Başarısız ya da tehdit bulundu: koruma penceresini açın", tw: "失敗或發現威脅：請開啟保護視窗", ko: "실패했거나 위협이 있습니다: 보호 창을 여세요"),
        }
        .into());
    });
    ping();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_row_per_detection_with_its_latest_action() {
        let event = |id: &str, action: &str| format!("<Event xmlns='x'><EventData><Data Name='Detection ID'>{id}</Data><Data Name='Detection Time'>2026-12-10T13:31:22Z</Data><Data Name='Threat Name'>Trojan:A&amp;B</Data><Data Name='Path'>file:_C:\\x.dll</Data><Data Name='Action Name'>{action}</Data><Data Name='Action ID'>2</Data></EventData></Event>");
        let got = parse(&(event("1", "Quarantine") + &event("1", "Not Applicable") + &event("2", "Remove")));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], Threat { name: "Trojan:A&B".into(), date: "2026-12-10".into(), action: "Quarantine".into(), quarantined: true, path: r"C:\x.dll".into() });
        assert!(parse("").is_empty());
    }

    #[test]
    fn parse_op_accepts_only_allowlisted_ops_and_ranges() {
        let s = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_op(&s(&["fw", "1", "1"])), Some(SecOp::Firewall { profile: 1, on: true }));
        assert_eq!(parse_op(&s(&["fw", "2", "0"])), Some(SecOp::Firewall { profile: 2, on: false }));
        assert_eq!(parse_op(&s(&["fw", "4", "1"])), Some(SecOp::Firewall { profile: 4, on: true }));
        assert_eq!(parse_op(&s(&["fw", "3", "1"])), None);
        assert_eq!(parse_op(&s(&["smartscreen", "0"])), Some(SecOp::SmartScreen(false)));
        assert_eq!(parse_op(&s(&["hvci", "1"])), Some(SecOp::MemoryIntegrity(true)));
        assert_eq!(parse_op(&s(&["mp-bool", "realtime", "1"])), Some(SecOp::MpBool { prop: "DisableRealtimeMonitoring", value: true }));
        assert_eq!(parse_op(&s(&["mp-bool", "unknown", "1"])), None);
        assert_eq!(parse_op(&s(&["mp-u8", "pua", "2"])), Some(SecOp::MpU8 { prop: "PUAProtection", value: 2 }));
        assert_eq!(parse_op(&s(&["mp-u8", "pua", "3"])), None);
        assert_eq!(parse_op(&s(&["mp-u8", "samples", "3"])), Some(SecOp::MpU8 { prop: "SubmitSamplesConsent", value: 3 }));
        assert_eq!(parse_op(&s(&["excl-add", r"C:\Dev Folder"])), Some(SecOp::AddExclusion(r"C:\Dev Folder".into())));
        assert_eq!(parse_op(&s(&["excl-add", ""])), None);
        assert_eq!(parse_op(&s(&["excl-rm", "bad\npath"])), None);
    }

    #[test]
    fn sec_op_round_trips_through_cli_args() {
        for op in [
            SecOp::Firewall { profile: 2, on: true },
            SecOp::SmartScreen(false),
            SecOp::MemoryIntegrity(true),
            SecOp::MpBool { prop: "DisableIOAVProtection", value: false },
            SecOp::MpU8 { prop: "EnableControlledFolderAccess", value: 1 },
            SecOp::AddExclusion(r"C:\My Projects\Build\".into()),
            SecOp::RemoveExclusion(r"C:\Temp".into()),
        ] {
            let encoded = encode_op(&op);
            assert_eq!(encoded[0], "--sec");
            assert_eq!(parse_op(&encoded[1..]), Some(op));
        }
    }

    #[test]
    fn quote_win_arg_handles_spaces_quotes_and_trailing_backslashes() {
        assert_eq!(quote_win_arg("fw"), "fw");
        assert_eq!(quote_win_arg(r"C:\Program Files\"), r#""C:\Program Files\\""#);
        assert_eq!(quote_win_arg(r#"a\"b"#), r#""a\\\"b""#);
    }

    #[test]
    fn only_windowsdefender_uris_are_allowed() {
        assert!(is_defender_uri("windowsdefender://threatsettings/"));
        assert!(is_defender_uri("windowsdefender://"));
        assert!(!is_defender_uri("https://example.com"));
        assert!(!is_defender_uri("cmd.exe"));
    }

    #[test]
    fn hvci_restart_flag_clears_when_reverted() {
        // Started On: flipping Off asks for restart, flipping back On clears it.
        assert!(!hvci_needs_restart(Some(true), Some(true)));
        assert!(hvci_needs_restart(Some(false), Some(true)));
        assert!(!hvci_needs_restart(Some(true), Some(true)));
        // Started Off: flipping On asks for restart, flipping back Off clears it.
        assert!(!hvci_needs_restart(Some(false), Some(false)));
        assert!(hvci_needs_restart(Some(true), Some(false)));
        assert!(!hvci_needs_restart(Some(false), Some(false)));
        assert!(!hvci_needs_restart(None, Some(true)));
        assert!(!hvci_needs_restart(Some(true), None));
        assert!(is_hvci_running_services(&[1, 2]));
        assert!(!is_hvci_running_services(&[1]));
        assert!(!is_hvci_running_services(&[]));
    }

    #[test]
    fn recent_detections_handles_singular_and_plural() {
        let zero = recent_detections_text(0);
        let one = recent_detections_text(1);
        let two = recent_detections_text(2);
        assert_ne!(zero, one);
        assert_ne!(one, two);
        assert!(one.contains('1') && !one.contains("(s)"));
        assert!(two.contains('2') && !two.contains("(s)"));
    }

    #[test]
    fn card_grid_lays_out_4x2_and_2x4_without_overlap() {
        for cw in [940, 620] {
            let rects: Vec<RECT> = (0..8).map(|i| card_rect(i, cw, 96, 0)).collect();
            for (i, a) in rects.iter().enumerate() {
                assert!(a.left >= 0 && a.right <= cw && a.top >= 110 && a.bottom > a.top);
                for b in &rects[i + 1..] {
                    let disjoint = a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top;
                    assert!(disjoint, "cards overlapped at cw={cw}");
                }
            }
            let r0 = rects[0];
            assert_eq!(card_at(cw, 96, 0, r0.left + 10, r0.top + 10), Some(0));
            assert_eq!(card_at(cw, 96, 0, r0.left + 10, 40), None);
        }
        assert_eq!(home_max_scroll(940, 620, 96), 0);
    }
}
