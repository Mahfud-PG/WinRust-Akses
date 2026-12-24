//! Several Chinese text services can share a single HKL. Keep the TSF identity
//! separate from both the layout and the IME's native/alphanumeric mode.
use super::*;
use windows::Win32::UI::TextServices::*;
use windows_core::GUID;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Profile {
    lang: u16,
    class: GUID,
    id: GUID,
}

thread_local! {
    // The bar's STA pumps the activation notifications. The IMM worker does not.
    static MANAGER: Option<ITfInputProcessorProfileMgr> = unsafe {
        CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER).ok()
    };
    static CURRENT: RefCell<Option<Indicator>> = const { RefCell::new(None) };
}

impl Profile {
    fn from_tip(p: &TF_INPUTPROCESSORPROFILE, lang: u16) -> Option<Self> {
        (p.langid == lang && p.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR && p.catid == GUID_TFCAT_TIP_KEYBOARD)
            .then_some(Self { lang, class: p.clsid, id: p.guidProfile })
    }

    pub(super) unsafe fn activate(self) {
        MANAGER.with(|mgr| {
            if let Some(mgr) = mgr {
                let _ = mgr.ActivateProfile(TF_PROFILETYPE_INPUTPROCESSOR, self.lang, &self.class, &self.id,
                    Default::default(), TF_IPPMF_FORSESSION | TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE);
            }
        });
    }

    pub(super) unsafe fn name(self) -> String {
        MANAGER.with(|mgr| {
            let profiles = mgr.as_ref()?.cast::<ITfInputProcessorProfiles>().ok()?;
            profiles.GetLanguageProfileDescription(&self.class, self.lang, &self.id).ok().map(|s| s.to_string())
        }).filter(|s| !s.is_empty()).unwrap_or_else(|| lang_short_of(self.lang.into()))
    }

    unsafe fn icon(self) -> HICON {
        use winrust_common::reg::{get_dword, get_text};
        let key = format!(r"HKLM\SOFTWARE\Microsoft\CTF\TIP\{{{:?}}}\LanguageProfile\0x{:08x}\{{{:?}}}", self.class, self.lang, self.id);
        let Some(path) = get_text(&key, "IconFile") else { return null_mut() };
        // Negative indices denote resource IDs.
        let index = get_dword(&key, "IconIndex").unwrap_or(0) as i32;
        let mut icon = null_mut();
        ExtractIconExW(wide(&path).as_ptr(), index, null_mut(), &mut icon, 1);
        icon
    }
}

pub(super) unsafe fn active(layout: HKL) -> Option<Profile> {
    if layout as usize & 0x3ff != LANG_CHINESE as usize { return None }
    MANAGER.with(|mgr| {
        let mut p = TF_INPUTPROCESSORPROFILE::default();
        mgr.as_ref()?.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut p).ok()?;
        Profile::from_tip(&p, layout as u16)
    })
}

pub(super) unsafe fn enabled(lang: u16) -> Vec<Profile> {
    let mut tips = Vec::new();
    MANAGER.with(|mgr| {
        let Some(list) = mgr.as_ref().and_then(|m| m.EnumProfiles(lang).ok()) else { return };
        let mut row = [TF_INPUTPROCESSORPROFILE::default()];
        let mut fetched = 0;
        while list.Next(&mut row, &mut fetched).is_ok() && fetched == 1 {
            if row[0].dwFlags & TF_IPP_FLAG_ENABLED != 0 && let Some(tip) = Profile::from_tip(&row[0], lang) {
                tips.push(tip);
            }
        }
    });
    tips
}

struct Indicator {
    tip: Profile,
    name: String,
    icon: HICON,
}

impl Drop for Indicator {
    fn drop(&mut self) {
        if !self.icon.is_null() { unsafe { DestroyIcon(self.icon); } }
    }
}

pub(super) unsafe fn update(layout: HKL) -> bool {
    let tip = active(layout);
    if CURRENT.with_borrow(|old| old.as_ref().map(|i| i.tip)) == tip { return false }
    CURRENT.set(tip.map(|tip| Indicator { tip, name: tip.name(), icon: tip.icon() }));
    true
}

pub(crate) fn current_name() -> String {
    CURRENT.with_borrow(|i| i.as_ref().map(|i| i.name.clone())).unwrap_or_else(|| unsafe { layout_names(layouts().1).0 })
}

pub(crate) fn has_icon() -> bool {
    CURRENT.with_borrow(|i| i.as_ref().is_some_and(|i| !i.icon.is_null()))
}

pub(crate) unsafe fn paint_language(dc: HDC, mut rc: RECT, color: u32) {
    let icon = CURRENT.with_borrow(|i| i.as_ref().map_or(null_mut(), |i| i.icon));
    LANG_LABEL.with_borrow(|label| {
        let label = if mac() { shelf::short_lang(label) } else { label.clone() };
        if !icon.is_null() {
            let mode = matches!(label.as_str(), "中" | "英");
            let size = sc(16).min(rc.bottom - rc.top).min(rc.right - rc.left);
            let x = rc.left + (rc.right - rc.left - size - if mode { sc(16) } else { 0 }).max(0) / 2;
            DrawIconEx(dc, x, (rc.top + rc.bottom - size) / 2, icon, size, size, 0, null_mut(), DI_NORMAL);
            if !mode { return }
            rc.left = x + size;
        }
        text(dc, &label, rc, color, DT_CENTER);
    });
}

#[test]
fn keyboard_profiles_are_distinct_even_with_the_same_language_and_class() {
    let mut p = TF_INPUTPROCESSORPROFILE {
        langid: 0x404, dwProfileType: TF_PROFILETYPE_INPUTPROCESSOR,
        catid: GUID_TFCAT_TIP_KEYBOARD, guidProfile: GUID::from_u128(1), ..Default::default()
    };
    let first = Profile::from_tip(&p, 0x404).unwrap();
    p.guidProfile = GUID::from_u128(2);
    assert_ne!(Profile::from_tip(&p, 0x404).unwrap(), first);
    assert_eq!(Profile::from_tip(&p, 0x804), None);
    p.catid = GUID_TFCAT_TIP_SPEECH;
    assert_eq!(Profile::from_tip(&p, 0x404), None);
}
