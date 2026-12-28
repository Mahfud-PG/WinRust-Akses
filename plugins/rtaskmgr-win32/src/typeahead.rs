//! Letter input on a list: what the Windows Task Manager does when you type while its process
//! list, not the search box, has the focus. The search text is the state; this module only says
//! how one typed character changes it.

/// The character a list key stands for, or None for keys that are not text.
///
/// Letters follow Shift (`f` / `F`), digits and space are themselves; Backspace and Esc come back
/// as the control characters [`typed`] understands. Tab, Enter, arrows and the rest are None.
pub fn key_char(vk: u32, shift: bool) -> Option<char> {
    match vk {
        0x08 => Some('\u{8}'), // Backspace
        0x1B => Some('\u{1b}'), // Esc
        0x20 => Some(' '),
        v if (b'0' as u32..=b'9' as u32).contains(&v) => char::from_u32(v),
        v if (b'A' as u32..=b'Z' as u32).contains(&v) => {
            let c = char::from_u32(v)?;
            Some(if shift { c } else { c.to_ascii_lowercase() })
        }
        _ => None,
    }
}

/// The search text after `ch` is typed over `cur`, or None when the key changes nothing.
///
/// Printable characters are appended (so "chr" narrows to chr...), Backspace removes the last
/// character and Esc clears the whole search. Anything else (Tab, Enter, arrows...) is left alone.
pub fn typed(cur: &str, ch: char) -> Option<String> {
    match ch {
        '\u{8}' => {
            let last = cur.chars().next_back()?;
            Some(cur[..cur.len() - last.len_utf8()].to_string())
        }
        '\u{1b}' => (!cur.is_empty()).then(String::new),
        c if !c.is_control() => Some(format!("{cur}{c}")),
        _ => None,
    }
}

/// Index of the first non-header row matching `q`: a name that starts with the search wins over one that only contains it.
/// None when the search is empty or nothing matches.
pub fn pick(rows: &[(&str, bool)]) -> impl Fn(&str) -> Option<usize> {
    move |q: &str| {
        let q = q.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        let hit = |prefix: bool| {
            rows.iter().position(|(name, header)| {
                !*header && {
                    let n = name.to_lowercase();
                    if prefix { n.starts_with(&q) } else { n.contains(&q) }
                }
            })
        };
        hit(true).or_else(|| hit(false))
    }
}

#[cfg(test)]
mod tests {
    use super::{key_char, pick, typed};

    #[test]
    fn letters_append_and_control_keys_edit() {
        assert_eq!(typed("", 'f'), Some("f".into()));
        assert_eq!(typed("fi", 'r'), Some("fir".into()));
        assert_eq!(typed("fir", '\u{8}'), Some("fi".into()));
        assert_eq!(typed("", '\u{8}'), None); // nothing left to delete
        assert_eq!(typed("fir", '\u{1b}'), Some(String::new()));
        assert_eq!(typed("", '\u{1b}'), None); // already empty
        assert_eq!(typed("fir", '\t'), None);
        assert_eq!(typed("fir", '\r'), None);
    }

    #[test]
    fn multibyte_text_is_edited_by_characters_not_bytes() {
        assert_eq!(typed("фай", '\u{8}'), Some("фа".into()));
        assert_eq!(typed("фа", 'ж'), Some("фаж".into()));
    }

    #[test]
    fn pick_prefers_a_name_that_starts_with_the_search() {
        let rows = [("Current windows", true), ("Codex", false), ("mscodex helper", false), ("Notepad", false)];
        let pick = pick(&rows);
        assert_eq!(pick("c"), Some(1)); // starts with c beats a header and a mere substring
        assert_eq!(pick("ms"), Some(2));
        assert_eq!(pick("n"), Some(3));
        assert_eq!(pick("zz"), None);
        assert_eq!(pick(""), None);
    }

    #[test]
    fn list_keys_become_text() {
        assert_eq!(key_char('F' as u32, false), Some('f'));
        assert_eq!(key_char('F' as u32, true), Some('F'));
        assert_eq!(key_char('7' as u32, false), Some('7'));
        assert_eq!(key_char(0x20, false), Some(' '));
        assert_eq!(key_char(0x08, false), Some('\u{8}'));
        assert_eq!(key_char(0x1B, false), Some('\u{1b}'));
        assert_eq!(key_char(0x09, false), None); // Tab
        assert_eq!(key_char(0x0D, false), None); // Enter
        assert_eq!(key_char(0x25, false), None); // Left
        assert_eq!(key_char(0x70, false), None); // F1
    }
}
