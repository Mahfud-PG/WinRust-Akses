//! Tabs of RichEdit controls in plain-text mode: many-step undo and redo, find and replace, zoom, font and printing.
use crate::{
    draw::{self, Font},
    gui::*,
    richedit::*,
    theme,
};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Globalization::{CP_ACP, MultiByteToWideChar, WideCharToMultiByte},
    Graphics::Gdi::*,
    Storage::Xps::*,
    System::LibraryLoader::LoadLibraryW,
    UI::{Controls::Dialogs::*, Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP}},
};
use winrust_common::{style::pal, t, tf};

const MAX: u64 = 50 << 20;

/// How the file was stored; saving keeps it, so opening and saving changes nothing else.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Enc {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Ansi,
}

fn ansi_to_string(b: &[u8]) -> String {
    if b.is_empty() {
        return String::new();
    }
    unsafe {
        let n = MultiByteToWideChar(CP_ACP, 0, b.as_ptr(), b.len() as i32, std::ptr::null_mut(), 0);
        let mut u = vec![0u16; n.max(0) as usize];
        MultiByteToWideChar(CP_ACP, 0, b.as_ptr(), b.len() as i32, u.as_mut_ptr(), n);
        String::from_utf16_lossy(&u)
    }
}

/// None when the ANSI code page cannot hold the text.
fn string_to_ansi(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() {
        return Some(vec![]);
    }
    let u: Vec<u16> = s.encode_utf16().collect();
    let mut b = vec![0u8; u.len() * 4];
    let n = unsafe { WideCharToMultiByte(CP_ACP, 0, u.as_ptr(), u.len() as i32, b.as_mut_ptr(), b.len() as i32, std::ptr::null(), std::ptr::null_mut()) };
    b.truncate(n.max(0) as usize);
    // a UTF-8 system code page forbids the used-default flag, so compare the way back instead
    (n > 0 && ansi_to_string(&b) == s).then_some(b)
}

/// None = not a text file.
pub fn decode(b: &[u8]) -> Option<(String, Enc)> {
    let utf16 = |b: &[u8], f: fn([u8; 2]) -> u16| {
        b.len().is_multiple_of(2).then(|| String::from_utf16(&b.chunks(2).map(|c| f([c[0], c[1]])).collect::<Vec<_>>()).ok()).flatten()
    };
    let r = match b {
        [0xEF, 0xBB, 0xBF, rest @ ..] => (String::from_utf8(rest.to_vec()).ok()?, Enc::Utf8Bom),
        [0xFF, 0xFE, rest @ ..] => (utf16(rest, u16::from_le_bytes)?, Enc::Utf16Le),
        [0xFE, 0xFF, rest @ ..] => (utf16(rest, u16::from_be_bytes)?, Enc::Utf16Be),
        _ => match std::str::from_utf8(b) {
            Ok(s) => (s.to_string(), Enc::Utf8),
            Err(_) => (ansi_to_string(b), Enc::Ansi),
        },
    };
    (!r.0.contains('\0')).then_some(r)
}

pub fn encode(s: &str, e: Enc) -> Option<Vec<u8>> {
    Some(match e {
        Enc::Utf8 => s.as_bytes().to_vec(),
        Enc::Utf8Bom => [&[0xEF, 0xBB, 0xBF], s.as_bytes()].concat(),
        Enc::Utf16Le => [0xFF, 0xFE].into_iter().chain(s.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        Enc::Utf16Be => [0xFE, 0xFF].into_iter().chain(s.encode_utf16().flat_map(u16::to_be_bytes)).collect(),
        Enc::Ansi => string_to_ansi(s)?,
    })
}

/// Case-insensitive replacement of every match; returns the new text and how many there were.
pub fn replace_all(text: &str, needle: &str, with: &str) -> (String, usize) {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let n: Vec<char> = needle.chars().map(low).collect();
    let t: Vec<char> = text.chars().collect();
    let (mut out, mut i, mut count) = (String::new(), 0, 0);
    while i < t.len() {
        if !n.is_empty() && t.len() - i >= n.len() && t[i..i + n.len()].iter().map(|&c| low(c)).eq(n.iter().copied()) {
            out.push_str(with);
            i += n.len();
            count += 1;
        } else {
            out.push(t[i]);
            i += 1;
        }
    }
    (out, count)
}

/// Writes beside the target and swaps it in: a failed write leaves the old file whole. An existing file keeps its
/// permissions, encryption and streams (ReplaceFileW), a symlink stays a link.
pub fn write_atomic(p: &Path, b: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use windows_sys::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
    let p = &std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut tmp = p.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let wide = |s: &std::ffi::OsStr| std::os::windows::ffi::OsStrExt::encode_wide(s).chain([0]).collect::<Vec<u16>>();
    let r = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(b).and_then(|_| f.sync_all())).and_then(|_| {
        let swapped = unsafe { ReplaceFileW(wide(p.as_os_str()).as_ptr(), wide(&tmp).as_ptr(), std::ptr::null(), REPLACEFILE_IGNORE_MERGE_ERRORS, std::ptr::null(), std::ptr::null()) } != 0;
        // a new file, or a file system without ReplaceFileW
        if swapped { Ok(()) } else { std::fs::rename(&tmp, p) }
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

#[derive(Clone)]
struct Doc {
    edit: isize,
    tab: isize,
    path: Option<PathBuf>,
    enc: Enc,
    lf: bool, // the file used bare \n
    disk: Option<Vec<u8>>, // the file's bytes when it was last opened or saved here
}

thread_local! {
    static DOCS: RefCell<Vec<Doc>> = const { RefCell::new(Vec::new()) };
    static CUR: Cell<usize> = const { Cell::new(0) };
    static MAIN_H: Cell<isize> = const { Cell::new(0) };
    static FIND: RefCell<(String, String)> = const { RefCell::new((String::new(), String::new())) };
    static FACE: RefCell<Option<LOGFONTW>> = const { RefCell::new(None) };
    static ZOOM: Cell<u32> = const { Cell::new(100) };
    static BAR: Cell<isize> = const { Cell::new(0) }; // the menus, opened from the buttons under the tabs
}

fn main_h() -> HWND {
    MAIN_H.get() as HWND
}

fn doc() -> Doc {
    DOCS.with_borrow(|d| d[CUR.get()].clone())
}

fn edit() -> HWND {
    doc().edit as HWND
}

fn modified(e: HWND) -> bool {
    send(e, EM_GETMODIFY, 0, 0) != 0
}

fn name(d: &Doc) -> String {
    d.path.as_ref().and_then(|p| p.file_name()).map_or_else(|| t!("Без имени", "Untitled", tw: "未命名").into(), |n| n.to_string_lossy().into_owned())
}

fn titles() {
    let docs = DOCS.with_borrow(Clone::clone);
    for d in &docs {
        let label = format!("{}{}", if modified(d.edit as HWND) { "● " } else { "" }, name(d));
        if text(d.tab as HWND) != label {
            set_text(d.tab as HWND, &label);
        }
    }
    let d = doc();
    let title = format!("{}{} — {}", if modified(d.edit as HWND) { "*" } else { "" }, name(&d), t!("Блокнот", "Notepad", tw: "記事本"));
    set_text(main_h(), &title);
    status_redraw();
}

fn apply_font(e: HWND) {
    let f = FACE.with_borrow(|f| *f);
    let font = f.map_or_else(|| crate::gui::font("Consolas", 11), |lf| unsafe { CreateFontIndirectW(&lf) });
    let dirty = send(e, EM_GETMODIFY, 0, 0);
    // WM_SETFONT replaces RichEdit's default character format: the colour must be set again after it.
    crate::look_order::apply(
        || {
            send(e, WM_SETFONT, font as usize, 1);
            send(e, EM_SETZOOM, ZOOM.get() as usize, 100);
        },
        || crate::theme::colour(e),
    );
    send(e, EM_SETMODIFY, dirty as usize, 0);
}

// tabs on top, then the menu row, the text, the status line
const STRIP: i32 = 42;
const ROW: i32 = 34;
const STATUS: i32 = 28;
const MENUS: usize = 91; // 91..=93

fn layout() {
    let h = main_h();
    let (cx, cy) = client(h);
    let docs = DOCS.with_borrow(Clone::clone);
    let (strip, row, status) = (px(STRIP), px(ROW), px(STATUS));
    let plus = px(36);
    let width = ((cx - plus - px(16)) / docs.len().max(1) as i32).min(px(220));
    for (i, d) in docs.iter().enumerate() {
        place(d.tab as HWND, px(8) + i as i32 * width, px(8), width - px(2), strip - px(8));
        place(d.edit as HWND, 0, strip + row + 1, cx, cy - strip - row - 1 - status);
    }
    place(unsafe { GetDlgItem(h, 90) }, px(10) + docs.len() as i32 * width, px(10), plus - px(4), strip - px(14));
    for i in 0..3 {
        place(unsafe { GetDlgItem(h, (MENUS + i) as i32) }, px(6) + i as i32 * px(72), strip + px(3), px(68), row - px(6));
    }
    unsafe { InvalidateRect(h, std::ptr::null(), 0) };
}

fn drop_menu(i: usize) {
    let h = main_h();
    let mut r: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        GetWindowRect(GetDlgItem(h, (MENUS + i) as i32), &mut r);
        let sub = GetSubMenu(BAR.get() as HMENU, i as i32);
        theme::menu_bg(sub);
        TrackPopupMenu(sub, TPM_LEFTALIGN | TPM_TOPALIGN, r.left, r.bottom + px(2), 0, h, std::ptr::null());
    }
}

/// (line and column, length, zoom, line ends, encoding) of the current tab.
fn status_parts() -> Option<[String; 5]> {
    let d = DOCS.with_borrow(|v| v.get(CUR.get()).cloned())?;
    let e = d.edit as HWND;
    let mut sel: CHARRANGE = unsafe { std::mem::zeroed() };
    send(e, EM_EXGETSEL, 0, &mut sel as *mut _ as isize);
    let line = send(e, EM_EXLINEFROMCHAR, 0, sel.cpMax as isize);
    let col = sel.cpMax as isize - send(e, EM_LINEINDEX, line as usize, 0);
    let mut q: GETTEXTLENGTHEX = unsafe { std::mem::zeroed() };
    (q.flags, q.codepage) = (GTL_NUMCHARS | GTL_PRECISE, 1200);
    let n = send(e, EM_GETTEXTLENGTHEX, &q as *const _ as usize, 0);
    let enc = match d.enc {
        Enc::Utf8 => "UTF-8",
        Enc::Utf8Bom => "UTF-8 BOM",
        Enc::Utf16Le => "UTF-16 LE",
        Enc::Utf16Be => "UTF-16 BE",
        Enc::Ansi => "ANSI",
    };
    let eol = if d.lf { "Unix (LF)" } else { "Windows (CRLF)" };
    Some([tf!("Стр {}, стлб {}", "Ln {}, Col {}", tw: "第 {} 行，第 {} 欄", line + 1, col + 1), tf!("Символов: {n}", "{n} characters", tw: "{n} 個字元"), format!("{}%", ZOOM.get()), eol.into(), enc.into()])
}

fn status_redraw() {
    let h = main_h();
    let (cx, cy) = client(h);
    unsafe { InvalidateRect(h, &RECT { left: 0, top: cy - px(STATUS), right: cx, bottom: cy }, 0) };
}

fn paint(h: HWND) {
    let parts = status_parts();
    draw::paint(h, |dc, r| {
        let p = pal();
        draw::fill(dc, &r, p.bg);
        draw::fill(dc, &RECT { bottom: px(STRIP), ..r }, theme::strip());
        let y = px(STRIP) + px(ROW);
        draw::fill(dc, &RECT { top: y, bottom: y + 1, ..r }, p.line);
        let s = RECT { top: r.bottom - px(STATUS), ..r };
        draw::fill(dc, &RECT { bottom: s.top + 1, ..s }, p.line);
        let Some([pos, count, zoom, eol, enc]) = parts else { return };
        let f = Font::new("Segoe UI", 9, 400);
        let one = DT_SINGLELINE | DT_VCENTER;
        let mut x = px(16);
        for part in [pos, count] {
            let w = draw::width(dc, &part, &f);
            draw::text(dc, &part, RECT { left: x, right: x + w + px(2), ..s }, p.dim, &f, DT_LEFT | one);
            x += w + px(32);
        }
        let mut x = s.right - px(16);
        for (i, part) in [enc, eol, zoom].iter().enumerate() {
            let w = draw::width(dc, part, &f);
            draw::text(dc, part, RECT { left: x - w - px(2), right: x, ..s }, p.dim, &f, DT_RIGHT | one);
            x -= w + px(16);
            if i < 2 {
                draw::fill(dc, &RECT { left: x, right: x + 1, top: s.top + px(8), bottom: s.bottom - px(7) }, p.line);
                x -= px(16);
            }
        }
    });
}

fn switch(i: usize) {
    CUR.set(i);
    for (k, d) in DOCS.with_borrow(Clone::clone).iter().enumerate() {
        unsafe {
            ShowWindow(d.edit as HWND, if k == i { SW_SHOW } else { SW_HIDE });
            SetPropW(d.tab as HWND, w("wr-active").as_ptr(), (k == i) as usize as HANDLE);
            InvalidateRect(d.tab as HWND, std::ptr::null(), 0);
        }
    }
    titles();
    unsafe { SetFocus(edit()) };
}

fn new_tab() {
    let h = main_h();
    let e = ctl(h, "RICHEDIT50W", "", WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_NOHIDESEL | ES_WANTRETURN) as u32, 0, 1);
    send(e, EM_SETTEXTMODE, TM_PLAINTEXT as usize, 0);
    send(e, EM_EXLIMITTEXT, 0, 0x7FFF_FFFE);
    send(e, EM_SETUNDOLIMIT, 1000, 0);
    send(e, EM_SETEVENTMASK, 0, (ENM_CHANGE | ENM_SELCHANGE) as isize);
    send(e, 0xD3 /* EM_SETMARGINS */, 3, (px(14) | px(14) << 16) as isize);
    apply_font(e); // sets the colour too, after the font
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(200);
    let tab = ctl(h, "BUTTON", "", BS_PUSHBUTTON as u32, 0, NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    set_kind(tab, KIND_TAB);
    DOCS.with_borrow_mut(|d| d.push(Doc { edit: e as isize, tab: tab as isize, path: None, enc: Enc::Utf8, lf: false, disk: None }));
    layout();
    switch(DOCS.with_borrow(Vec::len) - 1);
}

/// true = the current text may be thrown away (saved, or the user said so).
fn may_discard() -> bool {
    if !modified(edit()) {
        return true;
    }
    let ask = tf!("Сохранить изменения в «{}»?", "Save changes to '{}'?", tw: "要儲存對「{}」所做的變更嗎？", name(&doc()));
    match msg_box(main_h(), &ask, MB_YESNOCANCEL | MB_ICONQUESTION) {
        IDYES => save(false),
        IDNO => true,
        _ => false,
    }
}

fn close_tab() {
    if !may_discard() {
        return;
    }
    if DOCS.with_borrow(Vec::len) == 1 {
        unsafe { DestroyWindow(main_h()) };
        return;
    }
    let d = DOCS.with_borrow_mut(|d| d.remove(CUR.get()));
    // before the windows go: destroying the focused one sends messages that look the current tab up
    let cur = CUR.get().min(DOCS.with_borrow(Vec::len) - 1);
    CUR.set(cur);
    unsafe {
        DestroyWindow(d.edit as HWND);
        DestroyWindow(d.tab as HWND);
    }
    layout();
    switch(cur);
}

fn close_all() {
    for i in 0..DOCS.with_borrow(Vec::len) {
        if modified(DOCS.with_borrow(|d| d[i].edit) as HWND) {
            switch(i);
            if !may_discard() {
                return;
            }
        }
    }
    unsafe { DestroyWindow(main_h()) };
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Choice {
    Reload,
    Compare,
    SaveAs,
    Cancel,
}

thread_local! {
    static ASK: Cell<i32> = const { Cell::new(0) }; // 0 open, else the picked button id
    static ASK_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
}

/// The file changed outside Notepad: a themed window with the four choices. Esc = cancel, Enter = reload.
const ASK_COMPARE: i32 = 100;
const ASK_SAVE_AS: i32 = 101;

unsafe extern "system" fn ask_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if lp != 0 && ((wp >> 16) as u32) == BN_CLICKED => {
            let id = (wp & 0xffff) as i32;
            if id == IDOK || id == IDCANCEL || id == ASK_COMPARE || id == ASK_SAVE_AS {
                ASK.set(id);
            }
            0
        }
        WM_CLOSE => {
            ASK.set(IDCANCEL);
            0
        }
        WM_PAINT => {
            let p = pal();
            let content = ASK_TEXT.with_borrow(Clone::clone);
            draw::paint(h, |dc, r| {
                draw::fill(dc, &r, p.bg);
                let heading_font = draw::Font::new(theme::ui_face(), 12, 600);
                let body_font = draw::Font::new(theme::ui_face(), 9, 400);
                let heading = t!("Файл изменён вне Блокнота", "The file changed outside Notepad", tw: "檔案已在記事本外變更");
                draw::text(dc, heading, RECT { left: px(20), top: px(18), right: r.right - px(20), bottom: px(44) }, p.text, &heading_font, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
                draw::text(dc, &content, RECT { left: px(20), top: px(52), right: r.right - px(20), bottom: r.bottom - px(64) }, p.dim, &body_font, DT_LEFT | DT_WORDBREAK);
            });
            0
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// The file changed on disk: ask what to do with the open tab.
fn external_choice(owner: HWND, name: &str) -> Choice {
    let title = t!("Блокнот", "Notepad", tw: "記事本");
    let content = tf!(
        "«{name}» изменён на диске. Загрузить его, сравнить или сохранить в другой файл?",
        "'{name}' changed on disk. Reload it, compare, or save to another file?",
        tw: "「{name}」已在磁碟上變更。要重新載入、比較，或另存到其他檔案嗎？"
    );
    ASK_TEXT.with_borrow_mut(|c| *c = content);
    let h = window("wintools-ask", title, 540, 210, ask_proc, WS_POPUP | WS_CAPTION | WS_SYSMENU, WS_EX_DLGMODALFRAME);
    let reload = ctl(h, "BUTTON", t!("Загрузить с диска", "Reload from disk", tw: "從磁碟重新載入"), WS_TABSTOP | BS_DEFPUSHBUTTON as u32, 0, IDOK as usize);
    let compare = ctl(h, "BUTTON", t!("Сравнить", "Compare", tw: "比較"), WS_TABSTOP, 0, ASK_COMPARE as usize);
    let save_as = ctl(h, "BUTTON", t!("Сохранить как…", "Save as…", tw: "另存新檔…"), WS_TABSTOP, 0, ASK_SAVE_AS as usize);
    let cancel = ctl(h, "BUTTON", t!("Отмена", "Cancel", tw: "取消"), WS_TABSTOP, 0, IDCANCEL as usize);
    set_kind(reload, KIND_ACCENT);
    let (cx, cy) = client(h);
    let (y, bh) = (cy - px(42), px(30));
    let mut right = cx - px(16);
    for (b, w) in [(cancel, 92), (save_as, 108), (compare, 96), (reload, 148)] {
        place(b, right - px(w), y, px(w), bh);
        right -= px(w + 8);
    }
    theme::attach(h);
    ASK.set(0);
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(owner, &mut r);
        SetWindowPos(h, std::ptr::null_mut(), r.left + px(100), r.top + px(120), 0, 0, SWP_NOSIZE | SWP_NOZORDER);
        EnableWindow(owner, 0);
        crate::anim::open(h);
        ShowWindow(h, SW_SHOW);
        SetFocus(reload);
        let mut m: MSG = std::mem::zeroed();
        while ASK.get() == 0 && GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(h, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        let picked = ASK.get();
        EnableWindow(owner, 1);
        DestroyWindow(h);
        SetForegroundWindow(owner);
        match picked {
            id if id == IDOK => Choice::Reload,
            ASK_COMPARE => Choice::Compare,
            ASK_SAVE_AS => Choice::SaveAs,
            _ => Choice::Cancel,
        }
    }
}

/// Puts the file's current bytes into the tab and clears the edited state. true = the tab matches the disk again.
fn reload(d: &mut Doc, bytes: Vec<u8>) -> bool {
    let Some((s, enc)) = decode(&bytes) else {
        info(main_h(), &tf!("{}: это не текстовый файл", "{}: not a text file", tw: "{}: 這不是文字檔案", name(d)));
        return false;
    };
    let e = d.edit as HWND;
    let lf = s.contains('\n') && !s.contains("\r\n");
    set_text(e, &s);
    send(e, EM_EMPTYUNDOBUFFER, 0, 0);
    send(e, EM_SETMODIFY, 0, 0);
    (d.enc, d.lf, d.disk) = (enc, lf, Some(bytes));
    let updated = d.clone();
    DOCS.with_borrow_mut(|all| all[CUR.get()] = updated);
    titles();
    true
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Change {
    Same,
    Disk,
    Editor,
}

/// Line diff for the compare view: disk lines that differ come before the editor's replacement lines.
/// None when the two sides are too large for a line-by-line table.
fn diff(disk: &str, editor: &str) -> Option<Vec<(Change, String)>> {
    let a: Vec<&str> = disk.split('\n').collect();
    let b: Vec<&str> = editor.split('\n').collect();
    let (mut start, mut end_a, mut end_b) = (0, a.len(), b.len());
    while start < end_a && start < end_b && a[start] == b[start] {
        start += 1;
    }
    while end_a > start && end_b > start && a[end_a - 1] == b[end_b - 1] {
        end_a -= 1;
        end_b -= 1;
    }
    let (mid_a, mid_b) = (&a[start..end_a], &b[start..end_b]);
    let (n, m) = (mid_a.len(), mid_b.len());
    if n.saturating_mul(m) > 4_000_000 {
        return None;
    }
    let mut out: Vec<(Change, String)> = a[..start].iter().map(|l| (Change::Same, (*l).to_string())).collect();
    let mut dp = vec![0u32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * (m + 1) + j] = if mid_a[i] == mid_b[j] {
                dp[(i + 1) * (m + 1) + j + 1] + 1
            } else {
                dp[(i + 1) * (m + 1) + j].max(dp[i * (m + 1) + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if mid_a[i] == mid_b[j] {
            out.push((Change::Same, mid_a[i].to_string()));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * (m + 1) + j] >= dp[i * (m + 1) + j + 1] {
            out.push((Change::Disk, mid_a[i].to_string()));
            i += 1;
        } else {
            out.push((Change::Editor, mid_b[j].to_string()));
            j += 1;
        }
    }
    out.extend(mid_a[i..].iter().map(|l| (Change::Disk, (*l).to_string())));
    out.extend(mid_b[j..].iter().map(|l| (Change::Editor, (*l).to_string())));
    out.extend(a[end_a..].iter().map(|l| (Change::Same, (*l).to_string())));
    Some(out)
}

thread_local!(static VIEW: Cell<i32> = const { Cell::new(0) }); // 0 open, 1 closed

unsafe extern "system" fn compare_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if (wp & 0xffff) == IDOK as usize || (wp & 0xffff) == IDCANCEL as usize => {
            VIEW.set(1);
            0
        }
        WM_CLOSE => {
            VIEW.set(1);
            0
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// Side window with the line diff: `-` lines are only on disk, `+` lines only in Notepad.
fn compare_view(owner: HWND, file: &str, disk: &str, editor: &str) {
    let Some(lines) = diff(disk, editor) else {
        info(owner, t!("Файл слишком велик для построчного сравнения.", "The file is too large to compare line by line.", tw: "檔案太大，無法逐行比較。"));
        return;
    };
    let mut body = format!("{}\r\n", t!("- только на диске, + только в Блокноте", "- only on disk, + only in Notepad", tw: "- 僅在磁碟上，+ 僅在記事本中"));
    for (kind, line) in &lines {
        let sign = match kind {
            Change::Same => ' ',
            Change::Disk => '-',
            Change::Editor => '+',
        };
        body.push_str(&format!("{sign} {line}\r\n"));
    }
    let title = tf!("Сравнение — {file}", "Compare — {file}", tw: "比較 — {file}");
    let h = window("wintools-compare", &title, 760, 540, compare_proc, WS_POPUP | WS_CAPTION | WS_SYSMENU, WS_EX_DLGMODALFRAME);
    let e = ctl(h, "RICHEDIT50W", "", WS_VSCROLL | WS_HSCROLL | WS_TABSTOP | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32, WS_EX_CLIENTEDGE, 100);
    send(e, EM_SETTEXTMODE, TM_PLAINTEXT as usize, 0);
    send(e, WM_SETFONT, crate::gui::font("Consolas", 10) as usize, 1);
    crate::theme::colour(e);
    set_text(e, &body);
    let close = ctl(h, "BUTTON", t!("Закрыть", "Close", tw: "關閉"), WS_TABSTOP | BS_DEFPUSHBUTTON as u32, 0, IDOK as usize);
    let (cx, cy) = client(h);
    place(e, px(10), px(10), cx - px(20), cy - px(56));
    place(close, cx - px(110), cy - px(40), px(96), px(28));
    theme::attach(h);
    VIEW.set(0);
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(owner, &mut r);
        SetWindowPos(h, std::ptr::null_mut(), r.left + px(60), r.top + px(60), 0, 0, SWP_NOSIZE | SWP_NOZORDER);
        EnableWindow(owner, 0);
        crate::anim::open(h);
        ShowWindow(h, SW_SHOW);
        SetFocus(close);
        let mut m: MSG = std::mem::zeroed();
        while VIEW.get() == 0 && GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(h, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        EnableWindow(owner, 1);
        DestroyWindow(h);
        SetForegroundWindow(owner);
    }
}

fn save(ask: bool) -> bool {
    let main = main_h();
    let mut d = doc();
    let picked = ask || d.path.is_none();
    if picked {
        let initial = d.path.as_ref().map_or(String::new(), |p| p.display().to_string());
        let Some(p) = save_file(main, &initial, "*.txt|*.txt|*.*|*.*|") else { return false };
        d.path = Some(p);
        d.disk = None;
    } else if let Some(p) = d.path.clone() {
        // the file may have changed on disk since it was opened or saved here
        if let Ok(on_disk) = std::fs::read(&p) {
            if d.disk.as_deref() != Some(on_disk.as_slice()) {
                match external_choice(main, &name(&d)) {
                    Choice::Cancel => return false,
                    Choice::Reload => return reload(&mut d, on_disk),
                    Choice::Compare => {
                        if let Some((old, _)) = decode(&on_disk) {
                            let norm = |s: &str| s.replace("\r\n", "\n").replace('\r', "\n");
                            compare_view(main, &name(&d), &norm(&old), &norm(&text(d.edit as HWND)));
                        } else {
                            info(main, &tf!("{}: это не текстовый файл", "{}: not a text file", tw: "{}: 這不是文字檔案", name(&d)));
                        }
                        return false;
                    }
                    Choice::SaveAs => {
                        let initial = p.display().to_string();
                        let Some(np) = save_file(main, &initial, "*.txt|*.txt|*.*|*.*|") else { return false };
                        d.path = Some(np);
                        d.disk = None;
                    }
                }
            }
        }
    }
    let mut s = text(d.edit as HWND).replace("\r\n", "\n").replace('\r', "\n");
    if !d.lf {
        s = s.replace('\n', "\r\n");
    }
    let bytes = match encode(&s, d.enc) {
        Some(b) => b,
        None => {
            if !confirm(main, t!("Часть символов не помещается в кодировку ANSI. Сохранить в UTF-8?", "Some characters do not fit the ANSI code page. Save as UTF-8?", tw: "部分字元無法以 ANSI 編碼儲存。要改存為 UTF-8 嗎？")) {
                return false;
            }
            d.enc = Enc::Utf8;
            s.into_bytes()
        }
    };
    let p = d.path.clone().unwrap();
    if let Err(e) = write_atomic(&p, &bytes) {
        info(main, &format!("{}: {e}", p.display()));
        return false;
    }
    d.disk = Some(bytes);
    let e = d.edit as HWND;
    DOCS.with_borrow_mut(|all| all[CUR.get()] = d);
    send(e, EM_SETMODIFY, 0, 0);
    titles();
    true
}

/// A path as it is compared: Windows file names ignore case, and `/`, `\\?\` and a trailing slash change nothing.
fn norm_key(s: &str) -> String {
    let s = s.replace('/', "\\");
    let s = match s.strip_prefix("\\\\?\\UNC\\") {
        Some(rest) => format!("\\\\{rest}"),
        None => s.strip_prefix("\\\\?\\").unwrap_or(&s).to_string(),
    };
    s.trim_end_matches('\\').to_lowercase()
}

/// Made absolute (and spelled as the disk spells it, when the file exists) before it is compared.
fn same_key(p: &Path) -> String {
    norm_key(&std::fs::canonicalize(p).or_else(|_| std::path::absolute(p)).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy())
}

/// The tab of this window that has `p` open.
fn tab_of(p: &Path) -> Option<usize> {
    let key = same_key(p);
    DOCS.with_borrow(|d| d.iter().position(|d| d.path.as_deref().is_some_and(|q| same_key(q) == key)))
}

/// WM_COPYDATA's dwData: "open this file" from a notepad that was just started (#685).
const OPEN_MAGIC: usize = 0x5752_4E50;
const WM_SHOW_ME: u32 = WM_APP + 21; // posted to ourselves: come to the front after the sender got its answer

/// Another notepad window asks whether `p` is open here: switch to its tab and come forward (1), or say no (0).
fn open_request(h: HWND, lp: LPARAM) -> LRESULT {
    let c = unsafe { &*(lp as *const windows_sys::Win32::System::DataExchange::COPYDATASTRUCT) };
    if c.dwData != OPEN_MAGIC || c.lpData.is_null() {
        return 0;
    }
    let bytes = unsafe { std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize) };
    let u: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    let Some(i) = tab_of(Path::new(&from_w(&u))) else { return 0 };
    switch(i);
    unsafe { PostMessageW(h, WM_SHOW_ME, 0, 0) };
    1
}

/// Asks the running notepad windows whether one has `p` open (in any tab). true = it does and has come forward.
fn hand_over(p: &Path) -> bool {
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    let text = w(&std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy());
    let class = w("wintools-notepad");
    let mut prev: HWND = std::ptr::null_mut();
    loop {
        unsafe {
            prev = FindWindowExW(std::ptr::null_mut(), prev, class.as_ptr(), std::ptr::null());
            if prev.is_null() {
                return false;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(prev, &mut pid);
            AllowSetForegroundWindow(pid);
            let c = COPYDATASTRUCT { dwData: OPEN_MAGIC, cbData: (text.len() * 2) as u32, lpData: text.as_ptr() as *mut _ };
            let mut r = 0usize;
            if SendMessageTimeoutW(prev, WM_COPYDATA, 0, &c as *const _ as isize, SMTO_ABORTIFHUNG, 2000, &mut r) != 0 && r == 1 {
                return true;
            }
        }
    }
}

/// Into the current tab when it is new and untouched, else into a new one.
fn open(p: PathBuf) {
    let main = main_h();
    if let Some(i) = tab_of(&p) {
        return switch(i);
    }
    let read = std::fs::metadata(&p).and_then(|m| if m.len() > MAX { Err(std::io::Error::other("> 50 MB")) } else { std::fs::read(&p) });
    let bytes = match read {
        Ok(b) => b,
        Err(e) => return info(main, &format!("{}: {e}", p.display())),
    };
    let Some((s, enc)) = decode(&bytes) else {
        return info(main, &tf!("{}: это не текстовый файл", "{}: not a text file", tw: "{}: 這不是文字檔案", p.display()));
    };
    let d = doc();
    if d.path.is_some() || modified(d.edit as HWND) || !text(d.edit as HWND).is_empty() {
        new_tab();
    }
    let e = edit();
    let lf = s.contains('\n') && !s.contains("\r\n");
    set_text(e, &s);
    send(e, EM_EMPTYUNDOBUFFER, 0, 0);
    send(e, EM_SETMODIFY, 0, 0);
    DOCS.with_borrow_mut(|all| {
        let d = &mut all[CUR.get()];
        (d.path, d.enc, d.lf, d.disk) = (Some(p), enc, lf, Some(bytes));
    });
    titles();
}

/// The next match after the selection, wrapping around. false when there is none.
fn find_next() -> bool {
    let needle = w(&FIND.with_borrow(|f| f.0.clone()));
    if needle.len() < 2 {
        return false;
    }
    let e = edit();
    let mut sel: CHARRANGE = unsafe { std::mem::zeroed() };
    send(e, EM_EXGETSEL, 0, &mut sel as *mut _ as isize);
    for from in [sel.cpMax, 0] {
        let mut f: FINDTEXTEXW = unsafe { std::mem::zeroed() };
        f.chrg = CHARRANGE { cpMin: from, cpMax: -1 };
        f.lpstrText = needle.as_ptr();
        if send(e, EM_FINDTEXTEXW, FR_DOWN as usize, &mut f as *mut _ as isize) >= 0 {
            send(e, EM_EXSETSEL, 0, &f.chrgText as *const _ as isize);
            send(e, EM_SCROLLCARET, 0, 0);
            unsafe { SetFocus(e) };
            return true;
        }
    }
    false
}

fn ask_find() -> bool {
    let last = FIND.with_borrow(|f| f.0.clone());
    let Some(s) = prompt(main_h(), t!("Найти", "Find", tw: "尋找"), &last) else { return false };
    FIND.with_borrow_mut(|f| f.0 = s);
    true
}

fn replace() {
    if !ask_find() {
        return;
    }
    let last = FIND.with_borrow(|f| f.1.clone());
    let Some(with) = prompt(main_h(), t!("Заменить на", "Replace with", tw: "取代為"), &last) else { return };
    FIND.with_borrow_mut(|f| f.1 = with.clone());
    let e = edit();
    let old = text(e).replace("\r\n", "\n").replace('\r', "\n");
    let (new, n) = replace_all(&old, &FIND.with_borrow(|f| f.0.clone()), &with);
    if n == 0 {
        return info(main_h(), t!("Не найдено", "Not found", tw: "找不到"));
    }
    if confirm(main_h(), &tf!("Заменить совпадений: {n}?", "Replace {n} matches?", tw: "要取代 {n} 個符合項目嗎？")) {
        // one replacement of everything, so one Ctrl+Z takes it all back
        send(e, EM_SETSEL, 0, -1);
        send(e, EM_REPLACESEL, 1, w(&new).as_ptr() as isize);
        titles();
    }
}

fn choose_font() {
    let mut lf: LOGFONTW = FACE.with_borrow(|f| *f).unwrap_or_else(|| {
        let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
        unsafe { GetObjectW(crate::gui::font("Consolas", 11), size_of::<LOGFONTW>() as i32, (&mut lf as *mut LOGFONTW).cast()) };
        lf
    });
    let mut c: CHOOSEFONTW = unsafe { std::mem::zeroed() };
    c.lStructSize = size_of::<CHOOSEFONTW>() as u32;
    c.hwndOwner = main_h();
    c.lpLogFont = &mut lf;
    c.Flags = CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT;
    if unsafe { ChooseFontW(&mut c) } != 0 {
        FACE.set(Some(lf));
        for d in DOCS.with_borrow(Clone::clone) {
            apply_font(d.edit as HWND);
        }
    }
}

fn zoom(step: i32) {
    ZOOM.set(if step == 0 { 100 } else { (ZOOM.get() as i32 + step).clamp(20, 500) as u32 });
    for d in DOCS.with_borrow(Clone::clone) {
        send(d.edit as HWND, EM_SETZOOM, ZOOM.get() as usize, 100);
    }
    status_redraw();
}

fn print() {
    let e = edit();
    let mut pd: PRINTDLGW = unsafe { std::mem::zeroed() };
    pd.lStructSize = size_of::<PRINTDLGW>() as u32;
    pd.hwndOwner = main_h();
    pd.Flags = PD_RETURNDC | PD_NOSELECTION | PD_NOPAGENUMS;
    if unsafe { PrintDlgW(&mut pd) } == 0 {
        return;
    }
    let title = w(&name(&doc()));
    unsafe {
        let dc = pd.hDC;
        let mut di: DOCINFOW = std::mem::zeroed();
        di.cbSize = size_of::<DOCINFOW>() as i32;
        di.lpszDocName = title.as_ptr();
        // rich edit measures pages in twips (1/1440 inch)
        let twips = |index, dpi_index| GetDeviceCaps(dc, index as i32) * 1440 / GetDeviceCaps(dc, dpi_index as i32).max(1);
        let (width, height, margin) = (twips(HORZRES, LOGPIXELSX), twips(VERTRES, LOGPIXELSY), 1134);
        let area = RECT { left: margin, top: margin, right: width - margin, bottom: height - margin };
        let mut len_q: GETTEXTLENGTHEX = std::mem::zeroed();
        len_q.flags = GTL_NUMCHARS | GTL_PRECISE;
        len_q.codepage = 1200;
        let len = send(e, EM_GETTEXTLENGTHEX, &len_q as *const _ as usize, 0) as i32;
        if StartDocW(dc, &di) > 0 {
            let mut at = 0;
            while at < len {
                StartPage(dc);
                let mut f: FORMATRANGE = std::mem::zeroed();
                (f.hdc, f.hdcTarget, f.rc, f.rcPage) = (dc, dc, area, area);
                f.chrg = CHARRANGE { cpMin: at, cpMax: -1 };
                let next = send(e, EM_FORMATRANGE, 1, &f as *const _ as isize) as i32;
                EndPage(dc);
                if next <= at {
                    break;
                }
                at = next;
            }
            EndDoc(dc);
        }
        send(e, EM_FORMATRANGE, 0, 0);
        DeleteDC(dc);
    }
}

fn command(id: usize) {
    match id {
        1 => new_tab(),
        2 => {
            if let Some(p) = open_file(main_h(), "*.txt|*.txt|*.*|*.*|") {
                open(p);
            }
        }
        3 => {
            save(false);
        }
        4 => {
            save(true);
        }
        5 => close_all(),
        6 => {
            if ask_find() && !find_next() {
                info(main_h(), t!("Не найдено", "Not found", tw: "找不到"));
            }
        }
        7 => {
            if !find_next() {
                info(main_h(), t!("Не найдено", "Not found", tw: "找不到"));
            }
        }
        8 => {
            send(edit(), EM_SETSEL, 0, -1);
        }
        9 => print(),
        10 => close_tab(),
        11 => {
            send(edit(), EM_UNDO, 0, 0);
        }
        12 => {
            send(edit(), EM_REDO, 0, 0);
        }
        13 => replace(),
        14 => choose_font(),
        15 => zoom(10),
        16 => zoom(-10),
        17 => zoom(0),
        18 => {
            let n = DOCS.with_borrow(Vec::len);
            switch((CUR.get() + 1) % n);
        }
        _ => {}
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            MAIN_H.set(h as isize);
            set_kind(ctl(h, "BUTTON", "+", BS_PUSHBUTTON as u32, 0, 90), KIND_FLAT_STRIP);
            unsafe { SetPropW(h, w("wr-strip").as_ptr(), 1 as HANDLE) };
            menu(h, &[
                (t!("Файл", "File", tw: "檔案"), &[(1, t!("Новая вкладка\tCtrl+N", "New tab\tCtrl+N", tw: "新增索引標籤\tCtrl+N")), (2, t!("Открыть…\tCtrl+O", "Open…\tCtrl+O", tw: "開啟…\tCtrl+O")), (3, t!("Сохранить\tCtrl+S", "Save\tCtrl+S", tw: "儲存\tCtrl+S")), (4, t!("Сохранить как…", "Save as…", tw: "另存新檔…")), (9, t!("Печать…\tCtrl+P", "Print…\tCtrl+P", tw: "列印…\tCtrl+P")), (0, ""), (10, t!("Закрыть вкладку\tCtrl+W", "Close tab\tCtrl+W", tw: "關閉索引標籤\tCtrl+W")), (5, t!("Выход", "Exit", tw: "結束"))]),
                (t!("Правка", "Edit", tw: "編輯"), &[(11, t!("Отменить\tCtrl+Z", "Undo\tCtrl+Z", tw: "復原\tCtrl+Z")), (12, t!("Повторить\tCtrl+Y", "Redo\tCtrl+Y", tw: "重做\tCtrl+Y")), (0, ""), (6, t!("Найти…\tCtrl+F", "Find…\tCtrl+F", tw: "尋找…\tCtrl+F")), (7, t!("Найти далее\tF3", "Find next\tF3", tw: "找下一個\tF3")), (13, t!("Заменить…\tCtrl+H", "Replace…\tCtrl+H", tw: "取代…\tCtrl+H")), (8, t!("Выделить всё\tCtrl+A", "Select all\tCtrl+A", tw: "全選\tCtrl+A"))]),
                (t!("Вид", "View", tw: "檢視"), &[(14, t!("Шрифт…", "Font…", tw: "字型…")), (15, t!("Крупнее\tCtrl++", "Zoom in\tCtrl++", tw: "放大\tCtrl++")), (16, t!("Мельче\tCtrl+-", "Zoom out\tCtrl+-", tw: "縮小\tCtrl+-")), (17, t!("Обычный размер\tCtrl+0", "Reset zoom\tCtrl+0", tw: "重設縮放\tCtrl+0"))]),
            ]);
            // the menus open from buttons under the tabs, not from a bar above them
            unsafe {
                BAR.set(GetMenu(h) as isize);
                SetMenu(h, std::ptr::null_mut());
            }
            for (i, name) in [t!("Файл", "File", tw: "檔案"), t!("Правка", "Edit", tw: "編輯"), t!("Вид", "View", tw: "檢視")].into_iter().enumerate() {
                set_kind(ctl(h, "BUTTON", name, BS_PUSHBUTTON as u32, 0, MENUS + i), KIND_FLAT);
            }
            unsafe { DragAcceptFiles(h, 1) };
        }
        WM_SIZE => layout(),
        WM_PAINT => paint(h),
        WM_NOTIFY if unsafe { (*(lp as *const NMHDR)).code } == RE_SELCHANGE => status_redraw(),
        WM_SETFOCUS if DOCS.with_borrow(|d| !d.is_empty()) => {
            unsafe { SetFocus(edit()) };
        }
        WM_COMMAND if lp != 0 => {
            let (id, code) = (wp & 0xffff, (wp >> 16) as u32);
            if code == EN_CHANGE && id == 1 {
                titles();
            } else if code == BN_CLICKED && id == 90 {
                new_tab();
            } else if code == BN_CLICKED && (MENUS..MENUS + 3).contains(&id) {
                drop_menu(id - MENUS);
            } else if code == BN_CLICKED {
                if let Some(i) = DOCS.with_borrow(|d| d.iter().position(|d| d.tab == lp)) {
                    // the cross at the tab's right end closes it
                    let mut at = POINT { x: 0, y: 0 };
                    unsafe {
                        GetCursorPos(&mut at);
                        ScreenToClient(lp as HWND, &mut at);
                    }
                    switch(i);
                    if at.x > client(lp as HWND).0 - px(30) {
                        close_tab();
                    }
                }
            }
        }
        WM_COMMAND => command(wp & 0xffff),
        WM_COPYDATA => return open_request(h, lp),
        WM_SHOW_ME => winrust_common::fg::force_restore(h),
        WM_DROPFILES => {
            let mut b = vec![0u16; 32768];
            let drop = wp as HDROP;
            let count = unsafe { DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0) };
            let files: Vec<PathBuf> = (0..count)
                .filter_map(|i| (unsafe { DragQueryFileW(drop, i, b.as_mut_ptr(), b.len() as u32) } > 0).then(|| from_w(&b).into()))
                .collect();
            unsafe { DragFinish(drop) };
            files.into_iter().for_each(open);
        }
        WM_CLOSE => close_all(),
        WM_QUERYENDSESSION => return DOCS.with_borrow(|d| d.clone()).iter().all(|d| !modified(d.edit as HWND)) as LRESULT,
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    0
}

pub fn run(path: Option<PathBuf>) {
    // the file is already open in a running notepad: that window comes forward on its tab, no second copy of it (#685)
    if path.as_deref().is_some_and(hand_over) {
        return;
    }
    unsafe { LoadLibraryW(w("Msftedit.dll").as_ptr()) };
    let h = window("wintools-notepad", "", 860, 600, proc, MAIN, 0);
    new_tab();
    if let Some(p) = path {
        // a new file named on the command line is created on first save
        if p.exists() {
            open(p);
        } else {
            DOCS.with_borrow_mut(|d| d[0].path = Some(p));
            titles();
        }
    }
    let ctrl = |k: u16, id| (true, k, id);
    crate::gui::run(h, &[
        ctrl(b'N' as u16, 1), ctrl(b'O' as u16, 2), ctrl(b'S' as u16, 3), ctrl(b'F' as u16, 6), (false, VK_F3, 7), ctrl(b'A' as u16, 8), ctrl(b'P' as u16, 9),
        ctrl(b'W' as u16, 10), ctrl(b'H' as u16, 13), ctrl(b'Y' as u16, 12), ctrl(VK_OEM_PLUS, 15), ctrl(VK_OEM_MINUS, 16), ctrl(b'0' as u16, 17), ctrl(VK_TAB, 18),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_encoding_survives_a_round_trip() {
        for e in [Enc::Utf8, Enc::Utf8Bom, Enc::Utf16Le, Enc::Utf16Be] {
            let b = encode("a\r\nб", e).unwrap();
            assert_eq!(decode(&b), Some(("a\r\nб".to_string(), e)));
        }
        assert_eq!(decode(&[0x4d, 0x5a, 0, 0]), None);
    }

    #[test]
    fn paths_compare_without_case_slash_prefix_and_trailing_slash() {
        assert_eq!(norm_key(r"C:\Users\Bob\Notes.TXT"), norm_key("c:/users/bob/notes.txt"));
        assert_eq!(norm_key(r"\\?\C:\a\b.txt"), norm_key(r"c:\A\B.txt"));
        assert_eq!(norm_key(r"\\?\UNC\srv\share\f.txt"), norm_key(r"\\SRV\Share\F.txt"));
        assert_ne!(norm_key(r"C:\a\b.txt"), norm_key(r"C:\a\bb.txt"));
    }

    #[test]
    fn one_file_has_one_key_however_it_is_spelled() {
        let p = std::env::temp_dir().join(format!("wr-notepad-key-{}.txt", std::process::id()));
        std::fs::write(&p, "x").unwrap();
        let upper = PathBuf::from(p.to_string_lossy().to_uppercase());
        assert_eq!(same_key(&p), same_key(&upper));
        assert_eq!(same_key(&p), same_key(&p.parent().unwrap().join(".").join(p.file_name().unwrap())));
        let _ = std::fs::remove_file(&p);
        assert_ne!(same_key(&p), same_key(&p.with_extension("md")));
    }

    #[test]
    fn diff_marks_lines_from_each_side() {
        let show = |a: &str, b: &str| -> Vec<String> {
            diff(a, b)
                .unwrap()
                .iter()
                .map(|(k, l)| {
                    let sign = match k {
                        Change::Same => ' ',
                        Change::Disk => '-',
                        Change::Editor => '+',
                    };
                    format!("{sign} {l}")
                })
                .collect()
        };
        assert_eq!(show("a\nb\nc", "a\nB\nc\nd"), ["  a", "- b", "+ B", "  c", "+ d"]);
        assert_eq!(show("same", "same"), ["  same"]);
        assert_eq!(show("a\nb", "a"), ["  a", "- b"]);
        assert_eq!(diff(&"x\n".repeat(3000), &"y\n".repeat(3000)), None);
    }

    #[test]
    fn replaces_every_match_in_any_case() {
        assert_eq!(replace_all("Да да дА!", "да", "нет"), ("нет нет нет!".to_string(), 3));
        assert_eq!(replace_all("aaa", "aa", "b"), ("ba".to_string(), 1));
        assert_eq!(replace_all("abc", "", "x"), ("abc".to_string(), 0));
    }
}
