//! `notify <title> <text> [--open <file or link>]` shows a card in the screen corner and records it; `notify` alone
//! opens the notification centre. "Do not disturb" there keeps the record and shows nothing.
//! Only its own notifications: reading other apps' toasts needs a Store package identity.
use crate::{
    anim,
    draw::{self, Font},
    gui::*,
};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::Time::{FileTimeToSystemTime, SystemTimeToFileTime},
    UI::Shell::ShellExecuteW,
};
use winrust_common::{style::pal, t};

fn history() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"WinRust\notifications.tsv"))
}

/// The file whose presence means "do not disturb".
fn quiet_flag() -> Option<PathBuf> {
    Some(history()?.with_file_name("notifications.quiet"))
}

fn quiet() -> bool {
    quiet_flag().is_some_and(|p| p.exists())
}

/// (body, what the Open button opens).
pub fn split_open(args: &[String]) -> (String, Option<String>) {
    match args.iter().position(|a| a == "--open") {
        Some(i) => (args[..i].join(" "), args.get(i + 1).cloned()),
        None => (args.join(" "), None),
    }
}

/// One history line; tabs and newlines in the texts become spaces.
pub fn line(time: &str, title: &str, text: &str, open: Option<&str>) -> String {
    let clean = |s: &str| s.replace(['\t', '\r', '\n'], " ");
    format!("{}\t{}\t{}\t{}\n", clean(time), clean(title), clean(text), clean(open.unwrap_or("")))
}

fn local() -> SYSTEMTIME {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    t
}

fn stamp(t: &SYSTEMTIME) -> String {
    format!("{}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
}

fn now() -> String {
    stamp(&local())
}

fn yesterday() -> String {
    let (mut ft, mut st): (FILETIME, SYSTEMTIME) = unsafe { std::mem::zeroed() };
    unsafe {
        SystemTimeToFileTime(&local(), &mut ft);
        let day = ((ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64) - 864_000_000_000;
        ft = FILETIME { dwLowDateTime: day as u32, dwHighDateTime: (day >> 32) as u32 };
        FileTimeToSystemTime(&ft, &mut st);
    }
    stamp(&st)[..10].to_string()
}

fn open_target(h: HWND, target: &str) {
    unsafe { ShellExecuteW(h, w("open").as_ptr(), w(target).as_ptr(), null(), null(), SW_SHOW) };
}

// ---------------------------------------------------------------- the card in the corner

const WIDTH: i32 = 364;
const LIFE_MS: f32 = 6500.0;
const IN_MS: f32 = 300.0;
const OUT_MS: f32 = 200.0;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    In,
    Shown,
    Out,
}

#[derive(Clone, Copy, PartialEq)]
enum Hot {
    None,
    Close,
    Button,
    Card,
}

#[derive(Clone, Copy)]
struct Geo {
    close: RECT,
    title: RECT,
    body: RECT,
    button: Option<RECT>,
    height: i32,
}

struct Card {
    title: String,
    body: String,
    open: Option<String>,
    geo: Geo,
    phase: Phase,
    since: Instant,
    last: Instant,
    shown: f32, // ms on screen without the pointer over it
    x: i32,
    y: i32,
    hover: bool,
    hot: Hot,
    rounded: bool, // Windows 11 rounds and borders it; elsewhere a border is drawn
}

thread_local!(static CARD: RefCell<Option<Card>> = const { RefCell::new(None) });

fn fonts() -> (Font, Font, Font) {
    (Font::new("Segoe UI", 11, 600), Font::new("Segoe UI", 10, 400), Font::new("Segoe UI", 9, 400))
}

fn geometry(body: &str, button: bool) -> Geo {
    let (cx, pad) = (px(WIDTH), px(18));
    let (tf, bf, _) = fonts();
    let dc = unsafe { GetDC(null_mut()) };
    let th = draw::height(dc, "Ag", cx - 2 * pad, &tf, DT_SINGLELINE);
    let bh = if body.is_empty() { 0 } else { draw::height(dc, body, cx - 2 * pad, &bf, DT_WORDBREAK | DT_EDITCONTROL).min(px(84)) };
    unsafe { ReleaseDC(null_mut(), dc) };
    let close = RECT { left: cx - px(42), top: px(8), right: cx - px(8), bottom: px(40) };
    let title = RECT { left: pad, top: px(46), right: cx - pad, bottom: px(46) + th };
    let body = RECT { left: pad, top: title.bottom + px(4), right: cx - pad, bottom: title.bottom + px(4) + bh };
    let mut bottom = body.bottom + px(18);
    let button = button.then(|| {
        let r = RECT { left: pad, top: bottom - px(4), right: cx - pad, bottom: bottom + px(30) };
        bottom = r.bottom + px(18);
        r
    });
    Geo { close, title, body, button, height: bottom + px(3) }
}

fn paint_card(dc: HDC, r: RECT, c: &Card) {
    let p = pal();
    let (tf, bf, sf) = fonts();
    let back = draw::card();
    draw::fill(dc, &r, back);
    if !c.rounded {
        draw::fill(dc, &RECT { right: r.left + 1, ..r }, p.line);
        draw::fill(dc, &RECT { left: r.right - 1, ..r }, p.line);
        draw::fill(dc, &RECT { bottom: r.top + 1, ..r }, p.line);
    }
    draw::icon(dc, px(18), px(16), px(16));
    draw::text(dc, "WinRust", RECT { left: px(42), top: px(12), right: px(260), bottom: px(36) }, p.dim, &sf, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    if c.hover {
        if c.hot == Hot::Close {
            draw::round(dc, &c.geo.close, px(10), anim::mix(back, p.text, 0.1), None);
        }
        draw::glyph(dc, "\u{E8BB}", c.geo.close, p.dim, 8);
    }
    draw::text(dc, &c.title, c.geo.title, p.text, &tf, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
    draw::text(dc, &c.body, c.geo.body, anim::mix(p.text, back, 0.25), &bf, DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS);
    if let Some(b) = c.geo.button {
        let ink = draw::on(p.accent);
        let fill = if c.hot == Hot::Button { anim::mix(p.accent, ink, 0.14) } else { p.accent };
        draw::round(dc, &b, px(10), fill, None);
        draw::text(dc, t!("Открыть", "Open", tw: "開啟"), b, ink, &Font::new("Segoe UI", 10, 600), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
    // the time left, shrinking; it waits while the pointer is over the card
    let bar = RECT { top: r.bottom - px(3), ..r };
    draw::fill(dc, &bar, anim::mix(back, p.accent, 0.18));
    let left = (1.0 - c.shown / LIFE_MS).clamp(0.0, 1.0);
    draw::fill(dc, &RECT { right: r.left + ((r.right - r.left) as f32 * left) as i32, ..bar }, p.accent);
}

fn set_layered(h: HWND, on: bool, alpha: u8) {
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let ex = if on { ex | WS_EX_LAYERED as isize } else { ex & !(WS_EX_LAYERED as isize) };
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex);
        if on {
            SetLayeredWindowAttributes(h, 0, alpha, LWA_ALPHA);
        }
    }
}

fn leave(h: HWND) {
    let started = CARD.with_borrow_mut(|c| match c {
        Some(c) if c.phase != Phase::Out => {
            c.phase = Phase::Out;
            c.since = Instant::now();
            true
        }
        _ => false,
    });
    if started {
        set_layered(h, true, 255);
    }
}

fn tick(h: HWND) {
    let Some((phase, since, last, x, y, hover)) = CARD.with_borrow(|c| c.as_ref().map(|c| (c.phase, c.since, c.last, c.x, c.y, c.hover))) else { return };
    let ms = since.elapsed().as_secs_f32() * 1000.0;
    let moving = anim::enabled();
    let place = |dx: f32, alpha: f32| unsafe {
        SetWindowPos(h, null_mut(), x + (dx * px(1) as f32) as i32, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        SetLayeredWindowAttributes(h, 0, (alpha.clamp(0.0, 1.0) * 255.0) as u8, LWA_ALPHA);
    };
    match phase {
        Phase::In => {
            let t = if moving { anim::ease(ms / IN_MS) } else { 1.0 };
            place((1.0 - t) * 56.0, t);
            if t >= 1.0 {
                // plain again, so Windows 11 rounds the corners
                set_layered(h, false, 255);
                CARD.with_borrow_mut(|c| {
                    if let Some(c) = c {
                        (c.phase, c.last) = (Phase::Shown, Instant::now());
                    }
                });
                unsafe { InvalidateRect(h, null(), 0) };
            }
        }
        Phase::Shown => {
            let dt = if hover { 0.0 } else { last.elapsed().as_secs_f32() * 1000.0 };
            let done = CARD.with_borrow_mut(|c| {
                let c = c.as_mut().unwrap();
                (c.shown, c.last) = (c.shown + dt, Instant::now());
                c.shown >= LIFE_MS
            });
            let (cx, cy) = client(h);
            unsafe { InvalidateRect(h, &RECT { left: 0, top: cy - px(3), right: cx, bottom: cy }, 0) };
            if done {
                leave(h);
            }
        }
        Phase::Out => {
            let t = if moving { (ms / OUT_MS).min(1.0) } else { 1.0 };
            place(t * t * 28.0, 1.0 - t);
            if t >= 1.0 {
                unsafe { DestroyWindow(h) };
            }
        }
    }
}

fn hit(c: &Card, at: (i32, i32)) -> Hot {
    if draw::inside(&c.geo.close, at) {
        Hot::Close
    } else if c.geo.button.is_some_and(|b| draw::inside(&b, at)) {
        Hot::Button
    } else {
        Hot::Card
    }
}

unsafe extern "system" fn toast_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => draw::paint(h, |dc, r| CARD.with_borrow(|c| c.as_ref().map(|c| paint_card(dc, r, c))).unwrap_or(())),
        WM_TIMER => tick(h),
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            let at = draw::point(lp);
            let changed = CARD.with_borrow_mut(|c| {
                let c = c.as_mut()?;
                let hot = hit(c, at);
                let changed = !c.hover || c.hot != hot;
                (c.hover, c.hot) = (true, hot);
                Some((changed, hot))
            });
            if let Some((changed, hot)) = changed {
                if hot != Hot::Card {
                    draw::hand();
                }
                if changed {
                    draw::track_leave(h);
                    unsafe { InvalidateRect(h, null(), 0) };
                }
            }
        }
        WM_MOUSELEAVE => {
            CARD.with_borrow_mut(|c| {
                if let Some(c) = c {
                    (c.hover, c.hot, c.last) = (false, Hot::None, Instant::now());
                }
            });
            unsafe { InvalidateRect(h, null(), 0) };
        }
        WM_LBUTTONUP => {
            let Some((hot, open)) = CARD.with_borrow(|c| c.as_ref().map(|c| (hit(c, draw::point(lp)), c.open.clone()))) else { return 0 };
            if hot != Hot::Close {
                if let Some(o) = open {
                    open_target(h, &o);
                }
            }
            leave(h);
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    0
}

fn toast(title: &str, body: &str, open: Option<String>) {
    // stacked above the cards already on screen
    let class = w("wintools-toast");
    let mut highest: Option<i32> = None;
    let mut other = null_mut();
    loop {
        other = unsafe { FindWindowExW(null_mut(), other, class.as_ptr(), null()) };
        if other.is_null() {
            break;
        }
        let mut r: RECT = unsafe { std::mem::zeroed() };
        unsafe { GetWindowRect(other, &mut r) };
        highest = Some(highest.map_or(r.top, |t| t.min(r.top)));
    }
    let geo = geometry(body, open.is_some());
    let h = window("wintools-toast", title, WIDTH, 100, toast_proc, WS_POPUP, WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED);
    let p = pal();
    let rounded = unsafe {
        let (round, border) = (2u32, p.line);
        DwmSetWindowAttribute(h, 34, (&border as *const u32).cast(), 4);
        DwmSetWindowAttribute(h, 33, (&round as *const u32).cast(), 4) == 0
    };
    let mut area: RECT = unsafe { std::mem::zeroed() };
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) };
    let gap = px(12);
    let x = area.right - gap - px(WIDTH);
    let mut y = highest.unwrap_or(area.bottom) - gap - geo.height;
    if y < area.top {
        y = area.bottom - gap - geo.height;
    }
    let now = Instant::now();
    CARD.set(Some(Card { title: title.into(), body: body.into(), open, geo, phase: Phase::In, since: now, last: now, shown: 0.0, x, y, hover: false, hot: Hot::None, rounded }));
    unsafe {
        SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
        SetWindowPos(h, HWND_TOPMOST, x + px(56), y, px(WIDTH), geo.height, SWP_NOACTIVATE);
        ShowWindow(h, SW_SHOWNOACTIVATE);
        SetTimer(h, 1, 15, None);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&m);
        }
    }
}

// ---------------------------------------------------------------- the notification centre

#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Day(String),
    Note { time: String, title: String, text: String, open: String },
}

/// "2026-12-14" -> Today / Yesterday / 14.12.2026.
pub fn date_label(date: &str, today: &str, yesterday: &str) -> String {
    if date == today {
        return t!("Сегодня", "Today", tw: "今天").into();
    }
    if date == yesterday {
        return t!("Вчера", "Yesterday", tw: "昨天").into();
    }
    let mut f = date.split('-');
    match (f.next(), f.next(), f.next()) {
        (Some(y), Some(m), Some(d)) => format!("{d}.{m}.{y}"),
        _ => date.into(),
    }
}

/// The newest 300 lines of the history, a day heading before each day.
pub fn entries(all: &str, today: &str, yesterday: &str) -> Vec<Entry> {
    let mut out = vec![];
    let mut day = None;
    for l in all.lines().rev().filter(|l| !l.trim().is_empty()).take(300) {
        let mut f = l.splitn(4, '\t');
        let time = f.next().unwrap_or("");
        let date = time.get(..10).unwrap_or("");
        if day != Some(date) {
            day = Some(date);
            out.push(Entry::Day(date_label(date, today, yesterday)));
        }
        let (title, text, open) = (f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""));
        out.push(Entry::Note { time: time.get(11..).unwrap_or(time).into(), title: title.into(), text: text.into(), open: open.into() });
    }
    out
}

const HEAD: i32 = 116;
const LIST_ID: usize = 1;

thread_local! {
    static LIST: Cell<isize> = const { Cell::new(0) };
    static ENTRIES: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    static HOT: Cell<u8> = const { Cell::new(0) }; // 1 the switch, 2 clear
    static KNOB: Cell<f32> = const { Cell::new(0.0) }; // 0 off .. 1 on, moving towards quiet()
}

/// (switch with its label, the switch itself, clear button).
fn controls(h: HWND) -> (RECT, RECT, RECT) {
    let (cx, _) = client(h);
    // a row under the title: the switch on the left, clearing on the right
    let (top, bottom) = (px(68), px(100));
    let clear = RECT { left: cx - px(20) - px(118), top, right: cx - px(20), bottom };
    let pill = RECT { left: px(24) + px(122), top: top + px(6), right: px(24) + px(162), bottom: bottom - px(6) };
    let area = RECT { left: px(16), top, right: pill.right + px(4), bottom };
    (area, pill, clear)
}

fn paint_centre(h: HWND, dc: HDC, r: RECT) {
    let p = pal();
    let (area, pill, clear) = controls(h);
    draw::fill(dc, &r, p.bg);
    let title = Font::new("Segoe UI", 18, 600);
    let ui = Font::new("Segoe UI", 10, 400);
    draw::text(dc, t!("Уведомления", "Notifications", tw: "通知"), RECT { left: px(24), top: px(14), right: r.right - px(24), bottom: px(62) }, p.text, &title, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    draw::text(dc, t!("Не беспокоить", "Do not disturb", tw: "勿擾模式"), RECT { left: px(24), right: pill.left - px(10), ..area }, p.text, &ui, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let k = KNOB.get();
    let mix = anim::mix;
    let tall = pill.bottom - pill.top;
    draw::round(dc, &pill, tall, mix(p.bg, p.accent, k), Some(mix(p.dim, p.accent, k)));
    let d = tall - px(8) + if HOT.get() == 1 { px(2) } else { 0 };
    let kx = pill.left + px(4) + (((pill.right - pill.left) - px(8) - d) as f32 * k) as i32;
    let ky = (pill.top + pill.bottom - d) / 2;
    draw::round(dc, &RECT { left: kx, top: ky, right: kx + d, bottom: ky + d }, d, mix(p.dim, draw::on(p.accent), k), None);
    if HOT.get() == 2 {
        draw::round(dc, &clear, px(12), p.hover, None);
    }
    draw::text(dc, t!("Очистить всё", "Clear all", tw: "全部清除"), clear, p.text, &ui, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    if ENTRIES.with_borrow(Vec::is_empty) {
        let mid = (px(HEAD) + r.bottom) / 2;
        draw::glyph(dc, "\u{EA8F}", RECT { top: mid - px(90), bottom: mid - px(20), ..r }, mix(p.dim, p.bg, 0.3), 32);
        draw::text(dc, t!("Уведомлений нет", "No notifications", tw: "沒有通知"), RECT { top: mid - px(10), bottom: mid + px(18), ..r }, p.text, &Font::new("Segoe UI", 13, 600), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let sub = t!("Здесь появятся уведомления WinRust", "WinRust notifications will appear here", tw: "WinRust 通知將會顯示在這裡");
        draw::text(dc, sub, RECT { top: mid + px(20), bottom: mid + px(44), ..r }, p.dim, &ui, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}

fn draw_entry(d: &DRAWITEMSTRUCT) {
    let Some(e) = ENTRIES.with_borrow(|v| v.get(d.itemID as usize).cloned()) else { return };
    let selected = d.itemState & ODS_SELECTED != 0;
    draw::buffered(d.hDC, d.rcItem, |dc, r| {
        let p = pal();
        draw::fill(dc, &r, p.bg);
        match e {
            Entry::Day(s) => draw::text(dc, &s, RECT { left: r.left + px(6), top: r.top + px(12), ..r }, p.dim, &Font::new("Segoe UI", 10, 600), DT_LEFT | DT_VCENTER | DT_SINGLELINE),
            Entry::Note { time, title, text, open } => {
                let card = RECT { top: r.top + px(4), bottom: r.bottom - px(4), right: r.right - px(4), ..r };
                draw::round(dc, &card, px(16), draw::card(), Some(if selected { p.accent } else { p.line }));
                draw::icon(dc, card.left + px(16), card.top + px(16), px(32));
                let small = Font::new("Segoe UI", 9, 400);
                let tw = draw::width(dc, &time, &small);
                let row = RECT { top: card.top + px(12), bottom: card.top + px(36), ..card };
                draw::text(dc, &time, RECT { left: card.right - px(16) - tw, right: card.right - px(16), ..row }, p.dim, &small, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                let x = card.left + px(62);
                let head = RECT { left: x, right: card.right - px(28) - tw, ..row };
                draw::text(dc, &title, head, p.text, &Font::new("Segoe UI", 10, 600), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                let right = if open.is_empty() { card.right - px(16) } else { card.right - px(42) };
                let body = RECT { left: x, top: card.top + px(38), right, bottom: card.bottom - px(10) };
                draw::text(dc, &text, body, anim::mix(p.text, p.bg, 0.3), &Font::new("Segoe UI", 10, 400), DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS);
                if !open.is_empty() {
                    // double click opens it
                    draw::glyph(dc, "\u{E8A7}", RECT { left: card.right - px(38), top: card.bottom - px(34), right: card.right - px(12), bottom: card.bottom - px(10) }, p.dim, 9);
                }
            }
        }
    });
}

fn load(h: HWND) {
    let all = history().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let today = now()[..10].to_string();
    ENTRIES.set(entries(&all, &today, &yesterday()));
    let list = LIST.get() as HWND;
    send(list, WM_SETREDRAW, 0, 0);
    send(list, LB_RESETCONTENT, 0, 0);
    for _ in 0..ENTRIES.with_borrow(Vec::len) {
        send(list, LB_ADDSTRING, 0, 0);
    }
    send(list, WM_SETREDRAW, 1, 0);
    unsafe {
        ShowWindow(list, if ENTRIES.with_borrow(Vec::is_empty) { SW_HIDE } else { SW_SHOW });
        InvalidateRect(list, null(), 1);
        InvalidateRect(h, null(), 0);
    }
}

fn toggle_quiet(h: HWND) {
    if let Some(p) = quiet_flag() {
        if quiet() {
            let _ = std::fs::remove_file(p);
        } else {
            let _ = p.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(p, b"");
        }
    }
    unsafe { SetTimer(h, 3, 15, None) };
}

fn knob_step(h: HWND) {
    let target = if quiet() { 1.0 } else { 0.0 };
    let step = if anim::enabled() { 15.0 / 160.0 } else { 1.0 };
    let k = KNOB.get();
    let k = if target > k { (k + step).min(target) } else { (k - step).max(target) };
    KNOB.set(k);
    let (area, ..) = controls(h);
    unsafe {
        InvalidateRect(h, &area, 0);
        if k == target {
            KillTimer(h, 3);
        }
    }
}

unsafe extern "system" fn centre_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let style = WS_VSCROLL | (LBS_OWNERDRAWVARIABLE | LBS_NOINTEGRALHEIGHT | LBS_NOTIFY) as u32;
            LIST.set(ctl(h, "LISTBOX", "", style, 0, LIST_ID) as isize);
            KNOB.set(if quiet() { 1.0 } else { 0.0 });
            load(h);
        }
        WM_SIZE => {
            let (cx, cy) = client(h);
            place(LIST.get() as HWND, px(16), px(HEAD), cx - px(24), cy - px(HEAD) - px(12));
            unsafe { InvalidateRect(h, null(), 0) };
        }
        WM_PAINT => draw::paint(h, |dc, r| paint_centre(h, dc, r)),
        WM_MEASUREITEM => {
            let m = unsafe { &mut *(lp as *mut MEASUREITEMSTRUCT) };
            let day = ENTRIES.with_borrow(|e| matches!(e.get(m.itemID as usize), Some(Entry::Day(_))));
            m.itemHeight = px(if day { 38 } else { 96 }) as u32;
            return 1;
        }
        WM_DRAWITEM => {
            draw_entry(unsafe { &*(lp as *const DRAWITEMSTRUCT) });
            return 1;
        }
        WM_ACTIVATE if wp & 0xffff != 0 => load(h),
        WM_TIMER if wp == 3 => knob_step(h),
        WM_MOUSEMOVE => {
            let at = draw::point(lp);
            let (area, _, clear) = controls(h);
            let hot = if draw::inside(&area, at) { 1 } else if draw::inside(&clear, at) { 2 } else { 0 };
            if hot != 0 {
                draw::hand();
            }
            if hot != HOT.get() {
                HOT.set(hot);
                draw::track_leave(h);
                unsafe { InvalidateRect(h, null(), 0) };
            }
        }
        WM_MOUSELEAVE => {
            HOT.set(0);
            unsafe { InvalidateRect(h, null(), 0) };
        }
        WM_LBUTTONUP => match HOT.get() {
            1 => toggle_quiet(h),
            2 if !ENTRIES.with_borrow(Vec::is_empty) && confirm(h, t!("Удалить все уведомления?", "Delete all notifications?", tw: "要刪除所有通知嗎？")) => {
                if let Some(p) = history() {
                    let _ = std::fs::remove_file(p);
                }
                load(h);
            }
            _ => {}
        },
        WM_COMMAND if wp & 0xffff == LIST_ID && (wp >> 16) as u32 == LBN_DBLCLK => {
            let i = send(LIST.get() as HWND, LB_GETCURSEL, 0, 0);
            let open = ENTRIES.with_borrow(|e| match e.get(i.max(0) as usize) {
                Some(Entry::Note { open, .. }) if !open.is_empty() => Some(open.clone()),
                _ => None,
            });
            if let Some(o) = open {
                open_target(h, &o);
            }
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    0
}

pub fn run(args: &[String]) {
    let Some(title) = args.first() else {
        let h = window("wintools-notify", t!("Уведомления", "Notifications", tw: "通知"), 520, 660, centre_proc, MAIN, 0);
        return crate::gui::run(h, &[]);
    };
    let (body, open) = split_open(&args[1..]);
    if let Some(p) = history() {
        let _ = p.parent().map(std::fs::create_dir_all);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = f.write_all(line(&now(), title, &body, open.as_deref()).as_bytes());
        }
    }
    if !quiet() {
        toast(title, &body, open);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_history_line_stays_one_line() {
        assert_eq!(line("t", "a\tb", "c\r\nd", None), "t\ta b\tc  d\t\n");
        let args = |a: &[&str]| split_open(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(args(&["a", "b", "--open", "c:/x"]), ("a b".into(), Some("c:/x".into())));
        assert_eq!(args(&["a", "--open"]), ("a".into(), None));
    }

    #[test]
    fn groups_by_day_newest_first() {
        let all = "2026-12-12 10:00\tOld\tx\n2026-12-13 09:00\tY\ty\tC:\\a\n2026-12-14 08:00\tNew\tz\t\n";
        let e = entries(all, "2026-12-14", "2026-12-13");
        let note = |t: &str, ti: &str, x: &str, o: &str| Entry::Note { time: t.into(), title: ti.into(), text: x.into(), open: o.into() };
        assert_eq!(e, [
            Entry::Day("Сегодня".into()), note("08:00", "New", "z", ""),
            Entry::Day("Вчера".into()), note("09:00", "Y", "y", "C:\\a"),
            Entry::Day("12.12.2026".into()), note("10:00", "Old", "x", ""),
        ]);
    }
}
