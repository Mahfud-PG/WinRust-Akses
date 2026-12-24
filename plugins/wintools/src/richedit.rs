//! The few RichEdit declarations (richedit.h) that windows-sys does not carry.
#![allow(non_snake_case)]
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::HDC};

const WM_USER: u32 = 0x400;
pub const EM_EXGETSEL: u32 = WM_USER + 52;
pub const EM_EXLIMITTEXT: u32 = WM_USER + 53;
pub const EM_EXLINEFROMCHAR: u32 = WM_USER + 54;
pub const EM_EXSETSEL: u32 = WM_USER + 55;
pub const EM_FORMATRANGE: u32 = WM_USER + 57;
pub const EM_SETBKGNDCOLOR: u32 = WM_USER + 67;
pub const EM_SETCHARFORMAT: u32 = WM_USER + 68;
pub const EM_SETEVENTMASK: u32 = WM_USER + 69;
pub const EM_SETUNDOLIMIT: u32 = WM_USER + 82;
pub const EM_REDO: u32 = WM_USER + 84;
pub const EM_SETTEXTMODE: u32 = WM_USER + 89;
pub const EM_GETTEXTLENGTHEX: u32 = WM_USER + 95;
pub const EM_FINDTEXTEXW: u32 = WM_USER + 124;
pub const EM_SETZOOM: u32 = WM_USER + 225;
pub const TM_PLAINTEXT: u32 = 1;
pub const ENM_CHANGE: u32 = 1;
pub const ENM_SELCHANGE: u32 = 0x8_0000;
/// EN_SELCHANGE, sent as WM_NOTIFY.
pub const RE_SELCHANGE: u32 = 0x0702;
pub const SCF_DEFAULT: u32 = 0;
pub const SCF_ALL: u32 = 4;
pub const CFM_COLOR: u32 = 0x4000_0000;
pub const GTL_PRECISE: u32 = 2;
pub const GTL_NUMCHARS: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CHARRANGE {
    pub cpMin: i32,
    pub cpMax: i32,
}

#[repr(C)]
pub struct FINDTEXTEXW {
    pub chrg: CHARRANGE,
    pub lpstrText: *const u16,
    pub chrgText: CHARRANGE,
}

#[repr(C)]
pub struct FORMATRANGE {
    pub hdc: HDC,
    pub hdcTarget: HDC,
    pub rc: RECT,
    pub rcPage: RECT,
    pub chrg: CHARRANGE,
}

#[repr(C)]
pub struct GETTEXTLENGTHEX {
    pub flags: u32,
    pub codepage: u32,
}

#[repr(C)]
pub struct CHARFORMATW {
    pub cbSize: u32,
    pub dwMask: u32,
    pub dwEffects: u32,
    pub yHeight: i32,
    pub yOffset: i32,
    pub crTextColor: u32,
    pub bCharSet: u8,
    pub bPitchAndFamily: u8,
    pub szFaceName: [u16; 32],
}
