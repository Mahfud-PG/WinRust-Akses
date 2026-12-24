//! Window icons that follow the style and the chosen variant (A, B, C; %ProgramData%\WinRust\icons.txt). Each program
//! carries them as resources `id * 100 + variant * 10 + look`, drawn by scripts/make-icons.mjs; `id` is its plain icon's.
use crate::style::{Style, style};
use std::path::PathBuf;
use windows_sys::Win32::{
    Foundation::HWND,
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_GETICON, WM_SETICON},
};

pub fn file() -> Option<PathBuf> {
    crate::style::data_file("icons.txt")
}

fn parse(s: &str) -> u8 {
    match s.trim() {
        "a" => 0,
        "b" => 1,
        _ => 2,
    }
}

/// 0 = A, 1 = B, 2 = C (the default, as the exe icons are).
pub fn variant() -> u8 {
    parse(&crate::style::read_file("icons.txt").unwrap_or_default())
}

/// The caller announces it with `style::broadcast()`.
pub fn try_set_variant(v: u8) -> std::io::Result<()> {
    crate::style::write_file("icons.txt", ["a", "b", "c"][v.min(2) as usize])
}

pub fn set_variant(v: u8) {
    let _ = try_set_variant(v);
}

// the order of LOOKS in scripts/make-icons.mjs
fn look(s: Style, light: bool) -> u16 {
    match s {
        Style::Normal | Style::Dock | Style::Mac | Style::Win11Light | Style::Win11Dark => light as u16,
        Style::Terminal => 2,
        Style::Tiling => 3,
        Style::Road => 4,
        Style::Ruby => 5,
        Style::Win98 => 6,
        Style::Win7 => 7,
    }
}

/// The icon resource of program `id` for the current style and variant.
pub fn resource(id: u16) -> u16 {
    let s = style();
    id * 100 + variant() as u16 * 10 + look(s, s.light())
}

/// Gives `hwnd` the icon of program `id` for the current style and variant. Call it once the window exists and on
/// every `style::msg()`; a program without these resources keeps the icon it has.
pub fn apply(hwnd: HWND, id: u16) {
    let res = resource(id);
    unsafe {
        for (which, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            let size = GetSystemMetrics(metric);
            let icon = LoadImageW(GetModuleHandleW(std::ptr::null()), res as usize as *const u16, IMAGE_ICON, size, size, LR_SHARED);
            if !icon.is_null() && SendMessageW(hwnd, WM_GETICON, which as usize, 0) != icon as isize {
                SendMessageW(hwnd, WM_SETICON, which as usize, icon as isize);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::ALL;

    #[test]
    fn every_style_has_a_drawn_look() {
        assert_eq!((parse("a\r\n"), parse("b"), parse(""), parse("x")), (0, 1, 2, 2));
        for s in ALL {
            assert!(look(s, false) < 8 && look(s, true) < 8);
        }
    }
}
