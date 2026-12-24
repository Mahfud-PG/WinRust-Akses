//! topbar: the settings files and use counters.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

pub(super) static OPT_VALS: std::sync::OnceLock<[std::sync::atomic::AtomicU32; OPTS.len()]> = std::sync::OnceLock::new();

pub(super) fn appdata_file(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(name)
}

fn read_opt_file(name: &str) -> Option<u32> {
    std::fs::read_to_string(appdata_file(name)).ok().and_then(|s| s.trim().parse().ok())
}

const ISLAND_REST_LINE: u32 = 0;
const ISLAND_REST_PILL: u32 = 2;

/// Maps legacy Dynamic Island files onto `Opt::IslandRest` when `topbar-island-rest.txt` is absent.
/// `set_opt` deletes files when set to 0, so on real upgrades legacy flags are absent or non-zero:
/// `IslandSlim` (1) folded the island into a thin line at rest, while `IslandKeepOpen` (1) without
/// `IslandSlim` kept it visible instead of folding to a line.
fn resolve_island_rest(rest: Option<u32>, slim: Option<u32>, keep_open: Option<u32>) -> u32 {
    if let Some(v) = rest {
        return v;
    }
    if slim.is_some_and(|v| v != 0) {
        return ISLAND_REST_LINE;
    }
    if keep_open.is_some_and(|v| v != 0) {
        return ISLAND_REST_PILL;
    }
    ISLAND_REST_LINE
}

pub(super) fn opt_vals() -> &'static [std::sync::atomic::AtomicU32; OPTS.len()] {
    OPT_VALS.get_or_init(|| {
        let raw = OPTS.map(|(_, f)| read_opt_file(f));
        let mut vals = raw.map(|v| v.unwrap_or(0));
        vals[Opt::IslandRest as usize] = resolve_island_rest(
            raw[Opt::IslandRest as usize],
            raw[Opt::IslandSlim as usize],
            raw[Opt::IslandKeepOpen as usize],
        );
        vals.map(Into::into)
    })
}

pub(crate) fn opt(o: Opt) -> u32 {
    opt_vals()[o as usize].load(Relaxed)
}

/// Windows-style Start's Recent layout. The original toggle saved 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum StartRecentLayout {
    Off = 0,
    Vertical = 1,
    Horizontal = 2,
}

impl StartRecentLayout {
    fn from_opt(value: u32) -> Self {
        match value {
            1 => Self::Vertical,
            2 => Self::Horizontal,
            _ => Self::Off,
        }
    }
}

pub(crate) fn start_recent_layout() -> StartRecentLayout {
    StartRecentLayout::from_opt(opt(Opt::StartRecent))
}

#[cfg(test)]
#[test]
fn start_recent_layout_preserves_the_legacy_flag() {
    use StartRecentLayout::*;
    assert_eq!(StartRecentLayout::from_opt(0), Off);
    assert_eq!(StartRecentLayout::from_opt(1), Vertical);
    assert_eq!(StartRecentLayout::from_opt(2), Horizontal);
    assert_eq!(StartRecentLayout::from_opt(3), Off);
    assert_eq!([Off as u32, Vertical as u32, Horizontal as u32], [0, 1, 2]);
}

/// The air on each side of an app icon, in logical px, by the Spacing option: normal, tight, tighter, wide, very wide.
/// The settings list shows them narrowest first.
pub(crate) const SPACING_AIR: [i32; 5] = [8, 4, 6, 11, 14];

fn spacing_air() -> i32 {
    SPACING_AIR.get(opt(Opt::Spacing) as usize).copied().unwrap_or(SPACING_AIR[0])
}

/// How much wider (or narrower) than normal an icon-only app button is, in logical px: both sides' air.
pub(crate) fn spacing_delta() -> i32 {
    2 * (spacing_air() - SPACING_AIR[0])
}

/// The air on each side of an app icon, scaled: what `fit::compact_width` adds to the icon.
pub(crate) fn icon_air() -> i32 {
    sc(spacing_air())
}

/// PrtSc and the island's Screenshot button share this choice. 1 selects an area, 2 captures the whole screen;
/// unset defaults to the whole screen, regardless of the selected style.
pub(crate) fn prtsc_region() -> bool {
    prtsc_region_of(opt(Opt::PrtScRegion))
}
pub(crate) fn prtsc_region_of(set: u32) -> bool {
    set == 1
}

pub(crate) fn uncombine() -> bool {
    opt(Opt::NeverCombine) != 0
}

pub(super) fn show_labels() -> bool {
    uncombine() && !vert()
}

pub(super) fn fit_mode() -> bool {
    fit::keep_natural_widths(opt(Opt::FitContent) != 0, floating_bar()) && !vert()
}

pub(crate) unsafe fn win_title(w: HWND) -> String {
    let mut b = [0u16; 256];
    let n = GetWindowTextW(w, b.as_mut_ptr(), 256).max(0) as usize;
    let t = String::from_utf16_lossy(&b[..n]);
    if !t.trim().is_empty() {
        return t;
    }
    let exe = exe_of(w);
    std::path::Path::new(&exe).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string()
}

pub(crate) fn set_opt(o: Opt, v: u32) {
    opt_vals()[o as usize].store(v, Relaxed);
    let f = appdata_file(OPTS[o as usize].1);
    let _ = if v == 0 { std::fs::remove_file(f) } else { std::fs::write(f, v.to_string()) };
    // The global reset uses the same setting path as the explicit Off choice.
    if matches!(o, Opt::StartRecent) && StartRecentLayout::from_opt(v) == StartRecentLayout::Off {
        crate::fly::clear_windows_recent();
    }
    // Clear legacy Dynamic Island files once the user saves the new rest setting so 0 is not overridden on next start.
    if matches!(o, Opt::IslandRest) {
        for legacy in [Opt::IslandSlim, Opt::IslandKeepOpen] {
            opt_vals()[legacy as usize].store(0, Relaxed);
            let _ = std::fs::remove_file(appdata_file(OPTS[legacy as usize].1));
        }
    }
}

/// Launches of the app called `name` (lower case). Shared with the search card, which counts its launches too.
pub(super) fn uses(name: &str) -> u32 {
    winrust_common::usage::count(name)
}

/// Counts one launch of the shortcut at `path` (by file name, so the same app pinned and in Start counts together).
pub(super) fn bump(path: &str) {
    bump_name(&std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy());
}

/// Counts one launch of the app called `name` (Start search ranks by it).
pub(super) fn bump_name(name: &str) {
    let name = name.to_lowercase();
    winrust_common::usage::bump(&name); // on top of what the search card counted since
    stamp(&name);
    RECENT_GEN.fetch_add(1, Relaxed); // also when the stamp was too fresh to write: the count changed
}

/// When each app was last used, unix seconds, by the name its launches are counted under (topbar-recent.txt): Start's
/// recent apps in the macOS style.
static RECENT: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
/// Goes up whenever a use is counted or stamped: Start orders its list again.
pub(super) static RECENT_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub(super) fn last_used(name: &str) -> u64 {
    RECENT
        .lock()
        .unwrap()
        .get_or_insert_with(|| std::fs::read_to_string(appdata_file("topbar-recent.txt")).unwrap_or_default().lines().filter_map(|l| l.rsplit_once('\t')).filter_map(|(k, n)| Some((k.to_string(), n.parse().ok()?))).collect())
        .get(name)
        .copied()
        .unwrap_or(0)
}

/// The app called `name` (lower case) was used now. One it was stamped for in the last 20 seconds is left alone, so
/// going back and forth between two windows does not write a file each time.
pub(super) fn stamp(name: &str) {
    let (was, now) = (last_used(name), unix_now()); // loads the file first
    if name.is_empty() || now.saturating_sub(was) < 20 {
        return;
    }
    let mut g = RECENT.lock().unwrap();
    let m = g.as_mut().unwrap();
    m.insert(name.to_string(), now);
    // the newest 200 are plenty for a list of a dozen
    if m.len() > 240 {
        let mut all: Vec<(String, u64)> = m.drain().collect();
        all.sort_by(|a, b| b.1.cmp(&a.1));
        all.truncate(200);
        m.extend(all);
    }
    let _ = std::fs::write(appdata_file("topbar-recent.txt"), m.iter().map(|(k, n)| format!("{k}\t{n}\n")).collect::<String>());
    RECENT_GEN.fetch_add(1, Relaxed);
}

/// The app in front counts as used now, however it was started (the macOS style's recent apps). Once a second: only
/// a change of the window in front does any work.
pub(super) unsafe fn note_front() {
    thread_local! { static FRONT: Cell<isize> = const { Cell::new(0) }; }
    if !mac() {
        return;
    }
    let w = GetForegroundWindow();
    if w.is_null() || FRONT.replace(w as isize) == w as isize {
        return;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(w, &mut pid);
    if pid == windows_sys::Win32::System::Threading::GetCurrentProcessId() {
        return; // the bar's own panels
    }
    let exe = exe_of(w);
    if !exe.is_empty() {
        stamp(&mac::real_name(&exe, w, "").to_lowercase());
    }
}

pub(super) fn lnk_uses(lnk: &std::path::Path) -> u32 {
    uses(&lnk.file_stem().unwrap_or_default().to_string_lossy().to_lowercase())
}

pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_region_is_opt_in_and_style_independent() {
        assert!(!prtsc_region_of(0)); // the documented default is the whole screen for every style
        assert!(prtsc_region_of(1));
        assert!(!prtsc_region_of(2));
        assert!(!prtsc_region_of(u32::MAX));
    }

    #[test]
    fn spacing_normal_keeps_the_old_air_and_the_choices_are_ordered() {
        assert_eq!(SPACING_AIR[0], 8); // unset = the width every bar had before the option
        let width = |i: usize| crate::fit::compact_width(24, SPACING_AIR[i]);
        // narrowest first, as the settings list shows them: tight, tighter, normal, wide, very wide
        let order = [1, 2, 0, 3, 4].map(width);
        assert!(order.windows(2).all(|p| p[0] < p[1]), "{order:?}");
        assert!(SPACING_AIR.iter().all(|&a| a > 0));
    }

    #[test]
    fn legacy_island_settings_migrate_when_new_files_are_absent() {
        assert_eq!(resolve_island_rest(Some(1), Some(1), Some(1)), 1);
        assert_eq!(resolve_island_rest(None, Some(1), None), ISLAND_REST_LINE);
        assert_eq!(resolve_island_rest(None, Some(1), Some(1)), ISLAND_REST_LINE);
        assert_eq!(resolve_island_rest(None, None, Some(1)), ISLAND_REST_PILL);
        assert_eq!(resolve_island_rest(None, Some(0), Some(1)), ISLAND_REST_PILL);
        assert_eq!(resolve_island_rest(None, Some(0), None), ISLAND_REST_LINE);
        assert_eq!(resolve_island_rest(None, None, None), ISLAND_REST_LINE);
    }
}
