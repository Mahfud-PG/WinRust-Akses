//! topbar: widgets: the built-in processor and memory ones (#205) and the mods'. The `widget` blocks of the mods run in rs-launcher (with the user's normal rights, never in this
//! elevated bar); their texts arrive in %LOCALAPPDATA%\WinRust\widgets.txt, one per line, rewritten only when one
//! changes. They sit as small pills between the tray icons and the system group. Not on a side bar: text does not fit.
//!
//! A pill keeps the room it was given. `Layout` takes the widgets' width off the row (`sys.0 - widgets::width()`), and the
//! tray, the button width and the start of the row are laid out from that number. Measuring the text as it is at the
//! moment made "CPU 9%" and "CPU 100%" two different widths, so the whole bar (icons included) jumped sideways every time
//! the value was repainted (#466).
use super::*;
use std::sync::Mutex;

static TEXTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static STAMP: Mutex<Option<std::time::SystemTime>> = Mutex::new(None);

fn file() -> Option<PathBuf> {
    winrust_common::mods::widgets_file()
}

static OWN: Mutex<Vec<String>> = Mutex::new(Vec::new()); // the built-in ones, left of the mods'
static TIMES: Mutex<(u64, u64)> = Mutex::new((0, 0)); // (idle, total) processor time at the last look

/// Percent busy between two (idle, total) readings.
fn busy(was: (u64, u64), now: (u64, u64)) -> u64 {
    let (idle, total) = (now.0.saturating_sub(was.0), now.1.saturating_sub(was.1));
    if total == 0 { 0 } else { (total.saturating_sub(idle) * 100 + total / 2) / total }
}

/// Busy percent of the graphics card as Task Manager counts it: the processes of one engine add up, the busiest engine wins.
fn gpu_load() -> u32 {
    use windows_sys::Win32::System::Performance::*;
    static QUERY: std::sync::OnceLock<Option<(usize, usize)>> = std::sync::OnceLock::new();
    let &Some((query, counter)) = QUERY.get_or_init(|| unsafe {
        let (mut q, mut c) = (std::ptr::null_mut(), std::ptr::null_mut());
        let path = wide(r"\GPU Engine(*)\Utilization Percentage");
        (PdhOpenQueryW(null(), 0, &mut q) == 0 && PdhAddEnglishCounterW(q, path.as_ptr(), 0, &mut c) == 0).then_some((q as usize, c as usize))
    }) else { return 0 };
    unsafe {
        if PdhCollectQueryData(query as _) != 0 {
            return 0;
        }
        let (mut size, mut count) = (0u32, 0u32);
        if PdhGetFormattedCounterArrayW(counter as _, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) != PDH_MORE_DATA || size == 0 {
            return 0;
        }
        let mut buf = vec![0u64; size as usize / 8 + 8]; // u64: the alignment the items need
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        if PdhGetFormattedCounterArrayW(counter as _, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
            return 0;
        }
        busiest_engine((0..count as usize).filter_map(|i| {
            let it = &*items.add(i);
            if it.szName.is_null() || it.FmtValue.CStatus != 0 {
                return None;
            }
            let n = (0..).take_while(|&n| *it.szName.add(n) != 0).count();
            Some((String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, n)), it.FmtValue.Anonymous.doubleValue))
        }))
    }
}

/// Instances are "pid_1_luid_A_B_phys_0_eng_3_engtype_3D": one engine is everything after the process id.
fn busiest_engine(items: impl Iterator<Item = (String, f64)>) -> u32 {
    let mut sum = std::collections::HashMap::new();
    for (name, v) in items {
        let engine = name.find("luid_").map_or(name.as_str(), |i| &name[i..]).to_string();
        *sum.entry(engine).or_insert(0.0) += v;
    }
    sum.into_values().fold(0.0, f64::max).clamp(0.0, 100.0).round() as u32
}

#[cfg(test)]
mod gpu_tests {
    #[test]
    fn processes_of_one_engine_add_up() {
        let v = [("pid_1_luid_A_eng_0_engtype_3D", 20.0), ("pid_2_luid_A_eng_0_engtype_3D", 30.0), ("pid_1_luid_A_eng_1_engtype_Copy", 40.0)];
        assert_eq!(super::busiest_engine(v.iter().map(|&(n, x)| (n.to_string(), x))), 50);
    }
}

static NET: Mutex<Option<(std::time::Instant, u64, u64)>> = Mutex::new(None); // (when, bytes in, bytes out) at the last look

/// Bytes received and sent by the physical adapters that are up (virtual ones would count the same traffic twice).
fn net_octets() -> (u64, u64) {
    use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let (mut rx, mut tx) = (0u64, 0u64);
    unsafe {
        if GetIfTable2(&mut t) != 0 || t.is_null() {
            return (0, 0);
        }
        let rows = std::slice::from_raw_parts((*t).Table.as_ptr(), (*t).NumEntries as usize);
        for r in rows.iter().filter(|r| r.OperStatus == 1 && r.InterfaceAndOperStatusFlags._bitfield & 1 != 0) {
            rx += r.InOctets;
            tx += r.OutOctets;
        }
        FreeMibTable(t as _);
    }
    (rx, tx)
}

/// A rate in at most 4 characters ("512B", "34K", "1.2M", "120M"), so the pill never needs more than `sample` gives it.
fn rate(bytes: u64) -> String {
    let b = bytes as f64;
    if bytes < 1000 { format!("{bytes}B") }
    else if b < 1000.0 * 1024.0 { format!("{:.0}K", b / 1024.0) }
    else if b < 10.0 * 1048576.0 { format!("{:.1}M", b / 1048576.0) }
    else { format!("{:.0}M", (b / 1048576.0).min(999.0)) }
}

fn net_text() -> String {
    let (rx, tx) = net_octets();
    let now = std::time::Instant::now();
    let was = NET.lock().unwrap().replace((now, rx, tx));
    let (down, up) = match was {
        Some((t, r0, t0)) if now > t => {
            let secs = (now - t).as_secs_f64();
            ((rx.saturating_sub(r0) as f64 / secs) as u64, (tx.saturating_sub(t0) as f64 / secs) as u64)
        }
        _ => (0, 0),
    };
    format!("↓{} ↑{}", rate(down), rate(up))
}

const HISTORY: usize = 6;
static LOAD: Mutex<[u8; HISTORY]> = Mutex::new([0; HISTORY]);

fn record(samples: &mut [u8; HISTORY], percent: u8) -> bool {
    let before = *samples;
    samples.rotate_left(1);
    samples[HISTORY - 1] = percent;
    *samples != before
}

pub(crate) fn meter_width() -> i32 {
    if crate::opt(Opt::CpuWidget) == 2 && !vert() { sc(30) } else { 0 }
}

pub(crate) fn cpu_tip() -> String {
    format!("CPU {}%", LOAD.lock().unwrap()[HISTORY - 1])
}

// Six one-second samples, newest at the right. A faint full-height track shows the scale.
unsafe fn paint_meter(dc: HDC, left: i32, mid: i32, w: i32) {
    let p = pal();
    let samples = *LOAD.lock().unwrap();
    let h = sc(18);
    let start = left + (w - sc(23)) / 2;
    for (i, &pct) in samples.iter().enumerate() {
        let x = i as i32 * 4;
        let r = RECT { left: start + sc(x), right: start + sc(x + 3), top: mid - h / 2, bottom: mid - h / 2 + h };
        fill(dc, r, mix(p.bg, p.text, 0.14), sc(2));
        let height = ((h * pct as i32 + 50) / 100).max(sc(2));
        let color = if i == HISTORY - 1 { p.text } else { p.accent };
        fill(dc, RECT { top: r.bottom - height, ..r }, color, sc(2));
    }
}

/// (idle, total) processor time so far.
fn cpu_times() -> (u64, u64) {
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let mut t: [FILETIME; 3] = unsafe { zeroed() };
    let [idle, kernel, user] = &mut t;
    unsafe { GetSystemTimes(idle, kernel, user) };
    let n = |f: &FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    (n(&t[0]), n(&t[1]) + n(&t[2])) // kernel time includes the idle time
}

/// Percent of the physical memory in use.
fn mem_load() -> u32 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m: MEMORYSTATUSEX = unsafe { zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    unsafe { GlobalMemoryStatusEx(&mut m) };
    m.dwMemoryLoad
}

/// The island's line, "CPU 12%  RAM 40%  ↓2K ↑15K", read at most once a second. It keeps its own last readings: the
/// bar's pills keep theirs, and two readers of one pair would each measure only part of the interval.
pub(crate) fn island_stats() -> String {
    type Last = (std::time::Instant, (u64, u64), u64, u64, String);
    static LAST: Mutex<Option<Last>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    let now = std::time::Instant::now();
    if let Some(l) = last.as_ref().filter(|l| now.duration_since(l.0).as_millis() < 1000) {
        return l.4.clone();
    }
    let (cpu, (rx, tx), mem) = (cpu_times(), net_octets(), mem_load());
    let text = match last.as_ref() {
        Some((t, c0, r0, t0, _)) => {
            let secs = now.duration_since(*t).as_secs_f64().max(0.001);
            let per_s = |b: u64, a: u64| (b.saturating_sub(a) as f64 / secs) as u64;
            format!("CPU {}%   RAM {mem}%   ↓{} ↑{}", busy(*c0, cpu), rate(per_s(rx, *r0)), rate(per_s(tx, *t0)))
        }
        None => format!("CPU –   RAM {mem}%   ↓– ↑–"), // a rate needs two readings
    };
    *last = Some((now, cpu, rx, tx, text.clone()));
    text
}

fn own() -> (Vec<String>, bool) {
    let mut changed = false;
    let mut v = Vec::new();
    let mut cpu: Option<String> = None;
    if crate::opt(Opt::CpuWidget) != 0 {
        let now = cpu_times();
        let was = std::mem::replace(&mut *TIMES.lock().unwrap(), now);
        let pct = busy(was, now) as u8;
        if crate::opt(Opt::CpuWidget) == 2 {
            changed = record(&mut LOAD.lock().unwrap(), pct);
        } else {
            cpu = Some(format!("CPU {pct}%"));
        }
    }
    let mut ram: Option<String> = None;
    if crate::opt(Opt::MemWidget) != 0 {
        ram = Some(format!("RAM {}%", mem_load()));
    }
    // compact (the default off): CPU and RAM share one pill, CPU over RAM, instead of two pills of the row
    match (cpu, ram) {
        (Some(c), Some(r)) if crate::opt(Opt::CompactStats) != 0 => v.push(format!("{c}\n{r}")),
        (c, r) => {
            v.extend(c);
            v.extend(r);
        }
    }
    if crate::opt(Opt::GpuWidget) != 0 {
        v.push(format!("GPU {}%", gpu_load()));
    }
    if crate::opt(Opt::NetWidget) != 0 {
        v.push(net_text());
    }
    (v, changed)
}

fn texts() -> Vec<String> {
    let mut v = OWN.lock().unwrap().clone();
    v.extend(TEXTS.lock().unwrap().iter().cloned());
    v
}

/// Once a second: true when a widget's text changed.
pub(crate) fn poll() -> bool {
    let (new, meter_changed) = own();
    let changed = std::mem::replace(&mut *OWN.lock().unwrap(), new.clone()) != new;
    poll_mods() | changed | meter_changed
}

/// Reads the file again when it changed; true when the texts did.
fn poll_mods() -> bool {
    let Some(f) = file() else { return false };
    let stamp = std::fs::metadata(&f).and_then(|m| m.modified()).ok();
    if *STAMP.lock().unwrap() == stamp {
        return false;
    }
    *STAMP.lock().unwrap() = stamp;
    let new = parse(&std::fs::read_to_string(&f).unwrap_or_default());
    let mut t = TEXTS.lock().unwrap();
    let changed = *t != new;
    *t = new;
    changed
}

/// At most 6 widgets of at most 40 characters: a mod must not push the tray off the bar.
fn parse(s: &str) -> Vec<String> {
    winrust_common::mods::parse_widgets(s)
}

const PAD: i32 = 10; // inside a pill, each side
const GAP: i32 = 4;

/// The widest a built-in pill can get: a percentage is 0..100, so "CPU 100%" needs the room "CPU 9%" gets as well.
fn sample(s: &str) -> &str {
    if s.contains('\n') {
        "CPU 100%\nRAM 100%" // the compact pill: each of its lines is measured at its own widest
    } else if s.starts_with("CPU ") {
        "CPU 100%"
    } else if s.starts_with("RAM ") {
        "RAM 100%"
    } else if s.starts_with("GPU ") {
        "GPU 100%"
    } else if s.starts_with('↓') {
        "↓999M ↑999M"
    } else {
        s // a mod's own text: no pattern to widen it to, the latch below keeps it from wobbling
    }
}

/// (the digit cell the widths were latched at, the pill widths)
static SLOTS: Mutex<(i32, Vec<i32>)> = Mutex::new((0, Vec::new()));

/// Pill widths for these texts: whole digit cells, and never smaller than a pill has already been in this run, so a value
/// that gains or loses a digit (or a mod that rewrites its text) cannot resize anything on the bar.
fn slots(dc: HDC, f: HFONT, t: &[String]) -> Vec<i32> {
    let cell = unsafe { text_size(dc, f, "0").0.max(1) };
    let mut g = SLOTS.lock().unwrap();
    if g.0 != cell || g.1.len() != t.len() {
        *g = (cell, vec![0; t.len()]); // another scale or face, or another set of widgets: measure afresh
    }
    for (i, s) in t.iter().enumerate() {
        let sam = sample(s);
        let want = if sam.contains('\n') {
            sam.lines().map(|l| unsafe { text_size(dc, f, l).0 }).max().unwrap_or(0) + 2 * sc(PAD)
        } else {
            (unsafe { text_size(dc, f, sam).0 }) + 2 * sc(PAD)
        };
        let want = (want + cell - 1) / cell * cell; // a digit more is a whole cell, never half of one
        if want > g.1[i] {
            g.1[i] = want;
        }
    }
    g.1.clone()
}

/// The width the widgets take on the bar (0 without any, or on a side bar).
pub(crate) fn width() -> i32 {
    let t = texts();
    if t.is_empty() || vert() {
        return meter_width();
    }
    unsafe {
        let [_, f_small, _, _] = bar_fonts();
        let dc = CreateCompatibleDC(null_mut());
        let w: i32 = slots(dc, f_small, &t).iter().map(|w| w + sc(GAP)).sum::<i32>() + sc(GAP);
        DeleteDC(dc);
        w + meter_width()
    }
}

pub(crate) unsafe fn paint(dc: HDC, x0: i32, top: i32, bot: i32) {
    let meter = meter_width();
    if meter > 0 {
        paint_meter(dc, x0, (top + bot) / 2, meter);
    }
    let t = texts();
    if t.is_empty() || vert() {
        return;
    }
    let [_, f_small, _, _] = bar_fonts();
    let ws = slots(dc, f_small, &t); // the widths `width()` gave the layout: a pill keeps its size when it is repainted
    let mut x = x0 + meter + sc(GAP);
    let (pt, pb) = (top + sc(4), bot - sc(4));
    for (i, s) in t.iter().enumerate() {
        let w = ws.get(i).copied().unwrap_or(0);
        fill(dc, RECT { left: x, top: pt, right: x + w, bottom: pb }, mix(pal().bg, pal().hover, 0.8), sc(8));
        SelectObject(dc, f_small);
        if s.contains('\n') {
            // the compact pill: one line per reading, each centred in its own half, never overlapping
            let slot = (pb - pt) / s.lines().count() as i32;
            for (k, l) in s.lines().enumerate() {
                let lt = pt + k as i32 * slot;
                text(dc, l, RECT { left: x, top: lt, right: x + w, bottom: lt + slot }, pal().text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        } else {
            text(dc, s, RECT { left: x, top: pt, right: x + w, bottom: pb }, pal().text, DT_CENTER);
        }
        x += w + sc(GAP);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rates_are_short() {
        assert_eq!(super::rate(0), "0B");
        assert_eq!(super::rate(999), "999B");
        assert_eq!(super::rate(1000), "1K");
        assert_eq!(super::rate(34 * 1024), "34K");
        assert_eq!(super::rate(1_500_000), "1.4M");
        assert_eq!(super::rate(120 * 1048576), "120M");
        assert_eq!(super::rate(u64::MAX), "999M");
    }

    #[test]
    fn processor_load_is_the_share_not_idle() {
        assert_eq!(super::busy((100, 200), (150, 400)), 75);
        assert_eq!(super::busy((0, 0), (0, 0)), 0);
    }

    #[test]
    fn meter_keeps_six_samples_and_stops_repainting_at_rest() {
        let mut samples = [0; super::HISTORY];
        for v in [100, 0, 25, 50, 75, 99, 30] {
            assert!(super::record(&mut samples, v));
        }
        assert_eq!(samples, [0, 25, 50, 75, 99, 30]);
        for _ in 0..5 { assert!(super::record(&mut samples, 30)); }
        assert!(!super::record(&mut samples, 30));
    }

    #[test]
    fn caps() {
        let many = (0..9).map(|i| format!("w{i}")).collect::<Vec<_>>().join("\n");
        assert_eq!(super::parse(&many).len(), 6);
        assert_eq!(super::parse(&"x".repeat(80))[0].chars().count(), 40);
        assert_eq!(super::parse("\n  \nCPU 5%\n"), vec!["CPU 5%"]);
    }

    #[test]
    fn a_built_in_pill_is_measured_at_its_widest() {
        // 9% and 100% must be the same pill: the layout takes its width, so the value must not move the tray
        assert_eq!(super::sample("CPU 9%"), "CPU 100%");
        assert_eq!(super::sample("RAM 7%"), "RAM 100%");
        assert_eq!(super::sample("CPU 100%"), "CPU 100%");
        assert_eq!(super::sample("12:30"), "12:30"); // a mod's own text is taken as it is
    }

    #[test]
    fn the_compact_pill_is_measured_at_both_lines_widest() {
        assert_eq!(super::sample("CPU 9%\nRAM 7%"), "CPU 100%\nRAM 100%");
        assert!(super::sample("CPU 9%\nRAM 7%").lines().all(|l| super::sample(l) == l)); // each line already stands at its widest
    }
}
