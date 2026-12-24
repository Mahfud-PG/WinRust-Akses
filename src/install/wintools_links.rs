use winrust_common::{Lang, tables};

/// (Russian name, English name, tool); the position + 1 is the icon in wintools.exe.
pub(crate) const WT_LINKS: [(&str, &str, &str); 8] = [
    ("Блокнот WinRust", "WinRust Notepad", "notepad"),
    ("Калькулятор WinRust", "WinRust Calculator", "calc"),
    ("Редактор реестра WinRust", "WinRust Registry Editor", "regedit"),
    ("Просмотр событий WinRust", "WinRust Event Viewer", "events"),
    ("Диспетчер устройств WinRust", "WinRust Device Manager", "devices"),
    ("Управление дисками WinRust", "WinRust Disk Management", "disks"),
    ("Плеер WinRust", "WinRust Player", "player"),
    ("Уведомления WinRust", "WinRust Notifications", "notify"),
];

pub(crate) fn names(ru: &'static str, en: &'static str) -> Vec<&'static str> {
    // A pin may use an earlier UI language. Keep the two original names and
    // follow the installer's language cycle, including future additions.
    let mut names = vec![ru, en];
    let mut lang = Lang::En;
    loop {
        if let Some(name) = tables::text(lang, en) {
            if !names.contains(&name) { names.push(name); }
        }
        lang = lang.next();
        if lang == Lang::En { break; }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_a_known_shortcut_for_each_tool() {
        let mut all = std::collections::HashSet::new();
        for (ru, en, tool) in WT_LINKS {
            let candidates = names(ru, en);
            let mut lang = Lang::En;
            loop {
                let fallback = if lang == Lang::Ru { ru } else { en };
                let name = tables::text(lang, en).unwrap_or(fallback);
                assert!(candidates.contains(&name), "{tool}: {lang:?} {name}");
                assert!(name.contains("WinRust") && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']));
                if !matches!(lang, Lang::Ru | Lang::En) {
                    assert!(tables::text(lang, en).is_some(), "{tool}: {lang:?} missing");
                }
                lang = lang.next();
                if lang == Lang::En { break; }
            }
            assert!(candidates.contains(&en) && candidates.contains(&ru));
            for name in candidates {
                assert!(all.insert(name.to_lowercase()), "duplicate shortcut: {name}");
            }
        }
    }
}
