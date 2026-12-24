//! topbar: the small flyout popup and the hover tooltips.
//! (split out of main.rs; shares its items through `super::*`).

use super::*;

static VOL_OSD_PENDING: AtomicBool = AtomicBool::new(false);

thread_local! {
    pub(super) static TIPWND: Cell<HWND> = const { Cell::new(null_mut()) };
    pub(super) static TIP: RefCell<String> = const { RefCell::new(String::new()) };
    static TIP_VOL_OSD: Cell<bool> = const { Cell::new(false) };
    pub(super) static TIP_BTNS: RefCell<Vec<(RECT, shot::NoticeBtn)>> = const { RefCell::new(Vec::new()) }; // the notice's buttons and their rects
    pub(super) static TIP_THUMB: RefCell<Option<(String, HBITMAP)>> = const { RefCell::new(None) }; // the notice's picture, loaded once per file
    pub(super) static TRAY_MENU_OWNER: Cell<u32> = const { Cell::new(0) };
    static TRAY_MENU_UNTIL: Cell<u64> = const { Cell::new(0) }; // after a right click: whoever comes to the front until then shows the menu
    pub(super) static TF_ANIM: Cell<(u64, i32, i32)> = const { Cell::new((0, 0, 0)) }; // tray flyout: when it opened, its final x, y
    static FLY_SCALE: Cell<f32> = const { Cell::new(1.0) };
    pub(super) static FHOT: Cell<i32> = const { Cell::new(-1) };
}

pub(super) fn fly_hint(empty: bool) -> &'static str {
    if empty {
        t!("Больше значков нет", "No more icons", ja: "これ以上アイコンはありません", pt: "Não há mais ícones", zh: "没有更多图标", es: "No hay más iconos", de: "Keine weiteren Symbole", fr: "Plus d’icônes", tr: "Başka simge yok", tw: "沒有更多圖示")
    } else {
        t!("Средняя кнопка или Ctrl+клик: на панель", "Middle click or Ctrl+click: move to the bar", ja: "中クリックまたは Ctrl+クリック: バーに移動", pt: "Clique do meio ou Ctrl+clique: mover para a barra", zh: "中键或 Ctrl+单击：移到任务栏", es: "Clic central o Ctrl+clic: mover a la barra", fr: "Clic du milieu ou Ctrl+clic\u{00A0}: déplacer vers la barre", tw: "按中鍵或 Ctrl+按一下：移至工作列")
    }
}

pub(super) fn fly_cols(count: usize) -> usize {
    count.clamp(1, 6)
}

/// The flyout width for `cols` icon columns: the grid's own width, but at least three cells so a one-icon flyout is
/// not a sliver (#677). The footer hint wraps inside whatever width this gives instead of dictating it.
pub(super) fn fly_width(cols: usize, cell: i32, pad: i32) -> i32 {
    cell * cols.max(3) as i32 + 2 * pad
}

/// (columns, window width, window height) for `count` hidden icons and a footer hint band `hint_h` tall (already
/// measured wrapped at the width `fly_width` gives, so the hint stays fully readable on more lines (#677)).
/// Omits the empty icon row when no icons are hidden (#615).
pub(super) fn fly_dimensions(count: usize, hint_h: i32, cell: i32, pad: i32) -> (usize, i32, i32) {
    let cols = fly_cols(count);
    let w = fly_width(cols, cell, pad);
    if count == 0 {
        return (cols, w, hint_h + pad);
    }
    let rows = count.div_ceil(cols) as i32;
    (cols, w, cell * rows + 2 * pad + hint_h)
}

/// Only the overflow scales down when the grid plus its wrapped hint would leave the screen.
pub(super) fn fly_px(v: i32) -> i32 {
    ((v as f32 * FLY_SCALE.get()) as i32).max(1)
}

pub(super) fn fly_size() -> (usize, i32, i32) {
    let width = barmon::width() - sc(16) - if vert() { bar_h() } else { 0 };
    fit_fly(over_idx().len(), width, unsafe { pop_room() }, display_scale())
}

fn fit_fly(count: usize, width: i32, height: i32, mut scale: f32) -> (usize, i32, i32) {
    loop {
        FLY_SCALE.set(scale);
        let (cols, w, h) = measure_fly(count);
        if (w <= width && h <= height) || scale <= 1.0 / FCELL as f32 {
            return (cols, w, h);
        }
        // Re-measure after rounding: the hint can wrap to a different number of lines.
        scale *= (width as f32 / w as f32).min(height as f32 / h as f32).clamp(0.0, 0.98);
    }
}

#[test]
fn overflow_fits_both_axes_and_recovers_its_scale() {
    for (width, height) in [(450, 1600), (1600, 300), (1600, 1600)] {
        let (cols, w, h) = fit_fly(25, width, height, 3.0);
        assert!(w <= width && h <= height);
        let last = tray::overflow_icon_bounds(24, cols);
        assert!(last.right <= w && last.bottom <= h);
    }
    assert_eq!(fly_px(FCELL), FCELL * 3);
}

fn measure_fly(count: usize) -> (usize, i32, i32) {
    let (cell, pad) = (fly_px(FCELL), fly_px(8));
    let w = fly_width(fly_cols(count), cell, pad);
    let hint_h = unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let f = hint_font(fly_px(12));
        let of = SelectObject(dc, f);
        let (_, bh) = winrust_common::dwrite::measure_text(dc, fly_hint(count == 0), w - 2 * fly_px(10), DT_LEFT | DT_NOPREFIX | DT_WORDBREAK);
        SelectObject(dc, of);
        DeleteObject(f);
        DeleteDC(dc);
        bh + fly_px(4) // the wrapped hint plus the gap under the icon grid the painter leaves
    };
    fly_dimensions(count, hint_h, cell, pad)
}

/// Screen position of the tray overflow for its current size.
pub(super) unsafe fn fly_pos(fw: i32, fh: i32) -> (i32, i32) {
    let (ml, mw, mt, mh) = (crate::barmon::left(), crate::barmon::width(), crate::barmon::top(), crate::barmon::height());
    let (bx, bw) = bar_x_w();
    let cx = bx + layout(if vert() { axis_len() } else { bw }).apps.0 + sc(12); // above the chevron
    if vert() {
        (side_x(fw), (cx - fh / 2).min(mt + mh - fh - sc(8)).max(mt + sc(8)))
    } else {
        ((cx - fw / 2).min(ml + mw - fw - sc(8)).max(ml + sc(8)), pop_y(fh))
    }
}

unsafe fn fly_layout(w: HWND, start: u64) -> (i32, i32, i32, i32) {
    let (_, fw, fh) = fly_size();
    let (x, y) = fly_pos(fw, fh);
    TF_ANIM.set((start, x, y));
    let radius = rr(12).min(fly_px(12));
    SetWindowRgn(w, CreateRoundRectRgn(0, 0, fw + 1, fh + 1, radius, radius), 1);
    (x, y, fw, fh)
}

/// Redraw the bar and resize the open flyout after tray or display changes.
pub(super) unsafe fn fly_refresh() {
    let bar = BAR.load(Relaxed) as HWND;
    InvalidateRect(bar, null(), 0);
    let w = TRAYFLY.get();
    if IsWindowVisible(w) == 0 {
        return;
    }
    if !tray::chevron_shown() {
        hide_tray_flyout(w); // the last hidden icon moved to the bar: the flyout and its chevron are gone
        return;
    }
    let (x, y, fw, fh) = fly_layout(w, TF_ANIM.get().0);
    SetWindowPos(w, null_mut(), x, y, fw, fh, SWP_NOZORDER | SWP_NOACTIVATE);
    InvalidateRect(w, null(), 0);
}

pub(super) unsafe fn fly_toggle() {
    let w = TRAYFLY.get();
    if IsWindowVisible(w) != 0 {
        hide_tray_flyout(w);
        return;
    }
    TRAY_MENU_OWNER.set(0);
    FHOT.set(-1);
    let (x, y, fw, fh) = fly_layout(w, now_ms());
    let animate = winrust_common::motion::enabled();
    SetLayeredWindowAttributes(w, 0, if animate { 0 } else { 255 }, LWA_ALPHA); // tf_step fades it in; opaque at once with animation effects off
    let slide = if animate { tf_slide(0.0) } else { 0 };
    SetWindowPos(w, HWND_TOPMOST, x, y + slide, fw, fh, SWP_SHOWWINDOW);
    InvalidateRect(BAR.load(Relaxed) as HWND, null(), 0); // the bar's chevron turns with it
    if animate {
        SetTimer(w, 1, 15, None);
    }
    SetForegroundWindow(w); // Escape dismisses the panel while it has focus
}

pub(super) unsafe fn hide_tray_flyout(window: HWND) {
    TRAY_MENU_OWNER.set(0);
    TRAY_MENU_UNTIL.set(0);
    KillTimer(window, 1);
    ShowWindow(window, SW_HIDE);
    let bar = BAR.load(Relaxed) as HWND;
    if !bar.is_null() {
        InvalidateRect(bar, null(), 0); // the bar's chevron turns with it
    }
}

pub(super) unsafe fn tray_foreground_changed(window: HWND, pid: u32) {
    let flyout = TRAYFLY.get();
    // some apps show their tray menu from a helper process, not the one that owns the icon (#1001)
    if pid != 0 && window != flyout && now_ms() < TRAY_MENU_UNTIL.get() {
        TRAY_MENU_UNTIL.set(0);
        TRAY_MENU_OWNER.set(pid);
        return;
    }
    if !window.is_null() && window != flyout && IsWindowVisible(flyout) != 0
        && (pid == 0 || pid != TRAY_MENU_OWNER.get()) {
        hide_tray_flyout(flyout);
    }
}

/// Deduplicates tray menu entries by process key (`toggle_shown` acts on the exe key), keeping first-seen order and
/// preferring a non-empty tooltip if a later icon for the same process provides one (#615).
pub(super) fn dedup_tray_entries<I>(entries: I) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    let mut out: Vec<(String, String)> = Vec::new();
    for (key, tip) in entries {
        if let Some(existing) = out.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(&key)) {
            if existing.1.is_empty() && !tip.is_empty() {
                existing.1 = tip;
            }
        } else {
            out.push((key, tip));
        }
    }
    out
}

/// Right-click on the chevron: checked list of which tray icons stay on the bar (touchpad-friendly: two-finger tap).
pub(super) unsafe fn choose_shown() {
    let shown = SHOWN.with_borrow(|s| s.clone()).unwrap_or_default();
    let all: Vec<(String, String)> = TAPPS.with_borrow(|t| {
        dedup_tray_entries(t.iter().filter(|x| !x.hidden).map(|x| (x.key.clone(), x.tip.lines().next().unwrap_or("").trim().to_string())))
    });
    let items = all.iter().map(|(key, tip)| fly::MItem::new(if tip.is_empty() { key.clone() } else { tip.clone() }).on(shown.contains(key))).collect();
    let head = (
        null_mut(),
        "\u{E7F4}",
        t!("Значки на панели", "Icons on the bar", ja: "バー上のアイコン", pt: "Ícones na barra", zh: "任务栏上的图标", es: "Iconos en la barra", fr: "Icônes de la barre", tw: "工作列上的圖示").to_string(),
        t!("Нажмите, чтобы показать или убрать", "Click to show or hide", ja: "クリックで表示 / 非表示", pt: "Clique para mostrar ou ocultar", zh: "点击显示或隐藏", es: "Haz clic para mostrar u ocultar", de: "Klicken zum Ein- oder Ausblenden", fr: "Cliquez pour afficher ou masquer", tr: "Göstermek veya gizlemek için tıkla", tw: "按一下以顯示或隱藏").to_string(),
    );
    let bar = BAR.load(Relaxed) as HWND;
    fly::menu(tip_cx(&bar_layout(bar), TAPP), Some(head), items, move |i| {
        if let Some((key, _)) = all.get(i) {
            toggle_shown(key);
            unsafe { fly_refresh() };
        }
    });
}

/// How far the tray flyout still is from its place at opening progress `e` (0..1): it rises toward the bar's far side.
pub(super) unsafe fn tf_slide(e: f32) -> i32 {
    let d = ((1.0 - e) * sc(14) as f32) as i32;
    if at_top() { -d } else { d }
}

/// Opening progress 0..1 of the tray flyout, eased, and of its icon `n` (each one starts 25 ms after the previous).
/// With Windows' animation effects off the flyout is there at once.
pub(super) unsafe fn tf_progress(n: i32) -> f32 {
    if !winrust_common::motion::enabled() {
        return 1.0;
    }
    let age = now_ms().saturating_sub(TF_ANIM.get().0) as f32;
    ease(((age - 25.0 * n as f32) / 200.0).clamp(0.0, 1.0))
}

pub(super) unsafe extern "system" fn fly_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if matches!(msg, WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE) && IsWindowVisible(hwnd) != 0 {
        fly_refresh();
    }
    let cell_at = |lp: LPARAM| -> i32 {
        let (x, y) = ((lp & 0xffff) as i16 as i32 - fly_px(8), ((lp >> 16) & 0xffff) as i16 as i32 - fly_px(8));
        let n = over_idx().len();
        let cols = fly_cols(n);
        if x < 0 || y < 0 || x >= fly_px(FCELL) * cols as i32 {
            return -1;
        }
        let i = (y / fly_px(FCELL)) * cols as i32 + x / fly_px(FCELL);
        if i < n as i32 { i } else { -1 }
    };
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let wdc = BeginPaint(hwnd, &mut ps);
            let mut r: RECT = zeroed();
            GetClientRect(hwnd, &mut r);
            // drawn off screen first: painting every animation frame straight to the window flickered (#199)
            let (dc, bmp) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, r.right, r.bottom));
            let screen_bmp = SelectObject(dc, bmp);
            fill(dc, r, pal().line, fly_px(12));
            fill(dc, RECT { left: 1, top: 1, right: r.right - 1, bottom: r.bottom - 1 }, pal().bg, fly_px(12));
            let over = over_idx();
            let cols = fly_cols(over.len());
            let f = hint_font(fly_px(12));
            let of = SelectObject(dc, f);
            SetBkMode(dc, TRANSPARENT as i32);
            let mut tip = String::new();
            TAPPS.with_borrow(|t| {
                for (n, ti) in over.iter().map(|&i| &t[i]).enumerate() {
                    let (x, y) = (fly_px(8) + (n % cols) as i32 * fly_px(FCELL), fly_px(8) + (n / cols) as i32 * fly_px(FCELL));
                    if FHOT.get() == n as i32 {
                        fill(dc, RECT { left: x, top: y, right: x + fly_px(FCELL), bottom: y + fly_px(FCELL) }, pal().hover, fly_px(6));
                        tip = ti.tip.clone();
                    }
                    if !ti.icon.is_null() {
                        // 16 logical px, the small-icon size apps make theirs for: any other size gets resampled and blurs
                        let r = tray::overflow_icon_bounds(n, cols);
                        let size = r.right - r.left;
                        icon_contrast::draw(dc, r.left, r.top, ti.icon, size);
                    }
                }
            });
            if tip.is_empty() {
                tip = fly_hint(over.is_empty()).into();
            }
            // the same footer band fly_size measured the hint wrapped into: below the icon grid (plus its pad gap), above the bottom pad (#677)
            let tr = if over.is_empty() {
                RECT { left: fly_px(10), top: fly_px(4), right: r.right - fly_px(10), bottom: r.bottom - fly_px(4) }
            } else {
                RECT { left: fly_px(10), top: fly_px(8) + over.len().div_ceil(cols) as i32 * fly_px(FCELL) + fly_px(8), right: r.right - fly_px(10), bottom: r.bottom - fly_px(4) }
            };
            winrust_common::dwrite::draw_text(dc, &tip, tr, pal().dim, DT_LEFT | DT_NOPREFIX | DT_WORDBREAK);
            SelectObject(dc, of);
            DeleteObject(f);
            BitBlt(wdc, 0, 0, r.right, r.bottom, dc, 0, 0, SRCCOPY);
            SelectObject(dc, screen_bmp);
            DeleteObject(bmp);
            DeleteDC(dc);
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            TrackMouseEvent(&mut tme);
            if FHOT.replace(cell_at(lp)) != cell_at(lp) {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            FHOT.set(-1);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let i = cell_at(lp);
            let ti = over_idx().get(i.max(0) as usize).and_then(|&k| TAPPS.with_borrow(|t| t.get(k).map(|x| ((x.hwnd, x.uid, x.cb, x.ver), x.key.clone()))));
            if let (true, Some((t, key))) = (i >= 0, ti) {
                // middle-click, or Ctrl+left for touchpads without a middle button
                let move_to_bar = msg == WM_MBUTTONDOWN || (msg == WM_LBUTTONDOWN && GetAsyncKeyState(VK_CONTROL as i32) < 0);
                if move_to_bar {
                    toggle_shown(&key);
                    fly_refresh();
                } else {
                    let mut pid = 0;
                    GetWindowThreadProcessId(t.0, &mut pid);
                    // A right click keeps the panel for the app's menu. After a left click it goes as soon as anything
                    // comes to the front, the app's window included, like Windows 11 (#1001).
                    let menu = msg == WM_RBUTTONDOWN;
                    TRAY_MENU_OWNER.set(if menu { pid } else { 0 });
                    TRAY_MENU_UNTIL.set(if menu { now_ms() + 700 } else { 0 });
                    tray_click(t, msg == WM_LBUTTONDOWN);
                }
            }
            0
        }
        WM_KEYDOWN if wp == VK_ESCAPE as usize => {
            hide_tray_flyout(hwnd);
            0
        }
        WM_TIMER => {
            let (_, x, y) = TF_ANIM.get();
            let e = tf_progress(0);
            SetLayeredWindowAttributes(hwnd, 0, (255.0 * e) as u8, LWA_ALPHA);
            SetWindowPos(hwnd, null_mut(), x, y + tf_slide(e), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            InvalidateRect(hwnd, null(), 0);
            if e >= 1.0 {
                KillTimer(hwnd, 1);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub(super) unsafe fn tip_font() -> HFONT {
    hint_font(sc(12))
}

unsafe fn hint_font(height: i32) -> HFONT {
    CreateFontW(-height, 0, 0, 0, if mac() { 500 } else { 400 }, 0, 0, 0, 1, 0, 0, 5, 0, wide(ui_face()).as_ptr())
}

pub(crate) fn request_vol_osd() {
    VOL_OSD_PENDING.store(true, Relaxed);
}

/// Speaker glyph for the volume OSD pill.
pub(crate) fn vol_osd_glyph(vol: i32, muted: bool) -> &'static str {
    if muted || vol <= 0 {
        "\u{E74F}"
    } else if vol < 34 {
        "\u{E993}"
    } else if vol < 67 {
        "\u{E994}"
    } else {
        "\u{E995}"
    }
}

/// Filled track width in pixels: 0 when muted or at 0%, otherwise at least a full rounded cap (`track_h`).
pub(crate) fn vol_osd_fill_width(track_w: i32, track_h: i32, vol: i32, muted: bool) -> i32 {
    if muted || vol <= 0 || track_w <= 0 {
        return 0;
    }
    let frac = vol.clamp(0, 100) as f32 / 100.0;
    let raw = (track_w as f32 * frac).round() as i32;
    let min_cap = track_h.max(1).min(track_w);
    raw.clamp(min_cap, track_w)
}

/// Bottom-center `(x, y)` for the volume OSD pill: `gap` above a visible bottom bar, or `bottom_margin` above the screen edge.
#[allow(clippy::too_many_arguments)]
pub(crate) fn vol_osd_pos(
    screen_w: i32,
    screen_h: i32,
    osd_w: i32,
    osd_h: i32,
    at_bottom_bar: bool,
    bar_visible: bool,
    bar_top_y: i32,
    gap: i32,
    bottom_margin: i32,
) -> (i32, i32) {
    let x = ((screen_w - osd_w) / 2).max(0);
    let max_y = (screen_h - osd_h - gap).max(0);
    let y = if at_bottom_bar && bar_visible {
        (bar_top_y - osd_h - gap).clamp(gap.min(max_y), max_y)
    } else {
        (screen_h - osd_h - bottom_margin).max(0)
    };
    (x, y)
}

unsafe fn paint_vol_osd_content(dc: HDC, w: i32, h: i32) {
    let (vol, muted) = VOL.get();
    let vol = vol.max(0);
    let f_glyph = CreateFontW(
        -sc(18), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0,
        wide(winrust_common::style::icon_face()).as_ptr(),
    );
    let of = SelectObject(dc, f_glyph);
    SetBkMode(dc, TRANSPARENT as i32);
    let icon_rc = RECT { left: sc(14), top: 0, right: sc(42), bottom: h };
    text(dc, vol_osd_glyph(vol, muted), icon_rc, if muted { pal().dim } else { pal().text }, DT_CENTER);
    SelectObject(dc, of);
    DeleteObject(f_glyph);

    let (left, right, mid) = (sc(52), w - sc(22), h / 2);
    let th = sc(2).max(1);
    let track_h = 2 * th;
    let track_rc = RECT { left, top: mid - th, right, bottom: mid + th };
    let track_bg = mix(pal().bg, pal().text, if style().light() { 0.20 } else { 0.22 });
    fill(dc, track_rc, track_bg, track_h);

    let fw = vol_osd_fill_width(right - left, track_h, vol, muted);
    if fw > 0 {
        fill(dc, RECT { right: left + fw, ..track_rc }, pal().accent, track_h);
    }
}

unsafe fn paint_vol_osd(hwnd: HWND, wdc: HDC, r: RECT) {
    if r.right <= 0 || r.bottom <= 0 {
        return;
    }
    if mac() {
        let (bmp, bits) = mac::dib(wdc, r.right, r.bottom);
        let dc = CreateCompatibleDC(wdc);
        if dc.is_null() || bmp.is_null() || bits.is_null() {
            if !bmp.is_null() { DeleteObject(bmp); }
            if !dc.is_null() { DeleteDC(dc); }
            return;
        }
        let old = SelectObject(dc, bmp);
        let _frame = liquid::frame(dc, bits, r.right, r.bottom);
        liquid::base(hwnd, bits, r.right, r.bottom, sc(16), liquid::Mat::Panel, false);
        paint_vol_osd_content(dc, r.right, r.bottom);
        drop(_frame);
        liquid::present(hwnd, dc, bits, r.right, r.bottom);
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
        return;
    }
    let bmp = CreateCompatibleBitmap(wdc, r.right, r.bottom);
    let dc = CreateCompatibleDC(wdc);
    if dc.is_null() || bmp.is_null() {
        if !bmp.is_null() { DeleteObject(bmp); }
        if !dc.is_null() { DeleteDC(dc); }
        return;
    }
    let old = SelectObject(dc, bmp);
    let border = if style().light() { mix(pal().bg, pal().dim, 0.28) } else { mix(pal().bg, pal().text, 0.14) };
    let rad = rr(16);
    fill(dc, r, border, rad);
    fill(dc, RECT { left: 1, top: 1, right: r.right - 1, bottom: r.bottom - 1 }, pal().bg, (rad - 2).max(0));
    paint_vol_osd_content(dc, r.right, r.bottom);
    BitBlt(wdc, 0, 0, r.right, r.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
}

/// What each button on the screenshot's notice says (the ‹ › arrows say nothing: they are glyphs).
fn notice_label(b: shot::NoticeBtn) -> String {
    match b {
        shot::NoticeBtn::Folder => t!("Открыть папку", "Open folder", ja: "フォルダーを開く", pt: "Abrir pasta", zh: "打开文件夹", es: "Abrir carpeta", de: "Ordner öffnen", fr: "Ouvrir le dossier", tr: "Klasörü aç", tw: "開啟資料夾", ko: "폴더 열기").to_string(),
        shot::NoticeBtn::Copy => t!("Копировать", "Copy", ja: "コピー", pt: "Copiar", zh: "复制", es: "Copiar", de: "Kopieren", fr: "Copier", tr: "Kopyala", tw: "複製", ko: "복사").to_string(),
        shot::NoticeBtn::Edit if shot::notice_video() => t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开", cs: "Otevřít", es: "Abrir", de: "Öffnen", fr: "Ouvrir", tr: "Aç", tw: "開啟", ko: "열기").to_string(),
        shot::NoticeBtn::Edit => t!("Изменить", "Edit", ja: "編集", pt: "Editar", zh: "编辑", es: "Editar", de: "Bearbeiten", fr: "Modifier", tr: "Düzenle", tw: "編輯", ko: "편집").to_string(),
        shot::NoticeBtn::Close => t!("Закрыть", "Close", ja: "閉じる", pt: "Fechar", zh: "关闭", es: "Cerrar", de: "Schließen", fr: "Fermer", tr: "Kapat", tw: "關閉", ko: "닫기").to_string(),
        shot::NoticeBtn::Prev | shot::NoticeBtn::Next => String::new(),
    }
}

/// The point a click arrived at, in the tip's client pixels (from WM_LBUTTONUP's lParam).
fn tip_xy(lp: LPARAM) -> (i32, i32) {
    let l = lp as usize;
    (((l & 0xFFFF) as u16) as i16 as i32, (((l >> 16) & 0xFFFF) as u16) as i16 as i32)
}

/// The notice's button under the point, if any.
fn notice_btn_at(x: i32, y: i32) -> Option<shot::NoticeBtn> {
    TIP_BTNS.with_borrow(|b| b.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|(_, b)| *b))
}

/// The notice's button under the pointer right now: the bar styles it live as its fade line ticks.
unsafe fn hot_notice_btn() -> Option<shot::NoticeBtn> {
    let tw = TIPWND.get();
    if tw.is_null() || IsWindowVisible(tw) == 0 {
        return None;
    }
    let mut p: POINT = zeroed();
    GetCursorPos(&mut p);
    ScreenToClient(tw, &mut p);
    notice_btn_at(p.x, p.y)
}

/// The pointer is over the tip window: a notice holds its fade while it is.
pub(super) fn pointer_on_tip() -> bool {
    let tw = TIPWND.get();
    if tw.is_null() || unsafe { IsWindowVisible(tw) == 0 } {
        return false;
    }
    unsafe {
        let (mut pt, mut tr): (POINT, RECT) = (zeroed(), zeroed());
        GetCursorPos(&mut pt);
        GetWindowRect(tw, &mut tr);
        pt.x >= tr.left && pt.x < tr.right && pt.y >= tr.top && pt.y < tr.bottom
    }
}

/// The notice's bar repaints: its fade line and hover states move with time (timer 6's tick).
pub(super) fn repaint_tip() {
    unsafe { InvalidateRect(TIPWND.get(), null(), 0) }; // no erase: the paint covers every pixel itself
}

/// The notice's picture as a bitmap: GDI+ reads the file once, GDI stretches it into the bar afterwards.
unsafe fn thumb_of(path: &str) -> Option<HBITMAP> {
    use windows_sys::Win32::Graphics::GdiPlus::{GdipCreateBitmapFromFile, GdipCreateHBITMAPFromBitmap, GdipDisposeImage, GpBitmap};
    if let Some(hb) = TIP_THUMB.with_borrow(|t| t.as_ref().filter(|(p, _)| p == path).map(|(_, hb)| *hb)) {
        return Some(hb);
    }
    if let Some((_, hb)) = TIP_THUMB.with_borrow_mut(|t| t.take()) {
        DeleteObject(hb);
    }
    let mut bm: *mut GpBitmap = null_mut();
    if GdipCreateBitmapFromFile(wide(path).as_ptr(), &mut bm) != 0 || bm.is_null() {
        return None;
    }
    let mut hb: HBITMAP = null_mut();
    let ok = GdipCreateHBITMAPFromBitmap(bm as _, &mut hb, 0xFF00_0000) == 0 && !hb.is_null();
    GdipDisposeImage(bm as _);
    if !ok {
        return None;
    }
    TIP_THUMB.set(Some((path.to_string(), hb)));
    Some(hb)
}

/// The notice's picture is not on screen anymore: its bitmap goes too.
fn thumb_drop() {
    TIP_THUMB.with_borrow_mut(|t| {
        if let Some((_, hb)) = t.take() {
            unsafe { DeleteObject(hb) };
        }
    });
}

/// The notice's icons: the prototype's SVGs, drawn as GDI+ paths — anti-aliased strokes with round caps and
/// joins, crisp at any DPI, palette-coloured. No icon font is asked for, so nothing can ever come out as a
/// missing-glyph box.
#[derive(Clone, Copy, PartialEq)]
enum NoticeIcon { ChevL, ChevR, Copy, Edit, Folder, Close, Camera }

/// One figure on the icon's path, in the glyph's 24-unit box mapped into the button (`o`: the box's top-left
/// in pixels, `k`: pixels per unit); `close` joins the last point back to the first.
unsafe fn icon_lines(path: *mut GpPath, o: (f32, f32), k: f32, pts: &[(f32, f32)], close: bool) {
    use windows_sys::Win32::Graphics::GdiPlus::{GdipAddPathLine2, GdipClosePathFigure, GdipStartPathFigure, PointF};
    let v: Vec<PointF> = pts.iter().map(|&(x, y)| PointF { X: o.0 + x * k, Y: o.1 + y * k }).collect();
    if close {
        GdipStartPathFigure(path);
    }
    GdipAddPathLine2(path, v.as_ptr(), v.len() as i32);
    if close {
        GdipClosePathFigure(path);
    }
}

/// A rounded rectangle figure on the icon's path, in the glyph's own units (the way paint.rs fills its pills).
unsafe fn icon_round_rect(path: *mut GpPath, o: (f32, f32), k: f32, x: f32, y: f32, w: f32, h: f32, d: f32) {
    use windows_sys::Win32::Graphics::GdiPlus::{GdipAddPathArc, GdipClosePathFigure, GdipStartPathFigure};
    let (x, y, w, h, d) = (o.0 + x * k, o.1 + y * k, w * k, h * k, d * k);
    GdipStartPathFigure(path);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
}

/// One icon of the notice's bar, drawn centred in `r`. `c` is a COLORREF; the stroke is its opaque ARGB.
unsafe fn notice_icon(dc: HDC, i: NoticeIcon, r: RECT, c: u32) {
    use windows_sys::Win32::Graphics::GdiPlus::{FillModeAlternate, GdipAddPathEllipse, GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDrawPath, GdipSetPenEndCap, GdipSetPenLineJoin, GdipSetPenStartCap, GdipSetPixelOffsetMode, GdipSetSmoothingMode, GpGraphics, GpPath, GpPen, LineCapRound, LineJoinRound, PixelOffsetModeHalf, SmoothingModeAntiAlias, UnitPixel};
    let mut g: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf); // pixel i spans [i, i+1): straight edges stay crisp
    let (rw, rh) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
    let s = rw.min(rh).max(1.0); // the glyphs keep their margins inside the 24-unit box
    let (o, k) = ((r.left as f32 + (rw - s) / 2.0, r.top as f32 + (rh - s) / 2.0), s / 24.0);
    let mut path: *mut GpPath = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    if !path.is_null() {
        match i {
            NoticeIcon::ChevL => icon_lines(path, o, k, &[(15.0, 5.0), (8.5, 12.0), (15.0, 19.0)], false),
            NoticeIcon::ChevR => icon_lines(path, o, k, &[(9.0, 5.0), (15.5, 12.0), (9.0, 19.0)], false),
            NoticeIcon::Copy => {
                icon_round_rect(path, o, k, 9.5, 9.5, 12.0, 12.0, 2.5); // the page behind
                icon_lines(path, o, k, &[(15.0, 5.0), (4.0, 5.0), (2.5, 6.5), (2.5, 17.0), (4.0, 18.5), (15.0, 18.5)], false); // the page in front
            }
            NoticeIcon::Edit => {
                icon_lines(path, o, k, &[(16.5, 3.5), (19.5, 6.5), (7.0, 19.0), (3.0, 20.0), (4.0, 16.0)], true); // the pencil
                icon_lines(path, o, k, &[(12.0, 20.0), (21.0, 20.0)], false); // the line it writes on
            }
            NoticeIcon::Folder => icon_lines(path, o, k, &[(22.0, 18.5), (20.0, 20.5), (4.0, 20.5), (2.0, 18.5), (2.0, 5.0), (4.0, 3.0), (9.0, 3.0), (11.0, 6.0), (20.0, 6.0), (22.0, 8.0)], true),
            NoticeIcon::Close => {
                icon_lines(path, o, k, &[(6.5, 6.5), (17.5, 17.5)], false);
                icon_lines(path, o, k, &[(17.5, 6.5), (6.5, 17.5)], false);
            }
            NoticeIcon::Camera => {
                icon_round_rect(path, o, k, 2.5, 7.0, 19.0, 13.0, 2.5); // the body
                icon_lines(path, o, k, &[(8.0, 7.0), (9.5, 4.0), (14.5, 4.0), (16.0, 7.0)], false); // the top bump
                GdipAddPathEllipse(path, o.0 + 8.5 * k, o.1 + 9.5 * k, 7.0 * k, 7.0 * k); // the lens
            }
        }
        let argb = 0xFF00_0000 | (c & 255) << 16 | (c & 0xFF00) | (c >> 16 & 255); // COLORREF -> ARGB
        let mut pen: *mut GpPen = null_mut();
        GdipCreatePen1(argb, (2.2 * k).max(1.0), UnitPixel, &mut pen);
        if !pen.is_null() {
            GdipSetPenStartCap(pen, LineCapRound);
            GdipSetPenEndCap(pen, LineCapRound);
            GdipSetPenLineJoin(pen, LineJoinRound);
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeletePath(path);
    }
    GdipDeleteGraphics(g);
}

/// The notice's picture card: the shot scaled into a rounded frame, or a camera glyph when the file is gone.
unsafe fn draw_thumb(dc: HDC, r: RECT, path: &str) {
    let rgn = CreateRoundRectRgn(r.left, r.top, r.right + 1, r.bottom + 1, rr(8), rr(8));
    SelectClipRgn(dc, rgn);
    let mut drew = false;
    if let Some(hb) = thumb_of(path) {
        let mut bm: BITMAP = zeroed();
        if GetObjectW(hb as _, size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut _) > 0 && bm.bmWidth > 0 {
            let mdc = CreateCompatibleDC(dc);
            let old = SelectObject(mdc, hb as _);
            SetStretchBltMode(dc, HALFTONE);
            SetBrushOrgEx(dc, 0, 0, null_mut());
            StretchBlt(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, mdc, 0, 0, bm.bmWidth, bm.bmHeight, SRCCOPY);
            SelectObject(mdc, old);
            DeleteDC(mdc);
            drew = true;
        }
    }
    SelectClipRgn(dc, null_mut());
    DeleteObject(rgn);
    if !drew {
        fill(dc, r, mix(pal().bg, pal().hover, 0.6), sc(8));
        notice_icon(dc, NoticeIcon::Camera, RECT { left: (r.left + r.right - sc(26)) / 2, top: (r.top + r.bottom - sc(26)) / 2, right: (r.left + r.right + sc(26)) / 2, bottom: (r.top + r.bottom + sc(26)) / 2 }, pal().dim); // the camera: the file did not read
    }
    let b = CreateSolidBrush(pal().line);
    FrameRect(dc, &r, b);
    DeleteObject(b);
}

/// One word's width in the bar's font (already selected on `dc`).
unsafe fn text_w(dc: HDC, s: &str) -> i32 {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, DT_CALCRECT | DT_NOPREFIX | DT_SINGLELINE);
    r.right
}

/// The notice bar's geometry: one 60-px line — [‹] [picture] [›] · ● title / time · size · Click to edit ·
/// [Copy] [Edit] [folder] [×] — measured from its texts. Callers keep the bar's font selected on `dc`.
struct NoticeGeo {
    w: i32,
    h: i32,
    thumb: RECT,
    title: RECT,
    count: RECT,
    sub: RECT,
    btns: Vec<(RECT, shot::NoticeBtn)>,
    track: RECT,
}

unsafe fn notice_geo(dc: HDC) -> NoticeGeo {
    let (title, sub, _, sel, n) = shot::notice_data();
    let (pad, gap) = (sc(9), sc(10));
    let (bar_h, thumb_w, thumb_h) = (sc(60), sc(72), sc(44));
    let (btn_h, icon_w, xbtn) = (sc(30), sc(30), sc(26));
    let (ar_w, ar_h) = (sc(20), sc(34));
    let copy_w = sc(14) + sc(5) + text_w(dc, &notice_label(shot::NoticeBtn::Copy)) + sc(20);
    let edit_w = sc(14) + sc(5) + text_w(dc, &notice_label(shot::NoticeBtn::Edit)) + sc(20);
    let video = shot::notice_video(); // a recording: nothing to copy, so no Copy button
    let actions = if video { 0 } else { copy_w + sc(6) } + edit_w + sc(6) + icon_w + sc(6) + xbtn;
    let arrows_w = if n > 1 { ar_w * 2 + sc(10) } else { 0 };
    let fixed = pad + arrows_w + thumb_w + gap + actions + pad;
    // the count ("2/2") rides the title's row after its word; both rows keep their insets (the dot's 14 on
    // the left, the sub's 6 on the right) inside the measure, or DrawText's ellipsis would cut the
    // "Click to edit" the bar is all about — the old measure did and the sub always lost its tail
    let count_w = if n > 1 { text_w(dc, &format!("{}/{}", sel, n)) + sc(6) } else { 0 };
    let info_w = (text_w(dc, &title) + count_w + sc(14)).max(text_w(dc, &sub) + sc(20)).max(sc(60)).min((sc(680) - fixed).max(sc(60)));
    let w = fixed + info_w;
    let h = bar_h;
    let mut x = pad;
    let mut btns = Vec::new();
    if n > 1 {
        btns.push((RECT { left: x, top: (h - ar_h) / 2, right: x + ar_w, bottom: (h + ar_h) / 2 }, shot::NoticeBtn::Prev));
        x += ar_w + sc(5);
    }
    let thumb = RECT { left: x, top: (h - thumb_h) / 2, right: x + thumb_w, bottom: (h + thumb_h) / 2 };
    x += thumb_w;
    if n > 1 {
        x += sc(5);
        btns.push((RECT { left: x, top: (h - ar_h) / 2, right: x + ar_w, bottom: (h + ar_h) / 2 }, shot::NoticeBtn::Next));
        x += ar_w;
    }
    x += gap;
    let dot_x = x + sc(6);
    let count = RECT { left: dot_x + sc(8), top: sc(10), right: x + info_w, bottom: sc(28) };
    let title = RECT { left: dot_x + sc(8), top: sc(10), right: x + info_w - count_w, bottom: sc(28) };
    let sub = RECT { left: dot_x + sc(8), top: sc(32), right: x + info_w - sc(6), bottom: sc(50) };
    let mut rx = w - pad;
    let close = RECT { left: rx - xbtn, top: (h - xbtn) / 2, right: rx, bottom: (h + xbtn) / 2 };
    rx -= xbtn + sc(6);
    let folder = RECT { left: rx - icon_w, top: (h - btn_h) / 2, right: rx, bottom: (h + btn_h) / 2 };
    rx -= icon_w + sc(6);
    let edit = RECT { left: rx - edit_w, top: (h - btn_h) / 2, right: rx, bottom: (h + btn_h) / 2 };
    rx -= edit_w + sc(6);
    if !video {
        let copy = RECT { left: rx - copy_w, top: (h - btn_h) / 2, right: rx, bottom: (h + btn_h) / 2 };
        btns.push((copy, shot::NoticeBtn::Copy));
    }
    btns.push((edit, shot::NoticeBtn::Edit));
    btns.push((folder, shot::NoticeBtn::Folder));
    btns.push((close, shot::NoticeBtn::Close));
    let track = RECT { left: 1, top: h - sc(3), right: w - 1, bottom: h };
    NoticeGeo { w, h, thumb, title, count, sub, btns, track }
}

/// A small pill: the bar's line around a slightly hovered inner, the widget pills' own style. `k`: how far
/// the pointer has pushed the inner toward its hover colour.
unsafe fn notice_pill(dc: HDC, r: RECT, hot: bool) {
    fill(dc, r, pal().line, sc(8));
    fill(dc, RECT { left: r.left + 1, top: r.top + 1, right: r.right - 1, bottom: r.bottom - 1 }, mix(pal().bg, pal().hover, if hot { 0.4 } else { 0.8 }), sc(8));
}

/// The notice's bar (the prototype's horizontal line): the shot in a rounded card, a green dot before the
/// title, the time · size · Click to edit line under it, Copy in the accent, Edit and the folder beside it,
/// × at the end, ‹ › when older shots wait behind, and the fade line along the bottom edge. Every word paints
/// on the glass, so the text mode stays transparent — an opaque background would white whole rows out.
unsafe fn paint_notice_bar(dc: HDC, r: RECT) {
    let f = tip_font();
    let of = SelectObject(dc, f);
    SetBkMode(dc, TRANSPARENT as i32);
    let (title, sub, thumb_path, sel, n) = shot::notice_data();
    let geo = notice_geo(dc);
    // an icon-only pill draws its glyph in a square this big, centred: the optical size the labeled buttons'
    // 14-px icons have, so the folder and the × do not loom over the words beside them
    let sq = |rc: RECT, side: i32| RECT { left: (rc.left + rc.right - side) / 2, top: (rc.top + rc.bottom - side) / 2, right: (rc.left + rc.right + side) / 2, bottom: (rc.top + rc.bottom + side) / 2 };
    fill(dc, r, pal().line, sc(14));
    fill(dc, RECT { left: 1, top: 1, right: r.right - 1, bottom: r.bottom - 1 }, pal().bg, sc(14));
    draw_thumb(dc, geo.thumb, &thumb_path);
    // the green dot: the save went well
    let (cx, cy) = (geo.title.left - sc(10), (geo.title.top + geo.title.bottom) / 2);
    fill(dc, RECT { left: cx - sc(3), top: cy - sc(3), right: cx + sc(3), bottom: cy + sc(3) }, rgb(16, 185, 148), sc(6));
    text(dc, &title, geo.title, pal().text, DT_LEFT);
    if n > 1 {
        let lbl = format!("{sel}/{n}");
        let cw = text_w(dc, &lbl);
        let x0 = (geo.count.left + text_w(dc, &title) + sc(6)).min(geo.count.right - cw).max(geo.count.left); // after the title's word
        text(dc, &lbl, RECT { left: x0, top: geo.count.top, right: geo.count.right, bottom: geo.count.bottom }, pal().dim, DT_LEFT);
    }
    text(dc, &sub, geo.sub, pal().dim, DT_LEFT);
    let hot = hot_notice_btn();
    for (rc, b) in &geo.btns {
        match *b {
            shot::NoticeBtn::Prev => {
                notice_pill(dc, *rc, hot == Some(*b));
                notice_icon(dc, NoticeIcon::ChevL, sq(*rc, sc(14)), pal().text);
            }
            shot::NoticeBtn::Next => {
                notice_pill(dc, *rc, hot == Some(*b));
                notice_icon(dc, NoticeIcon::ChevR, sq(*rc, sc(14)), pal().text);
            }
            shot::NoticeBtn::Edit => {
                notice_pill(dc, *rc, hot == Some(*b));
                let lbl = notice_label(*b);
                let x0 = rc.left + (rc.right - rc.left - sc(19) - text_w(dc, &lbl)) / 2; // icon + gap + word, centred
                notice_icon(dc, NoticeIcon::Edit, RECT { left: x0, top: rc.top, right: x0 + sc(14), bottom: rc.bottom }, pal().text);
                text(dc, &lbl, RECT { left: x0 + sc(19), top: rc.top, right: rc.right - sc(6), bottom: rc.bottom }, pal().text, DT_LEFT);
            }
            shot::NoticeBtn::Folder => {
                notice_pill(dc, *rc, hot == Some(*b));
                notice_icon(dc, NoticeIcon::Folder, sq(*rc, sc(15)), pal().text);
            }
            shot::NoticeBtn::Copy => {
                fill(dc, *rc, if hot == Some(*b) { mix(pal().accent, pal().text, 0.25) } else { pal().accent }, sc(8));
                let lbl = notice_label(*b);
                let x0 = rc.left + (rc.right - rc.left - sc(19) - text_w(dc, &lbl)) / 2; // icon + gap + word, centred
                notice_icon(dc, NoticeIcon::Copy, RECT { left: x0, top: rc.top, right: x0 + sc(14), bottom: rc.bottom }, on_accent());
                text(dc, &lbl, RECT { left: x0 + sc(19), top: rc.top, right: rc.right - sc(6), bottom: rc.bottom }, on_accent(), DT_LEFT);
            }
            shot::NoticeBtn::Close => {
                if hot == Some(*b) {
                    fill(dc, *rc, mix(pal().bg, rgb(239, 68, 68), 0.82), sc(8));
                    notice_icon(dc, NoticeIcon::Close, sq(*rc, sc(15)), rgb(252, 129, 129));
                } else {
                    notice_icon(dc, NoticeIcon::Close, sq(*rc, sc(15)), mix(pal().text, pal().bg, 0.35));
                }
            }
        }
    }
    // the fade line along the bottom edge: what is left of this shot's time
    fill(dc, geo.track, pal().hover, 0);
    let tw = ((geo.track.right - geo.track.left) as f32 * shot::notice_remaining()) as i32;
    if tw > 0 {
        fill(dc, RECT { left: 1, top: geo.track.top, right: 1 + tw, bottom: geo.track.bottom }, pal().accent, 0);
    }
    SelectObject(dc, of);
    DeleteObject(f);
}

pub(super) unsafe extern "system" fn tip_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if TIP_VOL_OSD.get() {
        match msg {
            WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
            WM_ERASEBKGND => return 1,
            _ => {}
        }
    }
    if shot::notice_on() {
        // the notice of a screenshot: a click on its text opens the picture for editing, a button acts
        match msg {
            WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
            WM_SETCURSOR => {
                // WM_SETCURSOR's lParam is a hit-test code, not a point: ask the cursor where it is
                let mut p: POINT = zeroed();
                GetCursorPos(&mut p);
                ScreenToClient(hwnd, &mut p);
                SetCursor(LoadCursorW(null_mut(), if notice_btn_at(p.x, p.y).is_some() { IDC_ARROW } else { IDC_HAND }));
                return 1;
            }
            WM_LBUTTONUP => {
                let bar = BAR.load(Relaxed) as HWND;
                let (x, y) = tip_xy(lp);
                match notice_btn_at(x, y) {
                    Some(b) => shot::notice_btn(bar, b),
                    None => shot::notice_click(bar),
                }
                return 0;
            }
            _ => {}
        }
    }
    if msg == WM_ERASEBKGND {
        return 1; // the paint below covers every pixel: an erase between the fade's frames would flash
    }
    if msg != WM_PAINT {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let mut ps: PAINTSTRUCT = zeroed();
    let wdc = BeginPaint(hwnd, &mut ps);
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);
    if TIP_VOL_OSD.get() {
        paint_vol_osd(hwnd, wdc, r);
        EndPaint(hwnd, &ps);
        return 0;
    }
    if mac() {
        // a label of glass over the dock (liquid.rs)
        if r.right <= 0 || r.bottom <= 0 {
            EndPaint(hwnd, &ps);
            return 0;
        }
        let (bmp, bits) = mac::dib(wdc, r.right, r.bottom);
        let dc = CreateCompatibleDC(wdc);
        if dc.is_null() || bmp.is_null() || bits.is_null() {
            if !bmp.is_null() { DeleteObject(bmp); }
            if !dc.is_null() { DeleteDC(dc); }
            EndPaint(hwnd, &ps);
            return 0;
        }
        let old = SelectObject(dc, bmp);
        liquid::base(hwnd, bits, r.right, r.bottom, sc(9), liquid::Mat::Label, false);
        if shot::notice_on() {
            paint_notice_bar(dc, r);
        } else {
            let f = tip_font();
            let of = SelectObject(dc, f);
            SetBkMode(dc, TRANSPARENT as i32);
            let tr = RECT { left: sc(8), top: sc(5), right: r.right - sc(8), bottom: r.bottom - sc(5) };
            TIP.with_borrow(|s| winrust_common::dwrite::draw_text(dc, s, tr, pal().text, DT_CENTER | DT_NOPREFIX | DT_WORDBREAK));
            SelectObject(dc, of);
            DeleteObject(f);
        }
        liquid::present(hwnd, dc, bits, r.right, r.bottom);
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
        EndPaint(hwnd, &ps);
        return 0;
    }
    // the paint lands on a memory picture and goes to the screen as one Blt: the fade line and the hover
    // states move several times a second, and painting their steps straight onto the window would flicker
    let (bmp, _) = mac::dib(wdc, r.right, r.bottom);
    let mdc = CreateCompatibleDC(wdc);
    let old = SelectObject(mdc, bmp);
    if shot::notice_on() {
        paint_notice_bar(mdc, r);
    } else {
        fill(mdc, r, pal().line, sc(8));
        fill(mdc, RECT { left: 1, top: 1, right: r.right - 1, bottom: r.bottom - 1 }, pal().bg, sc(8));
        let f = tip_font();
        let of = SelectObject(mdc, f);
        SetBkMode(mdc, TRANSPARENT as i32);
        let tr = RECT { left: sc(8), top: sc(5), right: r.right - sc(8), bottom: r.bottom - sc(5) };
        TIP.with_borrow(|s| winrust_common::dwrite::draw_text(mdc, s, tr, pal().text, DT_LEFT | DT_NOPREFIX | DT_WORDBREAK));
        SelectObject(mdc, of);
        DeleteObject(f);
    }
    BitBlt(wdc, 0, 0, r.right, r.bottom, mdc, 0, 0, SRCCOPY);
    SelectObject(mdc, old);
    DeleteObject(bmp);
    DeleteDC(mdc);
    EndPaint(hwnd, &ps);
    0
}

/// Tooltip text of a bar element ("" = none).
pub(super) unsafe fn tip_text(h: i32) -> String {
    match h {
        SEARCH => t!("Search", "Search", tw: "搜尋").into(),
        TRASH => t!("Корзина", "Recycle Bin", ja: "ごみ箱", pt: "Lixeira", zh: "回收站", es: "Papelera", de: "Papierkorb", fr: "Corbeille", tr: "Geri Dönüşüm Kutusu", tw: "資源回收筒", ko: "휴지통").into(),
        TASKVIEW => t!("Представление задач", "Task View", ja: "タスク ビュー", pt: "Visão de Tarefas", es: "Vista de tareas", de: "Aufgabenansicht", fr: "Affichage des tâches", tr: "Görev Görünümü", tw: "工作檢視", ko: "작업 보기").into(),
        BELL => t!("Уведомления", "Notifications", ja: "通知", pt: "Notificações", zh: "通知", tw: "通知").into(),
        POW_R | POW_S | POW_H => crate::power_name(h).into(),
        KEYB => t!("Сенсорная клавиатура", "Touch keyboard", ja: "タッチ キーボード", pt: "Teclado virtual", zh: "触摸键盘", es: "Teclado táctil", de: "Touchtastatur", fr: "Clavier tactile", tr: "Dokunmatik klavye", tw: "觸控式鍵盤", ko: "터치 키보드").into(),
        0 => t!("Start", "Start", tw: "開始").into(),
        TAPP => t!("Hidden icons", "Hidden icons", tw: "隱藏的圖示").into(),
        GEAR if crate::winrust_settings().is_some() => t!("Настройки WinRust", "WinRust Settings", ja: "WinRust の設定", pt: "Configurações do WinRust", zh: "WinRust 设置", es: "Configuración de WinRust", de: "WinRust-Einstellungen", fr: "Paramètres de WinRust", tr: "WinRust ayarları", tw: "WinRust 設定", ko: "WinRust 설정").into(),
        GEAR => t!("Настройки панели", "Bar settings", ja: "バーの設定", pt: "Configurações da barra", zh: "任务栏设置", es: "Configuración de la barra", de: "Leisteneinstellungen", fr: "Paramètres de la barre", tr: "Çubuk ayarları", tw: "工作列設定", ko: "작업 표시줄 설정").into(),
        SHOWDESK => t!("Показать рабочий стол", "Show desktop", ja: "デスクトップを表示", pt: "Mostrar a área de trabalho", zh: "显示桌面", es: "Mostrar escritorio", de: "Desktop anzeigen", fr: "Afficher le bureau", tr: "Masaüstünü göster", tw: "顯示桌面").into(),
        CLOCK => {
            let mut t: SYSTEMTIME = zeroed();
            GetLocalTime(&mut t);
            let mut b = [0u16; 80];
            let n = GetDateFormatW(0x0400, 2, &t, null(), b.as_mut_ptr(), 80).max(1) as usize - 1; // DATE_LONGDATE
            String::from_utf16_lossy(&b[..n])
        }
        LANG => tf!("Язык ввода: {}", "Input language: {}", ja: "入力言語: {}", pt: "Idioma de entrada: {}", zh: "输入语言：{}", es: "Idioma de entrada: {}", de: "Eingabesprache: {}", fr: "Langue de saisie\u{00A0}: {}", tr: "Giriş dili: {}", tw: "輸入語言：{}", current_name()),
        WIFI_I => match net() {
            Link::Wifi(q) => tf!("Wi‑Fi · сигнал {q}%", "Wi‑Fi · signal {q}%", ja: "Wi‑Fi · 信号 {q}%", pt: "Wi‑Fi · sinal {q}%", zh: "Wi‑Fi · 信号 {q}%", es: "Wi‑Fi · señal {q}%", de: "Wi‑Fi · Signal {q} %", fr: "Wi‑Fi · signal {q}\u{00A0}%", tr: "Wi-Fi · sinyal %{q}", tw: "Wi‑Fi · 訊號 {q}%"),
            Link::NoInternet(_) => t!("Wi‑Fi подключён, но интернета нет", "Wi‑Fi connected, no internet", ja: "Wi‑Fi 接続済み、インターネットなし", pt: "Wi‑Fi conectado, sem internet", zh: "Wi‑Fi 已连接，无 Internet", es: "Wi‑Fi conectado, sin internet", de: "Wi‑Fi verbunden, kein Internet", fr: "Wi‑Fi connecté, sans accès à Internet", tr: "Wi-Fi bağlı, internet yok", tw: "Wi‑Fi 已連線，沒有網際網路").into(),
            Link::Cable => t!("Интернет по кабелю", "Internet over a cable", ja: "有線のインターネット", pt: "Internet por cabo", zh: "有线网络", es: "Internet por cable", de: "Internet über Kabel", fr: "Internet par câble", tr: "Kablolu internet", tw: "有線網路").into(),
            Link::Offline => t!("Нет подключения к сети", "Not connected", ja: "未接続", pt: "Não conectado", zh: "未连接", es: "No conectado", de: "Nicht verbunden", fr: "Non connecté", tr: "Bağlı değil", tw: "未連線").into(),
        },
        CPU_METER => widgets::cpu_tip(),
        VOL_I => vol_tip(),
        DEV_I => crate::devbat::list().iter().map(|d| format!("{} {}%", d.name, d.pct)).collect::<Vec<_>>().join("  ·  "),
        BAT_I => match BAT.get() {
            (p, ac) if p >= 0 => tf!("Battery {p}%{}", "Battery {p}%{}", tw: "電量 {p}%{}", if ac { t!(" · plugged in", " · plugged in", tw: " · 已接上電源") } else { "" }),
            _ => String::new(),
        },
        t if t > TAPP && t < TAPP + 100 => bar_idx().get((t - TAPP - 1) as usize).and_then(|&i| TAPPS.with_borrow(|t| t.get(i).map(|i| i.tip.clone()))).unwrap_or_default(),
        i if i >= 1 => {
            let (wins, pin) = BTNS.with_borrow(|b| b.get(i as usize).map(|b| (b.wins.clone(), b.pin))).unwrap_or_default();
            match wins.first() {
                Some(&w) if wins.len() > 1 => format!("{}  (+{})", win_title(w), wins.len() - 1),
                Some(&w) => win_title(w),
                None => PINS.with_borrow(|pins| pin.and_then(|i| pins.get(i)).map(|p| {
                    if p.file_manager { file_manager::NAME.into() } else {
                        std::path::Path::new(&wstr_of(&p.lnk)).file_stem().unwrap_or_default().to_string_lossy().into()
                    }
                }).unwrap_or_default()),
            }
        }
        _ => String::new(),
    }
}

pub(super) fn vol_tip() -> String {
    match VOL.get() {
        (v, false) if v >= 0 => tf!("Volume {v}%", "Volume {v}%", tw: "音量 {v}%"),
        (_, true) => t!("Muted", "Muted", tw: "已靜音").into(),
        _ => t!("Volume", "Volume", tw: "音量").into(),
    }
}

/// Where a readout's top goes while the dock is down: right above the notch, or above the screen's bottom edge when
/// there is no notch either. None while the dock is up: the readout stands over its own symbol.
pub(crate) fn tip_resting_y(dock_up: bool, notch_top: Option<i32>, screen_h: i32, h: i32, gap: i32) -> Option<i32> {
    (!dock_up).then(|| notch_top.unwrap_or(screen_h) - h - gap)
}

/// Fullscreen / presentation states where raising a desktop-band TOPMOST tooltip would knock an exclusive-fullscreen game out (#723).
unsafe fn tip_suppressed() -> bool {
    if FULLSCREEN.load(Relaxed) {
        return true;
    }
    let bar = BAR.load(Relaxed) as HWND;
    (!bar.is_null() && fullscreen_now(bar)) || quns_fullscreen()
}

/// Shows `s` in a small rounded popup above the bar, centered on screen x `cx`. `buttons`: the screenshot
/// notice's bar instead — the picture, its time and size, and Copy / Edit / folder / ×. Returns false when
/// suppressed or empty.
pub(super) unsafe fn show_tip(s: String, cx: i32, buttons: bool) -> bool {
    let osd = VOL_OSD_PENDING.load(Relaxed) && s == vol_tip() && !buttons;
    if osd {
        VOL_OSD_PENDING.store(false, Relaxed);
    }
    let tw = TIPWND.get();
    if tw.is_null() || tip_suppressed() {
        return false;
    }
    if buttons {
        return show_notice_bar(tw, cx);
    }
    if s.is_empty() {
        return false;
    }
    if osd {
        if opt(Opt::Island) != 0 && opt(Opt::IslandQuiet) == 0 {
            return false; // Dynamic Island HUD already shows volume changes
        }
        shot::forget_notice();
        liquid::forget(tw);
        TIP_VOL_OSD.set(true);
        let (w, h) = (sc(204), sc(52));
        if mac() {
            SetWindowRgn(tw, null_mut(), 1);
        } else {
            SetWindowRgn(tw, CreateRoundRectRgn(0, 0, w + 1, h + 1, rr(16), rr(16)), 1);
        }
        mac_glass(tw);
        let bar = BAR.load(Relaxed) as HWND;
        let at_bottom_bar = !vert() && !at_top();
        let bar_visible = !bar.is_null()
            && IsWindowVisible(bar) != 0
            && (!mac_dock() || BAR_P.get() > 0.0)
            && bar_off() < bar_h();
        let (x, y) = vol_osd_pos(
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
            w,
            h,
            at_bottom_bar,
            bar_visible,
            bar_top() + bar_off(),
            sc(12),
            sc(48),
        );
        SetWindowPos(tw, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        InvalidateRect(tw, null(), 0);
        return true;
    }
    liquid::forget(tw);
    TIP_VOL_OSD.set(false);
    shot::forget_notice(); // whatever is said now takes a screenshot's notice's place
    thumb_drop();
    let (dc, f) = (GetDC(tw), tip_font());
    let of = SelectObject(dc, f);
    let (tw_px, th_px) = winrust_common::dwrite::measure_text(dc, &s, sc(280), DT_NOPREFIX | DT_WORDBREAK);
    SelectObject(dc, of);
    DeleteObject(f);
    ReleaseDC(tw, dc);
    let (w, h) = (tw_px + sc(16), th_px + sc(10));
    TIP.set(s);
    TIP_BTNS.set(Vec::new());
    place_tip(tw, w, h, cx, 8);
    InvalidateRect(tw, null(), 1);
    true
}

/// The notice's bar laid out and set in place over the bar, one horizontal line for what it shows now.
unsafe fn show_notice_bar(tw: HWND, cx: i32) -> bool {
    if !shot::notice_on() {
        return false;
    }
    let (dc, f) = (GetDC(tw), tip_font());
    let of = SelectObject(dc, f);
    let geo = notice_geo(dc);
    SelectObject(dc, of);
    DeleteObject(f);
    ReleaseDC(tw, dc);
    TIP.set(String::new());
    TIP_BTNS.set(geo.btns);
    place_tip(tw, geo.w, geo.h, cx, 14);
    InvalidateRect(tw, null(), 1);
    true
}

/// A rounded popup `w`×`h` in place above the bar, centered on screen x `cx` (`rad`: the corner's diameter).
unsafe fn place_tip(tw: HWND, w: i32, h: i32, cx: i32, rad: i32) {
    if mac() {
        SetWindowRgn(tw, null_mut(), 1);
    } else {
        SetWindowRgn(tw, CreateRoundRectRgn(0, 0, w + 1, h + 1, rr(rad), rr(rad)), 1);
    }
    mac_glass(tw);
    let (ml, mw, mt, mh) = (crate::barmon::left(), crate::barmon::width(), crate::barmon::top(), crate::barmon::height());
    if vert() {
        let y = (cx - h / 2).min(mt + mh - h - sc(4)).max(mt + sc(4));
        SetWindowPos(tw, HWND_TOPMOST, side_x(w), y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        return;
    }
    // The dock is down (over an app that fills the screen, or a film): a readout over where its symbol would be hangs
    // in mid-air. It keeps to what is on screen then: the notch, or the screen's edge.
    let bar = BAR.load(Relaxed) as HWND;
    let up = !mac_dock() || (IsWindowVisible(bar) != 0 && BAR_P.get() > 0.0);
    if let Some(y) = tip_resting_y(up, shelf::top(), mt + mh, h, sc(6)) {
        SetWindowPos(tw, HWND_TOPMOST, ml + (mw - w) / 2, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        return;
    }
    let x = (cx - w / 2).min(ml + mw - w - sc(4)).max(ml + sc(4));
    SetWindowPos(tw, HWND_TOPMOST, x, if at_top() { mt + bar_h() - bar_off() + sc(6) } else { bar_top() + bar_off() - h - sc(6) }, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
}

/// The pointer is still about where the switcher found it: a hand resting on the mouse while typing Alt+Tab nudges it a
/// few px, and that must not take the pick away from the keyboard (#389). Only a real move hands it to the pointer.
pub(super) fn nudged(at: (i32, i32), now: (i32, i32), slack: i32) -> bool {
    (at.0 - now.0).abs() <= slack && (at.1 - now.1).abs() <= slack
}

pub(super) unsafe fn cursor() -> (i32, i32) {
    let mut p: POINT = zeroed();
    GetCursorPos(&mut p);
    (p.x, p.y)
}

/// A clip smaller than the whole virtual desktop: a game (or another app) has confined the pointer.
pub(super) unsafe fn clipped(c: &RECT) -> bool {
    c.left > GetSystemMetrics(SM_XVIRTUALSCREEN)
        || c.top > GetSystemMetrics(SM_YVIRTUALSCREEN)
        || c.right < GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN)
        || c.bottom < GetSystemMetrics(SM_YVIRTUALSCREEN) + GetSystemMetrics(SM_CYVIRTUALSCREEN)
}

pub(super) unsafe fn hide_tip(bar: HWND) {
    KillTimer(bar, 2);
    if shot::notice_on() {
        return; // a screenshot's notice stays its time: the pointer may cross the dock on its way to it
    }
    KillTimer(bar, 6);
    TIP_VOL_OSD.set(false);
    TIP_BTNS.set(Vec::new());
    thumb_drop();
    let tw = TIPWND.get();
    if !tw.is_null() && IsWindowVisible(tw) != 0 {
        liquid::forget(tw);
        ShowWindow(tw, SW_HIDE);
    }
}

#[cfg(test)]
mod vol_osd_tests {
    use super::{vol_osd_fill_width, vol_osd_glyph, vol_osd_pos};

    #[test]
    fn speaker_glyph_matches_level_and_mute() {
        assert_eq!(vol_osd_glyph(50, true), "\u{E74F}");
        assert_eq!(vol_osd_glyph(0, false), "\u{E74F}");
        assert_eq!(vol_osd_glyph(1, false), "\u{E993}");
        assert_eq!(vol_osd_glyph(33, false), "\u{E993}");
        assert_eq!(vol_osd_glyph(34, false), "\u{E994}");
        assert_eq!(vol_osd_glyph(66, false), "\u{E994}");
        assert_eq!(vol_osd_glyph(67, false), "\u{E995}");
        assert_eq!(vol_osd_glyph(100, false), "\u{E995}");
    }

    #[test]
    fn fill_width_clamps_and_handles_mute() {
        assert_eq!(vol_osd_fill_width(130, 4, 50, true), 0);
        assert_eq!(vol_osd_fill_width(130, 4, 0, false), 0);
        assert_eq!(vol_osd_fill_width(130, 4, 1, false), 4);
        assert_eq!(vol_osd_fill_width(130, 4, 50, false), 65);
        assert_eq!(vol_osd_fill_width(130, 4, 100, false), 130);
        assert_eq!(vol_osd_fill_width(130, 4, 140, false), 130);
        assert_eq!(vol_osd_fill_width(0, 4, 50, false), 0);
    }

    #[test]
    fn osd_pos_centers_above_bottom_bar_or_screen_edge() {
        assert_eq!(vol_osd_pos(1920, 1080, 204, 52, true, true, 1032, 12, 48), (858, 968));
        assert_eq!(vol_osd_pos(1920, 1080, 204, 52, false, true, 0, 12, 48), (858, 980));
        assert_eq!(vol_osd_pos(1920, 1080, 204, 52, true, false, 1080, 12, 48), (858, 980));
        assert_eq!(vol_osd_pos(160, 100, 204, 52, false, false, 0, 12, 48), (0, 0));
    }
}
