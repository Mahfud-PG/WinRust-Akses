//! topbar: the right-click menu of an empty spot of the bar: which items it has, in what order, and where its
//! dividers stand.
//!
//! The whole menu is the user's to arrange: every item of the catalog can be shown or hidden, the shown ones
//! stand in the saved order, and a divider can be put between any two rows. The order lives in
//! `%APPDATA%\topbar-barmenu.txt`, one line per shown entry in menu order — an item's key (`close`), a run of
//! dashes (`---`) for a divider, `-` before a key hides it (`-close`). A key the file does not mention stands
//! last, shown: an item a new version brings is there without the user having to look for it. Without the file
//! the menu is the Windows 10-like default below. Pure here: parsing, defaults, the order math and the
//! on-screen collapse are tested on the host.

use super::*;

/// One item of the bar's right-click menu. The kind decides what choosing it does (fly::menus::context_menu).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Item {
    Cascade, // the open windows cascade over the work area
    Stacked, // the open windows as full-width bands
    SideBySide, // the open windows in columns
    ShowDesktop, // Windows' own show-the-desktop toggle (Win+D)
    TaskMgr, // Task Manager (ours with rtaskmgr-win32 installed)
    Lock, // Lock the taskbar: pinned buttons stop being draggable
    BarSettings, // the bar's settings window
    WinSettings, // Windows Settings
    Personalization, // Windows' personalization page
    DiskCleaner, // WinRust's disk cleaner
    Hardware, // the dialog for safely removing hardware
    Opacity, // the bar's opacity, stepped through without opening the settings
    Oxid, // the macOS style's own settings program
    Purge, // removing Windows junk, irreversible
    CloseBar, // quit the bar, the Windows taskbar comes back
}

/// One line of the saved order: a menu item, or the divider drawn between two rows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Entry {
    Item(Item),
    Divider,
}

use Item::*;

/// The catalog in its default order: the Windows 10 items first, then what WinRust adds. The menu's dividers
/// are entries of the order now ([`default_order`]); what stands on screen comes from [`shown`].
pub(crate) const CATALOG: [Item; 15] = [Cascade, Stacked, SideBySide, ShowDesktop, TaskMgr, Lock, BarSettings, WinSettings, Personalization, DiskCleaner, Hardware, Opacity, Oxid, Purge, CloseBar];

/// The key of an item in `topbar-barmenu.txt` (never changes: the file outlives versions).
pub(crate) fn key(i: Item) -> &'static str {
    match i {
        Cascade => "cascade",
        Stacked => "stacked",
        SideBySide => "sidebyside",
        ShowDesktop => "showdesk",
        TaskMgr => "taskmgr",
        Lock => "lock",
        BarSettings => "bars",
        WinSettings => "winset",
        Personalization => "person",
        DiskCleaner => "disk",
        Hardware => "hardware",
        Opacity => "opacity",
        Oxid => "oxid",
        Purge => "purge",
        CloseBar => "close",
    }
}

fn from_key(s: &str) -> Option<Item> {
    CATALOG.iter().copied().find(|&i| key(i) == s)
}

/// The menu as it is without a file (or without a line for an item): Windows 10's breaks stand where Windows 10
/// puts them — before Lock the taskbar, before the bar's own rows, and before the danger rows at the end.
pub(crate) fn default_order() -> Vec<Entry> {
    let mut v: Vec<Entry> = Vec::new();
    for i in CATALOG {
        if matches!(i, Lock | BarSettings | Purge | CloseBar) {
            v.push(Entry::Divider);
        }
        v.push(Entry::Item(i));
    }
    v
}

pub(crate) fn file() -> PathBuf {
    appdata_file("topbar-barmenu.txt")
}

/// A line of dashes is a divider (two are enough; `-close` is a hidden item, not a line of dashes).
fn is_divider(l: &str) -> bool {
    l.len() >= 2 && l.chars().all(|c| c == '-')
}

/// The saved order: the file's lines in order, then the catalog items it does not mention. A line's leading `-`
/// hides an item the file carried before (`-close`); nothing of it stays in the order. Dividers stand where the
/// file puts them; the ones that cannot show (at an end, doubled, or lost with an item that is not on this bar)
/// are dropped only on the way to the screen ([`shown`]) and when writing back ([`serialize`]), so the file
/// keeps what the user saved.
pub(crate) fn parse(text: &str) -> Vec<Entry> {
    let mut named: Vec<(bool, &str)> = Vec::new();
    let mut divs: Vec<usize> = Vec::new(); // the file's divider lines, counted in `named` positions
    for l in text.lines() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if is_divider(l) {
            divs.push(named.len());
            continue;
        }
        let (on, k) = match l.strip_prefix('-') {
            Some(k) => (false, k.trim()),
            None => (true, l),
        };
        if from_key(k).is_some() {
            named.push((on, k));
        }
    }
    // the first mention decides the place, the last one decides whether the item shows at all
    let mut seen: Vec<Item> = Vec::new();
    let mut on_last: Vec<bool> = Vec::new();
    for (on, k) in &named {
        let it = from_key(k).unwrap();
        match seen.iter().position(|&x| x == it) {
            Some(p) => on_last[p] = *on,
            None => {
                seen.push(it);
                on_last.push(*on);
            }
        }
    }
    // the entries in file order: each shown item at its first mention's place, the dividers between them
    let mut v: Vec<Entry> = Vec::new();
    let mut emitted: Vec<Item> = Vec::new();
    let mut next_div = 0;
    for (p, _) in named.iter().enumerate() {
        while next_div < divs.len() && divs[next_div] == p {
            v.push(Entry::Divider);
            next_div += 1;
        }
        let it = from_key(named[p].1).unwrap();
        let sp = seen.iter().position(|&x| x == it).unwrap();
        if on_last[sp] && !emitted.contains(&it) {
            v.push(Entry::Item(it));
            emitted.push(it);
        }
    }
    while next_div < divs.len() && divs[next_div] == named.len() {
        v.push(Entry::Divider);
        next_div += 1;
    }
    for i in CATALOG {
        if !seen.contains(&i) {
            v.push(Entry::Item(i));
        }
    }
    v
}

/// What to write back: the items in order with the dividers between them — a divider that would never show (at
/// an end or doubled) gets no line — then a `-key` line for every catalog item the order does not carry.
pub(crate) fn serialize(entries: &[Entry]) -> String {
    let mut s = String::new();
    let mut pending = false; // a divider waits for the next item; an end or a neighbour drops it
    for e in entries {
        match *e {
            Entry::Divider => pending = true,
            Entry::Item(i) => {
                if pending && !s.is_empty() {
                    s.push_str("---\n");
                }
                pending = false;
                s.push_str(key(i));
                s.push('\n');
            }
        }
    }
    for i in CATALOG {
        if !entries.iter().any(|e| matches!(e, Entry::Item(x) if *x == i)) {
            s.push('-');
            s.push_str(key(i));
            s.push('\n');
        }
    }
    s
}

pub(crate) fn order() -> Vec<Entry> {
    parse(&std::fs::read_to_string(file()).unwrap_or_default())
}

pub(crate) fn save(entries: &[Entry]) {
    let _ = std::fs::write(file(), serialize(entries));
}

/// The menu as the bar shows it: each shown item with whether a divider stands above its row. The items that
/// cannot show are left out here, not rearranged, and a divider saved above one goes with it (Oxid without the
/// glass style, the junk row without the cleaner installed). A divider at the top of the menu, doubled, or after
/// the last row cannot show either. Both the bar's menu and the settings' picture of it are drawn from this one
/// list, so they cannot disagree.
pub(crate) fn shown(entries: &[Entry], available: impl Fn(Item) -> bool) -> Vec<(Item, bool)> {
    let mut v: Vec<(Item, bool)> = Vec::new();
    let mut pending = false; // a divider waited for the next item that can show
    for e in entries {
        match *e {
            Entry::Divider => {
                if !v.is_empty() {
                    pending = true;
                }
            }
            Entry::Item(i) => {
                if available(i) {
                    v.push((i, pending));
                }
                pending = false;
            }
        }
    }
    v
}

/// Swaps a shown item with its neighbour among the items: `up` = with the one before, else the one after (the
/// ends wrap around the items), so one control reorders without separate up and down rows. The dividers stay
/// where they are: they belong to the gap between rows, and the items walk past them. Returns false when the
/// item is not shown.
pub(crate) fn shifted(entries: &mut [Entry], i: Item, up: bool) -> bool {
    let Some(p) = entries.iter().position(|e| matches!(e, Entry::Item(x) if *x == i)) else { return false };
    let places: Vec<usize> = entries.iter().enumerate().filter(|(_, e)| matches!(e, Entry::Item(_))).map(|(p, _)| p).collect();
    let Some(k) = places.iter().position(|&x| x == p) else { return false };
    let n = places.len();
    if n < 2 {
        return true;
    }
    // the item steps over its neighbour, one place at a time; past an end it wraps: the first item up
    // turns into the last row, the last item down into the first
    let other = if up {
        places[if k == 0 { n - 1 } else { k - 1 }]
    } else {
        places[if k == n - 1 { 0 } else { k + 1 }]
    };
    entries.swap(p, other);
    true
}

/// Puts a divider above item `i`'s row, or takes it away again (the toggle of the settings' editor). A divider
/// above the first row would never show, so the first row does not take one. Returns whether one stands above now.
pub(crate) fn divided(entries: &mut Vec<Entry>, i: Item) -> bool {
    let Some(p) = entries.iter().position(|e| matches!(e, Entry::Item(x) if *x == i)) else { return false };
    if p == 0 {
        return false;
    }
    if matches!(entries[p - 1], Entry::Divider) {
        entries.remove(p - 1);
        return false;
    }
    entries.insert(p, Entry::Divider);
    true
}

/// Whether a divider stands above item `i`'s row in the saved order (the editor's chip state).
pub(crate) fn has_divider_above(entries: &[Entry], i: Item) -> bool {
    match entries.iter().position(|e| matches!(e, Entry::Item(x) if *x == i)) {
        Some(0) | None => false,
        Some(p) => matches!(entries[p - 1], Entry::Divider),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The items of a saved order, dividers left out.
    fn items(v: &[Entry]) -> Vec<Item> {
        v.iter().filter_map(|e| match e { Entry::Item(i) => Some(*i), _ => None }).collect()
    }

    /// The saved order the file's text makes (dividers and all).
    fn of(text: &str) -> Vec<Entry> {
        parse(text)
    }

    #[test]
    fn default_order_is_the_whole_catalog_with_windows_breaks() {
        let s = shown(&default_order(), |_| true);
        assert_eq!(items(&default_order()), CATALOG.to_vec());
        // Windows 10's breaks: before Lock the taskbar, before the bar's own rows, before the danger rows
        assert_eq!(s.iter().filter(|(_, sep)| *sep).count(), 4);
        for i in [Lock, BarSettings, Purge, CloseBar] {
            assert!(s.iter().find(|(x, _)| *x == i).unwrap().1, "{i:?} keeps its break");
        }
        assert!(!s[0].1); // no divider over the first row
    }

    #[test]
    fn file_order_wins_and_minus_hides() {
        let v = of("bars\ncascade\n-close\nstacked\n");
        assert_eq!(items(&v), vec![BarSettings, Cascade, Stacked, SideBySide, ShowDesktop, TaskMgr, Lock, WinSettings, Personalization, DiskCleaner, Hardware, Opacity, Oxid, Purge]);
    }

    #[test]
    fn a_hidden_item_stays_hidden_and_unknown_lines_are_skipped() {
        let v = of("-close\n# a comment\n\n-winset\nnope\nlock\n");
        let shown_items = items(&v);
        assert!(!shown_items.contains(&CloseBar));
        assert!(!shown_items.contains(&WinSettings));
        assert_eq!(shown_items[0], Lock);
        assert_eq!(shown_items.len(), CATALOG.len() - 2);
        // a later line wins: the same item hidden and then named is shown
        assert!(of("-close\nclose\n").iter().any(|e| matches!(e, Entry::Item(x) if *x == CloseBar)));
        assert!(!of("close\n-close\n").iter().any(|e| matches!(e, Entry::Item(x) if *x == CloseBar)));
    }

    #[test]
    fn dividers_stand_where_the_file_puts_them() {
        let v = of("lock\n---\nbars\n");
        assert_eq!(v[0], Entry::Item(Lock));
        assert_eq!(v[1], Entry::Divider);
        assert_eq!(v[2], Entry::Item(BarSettings));
        // the unmentioned items follow whole, after the named block
        assert_eq!(v[3], Entry::Item(Cascade));
        let s = shown(&v, |_| true);
        assert_eq!(s[0], (Lock, false));
        assert_eq!(s[1], (BarSettings, true));
        assert_eq!(s[2], (Cascade, false));
    }

    #[test]
    fn round_trip_keeps_the_dividers_and_the_hidden() {
        let v = of("-oxid\nlock\n---\nbars\n");
        assert!(!items(&v).contains(&Oxid));
        let text = serialize(&v);
        assert_eq!(parse(&text), v);
        assert!(text.starts_with("lock\n---\nbars\n"));
        assert!(text.contains("-oxid\n"));
        assert_eq!(text.lines().last(), Some("-oxid"));
        // an item the file never mentions stands last, shown (a version that adds one puts it on the menu)
        let mut v = of("lock\n");
        assert_eq!(v.pop(), Some(Entry::Item(CloseBar)));
        assert_eq!(v[0], Entry::Item(Lock));
    }

    #[test]
    fn a_divider_that_cannot_show_drops_on_the_way_to_the_screen() {
        // at the top, doubled, after the last row: none of them shows
        let s = shown(&of("---\nlock\n---\n---\nbars\n---\n"), |_| true);
        assert_eq!(s[0], (Lock, false));
        assert_eq!(s[1], (BarSettings, true));
        // a divider above an item that is not on this bar goes with it, the next one keeps its own
        let s = shown(&of("lock\n---\noxid\n---\nbars\n"), |i| i != Oxid);
        assert_eq!(s[0], (Lock, false));
        assert_eq!(s[1], (BarSettings, true));
        assert_eq!(s[2], (Cascade, false));
    }

    #[test]
    fn shift_moves_items_past_the_dividers_and_wraps() {
        let mut v = of("cascade\n---\nstacked\n");
        assert!(shifted(&mut v, Cascade, false));
        assert_eq!(&v[..3], &[Entry::Item(Stacked), Entry::Divider, Entry::Item(Cascade)]);
        assert!(shifted(&mut v, Cascade, true));
        assert_eq!(&v[..3], &[Entry::Item(Cascade), Entry::Divider, Entry::Item(Stacked)]);
        // the first item moved up wraps to the end, the dividers stay in their gaps
        let mut w = default_order();
        assert!(shifted(&mut w, Cascade, true));
        assert_eq!(w[0], Entry::Item(CloseBar));
        assert_eq!(w[1], Entry::Item(Stacked));
        assert_eq!(w[17], Entry::Divider);
        assert_eq!(w[18], Entry::Item(Cascade));
        // the last item moved down wraps to the front
        let mut u = default_order();
        assert!(shifted(&mut u, CloseBar, false));
        assert_eq!(u[0], Entry::Item(CloseBar));
        assert_eq!(u[1], Entry::Item(Stacked));
        // an item that is not shown does not move
        let mut h = of("-lock\n");
        assert!(!shifted(&mut h, Lock, true));
        assert!(!items(&h).contains(&Lock));
    }

    #[test]
    fn the_divider_toggle_puts_one_above_and_takes_it_back() {
        let mut v = of("lock\nbars\n");
        assert!(divided(&mut v, BarSettings));
        assert_eq!(&v[..3], &[Entry::Item(Lock), Entry::Divider, Entry::Item(BarSettings)]);
        assert!(has_divider_above(&v, BarSettings));
        assert!(!has_divider_above(&v, Lock));
        assert!(!divided(&mut v, BarSettings)); // the same toggle takes it away
        assert!(!v.contains(&Entry::Divider));
        // the first row takes none: a divider there would never show
        assert!(!divided(&mut v, Lock));
        assert_eq!(v, of("lock\nbars\n"));
        // one the file already carries is seen, and the toggle takes it away
        let mut w = of("lock\n---\nbars\n");
        assert!(has_divider_above(&w, BarSettings));
        assert!(!divided(&mut w, BarSettings));
        assert!(!w.contains(&Entry::Divider));
    }

    #[test]
    fn serialize_leaves_a_divider_out_where_it_would_never_show() {
        // leading and doubled dividers get no line; the breaks that stand between rows keep their own —
        // the file's last one stands before the items the file does not mention, which follow whole
        let text = serialize(&of("---\nlock\n---\n---\nbars\n---\n"));
        assert!(text.starts_with("lock\n---\nbars\n"));
        assert!(!text.contains("---\n---"));
        assert_eq!(text.matches("---").count(), 2);
        // a divider after the very last row of a whole order cannot show and gets no line
        let mut whole = default_order();
        whole.push(Entry::Divider);
        assert_eq!(serialize(&whole).matches("---").count(), 4);
    }
}
