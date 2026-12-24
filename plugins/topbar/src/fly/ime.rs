//! Inline composition for the owner-drawn Start search field. Keep unconfirmed
//! text out of QUERY so Escape can cancel it without changing the results.
use super::*;
use windows_sys::Win32::UI::Input::Ime::*;

thread_local! {
    static PREEDIT: RefCell<String> = const { RefCell::new(String::new()) };
    static CURSOR: Cell<usize> = const { Cell::new(0) }; // UTF-16 units
    static QUERY_CARET: Cell<Option<usize>> = const { Cell::new(None) }; // UTF-8 byte offset, None at the end
    static ANCHOR: Cell<Option<(i32, i32, i32)>> = const { Cell::new(None) };
}

pub(super) fn reset() {
    PREEDIT.set(String::new());
    ANCHOR.set(None);
    reset_query_caret();
}

unsafe fn read(ctx: HIMC, kind: IME_COMPOSITION_STRING) -> Option<String> {
    let bytes = ImmGetCompositionStringW(ctx, kind, null_mut(), 0);
    if bytes < 0 || bytes % 2 != 0 { return None }
    if bytes == 0 { return Some(String::new()) }
    let mut buf = vec![0u16; bytes as usize / 2];
    let n = ImmGetCompositionStringW(ctx, kind, buf.as_mut_ptr().cast(), bytes as u32);
    if n < 0 || n > bytes || n % 2 != 0 { return None }
    Some(String::from_utf16_lossy(&buf[..n as usize / 2]))
}

unsafe fn position(hw: HWND) {
    let Some((x, y, bottom)) = ANCHOR.get() else { return };
    if hw.is_null() || GetFocus() != hw { return }
    SetCaretPos(x, y);
    let ctx = ImmGetContext(hw);
    if ctx.is_null() { return }
    let pt = POINT { x, y };
    let area = RECT { left: x, top: y, right: x + 1, bottom };
    ImmSetCompositionWindow(ctx, &COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: pt, rcArea: area });
    ImmSetCandidateWindow(ctx, &CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_EXCLUDE, ptCurrentPos: pt, rcArea: area });
    ImmReleaseContext(hw, ctx);
}

pub(super) fn reset_query_caret() {
    QUERY_CARET.set(None);
}

fn query_caret(query: &str) -> usize {
    QUERY_CARET.get().filter(|&i| i <= query.len() && query.is_char_boundary(i)).unwrap_or(query.len())
}

fn set_query_caret(query: &str, i: usize) {
    QUERY_CARET.set((i < query.len()).then_some(i));
}

fn previous_boundary(query: &str, i: usize) -> usize {
    query[..i].char_indices().next_back().map_or(0, |(i, _)| i)
}

fn next_boundary(query: &str, i: usize) -> usize {
    i + query[i..].chars().next().map_or(0, char::len_utf8)
}

fn insert(query: &mut String, text: &str) {
    if SELALL.replace(false) { query.clear(); }
    let i = query_caret(query);
    query.insert_str(i, text);
    set_query_caret(query, i + text.len());
}

pub(super) fn composing() -> bool {
    PREEDIT.with_borrow(|s| !s.is_empty())
}

pub(super) fn query_key(key: u16) -> bool {
    QUERY.with_borrow_mut(|q| {
        let i = query_caret(q);
        let all = SELALL.replace(false);
        let next = match key {
            VK_LEFT => if all { 0 } else { previous_boundary(q, i) },
            VK_RIGHT => if all { q.len() } else { next_boundary(q, i) },
            VK_HOME => 0,
            VK_END => q.len(),
            VK_DELETE => {
                let (start, end) = if all { (0, q.len()) } else { (i, next_boundary(q, i)) };
                q.replace_range(start..end, "");
                set_query_caret(q, start);
                return start != end;
            }
            _ => return false,
        };
        set_query_caret(q, next);
        false
    })
}

pub(super) fn query_char(c: u32) -> bool {
    QUERY.with_borrow_mut(|q| {
        if c == 1 {
            SELALL.set(!q.is_empty()); // Ctrl+A
            return false;
        }
        if matches!(c, 8 | 127) {
            let all = SELALL.replace(false);
            let end = if all { q.len() } else { query_caret(q) };
            let start = if all {
                0
            } else if c == 127 {
                let prefix = q[..end].trim_end();
                prefix.rfind(' ').map_or(0, |i| i + 1)
            } else {
                previous_boundary(q, end)
            };
            q.replace_range(start..end, "");
            set_query_caret(q, start);
            return start != end;
        }
        if let Some(ch) = char::from_u32(c).filter(|_| c >= 32) {
            insert(q, ch.encode_utf8(&mut [0; 4]));
            return true;
        }
        false
    })
}

fn compose(result: Option<String>, preedit: String, cursor: i32) -> bool {
    CURSOR.set(usize::try_from(cursor).unwrap_or(usize::MAX));
    PREEDIT.set(preedit);
    let Some(result) = result.filter(|s| !s.is_empty()) else { return false };
    QUERY.with_borrow_mut(|q| insert(q, &result));
    true
}

pub(super) unsafe fn message(hw: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_SETFOCUS => {
            // A hidden system caret gives TSF clients the same position we paint.
            CreateCaret(hw, null_mut(), 1, sc(if crate::mac() { 24 } else { 20 }));
            position(hw);
            return None;
        }
        WM_KILLFOCUS => {
            DestroyCaret();
            reset();
            return None;
        }
        WM_IME_SETCONTEXT => return Some(DefWindowProcW(hw, msg, wp, lp & !(ISC_SHOWUICOMPOSITIONWINDOW as isize))),
        WM_IME_STARTCOMPOSITION => {
            PREEDIT.set(String::new());
            position(hw);
        }
        WM_IME_COMPOSITION => {
            let ctx = ImmGetContext(hw);
            if ctx.is_null() { return None }
            let flags = lp as u32;
            let result = (flags & GCS_RESULTSTR != 0).then(|| read(ctx, GCS_RESULTSTR)).flatten();
            let preedit = if flags & (GCS_COMPSTR | GCS_CURSORPOS | GCS_COMPATTR | GCS_COMPCLAUSE) != 0 {
                read(ctx, GCS_COMPSTR).unwrap_or_default()
            } else { String::new() };
            let cursor = ImmGetCompositionStringW(ctx, GCS_CURSORPOS, null_mut(), 0);
            ImmReleaseContext(hw, ctx);
            if flags & GCS_RESULTSTR != 0 && result.is_none() { return None }
            if compose(result, preedit, cursor) {
                query_changed(hw);
                repaint_bar();
            }
            // Consumed the result here. DefWindowProc would send it again as WM_CHAR.
        }
        WM_IME_ENDCOMPOSITION => PREEDIT.set(String::new()),
        _ => return None,
    }
    InvalidateRect(hw, null(), 0);
    Some(0)
}

/// Use the selected font and actual field rectangle in both Start styles.
pub(super) unsafe fn paint(dc: HDC, query: &str, field: RECT) -> bool {
    let preedit = PREEDIT.with_borrow(Clone::clone);
    let query = if SELALL.get() && !preedit.is_empty() { "" } else { query };
    let at = query_caret(query);
    let mut line: Vec<u16> = query[..at].encode_utf16().collect();
    let base = line.len();
    line.extend(preedit.encode_utf16());
    let preedit_end = line.len();
    let cursor = base + CURSOR.get().min(preedit_end - base);
    line.extend(query[at..].encode_utf16());
    let len = line.len();
    let full_str = String::from_utf16_lossy(&line);
    let width = |n: usize| {
        if n == 0 { return 0 }
        let sub = String::from_utf16_lossy(&line[..n]);
        winrust_common::dwrite::measure_text(dc, &sub, 0, DT_SINGLELINE | DT_NOPREFIX).0
    };
    let caret = width(cursor);
    let x = field.left.min(field.right - caret - sc(2));
    if len != 0 {
        let saved = SaveDC(dc);
        IntersectClipRect(dc, field.left, field.top, field.right, field.bottom);
        let rc = RECT { left: x, ..field };
        let col = if SELALL.get() && preedit.is_empty() { pal().accent } else { pal().text };
        winrust_common::dwrite::draw_text_clipped(dc, &full_str, rc, field, col, DT_SINGLELINE | DT_NOPREFIX | DT_VCENTER);
        if !preedit.is_empty() {
            let y = field.bottom - sc(8);
            fill(dc, RECT { left: (x + width(base)).max(field.left), top: y, right: (x + width(preedit_end)).min(field.right), bottom: y + 1 }, pal().accent, 0);
        }
        RestoreDC(dc, saved);
    }
    let cx = x + caret + sc(1);
    let top = field.top + sc(8);
    let bottom = field.bottom - sc(8);
    fill(dc, RECT { left: cx, top, right: cx + sc(if crate::mac() { 2 } else { 1 }).max(1), bottom }, pal().accent, 0);
    let anchor = (cx, top, bottom);
    if ANCHOR.replace(Some(anchor)) != Some(anchor) { position(FH.get()); }
    len != 0
}

#[test]
fn search_edits_at_unicode_boundaries_without_changing_the_suffix() {
    reset();
    SELALL.set(false);
    QUERY.set("A\u{4e2d}\u{1f600}Z".into());
    assert!(!query_key(VK_LEFT));
    assert!(!query_key(VK_LEFT));
    assert!(query_char('x' as u32));
    assert_eq!(QUERY.with_borrow(Clone::clone), "A\u{4e2d}x\u{1f600}Z");
    assert!(query_key(VK_DELETE));
    assert_eq!(QUERY.with_borrow(Clone::clone), "A\u{4e2d}xZ");
    assert!(query_char(8));
    assert_eq!(QUERY.with_borrow(Clone::clone), "A\u{4e2d}Z");
    assert!(!query_key(VK_HOME));
    assert!(!query_char(8));
    assert!(!query_key(VK_RIGHT));
    assert!(compose(Some("\u{65b0}".into()), String::new(), 0));
    assert_eq!(QUERY.with_borrow(Clone::clone), "A\u{65b0}\u{4e2d}Z");
    assert!(!query_key(VK_END));
    assert!(!query_key(VK_DELETE));
}

#[test]
fn selection_survives_cancel_and_is_replaced_only_by_the_result() {
    QUERY.set("old".into());
    SELALL.set(true);
    assert!(!compose(None, "ㄓㄨ".into(), 2));
    reset();
    assert!(SELALL.get());
    assert_eq!(QUERY.with_borrow(Clone::clone), "old");
    assert!(compose(Some("中文".into()), "ㄕ".into(), 1));
    assert_eq!(QUERY.with_borrow(Clone::clone), "中文");
    assert_eq!(PREEDIT.with_borrow(Clone::clone), "ㄕ");
    assert!(!SELALL.get());
    assert!(compose(Some("𠮷".into()), String::new(), 0));
    assert_eq!(QUERY.with_borrow(Clone::clone), "中文𠮷");
}

#[test]
fn preedit_moves_the_caret_inside_the_field_without_committing() {
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        assert!(!dc.is_null());
        let field = r(64, 20, 420, 56);
        assert!(!paint(dc, "", field));
        let start = ANCHOR.get().unwrap();
        assert!(!compose(None, "ㄓㄨㄥ".into(), 2));
        assert!(paint(dc, "", field));
        let mid = ANCHOR.get().unwrap();
        assert!(mid.0 > start.0 && mid.1 == start.1 && mid.2 == start.2);
        assert!(!compose(None, "中文".repeat(80), 160));
        assert!(paint(dc, "", field));
        let end = ANCHOR.get().unwrap();
        assert!(end.0 > mid.0 && end.0 < field.right);
        assert!(QUERY.with_borrow(String::is_empty));
        reset();
        DeleteDC(dc);
    }
}
