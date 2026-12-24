//! OLE effects for file lists and tabs. Only return operations offered by the source.
use std::path::{Path, PathBuf};

const COPY: u32 = 1;
const MOVE: u32 = 2;
const SHIFT: u32 = 4;
const CTRL: u32 = 8;
const ALT: u32 = 32;
const LINK: u32 = 4;

/// The effect Alt+drag asks for: a shortcut in the destination folder (#1017).
pub(super) fn shortcut(keys: u32, allowed: u32) -> u32 {
    if keys & ALT != 0 { LINK & allowed } else { 0 }
}

pub(super) fn choose(keys: u32, allowed: u32, paths: &[PathBuf], to: &Path) -> u32 {
    if paths.is_empty() || keys & ALT != 0 || keys & (CTRL | SHIFT) == CTRL | SHIFT {
        return 0; // a shortcut request must never turn into a file transfer
    }
    let same = paths.iter().all(|p| p.components().next() == to.components().next());
    let effect = if keys & CTRL != 0 {
        COPY
    } else if keys & SHIFT != 0 || (same && allowed & MOVE != 0) {
        MOVE
    } else {
        COPY
    };
    allowed & effect
}

#[cfg(test)]
mod tests {
    use super::*;
    fn drive(keys: u32, mask: u32, to: &str) -> u32 {
        choose(keys, mask, &[PathBuf::from(r"C:\src\a.txt")], Path::new(to))
    }
    #[test]
    fn shift_moves_between_drives_and_ctrl_copies_locally() {
        assert_eq!(drive(0, 3, r"C:\out"), MOVE);
        assert_eq!(drive(CTRL, 3, r"C:\out"), COPY);
        assert_eq!(drive(0, 3, r"D:\out"), COPY);
        assert_eq!(drive(SHIFT, 3, r"D:\out"), MOVE);
    }
    #[test]
    fn mixed_drives_default_to_copy_in_either_order() {
        let mut files = [PathBuf::from(r"C:\a"), PathBuf::from(r"D:\b")];
        for _ in 0..2 {
            assert_eq!(choose(0, 3, &files, Path::new(r"C:\out")), COPY);
            files.reverse();
        }
    }
    #[test]
    fn explicit_choices_are_never_silently_substituted() {
        assert_eq!(drive(0, COPY, r"C:\out"), COPY);
        assert_eq!(drive(CTRL, MOVE, r"C:\out"), 0);
        assert_eq!(drive(SHIFT, COPY, r"D:\out"), 0);
        assert_eq!(drive(CTRL | SHIFT, 7, r"C:\out"), 0);
        assert_eq!(drive(ALT, 7, r"C:\out"), 0);
        assert_eq!(choose(0, 3, &[], Path::new(r"C:\out")), 0);
    }
    #[test]
    fn alt_asks_for_a_shortcut_only_when_the_source_offers_links() {
        assert_eq!(shortcut(ALT, 7), LINK);
        assert_eq!(shortcut(ALT, COPY | MOVE), 0);
        assert_eq!(shortcut(0, 7), 0);
        assert_eq!(shortcut(CTRL, 7), 0);
    }
    #[test]
    fn effect_is_always_a_subset_of_the_offer() {
        for mask in 0..8 {
            for keys in 0..64 {
                for dir in [r"C:\out", r"D:\out"] {
                    let e = drive(keys, mask, dir);
                    assert_eq!(e & !mask, 0);
                    assert!(matches!(e, 0 | COPY | MOVE));
                }
            }
        }
    }
}
