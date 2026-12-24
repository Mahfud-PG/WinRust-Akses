//! The newest events of any channel, filtered by level and text; the message of the selected one below.
//! A channel can be exported to .evtx, and cleared once its copy is saved.
use crate::gui::*;
use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{EventLog::*, Time::*},
};
use winrust_common::{t, tf};

const COUNT: usize = 1000; // shortcut: newest 1000 per log, add paging when someone needs older ones
const LOGS: [&str; 4] = ["System", "Application", "Security", "Setup"]; // first in the list, then every other channel
/// (label, the query) of the level box.
fn levels() -> [(&'static str, &'static str); 5] {
    [
        (t!("Все уровни", "All levels", tw: "所有層級"), "*"),
        (t!("Критические и ошибки", "Critical and errors", tw: "重大與錯誤"), "*[System[(Level=1 or Level=2)]]"),
        (t!("Предупреждения", "Warnings", tw: "警告"), "*[System[(Level=3)]]"),
        (t!("Сведения", "Information", tw: "資訊"), "*[System[(Level=4 or Level=0)]]"),
        (t!("Подробно", "Verbose", tw: "詳細"), "*[System[(Level=5)]]"),
    ]
}

struct Evt {
    h: EVT_HANDLE,
    provider: String,
    xml: String,
}

impl Drop for Evt {
    fn drop(&mut self) {
        unsafe { EvtClose(self.h) };
    }
}

thread_local! {
    static EVENTS: RefCell<Vec<Evt>> = const { RefCell::new(Vec::new()) };
    static CTL: Cell<[isize; 5]> = const { Cell::new([0; 5]) }; // log combo, list, message, level combo, search
    static ROWS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) }; // list row -> event
}

fn channels() -> Vec<String> {
    let mut all: Vec<String> = LOGS.iter().map(|s| s.to_string()).collect();
    let e = unsafe { EvtOpenChannelEnum(0, 0) };
    if e == 0 {
        return all;
    }
    let mut more = vec![];
    let mut b = [0u16; 512];
    let mut used = 0;
    while unsafe { EvtNextChannelPath(e, b.len() as u32, b.as_mut_ptr(), &mut used) } != 0 {
        let name = from_w(&b);
        if !LOGS.contains(&name.as_str()) {
            more.push(name);
        }
    }
    unsafe { EvtClose(e) };
    more.sort_by_key(|n| n.to_lowercase());
    all.extend(more);
    all
}

fn channel() -> String {
    text(ctl_h(0))
}

fn query() -> &'static str {
    levels()[send(ctl_h(3), CB_GETCURSEL, 0, 0).max(0) as usize].1
}

/// Fills the list with the loaded events that contain the search text in their source, id or data.
fn show() {
    let needle = text(ctl_h(4)).to_lowercase();
    clear(ctl_h(1));
    set_text(ctl_h(2), "");
    send(ctl_h(1), WM_SETREDRAW, 0, 0);
    let rows: Vec<usize> = EVENTS.with_borrow(|v| {
        v.iter().enumerate().filter(|(_, e)| needle.is_empty() || e.xml.to_lowercase().contains(&needle)).map(|(i, _)| i).collect()
    });
    for &i in &rows {
        let Some(cells) = EVENTS.with_borrow(|v| {
            v.get(i).map(|e| {
                let field = |tag, attr| field(&e.xml, tag, attr).unwrap_or("").to_string();
                [level(&field("Level", None)).to_string(), local_time(&field("TimeCreated", Some("SystemTime"))), e.provider.clone(), field("EventID", None)]
            })
        }) else { continue };
        row(ctl_h(1), &cells.each_ref().map(String::as_str));
    }
    send(ctl_h(1), WM_SETREDRAW, 1, 0);
    ROWS.set(rows);
}

/// Asks where to, then writes the channel (with the level filter) as .evtx. true = the file is written.
fn export(h: HWND, query: &str) -> bool {
    let Some(mut to) = save_file(h, "", "*.evtx|*.evtx|") else { return false };
    if to.extension().is_none() {
        to.set_extension("evtx");
    }
    // written beside the target first: a failed export must not cost an older file
    let mut tmp = to.clone().into_os_string();
    tmp.push(format!(".{}.evtx", std::process::id()));
    let log = channel();
    let ok = unsafe { EvtExportLog(0, w(&log).as_ptr(), w(query).as_ptr(), w(&tmp.to_string_lossy()).as_ptr(), EvtExportLogChannelPath) } != 0
        && std::fs::rename(&tmp, &to).is_ok();
    if !ok {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
        let _ = std::fs::remove_file(&tmp);
        os_error(h, &log, code);
    }
    ok
}

fn clear_log(h: HWND) {
    let log = channel();
    let ask = tf!("Очистить журнал «{log}»? Сначала сохраните его копию: без неё журнал не очищается.", "Clear the '{log}' log? Save a copy first: without one it is not cleared.", tw: "要清除「{log}」記錄嗎？請先儲存複本：若未儲存複本，將不會清除記錄。");
    // the copy holds everything, whatever the level filter says
    if !confirm(h, &ask) || !export(h, "*") {
        return;
    }
    if unsafe { EvtClearLog(0, w(&log).as_ptr(), null(), 0) } == 0 {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
        return os_error(h, &log, code);
    }
    load(h);
}

fn ctl_h(i: usize) -> HWND {
    CTL.get()[i] as HWND
}

/// The first `<tag ...>` element: its attribute `attr`, or its text when `attr` is None.
pub fn field<'a>(xml: &'a str, tag: &str, attr: Option<&str>) -> Option<&'a str> {
    let open = format!("<{tag}");
    let at = xml.match_indices(&open).map(|m| m.0 + open.len()).find(|&i| matches!(xml.as_bytes().get(i), Some(b' ' | b'>' | b'/')))?;
    let rest = &xml[at..];
    let end = rest.find('>')?;
    match attr {
        Some(a) => {
            let key = format!(" {a}='");
            let v = &rest[..end][rest[..end].find(&key)? + key.len()..];
            v.split('\'').next()
        }
        None => rest[end + 1..].split('<').next(),
    }
}

/// "2026-12-14T10:11:12.5Z" (UTC) -> local "2026-12-14 13:11:12".
fn local_time(s: &str) -> String {
    let n: Vec<u16> = s.split(['-', 'T', ':', '.', 'Z']).filter_map(|p| p.parse().ok()).take(6).collect();
    let [y, mo, d, h, mi, sec] = n[..] else { return s.to_string() };
    let utc = SYSTEMTIME { wYear: y, wMonth: mo, wDayOfWeek: 0, wDay: d, wHour: h, wMinute: mi, wSecond: sec, wMilliseconds: 0 };
    let (mut ft, mut l): (FILETIME, SYSTEMTIME) = unsafe { std::mem::zeroed() };
    unsafe {
        if SystemTimeToFileTime(&utc, &mut ft) == 0 || SystemTimeToTzSpecificLocalTime(null(), &utc, &mut l) == 0 {
            return s.to_string();
        }
    }
    format!("{}-{:02}-{:02} {:02}:{:02}:{:02}", l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute, l.wSecond)
}

fn level(n: &str) -> &'static str {
    match n {
        "1" => t!("Критический", "Critical", tw: "重大"),
        "2" => t!("Ошибка", "Error", tw: "錯誤"),
        "3" => t!("Предупреждение", "Warning", tw: "警告"),
        "5" => t!("Подробно", "Verbose", tw: "詳細"),
        _ => t!("Сведения", "Information", tw: "資訊"),
    }
}

fn render_xml(h: EVT_HANDLE) -> String {
    let (mut used, mut props) = (0, 0);
    unsafe {
        EvtRender(0, h, EvtRenderEventXml, 0, null_mut(), &mut used, &mut props);
        let mut b = vec![0u16; used as usize / 2 + 1];
        if EvtRender(0, h, EvtRenderEventXml, (b.len() * 2) as u32, b.as_mut_ptr().cast(), &mut used, &mut props) == 0 {
            return String::new();
        }
        from_w(&b)
    }
}

/// The publisher's text for the event; the raw XML when the publisher has none.
fn message(e: &Evt) -> String {
    unsafe {
        let meta = EvtOpenPublisherMetadata(0, w(&e.provider).as_ptr(), null(), 0, 0);
        if meta != 0 {
            let mut used = 0;
            EvtFormatMessage(meta, e.h, 0, 0, null(), EvtFormatMessageEvent, 0, null_mut(), &mut used);
            let mut b = vec![0u16; used as usize + 1];
            let ok = used > 0 && EvtFormatMessage(meta, e.h, 0, 0, null(), EvtFormatMessageEvent, b.len() as u32, b.as_mut_ptr(), &mut used) != 0;
            EvtClose(meta);
            if ok {
                return format!("{}\n\n{}", from_w(&b), e.xml);
            }
        }
    }
    e.xml.clone()
}

fn load(h: HWND) {
    let log = channel();
    let log = log.as_str();
    clear(ctl_h(1));
    set_text(ctl_h(2), "");
    EVENTS.set(Vec::new());
    let q = unsafe { EvtQuery(0, w(log).as_ptr(), w(query()).as_ptr(), EvtQueryChannelPath | EvtQueryReverseDirection) };
    if q == 0 {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
        return os_error(h, log, code); // Security needs administrator
    }
    let mut events = Vec::new();
    let mut batch = [0isize; 64];
    let mut n = 0;
    while events.len() < COUNT && unsafe { EvtNext(q, batch.len() as u32, batch.as_mut_ptr(), 2000, 0, &mut n) } != 0 {
        for &eh in &batch[..n as usize] {
            let xml = render_xml(eh);
            let provider = field(&xml, "Provider", Some("Name")).unwrap_or("").to_string();
            events.push(Evt { h: eh, provider, xml });
        }
    }
    unsafe { EvtClose(q) };
    EVENTS.set(events);
    show();
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let combo = ctl(h, "COMBOBOX", "", WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32, 0, 1);
            for l in channels() {
                send(combo, CB_ADDSTRING, 0, w(&l).as_ptr() as isize);
            }
            let level = ctl(h, "COMBOBOX", "", WS_TABSTOP | CBS_DROPDOWNLIST as u32, 0, 4);
            for (l, _) in levels() {
                send(level, CB_ADDSTRING, 0, w(l).as_ptr() as isize);
            }
            send(level, CB_SETCURSEL, 0, 0);
            let search = ctl(h, "EDIT", "", WS_TABSTOP | ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 5);
            send(search, EM_SETCUEBANNER, 1, w(t!("Поиск: источник, код, текст", "Search: source, id, text", tw: "搜尋：來源、識別碼、文字")).as_ptr() as isize);
            send(combo, CB_SETCURSEL, 0, 0);
            let list = list(h, 2, &[(t!("Уровень", "Level", tw: "層級"), 130), (t!("Время", "Time", tw: "時間"), 150), (t!("Источник", "Source", tw: "來源"), 340), (t!("Код", "ID", tw: "識別碼"), 70)]);
            let text = ctl(h, "EDIT", "", WS_VSCROLL | (ES_MULTILINE | ES_READONLY) as u32, WS_EX_CLIENTEDGE, 3);
            CTL.set([combo as isize, list as isize, text as isize, level as isize, search as isize]);
            menu(h, &[(t!("Действие", "Action", tw: "動作"), &[(2, t!("Обновить\tF5", "Refresh\tF5", tw: "重新整理\tF5")), (6, t!("Экспорт в .evtx…", "Export as .evtx…", tw: "匯出為 .evtx…")), (7, t!("Очистить журнал…", "Clear log…", tw: "清除記錄…")), (3, t!("Перезапустить от администратора", "Restart as administrator", tw: "以系統管理員身分重新啟動"))])]);
        }
        WM_SIZE => {
            let (cx, cy) = client(h);
            let (top, low) = (px(32), cy / 3);
            place(ctl_h(0), px(4), px(4), px(380), px(400));
            place(ctl_h(3), px(390), px(4), px(190), px(200));
            place(ctl_h(4), px(586), px(4), cx - px(590), px(24));
            place(ctl_h(1), 0, top, cx, cy - top - low);
            place(ctl_h(2), 0, cy - low, cx, low);
        }
        WM_NOTIFY => {
            let (id, code) = notification(lp);
            if id == 2 && code == LVN_ITEMCHANGED {
                let at = selected(ctl_h(1)).and_then(|i| ROWS.with_borrow(|r| r.get(i).copied()));
                let text = at.and_then(|i| EVENTS.with_borrow(|v| v.get(i).map(message)));
                if let Some(s) = text {
                    set_text(ctl_h(2), &s.replace("\r\n", "\n").replace('\n', "\r\n"));
                }
            }
        }
        WM_COMMAND => {
            let (id, code) = (wp & 0xffff, (wp >> 16) as u32);
            match id {
                1 | 4 if lp != 0 && code == CBN_SELCHANGE => load(h),
                5 if lp != 0 && code == EN_CHANGE => show(),
                2 if lp == 0 => load(h),
                3 if lp == 0 => elevate(h, "events"),
                6 if lp == 0 => {
                    export(h, query());
                }
                7 if lp == 0 => clear_log(h),
                _ => {}
            }
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    0
}

pub fn run() {
    let h = window("wintools-events", t!("Просмотр событий", "Event Viewer", tw: "事件檢視器"), 900, 620, proc, MAIN, 0);
    send(ctl_h(0), CB_SETCURSEL, 0, 0);
    load(h);
    crate::gui::run(h, &[(false, VK_F5, 2)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fields_from_event_xml() {
        let x = "<Event><System><Provider Name='Service Control Manager' Guid='{1}'/><EventID Qualifiers='1'>7036</EventID><Level>4</Level></System></Event>";
        assert_eq!(field(x, "Provider", Some("Name")), Some("Service Control Manager"));
        assert_eq!(field(x, "EventID", None), Some("7036"));
        assert_eq!(field(x, "Level", None), Some("4"));
        assert_eq!(field(x, "Task", None), None);
    }
}
