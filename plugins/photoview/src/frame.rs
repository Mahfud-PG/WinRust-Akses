use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::{Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE}, Gdi::{RedrawWindow, RDW_FRAME, RDW_INVALIDATE}},
    UI::{Accessibility::{HIGHCONTRASTW, HCF_HIGHCONTRASTON}, WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW}},
};

/// The viewer keeps a neutral canvas for photos; the native frame follows WinRust.
pub(super) fn apply(hwnd: HWND) {
    let mut contrast = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    let high_contrast = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize, (&raw mut contrast).cast(), 0) } != 0
        && contrast.dwFlags & HCF_HIGHCONTRASTON != 0;
    let (dark, caption, text) = if high_contrast {
        // Leave the caption and its buttons to Windows when a contrast theme is active.
        (false, DWMWA_COLOR_DEFAULT, DWMWA_COLOR_DEFAULT)
    } else {
        let p = winrust_common::style::pal();
        (!winrust_common::style::style().light(), p.bg, p.text)
    };
    let set = |attr: i32, value: u32| unsafe { DwmSetWindowAttribute(hwnd, attr as u32, (&raw const value).cast(), size_of::<u32>() as u32) };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(dark));
    // The immersive flag alone can keep a light caption when Windows uses Light.
    // Older Windows without explicit caption colors retains its own native frame.
    set(DWMWA_CAPTION_COLOR, caption);
    set(DWMWA_TEXT_COLOR, text);
}

pub(super) fn refresh(hwnd: HWND) {
    winrust_common::style::reload();
    apply(hwnd);
    unsafe { RedrawWindow(hwnd, std::ptr::null(), std::ptr::null_mut(), RDW_FRAME | RDW_INVALIDATE) };
}
