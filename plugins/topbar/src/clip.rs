//! Win+Shift+S: interactive snipping overlay (Region / Window / Full) with inline annotations
//! (Pen, Box, Arrow, Blur, conditional Undo), resizable floating Pin preview, external Edit, Save, and Copy.
//! Switched to Video (or opened so by Win+Shift+R) the selection is recorded instead: `rec.rs` takes over from there.
//! Runs on its own thread and message loop so a busy bar cannot stall it.
mod text;
mod ui;
use self::ui::{DragKind, Handle, Mode, Rect, RectF, SelAction, SelBarLayout, Stroke, Tool, TopAction, TopBarLayout};
use std::{
    cell::RefCell,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{
        Dwm::{DwmFlush, DwmGetWindowAttribute},
        Gdi::*,
        GdiPlus::{
            FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
            GdipDeletePen, GdipDrawLine, GdipDrawPath, GdipFillEllipse, GdipFillPath, GdipSetPenEndCap, GdipSetPenStartCap, GdipSetPixelOffsetMode, GdipSetSmoothingMode, GpBrush, GpGraphics,
            GpPath, GpPen, GpSolidFill, LineCapRound, PixelOffsetModeHalf, SmoothingModeAntiAlias, UnitPixel,
        },
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
use winrust_common::style::{icon_face, on_accent, pal, rgb, ui_face};

/// The file of the last saved region ("": clipboard only), for the bar's notice (taken by `clip_notice`).
pub static DONE: Mutex<Option<String>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);

const STROKE_COLOR: u32 = rgb(255, 69, 58);
const ANIM_TIMER: usize = 1;
const ANIM_TICK_MS: u32 = 8;
const TOP_ANIM_MS: f32 = 160.0;
const SEL_ANIM_MS: f32 = 140.0;
const MODE_ANIM_MS: f32 = 180.0;
const PRESS_ANIM_MS: f32 = 110.0;

struct St {
    orig: HBITMAP,
    dim: HBITMAP,
    dim_sel: HBITMAP,
    vx: i32,
    vy: i32,
    w: i32,
    h: i32,
    scale: f32,
    mode: Mode,
    video: bool, // record the selection instead of taking a picture of it
    mon: Rect,   // the monitor the pointer was on: what Full records (all of them at once would be too much for a video)
    film: Option<(Rect, isize)>, // record this once the overlay is gone, with this window (0: none) brought forward
    sel: Option<Rect>,
    drag: Option<DragKind>,
    tool: Option<Tool>,
    strokes: Vec<Stroke>,
    active_stroke: Option<Stroke>,
    windows: Vec<Rect>,
    handles: Vec<isize>, // of `windows`, in the same order
    hover_win: Option<Rect>,
    hover_top: Option<TopAction>,
    hover_sel: Option<SelAction>,
    top_bar: TopBarLayout,
    open_at: Instant,
    sel_bar_at: Option<Instant>,
    mode_anim: Option<(Mode, Instant)>,
    video_anim: Option<Instant>, // Photo | Video was switched
    tool_anim: Option<(Option<Tool>, Instant)>,
    top_pressed: bool,
    top_press_anim: Option<(f32, f32, Instant)>,
    sel_pressed: bool,
    sel_press_anim: Option<(f32, f32, Instant)>,
    cursor: *const u16,
    app: String, // foreground program when the overlay opened, for %window
    f_ui: HFONT,
    f_ico: HFONT,
    f_dim: HFONT,
}

thread_local! {
    static ST: RefCell<Option<St>> = const { RefCell::new(None) };
}

/// The dimmed screen is up and a region is being picked.
pub fn running() -> bool {
    BUSY.load(Relaxed)
}

/// `video`: opened to record (Win+Shift+R).
pub fn start(video: bool) {
    if BUSY.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        unsafe { run(video) };
        BUSY.store(false, Relaxed);
    });
}

fn sound_on() -> bool {
    super::opt(super::Opt::RecNoSound) == 0
}

fn to_win_rect(r: Rect) -> RECT {
    RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

fn argb(c: u32, alpha: u8) -> u32 {
    ((alpha as u32) << 24) | ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

fn top_item_meta(act: TopAction) -> (&'static str, &'static str) {
    match act {
        TopAction::Video(false) => ("\u{E722}", t!("Снимок", "Photo", ja: "静止画", pt: "Foto", zh: "截图", cs: "Snímek", es: "Foto", de: "Foto", fr: "Photo", tr: "Fotoğraf", tw: "截圖", ko: "캡처")),
        TopAction::Video(true) if crate::rec::running() => ("\u{E71A}", crate::rec::stop_text()),
        TopAction::Video(true) => ("\u{E714}", t!("Видео", "Video", ja: "動画", pt: "Vídeo", zh: "视频", cs: "Video", es: "Vídeo", de: "Video", fr: "Vidéo", tr: "Video", tw: "影片", ko: "동영상")),
        TopAction::Mode(Mode::Region) => ("\u{E7A8}", t!("Область", "Region", tw: "區域")),
        TopAction::Mode(Mode::Window) => ("\u{E737}", t!("Окно", "Window", tw: "視窗")),
        TopAction::Mode(Mode::Full) => ("\u{E740}", t!("Весь", "Full", tw: "全螢幕")),
        TopAction::Close => ("\u{E8BB}", ""),
    }
}

fn sel_item_meta(act: SelAction) -> (&'static str, &'static str) {
    match act {
        SelAction::Tool(Tool::Pen) => ("\u{E76D}", t!("Перо", "Pen", tw: "畫筆")),
        SelAction::Tool(Tool::Rect) => ("\u{E739}", t!("Рамка", "Box", tw: "方框")),
        SelAction::Tool(Tool::Arrow) => ("\u{E72A}", t!("Стрелка", "Arrow", tw: "箭頭")),
        SelAction::Tool(Tool::Blur) => ("\u{E80A}", t!("Размыть", "Blur", tw: "模糊")),
        SelAction::Undo => ("\u{E7A7}", ""),
        SelAction::Pin => ("\u{E718}", t!("Закреп.", "Pin", tw: "釘選")),
        SelAction::Edit => ("\u{E790}", t!("Изм.", "Edit", tw: "編輯")),
        SelAction::Save => ("\u{E74E}", t!("Сохр.", "Save", tw: "儲存")),
        SelAction::Text => ("\u{E8D2}", t!("Текст", "Text", ja: "テキスト", pt: "Texto", zh: "文字", es: "Texto", de: "Text", fr: "Texte", tr: "Metin", tw: "文字")),
        SelAction::Copy => ("\u{E8C8}", t!("Копир.", "Copy", tw: "複製")),
        SelAction::Clear => ("\u{E8BB}", ""),
        SelAction::Sound if sound_on() => ("\u{E767}", t!("Со звуком", "Sound on", ja: "音声あり", pt: "Com som", zh: "有声音", cs: "Se zvukem", es: "Con sonido", de: "Mit Ton", fr: "Avec son", tr: "Sesli", tw: "有聲音", ko: "소리 켬")),
        SelAction::Sound => ("\u{E74F}", t!("Без звука", "Sound off", ja: "音声なし", pt: "Sem som", zh: "无声音", cs: "Bez zvuku", es: "Sin sonido", de: "Ohne Ton", fr: "Sans son", tr: "Sessiz", tw: "無聲音", ko: "소리 끔")),
        SelAction::Record => ("\u{E7C8}", t!("Записать", "Record", ja: "録画", pt: "Gravar", zh: "录制", cs: "Nahrát", es: "Grabar", de: "Aufnehmen", fr: "Enregistrer", tr: "Kaydet", tw: "錄製", ko: "녹화")),
    }
}

fn handle_cursor(h: Handle) -> *const u16 {
    match h {
        Handle::NW | Handle::SE => IDC_SIZENWSE,
        Handle::NE | Handle::SW => IDC_SIZENESW,
        Handle::N | Handle::S => IDC_SIZENS,
        Handle::E | Handle::W => IDC_SIZEWE,
    }
}

/// Enumerates visible, non-cloaked top-level windows: their bounds in overlay-local coordinates and their handles.
unsafe fn collect_windows(vx: i32, vy: i32, bounds: Rect) -> (Vec<Rect>, Vec<isize>) {
    struct Ctx {
        vx: i32,
        vy: i32,
        bounds: Rect,
        out: (Vec<Rect>, Vec<isize>),
    }
    unsafe extern "system" fn cb(w: HWND, lp: LPARAM) -> i32 {
        let ctx = &mut *(lp as *mut Ctx);
        if IsWindowVisible(w) == 0 || IsIconic(w) != 0 {
            return 1;
        }
        let mut cloaked: u32 = 0;
        DwmGetWindowAttribute(w, 14, &mut cloaked as *mut u32 as _, 4);
        if cloaked != 0 {
            return 1;
        }
        let mut class = [0u16; 32];
        let n = GetClassNameW(w, class.as_mut_ptr(), 32).max(0) as usize;
        let cls = String::from_utf16_lossy(&class[..n]);
        if matches!(cls.as_str(), "Progman" | "WorkerW" | "WinRustClip" | "Shell_TrayWnd" | "WinRustRec" | "WinRustRecFrame") {
            return 1;
        }
        let mut r: RECT = zeroed();
        if DwmGetWindowAttribute(w, 9, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32) != 0 {
            GetWindowRect(w, &mut r);
        }
        let local = Rect { left: r.left - ctx.vx, top: r.top - ctx.vy, right: r.right - ctx.vx, bottom: r.bottom - ctx.vy }.clamp_to(ctx.bounds);
        if local.w() >= 32 && local.h() >= 32 {
            ctx.out.0.push(local);
            ctx.out.1.push(w as isize);
        }
        1
    }
    let mut ctx = Ctx { vx, vy, bounds, out: Default::default() };
    EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM);
    ctx.out
}

/// The monitor the pointer is on, in overlay-local coordinates.
unsafe fn pointer_monitor(vx: i32, vy: i32, bounds: Rect) -> Rect {
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut mi);
    let r = mi.rcMonitor;
    Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }.offset(-vx, -vy).clamp_to(bounds)
}

/// The overlay from opening to the end. `topbar --clip` calls it directly.
pub(crate) unsafe fn run(video: bool) {
    // physical pixels on every monitor: with system awareness a secondary monitor at another scale is cut short (#77)
    windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(-4isize as _);
    let (vx, vy, w, h) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
    if w <= 0 || h <= 0 {
        return;
    }
    let scr = GetDC(null_mut());
    let scale = (GetDeviceCaps(scr, LOGPIXELSX as i32) as f32 / 96.0).max(1.0);
    let (mem, dd, ds, one) = (CreateCompatibleDC(scr), CreateCompatibleDC(scr), CreateCompatibleDC(scr), CreateCompatibleDC(scr));
    let (orig, dim, dim_sel, black) = (
        CreateCompatibleBitmap(scr, w, h),
        CreateCompatibleBitmap(scr, w, h),
        CreateCompatibleBitmap(scr, w, h),
        CreateCompatibleBitmap(scr, 1, 1),
    );
    let (o1, o2, o3, o4) = (SelectObject(mem, orig), SelectObject(dd, dim), SelectObject(ds, dim_sel), SelectObject(one, black));
    BitBlt(mem, 0, 0, w, h, scr, vx, vy, SRCCOPY | 0x4000_0000); // CAPTUREBLT: layered windows too
    BitBlt(dd, 0, 0, w, h, mem, 0, 0, SRCCOPY);
    PatBlt(one, 0, 0, 1, 1, BLACKNESS);
    AlphaBlend(dd, 0, 0, w, h, one, 0, 0, 1, 1, BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 120, AlphaFormat: 0 });
    BitBlt(ds, 0, 0, w, h, dd, 0, 0, SRCCOPY);
    AlphaBlend(ds, 0, 0, w, h, one, 0, 0, 1, 1, BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 68, AlphaFormat: 0 });
    SelectObject(mem, o1);
    SelectObject(dd, o2);
    SelectObject(ds, o3);
    SelectObject(one, o4);
    for d in [mem, dd, ds, one] {
        DeleteDC(d);
    }
    DeleteObject(black);
    ReleaseDC(null_mut(), scr);

    let bounds = Rect { left: 0, top: 0, right: w, bottom: h };
    let primary = Rect { left: -vx, top: -vy, right: -vx + GetSystemMetrics(SM_CXSCREEN), bottom: -vy + GetSystemMetrics(SM_CYSCREEN) }.clamp_to(bounds);
    let (windows, handles) = collect_windows(vx, vy, bounds);
    let top_bar = ui::top_bar_layout(primary, scale);
    let f_ui = CreateFontW(-((13.0 * scale).round() as i32), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, super::wide(ui_face()).as_ptr());
    let f_ico = CreateFontW(-((15.0 * scale).round() as i32), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, super::wide(icon_face()).as_ptr());
    let f_dim = CreateFontW(-((12.0 * scale).round() as i32), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, super::wide(ui_face()).as_ptr());

    ST.set(Some(St {
        orig,
        dim,
        dim_sel,
        vx,
        vy,
        w,
        h,
        scale,
        mode: Mode::Region,
        video,
        mon: pointer_monitor(vx, vy, bounds),
        film: None,
        sel: None,
        drag: None,
        tool: None,
        strokes: Vec::new(),
        active_stroke: None,
        windows,
        handles,
        hover_win: None,
        hover_top: None,
        hover_sel: None,
        top_bar,
        open_at: Instant::now(),
        sel_bar_at: None,
        mode_anim: None,
        video_anim: None,
        tool_anim: None,
        top_pressed: false,
        top_press_anim: None,
        sel_pressed: false,
        sel_press_anim: None,
        cursor: IDC_CROSS,
        app: super::window_name(GetForegroundWindow()),
        f_ui,
        f_ico,
        f_dim,
    }));

    let (cls, hi) = (super::wide("WinRustClip"), GetModuleHandleW(null()));
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = hi;
    wc.hCursor = LoadCursorW(null_mut(), IDC_CROSS);
    wc.lpszClassName = cls.as_ptr();
    RegisterClassW(&wc); // 0 when it exists already (a second clip): fine
    let hw = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, cls.as_ptr(), null(), WS_POPUP | WS_VISIBLE, vx, vy, w, h, null_mut(), null_mut(), hi, null());
    if !hw.is_null() {
        super::force_fg(hw);
        SetTimer(hw, ANIM_TIMER, ANIM_TICK_MS, None);
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    DeleteObject(f_ui);
    DeleteObject(f_ico);
    DeleteObject(f_dim);
    DeleteObject(orig);
    DeleteObject(dim);
    DeleteObject(dim_sel);
    if let Some((r, win)) = ST.take().and_then(|s| s.film) {
        if win != 0 {
            super::force_fg(win as HWND);
        }
        DwmFlush(); // the overlay is really gone: the first picture is the desktop again
        crate::rec::start((r.left, r.top, r.right, r.bottom), sound_on());
    }
}

unsafe fn draw_rrect_f(dc: HDC, r: RectF, fill_col: u32, border_col: Option<u32>, rad: f32) {
    let (w, h) = (r.w(), r.h());
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let mut g: *mut GpGraphics = null_mut();
    if rad <= 0.0 || GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
        let br = CreateSolidBrush(fill_col);
        let wr = RECT { left: r.left.round() as i32, top: r.top.round() as i32, right: r.right.round() as i32, bottom: r.bottom.round() as i32 };
        FillRect(dc, &wr, br);
        DeleteObject(br);
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    let (x, y, d) = (r.left, r.top, rad.min(w).min(h));
    let mut path: *mut GpPath = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    let mut br: *mut GpSolidFill = null_mut();
    GdipCreateSolidFill(argb(fill_col, 246), &mut br);
    GdipFillPath(g, br as *mut GpBrush, path);
    GdipDeleteBrush(br as *mut GpBrush);
    if let Some(bc) = border_col {
        let mut pen: *mut GpPen = null_mut();
        if GdipCreatePen1(argb(bc, 255), 1.0, UnitPixel, &mut pen) == 0 && !pen.is_null() {
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
    }
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

unsafe fn draw_rrect(dc: HDC, r: Rect, fill_col: u32, border_col: Option<u32>, rad: i32) {
    draw_rrect_f(dc, RectF { left: r.left as f32, top: r.top as f32, right: r.right as f32, bottom: r.bottom as f32 }, fill_col, border_col, rad as f32);
}

unsafe fn draw_divider(dc: HDC, x: i32, bar: Rect, col: u32, scale: f32) {
    let inset = (8.0 * scale).round() as i32;
    let br = CreateSolidBrush(col);
    FillRect(dc, &RECT { left: x, top: bar.top + inset, right: x + 1, bottom: bar.bottom - inset }, br);
    DeleteObject(br);
}

struct BtnStyle {
    fg: u32,
    bg: Option<u32>,
}

fn press_width_scale(anim: Option<(f32, f32, Instant)>) -> f32 {
    match anim {
        Some((a, b, at)) => {
            let e = ui::ease_out_cubic(at.elapsed().as_secs_f32() * 1000.0 / PRESS_ANIM_MS);
            a + (b - a) * e
        }
        None => 1.0,
    }
}

unsafe fn draw_btn(dc: HDC, r: Rect, glyph: &str, label: &str, f_ico: HFONT, f_ui: HFONT, st: BtnStyle, scale: f32) {
    if let Some(c) = st.bg {
        draw_rrect(dc, r, c, None, (10.0 * scale).round() as i32);
    }
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, st.fg);
    let wg = super::wide(glyph);
    if label.is_empty() {
        let old = SelectObject(dc, f_ico);
        let mut tr = RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
        DrawTextW(dc, wg.as_ptr(), -1, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, old);
    } else {
        let wl = super::wide(label);
        let gap = (5.0 * scale).round() as i32;
        let pad = (6.0 * scale).round() as i32;
        let mut gs: SIZE = zeroed();
        let mut ls: SIZE = zeroed();
        let old = SelectObject(dc, f_ico);
        GetTextExtentPoint32W(dc, wg.as_ptr(), (wg.len().saturating_sub(1)) as i32, &mut gs);
        SelectObject(dc, f_ui);
        GetTextExtentPoint32W(dc, wl.as_ptr(), (wl.len().saturating_sub(1)) as i32, &mut ls);
        let content_w = gs.cx + gap + ls.cx;
        let start_x = r.left + ((r.w() - content_w) / 2).max(pad);

        SelectObject(dc, f_ico);
        let mut ir = RECT { left: start_x, top: r.top, right: start_x + gs.cx, bottom: r.bottom };
        DrawTextW(dc, wg.as_ptr(), -1, &mut ir, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, f_ui);
        let mut lr = RECT { left: ir.right + gap, top: r.top, right: r.right - pad, bottom: r.bottom };
        DrawTextW(dc, wl.as_ptr(), -1, &mut lr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, old);
    }
}

unsafe fn draw_selection_chrome(dc: HDC, r: Rect, accent: u32, show_handles: bool, scale: f32) {
    let mut g: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(dc, &mut g) == 0 && !g.is_null() {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        let mut pen: *mut GpPen = null_mut();
        let bw = (1.5 * scale).max(1.5);
        if GdipCreatePen1(argb(accent, 255), bw, UnitPixel, &mut pen) == 0 && !pen.is_null() {
            let (l, t, rr, bb) = (r.left as f32, r.top as f32, r.right as f32, r.bottom as f32);
            GdipDrawLine(g, pen, l, t, rr, t);
            GdipDrawLine(g, pen, rr, t, rr, bb);
            GdipDrawLine(g, pen, rr, bb, l, bb);
            GdipDrawLine(g, pen, l, bb, l, t);
            GdipDeletePen(pen);
        }
        if show_handles {
            let outer_d = (10.0 * scale).round();
            let ring = (2.0 * scale).max(1.5);
            let inner_d = (outer_d - ring * 2.0).max(4.0);
            let mut br_acc: *mut GpSolidFill = null_mut();
            let mut br_wht: *mut GpSolidFill = null_mut();
            GdipCreateSolidFill(argb(accent, 255), &mut br_acc);
            GdipCreateSolidFill(0xFFFF_FFFF, &mut br_wht);
            if !br_acc.is_null() && !br_wht.is_null() {
                for (hx, hy) in [(r.left, r.top), (r.right, r.top), (r.left, r.bottom), (r.right, r.bottom)] {
                    let (fx, fy) = (hx as f32, hy as f32);
                    GdipFillEllipse(g, br_acc as *mut GpBrush, fx - outer_d / 2.0, fy - outer_d / 2.0, outer_d, outer_d);
                    GdipFillEllipse(g, br_wht as *mut GpBrush, fx - inner_d / 2.0, fy - inner_d / 2.0, inner_d, inner_d);
                }
            }
            if !br_acc.is_null() {
                GdipDeleteBrush(br_acc as *mut GpBrush);
            }
            if !br_wht.is_null() {
                GdipDeleteBrush(br_wht as *mut GpBrush);
            }
        }
        GdipDeleteGraphics(g);
    }
    if show_handles && r.w() >= 48 && r.h() >= 48 {
        let (mx, my) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let len = (10.0 * scale).round() as i32;
        let thick = (2.0 * scale).round().max(2.0) as i32;
        let pill_r = thick * 2;
        for pill in [
            Rect { left: mx - len, top: r.top - thick, right: mx + len, bottom: r.top + thick },
            Rect { left: mx - len, top: r.bottom - thick, right: mx + len, bottom: r.bottom + thick },
            Rect { left: r.left - thick, top: my - len, right: r.left + thick, bottom: my + len },
            Rect { left: r.right - thick, top: my - len, right: r.right + thick, bottom: my + len },
        ] {
            draw_rrect(dc, pill, rgb(255, 255, 255), Some(accent), pill_r);
        }
    }
}

unsafe fn draw_stroke(dc: HDC, src: HDC, stroke: &Stroke, ox: i32, oy: i32, scale: f32) {
    let width = (2.5 * scale).max(2.0);
    if let Stroke::Blur(a, b) = *stroke {
        let r = Rect::from_corners(a, b);
        let (rw, rh) = (r.w(), r.h());
        if rw < 6 || rh < 6 {
            return;
        }
        let block = (8.0 * scale).round().max(6.0) as i32;
        let (sw, sh) = ((rw / block).max(1), (rh / block).max(1));
        // `src` already holds the capture: a bitmap cannot be selected into a second DC (that left a black box)
        let tiny_dc = CreateCompatibleDC(dc);
        let tiny_bmp = CreateCompatibleBitmap(dc, sw, sh);
        let old = SelectObject(tiny_dc, tiny_bmp);
        SetStretchBltMode(tiny_dc, COLORONCOLOR);
        StretchBlt(tiny_dc, 0, 0, sw, sh, src, r.left, r.top, rw, rh, SRCCOPY);
        SetStretchBltMode(dc, COLORONCOLOR);
        StretchBlt(dc, r.left - ox, r.top - oy, rw, rh, tiny_dc, 0, 0, sw, sh, SRCCOPY);
        SelectObject(tiny_dc, old);
        DeleteObject(tiny_bmp);
        DeleteDC(tiny_dc);
        return;
    }

    let mut g: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    let mut pen: *mut GpPen = null_mut();
    if GdipCreatePen1(argb(STROKE_COLOR, 255), width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
        GdipSetPenStartCap(pen, LineCapRound);
        GdipSetPenEndCap(pen, LineCapRound);
        match stroke {
            Stroke::Pen(pts) => {
                for seg in pts.windows(2) {
                    GdipDrawLine(g, pen, (seg[0].0 - ox) as f32, (seg[0].1 - oy) as f32, (seg[1].0 - ox) as f32, (seg[1].1 - oy) as f32);
                }
            }
            Stroke::Rect(a, b) => {
                let r = Rect::from_corners(*a, *b);
                let (l, t, rr, bb) = ((r.left - ox) as f32, (r.top - oy) as f32, (r.right - ox) as f32, (r.bottom - oy) as f32);
                GdipDrawLine(g, pen, l, t, rr, t);
                GdipDrawLine(g, pen, rr, t, rr, bb);
                GdipDrawLine(g, pen, rr, bb, l, bb);
                GdipDrawLine(g, pen, l, bb, l, t);
            }
            Stroke::Arrow(a, b) => {
                let (ax, ay, bx, by) = ((a.0 - ox) as f32, (a.1 - oy) as f32, (b.0 - ox) as f32, (b.1 - oy) as f32);
                GdipDrawLine(g, pen, ax, ay, bx, by);
                let [w1, w2] = ui::arrow_wings((a.0 - ox, a.1 - oy), (b.0 - ox, b.1 - oy), 13.0 * scale);
                GdipDrawLine(g, pen, bx, by, w1.0, w1.1);
                GdipDrawLine(g, pen, bx, by, w2.0, w2.1);
            }
            Stroke::Blur(_, _) => {}
        }
        GdipDeletePen(pen);
    }
    GdipDeleteGraphics(g);
}

fn current_top_bar(s: &St) -> TopBarLayout {
    let elapsed = s.open_at.elapsed().as_secs_f32() * 1000.0;
    let dy = ui::anim_offset(elapsed, TOP_ANIM_MS, -(24.0 * s.scale).round() as i32);
    s.top_bar.offset_y(dy)
}

fn current_sel_bar(s: &St) -> Option<SelBarLayout> {
    let sel = s.sel?;
    if s.drag.is_some() || sel.w() < 12 || sel.h() < 12 {
        return None;
    }
    let bounds = Rect { left: 0, top: 0, right: s.w, bottom: s.h };
    let sb = ui::sel_bar_layout(sel, bounds, s.top_bar.bar, s.video, !s.strokes.is_empty(), s.scale);
    let dy = if let Some(at) = s.sel_bar_at {
        let elapsed = at.elapsed().as_secs_f32() * 1000.0;
        let dist = (10.0 * s.scale).round() as i32;
        ui::anim_offset(elapsed, SEL_ANIM_MS, if sb.above { dist } else { -dist })
    } else {
        0
    };
    Some(sb.offset_y(dy))
}

unsafe fn paint(hw: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let wdc = BeginPaint(hw, &mut ps);
    let p = ps.rcPaint;
    let (pw, ph) = ((p.right - p.left).max(1), (p.bottom - p.top).max(1));
    let (hdc, back) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, pw, ph));
    let old_back = SelectObject(hdc, back);
    SetWindowOrgEx(hdc, p.left, p.top, null_mut());

    ST.with_borrow(|slot| {
        let Some(s) = slot.as_ref() else { return };
        let pal = pal();
        let paint_r = Rect { left: p.left, top: p.top, right: p.right, bottom: p.bottom };
        let mem = CreateCompatibleDC(hdc);
        let old = SelectObject(mem, if s.sel.is_some() { s.dim_sel } else { s.dim });
        BitBlt(hdc, p.left, p.top, pw, ph, mem, p.left, p.top, SRCCOPY);

        let top_bar = current_top_bar(s);
        let active_rect = s.sel.or(if s.mode == Mode::Window { s.hover_win } else { None });
        if let Some(r) = active_rect
            && r.w() > 2
            && r.h() > 2
        {
            let (l, t, rr, b) = (r.left.max(p.left), r.top.max(p.top), r.right.min(p.right), r.bottom.min(p.bottom));
            if rr > l && b > t {
                SelectObject(mem, s.orig);
                BitBlt(hdc, l, t, rr - l, b - t, mem, l, t, SRCCOPY);
                let clip_rgn = CreateRectRgn(r.left - p.left, r.top - p.top, r.right - p.left, r.bottom - p.top);
                SelectClipRgn(hdc, clip_rgn);
                // a recording has no marks; they are back when the user returns to Photo
                for st in s.strokes.iter().filter(|_| !s.video) {
                    draw_stroke(hdc, mem, st, 0, 0, s.scale);
                }
                if let Some(st) = &s.active_stroke {
                    draw_stroke(hdc, mem, st, 0, 0, s.scale);
                }
                SelectClipRgn(hdc, null_mut());
                DeleteObject(clip_rgn);
            }

            let hpad = (12.0 * s.scale).round() as i32;
            let chrome_r = Rect { left: r.left - hpad, top: r.top - hpad, right: r.right + hpad, bottom: r.bottom + hpad };
            if chrome_r.intersects(paint_r) {
                draw_selection_chrome(hdc, r, pal.accent, s.sel.is_some(), s.scale);
            }

            let bounds = Rect { left: 0, top: 0, right: s.w, bottom: s.h };
            let chip = ui::dim_chip_rect(r, bounds, top_bar.bar, s.scale);
            if chip.intersects(paint_r) {
                draw_rrect(hdc, chip, pal.bg, Some(pal.line), (8.0 * s.scale).round() as i32);
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, pal.text);
                let old_f = SelectObject(hdc, s.f_dim);
                let txt = super::wide(&format!("{} \u{00D7} {}", r.w(), r.h()));
                let mut tr = to_win_rect(chip);
                DrawTextW(hdc, txt.as_ptr(), -1, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                SelectObject(hdc, old_f);
            }
        }
        SelectObject(mem, old);
        DeleteDC(mem);

        let bar_rad = (14.0 * s.scale).round() as i32;
        let btn_rad = 10.0 * s.scale;

        // Top segmented capture bar (Photo | Video, Region | Window | Full, Close)
        if top_bar.bar.intersects(paint_r) {
            draw_rrect(hdc, top_bar.bar, pal.bg, Some(pal.line), bar_rad);
            for sx in top_bar.seps {
                draw_divider(hdc, sx, top_bar.bar, pal.line, s.scale);
            }
            let mode_t = s.mode_anim.map_or(1.0, |(_, at)| (at.elapsed().as_secs_f32() * 1000.0 / MODE_ANIM_MS).clamp(0.0, 1.0));
            let mode_from = s.mode_anim.and_then(|(m, _)| ui::top_rect(&top_bar, TopAction::Mode(m)));
            let mode_to = ui::top_rect(&top_bar, TopAction::Mode(s.mode));
            let video_t = s.video_anim.map_or(1.0, |at| (at.elapsed().as_secs_f32() * 1000.0 / MODE_ANIM_MS).clamp(0.0, 1.0));
            let video_to = ui::top_rect(&top_bar, TopAction::Video(s.video));
            let video_from = if s.video_anim.is_some() { ui::top_rect(&top_bar, TopAction::Video(!s.video)) } else { video_to };
            for (from, to, t) in [(video_from, video_to, video_t), (mode_from.or(mode_to), mode_to, mode_t)] {
                if let (Some(a), Some(b)) = (from, to) {
                    draw_rrect_f(hdc, ui::lerp_rect(a, b, t), pal.active, Some(pal.line), btn_rad);
                }
            }
            for (act, r) in top_bar.items {
                let (glyph, label) = top_item_meta(act);
                let is_active = act == TopAction::Mode(s.mode) || act == TopAction::Video(s.video);
                let is_hover = s.hover_top == Some(act);
                let st = if is_active {
                    BtnStyle { fg: pal.text, bg: None }
                } else if is_hover {
                    BtnStyle { fg: pal.text, bg: Some(pal.hover) }
                } else {
                    BtnStyle { fg: pal.dim, bg: None }
                };
                draw_btn(hdc, r, glyph, label, s.f_ico, s.f_ui, st, s.scale);
            }
            let press = press_width_scale(s.top_press_anim);
            for ind in [ui::indicator_rect(video_from, video_to, video_t, 1.0, s.scale), ui::indicator_rect(mode_from.or(mode_to), mode_to, mode_t, press, s.scale)].into_iter().flatten() {
                draw_rrect_f(hdc, ind, pal.accent, None, ind.h());
            }
        }

        // Floating selection action bar (Icons + Labels, conditional Undo)
        if let Some(sb) = current_sel_bar(s)
            && sb.bar.intersects(paint_r)
        {
            draw_rrect(hdc, sb.bar, pal.bg, Some(pal.line), bar_rad);
            for sx in sb.seps {
                if sx > 0 {
                    draw_divider(hdc, sx, sb.bar, pal.line, s.scale);
                }
            }
            let tool_t = s.tool_anim.map_or(1.0, |(_, at)| (at.elapsed().as_secs_f32() * 1000.0 / MODE_ANIM_MS).clamp(0.0, 1.0));
            let tool_from = s.tool_anim.and_then(|(opt, _)| opt.and_then(|t| ui::sel_tool_rect(&sb, t)));
            let tool_to = s.tool.and_then(|t| ui::sel_tool_rect(&sb, t));
            if let Some(b) = tool_to {
                draw_rrect_f(hdc, ui::lerp_rect(tool_from.unwrap_or(b), b, tool_t), pal.active, Some(pal.line), btn_rad);
            }
            for &(act, r) in &sb.items {
                let (glyph, label) = sel_item_meta(act);
                let is_primary = matches!(act, SelAction::Copy | SelAction::Record);
                let is_active = matches!(act, SelAction::Tool(t) if s.tool == Some(t));
                let is_hover = s.hover_sel == Some(act);
                let st = if is_primary {
                    BtnStyle { fg: on_accent(), bg: Some(pal.accent) }
                } else if is_active {
                    BtnStyle { fg: pal.text, bg: None }
                } else if is_hover {
                    BtnStyle { fg: pal.text, bg: Some(pal.hover) }
                } else {
                    BtnStyle { fg: pal.dim, bg: None }
                };
                draw_btn(hdc, r, glyph, label, s.f_ico, s.f_ui, st, s.scale);
            }
            let ind_from = if s.tool_anim.is_some() { tool_from } else { tool_to };
            if let Some(ind) = ui::indicator_rect(ind_from, tool_to, tool_t, press_width_scale(s.sel_press_anim), s.scale) {
                draw_rrect_f(hdc, ind, pal.accent, None, ind.h());
            }
        }
    });

    BitBlt(wdc, p.left, p.top, pw, ph, hdc, p.left, p.top, SRCCOPY);
    SelectObject(hdc, old_back);
    DeleteObject(back);
    DeleteDC(hdc);
    EndPaint(hw, &ps);
}

/// Composites `orig` + all recorded annotations into a cropped `HBITMAP` for the selection.
unsafe fn render_selection_bitmap() -> Option<(HBITMAP, String, Rect, i32, i32)> {
    ST.with_borrow(|slot| {
        let s = slot.as_ref()?;
        let r = s.sel?;
        let (rw, rh) = (r.w(), r.h());
        if rw < 3 || rh < 3 {
            return None;
        }
        let scr = GetDC(null_mut());
        let (src, dst) = (CreateCompatibleDC(scr), CreateCompatibleDC(scr));
        let piece = CreateCompatibleBitmap(scr, rw, rh);
        let (o1, o2) = (SelectObject(src, s.orig), SelectObject(dst, piece));
        BitBlt(dst, 0, 0, rw, rh, src, r.left, r.top, SRCCOPY);
        for st in &s.strokes {
            draw_stroke(dst, src, st, r.left, r.top, s.scale);
        }
        SelectObject(src, o1);
        SelectObject(dst, o2);
        DeleteDC(src);
        DeleteDC(dst);
        ReleaseDC(null_mut(), scr);
        Some((piece, s.app.clone(), r, s.vx, s.vy))
    })
}

/// The selected part of the untouched capture (no pen or blur marks), as top-down BGRA rows for the OCR engine.
unsafe fn selection_pixels(s: &St) -> Option<(Vec<u8>, i32, i32)> {
    let r = s.sel?;
    let (w, h) = (r.w(), r.h());
    if w < 3 || h < 3 {
        return None;
    }
    let scr = GetDC(null_mut());
    let (src, dst) = (CreateCompatibleDC(scr), CreateCompatibleDC(scr));
    let piece = CreateCompatibleBitmap(scr, w, h);
    let (o1, o2) = (SelectObject(src, s.orig), SelectObject(dst, piece));
    BitBlt(dst, 0, 0, w, h, src, r.left, r.top, SRCCOPY);
    SelectObject(dst, o2); // GetDIBits wants the bitmap out of every DC
    let mut bi: BITMAPINFO = zeroed();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..zeroed() };
    let mut px = vec![0u8; w as usize * h as usize * 4];
    let lines = GetDIBits(dst, piece, 0, h as u32, px.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
    SelectObject(src, o1);
    DeleteObject(piece);
    DeleteDC(src);
    DeleteDC(dst);
    ReleaseDC(null_mut(), scr);
    (lines == h).then_some((px, w, h))
}

enum CompleteKind {
    Copy,
    Save,
    Edit,
    Pin,
}

unsafe fn complete(hw: HWND, kind: CompleteKind) {
    let Some((piece, app, r, vx, vy)) = render_selection_bitmap() else {
        DestroyWindow(hw);
        return;
    };
    DestroyWindow(hw); // dismiss the dimmed overlay immediately before disk I/O or editor launch
    match kind {
        CompleteKind::Copy => {
            if super::copy_bitmap(piece) {
                if let Ok(mut d) = DONE.lock() {
                    *d = Some(String::new());
                }
                PostMessageW(super::BAR.load(Relaxed) as HWND, super::SNIP, 2, 0);
            }
        }
        CompleteKind::Save => {
            if let Some(path) = super::save_bitmap(piece, &app) {
                if let Ok(mut d) = DONE.lock() {
                    *d = Some(path);
                }
                PostMessageW(super::BAR.load(Relaxed) as HWND, super::SNIP, 2, 0);
            }
        }
        CompleteKind::Edit => {
            if let Some(path) = super::save_bitmap(piece, &app)
                && !path.is_empty()
            {
                super::open_editor(std::path::Path::new(&path));
            }
        }
        CompleteKind::Pin => {
            spawn_pinned_window(piece, vx + r.left, vy + r.top, r.w(), r.h());
        }
    }
}

struct PinState {
    bmp: HBITMAP,
    src_w: i32,
    src_h: i32,
}

/// Spawns a lightweight always-on-top draggable and resizable preview window showing the captured snip.
/// Drag edges/corners or scroll wheel to resize; right-click, double-click, or Esc closes it and frees its bitmap.
fn spawn_pinned_window(bmp: HBITMAP, x: i32, y: i32, w: i32, h: i32) {
    let bmp_raw = bmp as isize;
    std::thread::spawn(move || unsafe {
        windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(-4isize as _);
        let (cls, hi) = (super::wide("WinRustSnipPin"), GetModuleHandleW(null()));
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(pin_proc);
        wc.style = CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW;
        wc.hInstance = hi;
        wc.hCursor = LoadCursorW(null_mut(), IDC_SIZEALL);
        wc.lpszClassName = cls.as_ptr();
        RegisterClassW(&wc);
        let hw = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            cls.as_ptr(),
            null(),
            WS_POPUP | WS_THICKFRAME | WS_VISIBLE,
            x,
            y,
            w + 4,
            h + 4,
            null_mut(),
            null_mut(),
            hi,
            null(),
        );
        if hw.is_null() {
            DeleteObject(bmp_raw as HBITMAP);
            return;
        }
        let st = Box::new(PinState { bmp: bmp_raw as HBITMAP, src_w: w.max(1), src_h: h.max(1) });
        SetWindowLongPtrW(hw, GWLP_USERDATA, Box::into_raw(st) as isize);
        SetWindowPos(hw, null_mut(), x, y, w + 4, h + 4, SWP_NOZORDER | SWP_FRAMECHANGED);
        InvalidateRect(hw, null(), 0);
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    });
}

unsafe extern "system" fn pin_proc(hw: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCCALCSIZE if wp != 0 => 0,
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => {
            let mut wr: RECT = zeroed();
            GetWindowRect(hw, &mut wr);
            let (px, py) = ((lp & 0xffff) as i16 as i32, ((lp >> 16) & 0xffff) as i16 as i32);
            let grip = 8;
            let (l, r, t, b) = (px < wr.left + grip, px >= wr.right - grip, py < wr.top + grip, py >= wr.bottom - grip);
            match (l, r, t, b) {
                (true, _, true, _) => HTTOPLEFT as LRESULT,
                (_, true, true, _) => HTTOPRIGHT as LRESULT,
                (true, _, _, true) => HTBOTTOMLEFT as LRESULT,
                (_, true, _, true) => HTBOTTOMRIGHT as LRESULT,
                (true, _, _, _) => HTLEFT as LRESULT,
                (_, true, _, _) => HTRIGHT as LRESULT,
                (_, _, true, _) => HTTOP as LRESULT,
                (_, _, _, true) => HTBOTTOM as LRESULT,
                _ => HTCAPTION as LRESULT,
            }
        }
        WM_SIZING => {
            let ptr = GetWindowLongPtrW(hw, GWLP_USERDATA) as *const PinState;
            if !ptr.is_null() && lp != 0 {
                let st = &*ptr;
                let r = &mut *(lp as *mut RECT);
                let out = ui::pin_aspect_rect(wp as u32, Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }, st.src_w, st.src_h);
                r.left = out.left;
                r.top = out.top;
                r.right = out.right;
                r.bottom = out.bottom;
            }
            1
        }
        WM_MOUSEWHEEL => {
            let ptr = GetWindowLongPtrW(hw, GWLP_USERDATA) as *const PinState;
            if !ptr.is_null() {
                let st = &*ptr;
                let delta = ((wp >> 16) as u16 as i16) as i32;
                let factor = if delta > 0 { 1.1f64 } else { 1.0 / 1.1f64 };
                let mut wr: RECT = zeroed();
                GetWindowRect(hw, &mut wr);
                let (cx, cy) = ((wr.left + wr.right) / 2, (wr.top + wr.bottom) / 2);
                let cur_w = (wr.right - wr.left - 4).max(64) as f64;
                let nw = (cur_w * factor).round().clamp(64.0, 3840.0) as i32;
                let nh = ((nw as f64) * (st.src_h as f64) / (st.src_w as f64)).round().clamp(64.0, 2160.0) as i32;
                let (ow, oh) = (nw + 4, nh + 4);
                SetWindowPos(hw, null_mut(), cx - ow / 2, cy - oh / 2, ow, oh, SWP_NOZORDER | SWP_NOACTIVATE);
                InvalidateRect(hw, null(), 0);
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(hw, &mut ps);
            let mut rc: RECT = zeroed();
            GetClientRect(hw, &mut rc);
            let br = CreateSolidBrush(pal().accent);
            FillRect(dc, &rc, br);
            DeleteObject(br);
            let ptr = GetWindowLongPtrW(hw, GWLP_USERDATA) as *const PinState;
            if !ptr.is_null() {
                let st = &*ptr;
                let mem = CreateCompatibleDC(dc);
                let old = SelectObject(mem, st.bmp);
                SetStretchBltMode(dc, HALFTONE);
                SetBrushOrgEx(dc, 0, 0, null_mut());
                StretchBlt(dc, 2, 2, (rc.right - 4).max(1), (rc.bottom - 4).max(1), mem, 0, 0, st.src_w, st.src_h, SRCCOPY);
                SelectObject(mem, old);
                DeleteDC(mem);
            }
            EndPaint(hw, &ps);
            0
        }
        WM_NCLBUTTONDBLCLK | WM_LBUTTONDBLCLK | WM_NCRBUTTONUP | WM_RBUTTONUP => {
            DestroyWindow(hw);
            0
        }
        WM_KEYDOWN if wp == VK_ESCAPE as usize => {
            DestroyWindow(hw);
            0
        }
        WM_NCDESTROY => {
            let ptr = SetWindowLongPtrW(hw, GWLP_USERDATA, 0) as *mut PinState;
            if !ptr.is_null() {
                let st = Box::from_raw(ptr);
                if !st.bmp.is_null() {
                    DeleteObject(st.bmp);
                }
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hw, msg, wp, lp),
    }
}

/// What Full selects: every monitor for a picture, one for a recording.
fn full_rect(s: &St) -> Rect {
    if s.video { s.mon } else { Rect { left: 0, top: 0, right: s.w, bottom: s.h } }
}

/// Photo or Video. The selection stays, so a picture can become a recording after all.
unsafe fn set_video(hw: HWND, video: bool) {
    ST.with_borrow_mut(|slot| {
        let Some(s) = slot.as_mut() else { return };
        if s.video == video {
            return;
        }
        s.video = video;
        s.video_anim = Some(Instant::now());
        s.tool = None;
        s.tool_anim = None;
        if s.mode == Mode::Full {
            s.sel = Some(full_rect(s));
        }
        if s.sel.is_some() {
            s.sel_bar_at = Some(Instant::now());
        }
    });
    SetTimer(hw, ANIM_TIMER, ANIM_TICK_MS, None);
    InvalidateRect(hw, null(), 0);
}

/// Closes the overlay and leaves the selection to be recorded by `run`. Nothing selected yet: nothing happens.
unsafe fn record(hw: HWND) {
    let ready = ST.with_borrow_mut(|slot| {
        let Some(s) = slot.as_mut() else { return false };
        let Some(sel) = s.sel.filter(|r| s.drag.is_none() && r.w() >= 12 && r.h() >= 12) else { return false };
        // a window taken as it is comes to the front; after a resize it is just an area
        let win = if s.mode == Mode::Window { s.windows.iter().position(|w| *w == sel).map_or(0, |i| s.handles[i]) } else { 0 };
        let r = crate::rec::plan::grow((sel.left, sel.top, sel.right, sel.bottom), (0, 0, s.w, s.h));
        s.film = Some((Rect { left: r.0, top: r.1, right: r.2, bottom: r.3 }.offset(s.vx, s.vy), win));
        true
    });
    if ready {
        DestroyWindow(hw);
    }
}

unsafe fn set_mode(hw: HWND, mode: Mode) {
    let mut start_anim = false;
    ST.with_borrow_mut(|slot| {
        let Some(s) = slot.as_mut() else { return };
        if s.mode != mode {
            s.mode_anim = Some((s.mode, Instant::now()));
            start_anim = true;
        }
        s.mode = mode;
        s.tool = None;
        s.tool_anim = None;
        s.sel_pressed = false;
        s.sel_press_anim = None;
        s.strokes.clear();
        s.active_stroke = None;
        s.drag = None;
        s.sel = if mode == Mode::Full { Some(full_rect(s)) } else { None };
        s.sel_bar_at = if s.sel.is_some() {
            start_anim = true;
            Some(Instant::now())
        } else {
            None
        };
    });
    if start_anim {
        SetTimer(hw, ANIM_TIMER, ANIM_TICK_MS, None);
    }
    InvalidateRect(hw, null(), 0);
}

unsafe fn handle_sel_action(hw: HWND, act: SelAction) {
    match act {
        SelAction::Tool(t) => {
            ST.with_borrow_mut(|slot| {
                if let Some(s) = slot.as_mut() {
                    let prev = s.tool;
                    s.tool = if prev == Some(t) { None } else { Some(t) };
                    s.tool_anim = Some((prev, Instant::now()));
                    let cur = press_width_scale(s.sel_press_anim);
                    s.sel_pressed = true;
                    s.sel_press_anim = Some((cur, 0.55, Instant::now()));
                }
            });
            SetCapture(hw);
            SetTimer(hw, ANIM_TIMER, ANIM_TICK_MS, None);
            InvalidateRect(hw, null(), 0);
        }
        SelAction::Undo => {
            ST.with_borrow_mut(|slot| {
                if let Some(s) = slot.as_mut() {
                    s.strokes.pop();
                }
            });
            InvalidateRect(hw, null(), 0);
        }
        SelAction::Clear => {
            ST.with_borrow_mut(|slot| {
                if let Some(s) = slot.as_mut() {
                    s.sel = None;
                    s.drag = None;
                    s.sel_bar_at = None;
                    s.strokes.clear();
                    s.active_stroke = None;
                    s.tool = None;
                    s.tool_anim = None;
                    s.sel_pressed = false;
                    s.sel_press_anim = None;
                }
            });
            InvalidateRect(hw, null(), 0);
        }
        SelAction::Sound => {
            super::set_opt(super::Opt::RecNoSound, sound_on() as u32);
            InvalidateRect(hw, null(), 0);
        }
        SelAction::Record => record(hw),
        SelAction::Copy => complete(hw, CompleteKind::Copy),
        SelAction::Save => complete(hw, CompleteKind::Save),
        SelAction::Edit => complete(hw, CompleteKind::Edit),
        SelAction::Pin => complete(hw, CompleteKind::Pin),
        SelAction::Text => {
            let pixels = ST.with_borrow(|slot| slot.as_ref().and_then(|s| unsafe { selection_pixels(s) }));
            DestroyWindow(hw);
            if let Some((px, w, h)) = pixels {
                text::start(super::BAR.load(Relaxed) as HWND, w, h, px);
            }
        }
    }
}

/// OCR of the selection is done: the bar says above the taskbar how it went (the text is already on the clipboard).
pub(crate) unsafe fn text_notice(bar: HWND) {
    text::notice(bar);
}

unsafe extern "system" fn proc(hw: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let pt = ((lp & 0xffff) as i16 as i32, ((lp >> 16) & 0xffff) as i16 as i32);
    match msg {
        WM_ERASEBKGND => 1,
        WM_SETCURSOR => {
            let cur = ST.with_borrow(|slot| slot.as_ref().map_or(IDC_CROSS, |s| s.cursor));
            SetCursor(LoadCursorW(null_mut(), cur));
            1
        }
        WM_TIMER if wp == ANIM_TIMER => {
            let mut dirty: [Option<RECT>; 2] = [None, None];
            let done = ST.with_borrow_mut(|slot| {
                let Some(s) = slot.as_mut() else { return true };
                let pad = (4.0 * s.scale).round() as i32;
                let top_slide = (26.0 * s.scale).round() as i32;
                let sel_slide = (12.0 * s.scale).round() as i32;

                let top_done = s.open_at.elapsed().as_secs_f32() * 1000.0 >= TOP_ANIM_MS;
                let sel_done = s.sel_bar_at.is_none_or(|t| t.elapsed().as_secs_f32() * 1000.0 >= SEL_ANIM_MS);
                let mode_active = s.mode_anim.is_some();
                let mode_done = s.mode_anim.is_none_or(|(_, t)| t.elapsed().as_secs_f32() * 1000.0 >= MODE_ANIM_MS);
                if mode_done {
                    s.mode_anim = None;
                }
                let video_active = s.video_anim.is_some();
                let video_done = s.video_anim.is_none_or(|t| t.elapsed().as_secs_f32() * 1000.0 >= MODE_ANIM_MS);
                if video_done {
                    s.video_anim = None;
                }
                let tool_active = s.tool_anim.is_some();
                let tool_done = s.tool_anim.is_none_or(|(_, t)| t.elapsed().as_secs_f32() * 1000.0 >= MODE_ANIM_MS);
                if tool_done {
                    s.tool_anim = None;
                }
                let top_press_active = s.top_press_anim.is_some();
                let top_press_done = s.top_press_anim.is_none_or(|(_, _, t)| t.elapsed().as_secs_f32() * 1000.0 >= PRESS_ANIM_MS);
                let sel_press_active = s.sel_press_anim.is_some();
                let sel_press_done = s.sel_press_anim.is_none_or(|(_, _, t)| t.elapsed().as_secs_f32() * 1000.0 >= PRESS_ANIM_MS);

                if !top_done || mode_active || video_active || top_press_active {
                    let b = s.top_bar.bar;
                    dirty[0] = Some(RECT { left: b.left - pad, top: (b.top - top_slide).max(0), right: b.right + pad, bottom: b.bottom + pad });
                }
                if (!sel_done || tool_active || sel_press_active)
                    && let Some(sel) = s.sel
                    && s.drag.is_none()
                    && sel.w() >= 12
                    && sel.h() >= 12
                {
                    let bounds = Rect { left: 0, top: 0, right: s.w, bottom: s.h };
                    let sb = ui::sel_bar_layout(sel, bounds, s.top_bar.bar, s.video, !s.strokes.is_empty(), s.scale);
                    let b = sb.bar;
                    dirty[1] = Some(RECT { left: b.left - pad, top: (b.top - sel_slide).max(0), right: b.right + pad, bottom: b.bottom + sel_slide });
                }
                top_done && sel_done && mode_done && video_done && tool_done && top_press_done && sel_press_done
            });
            if done {
                KillTimer(hw, ANIM_TIMER);
            }
            for r in dirty.into_iter().flatten() {
                InvalidateRect(hw, &r, 0);
            }
            0
        }
        WM_PAINT => {
            paint(hw);
            0
        }
        WM_LBUTTONDOWN => {
            let (in_top, top_hit) = ST.with_borrow(|slot| {
                slot.as_ref().map_or((false, None), |s| {
                    let tb = current_top_bar(s);
                    (tb.bar.contains(pt), ui::hit_top_bar(&tb, pt))
                })
            });
            if in_top {
                if let Some(act) = top_hit {
                    match act {
                        TopAction::Video(true) if crate::rec::running() => {
                            crate::rec::stop();
                            DestroyWindow(hw);
                        }
                        TopAction::Video(video) => set_video(hw, video),
                        TopAction::Mode(m) => {
                            ST.with_borrow_mut(|slot| {
                                if let Some(s) = slot.as_mut() {
                                    let cur = press_width_scale(s.top_press_anim);
                                    s.top_pressed = true;
                                    s.top_press_anim = Some((cur, 0.55, Instant::now()));
                                }
                            });
                            SetCapture(hw);
                            SetTimer(hw, ANIM_TIMER, ANIM_TICK_MS, None);
                            set_mode(hw, m);
                        }
                        TopAction::Close => {
                            DestroyWindow(hw);
                        }
                    }
                }
                return 0;
            }
            let (in_sel_bar, sel_hit) = ST.with_borrow(|slot| {
                slot.as_ref().and_then(current_sel_bar).map_or((false, None), |sb| (sb.bar.contains(pt), ui::hit_sel_bar(&sb, pt)))
            });
            if in_sel_bar {
                if let Some(act) = sel_hit {
                    handle_sel_action(hw, act);
                }
                return 0;
            }
            let mut need_capture = false;
            let mut start_anim = false;
            ST.with_borrow_mut(|slot| {
                let Some(s) = slot.as_mut() else { return };
                if let (Some(tool), Some(sel)) = (s.tool, s.sel)
                    && sel.contains(pt)
                {
                    s.active_stroke = Some(match tool {
                        Tool::Pen => Stroke::Pen(vec![pt]),
                        Tool::Rect => Stroke::Rect(pt, pt),
                        Tool::Arrow => Stroke::Arrow(pt, pt),
                        Tool::Blur => Stroke::Blur(pt, pt),
                    });
                    need_capture = true;
                    return;
                }
                if let Some(sel) = s.sel {
                    let radius = (8.0 * s.scale).round() as i32;
                    if let Some(handle) = ui::hit_handle(sel, pt, radius) {
                        s.drag = Some(DragKind::Resize { handle, orig: sel });
                        s.sel_bar_at = None;
                        need_capture = true;
                        return;
                    }
                    if s.tool.is_none() && sel.contains(pt) {
                        s.drag = Some(DragKind::Move { start: pt, orig: sel });
                        s.sel_bar_at = None;
                        need_capture = true;
                        return;
                    }
                }
                if s.mode == Mode::Window {
                    if let Some(win_r) = ui::window_at(&s.windows, pt) {
                        s.sel = Some(win_r);
                        s.strokes.clear();
                        s.tool = None;
                        s.sel_bar_at = Some(Instant::now());
                        start_anim = true;
                    }
                    return;
                }
                s.drag = Some(DragKind::New(pt.0, pt.1));
                s.sel = Some(Rect::from_corners(pt, pt));
                s.sel_bar_at = None;
                s.strokes.clear();
                s.tool = None;
                need_capture = true;
            });
            if need_capture {
                SetCapture(hw);
            }
            if start_anim {
                SetTimer(hw, ANIM_TIMER, ANIM_TICK_MS, None);
            }
            InvalidateRect(hw, null(), 0);
            0
        }
        WM_MOUSEMOVE => {
            let mut changed = false;
            let mut cursor = IDC_CROSS;
            ST.with_borrow_mut(|slot| {
                let Some(s) = slot.as_mut() else { return };
                let bounds = Rect { left: 0, top: 0, right: s.w, bottom: s.h };
                let clamped = (pt.0.clamp(0, s.w), pt.1.clamp(0, s.h));
                if let Some(st) = s.active_stroke.as_mut() {
                    match st {
                        Stroke::Pen(pts) => pts.push(clamped),
                        Stroke::Rect(_, b) | Stroke::Arrow(_, b) | Stroke::Blur(_, b) => *b = clamped,
                    }
                    s.cursor = IDC_CROSS;
                    changed = true;
                    return;
                }
                if let Some(drag) = s.drag {
                    if wp & 1 != 0 {
                        match drag {
                            DragKind::New(ax, ay) => {
                                s.sel = Some(Rect::from_corners((ax, ay), clamped));
                            }
                            DragKind::Resize { handle, orig } => {
                                s.sel = Some(ui::apply_resize(orig, handle, clamped, bounds));
                                cursor = handle_cursor(handle);
                            }
                            DragKind::Move { start, orig } => {
                                s.sel = Some(ui::apply_move(orig, start, clamped, bounds));
                                cursor = IDC_SIZEALL;
                            }
                        }
                        s.cursor = cursor;
                        changed = true;
                    }
                    return;
                }
                let tb = current_top_bar(s);
                let in_top = tb.bar.contains(pt);
                let ht = if in_top { ui::hit_top_bar(&tb, pt) } else { None };
                let (in_sel, hs) = current_sel_bar(s).map_or((false, None), |sb| {
                    let inside = sb.bar.contains(pt);
                    (inside, if inside { ui::hit_sel_bar(&sb, pt) } else { None })
                });
                let over_ui = in_top || in_sel;
                if ht.is_some() || hs.is_some() {
                    cursor = IDC_HAND;
                } else if over_ui {
                    cursor = IDC_ARROW;
                } else if let Some(sel) = s.sel {
                    let radius = (8.0 * s.scale).round() as i32;
                    if let Some(handle) = ui::hit_handle(sel, pt, radius) {
                        cursor = handle_cursor(handle);
                    } else if s.tool.is_none() && sel.contains(pt) {
                        cursor = IDC_SIZEALL;
                    }
                }
                s.cursor = cursor;
                if ht != s.hover_top || hs != s.hover_sel {
                    s.hover_top = ht;
                    s.hover_sel = hs;
                    changed = true;
                }
                if s.mode == Mode::Window && s.sel.is_none() {
                    let hw_r = if over_ui { None } else { ui::window_at(&s.windows, pt) };
                    if hw_r != s.hover_win {
                        s.hover_win = hw_r;
                        changed = true;
                    }
                }
            });
            SetCursor(LoadCursorW(null_mut(), cursor));
            if changed {
                InvalidateRect(hw, null(), 0);
            }
            0
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            let mut changed = false;
            let mut start_anim = false;
            ST.with_borrow_mut(|slot| {
                let Some(s) = slot.as_mut() else { return };
                if s.top_pressed {
                    s.top_pressed = false;
                    let cur = press_width_scale(s.top_press_anim);
                    s.top_press_anim = Some((cur, 1.0, Instant::now()));
                    start_anim = true;
                    changed = true;
                }
                if s.sel_pressed {
                    s.sel_pressed = false;
                    let cur = press_width_scale(s.sel_press_anim);
                    s.sel_press_anim = Some((cur, 1.0, Instant::now()));
                    start_anim = true;
                    changed = true;
                }
                if let Some(st) = s.active_stroke.take() {
                    s.strokes.push(st);
                    changed = true;
                    return;
                }
                if s.drag.take().is_some() {
                    if s.sel.is_some_and(|r| r.w() < 12 || r.h() < 12) {
                        s.sel = None;
                        s.sel_bar_at = None;
                    } else if s.sel.is_some() {
                        s.sel_bar_at = Some(Instant::now());
                        start_anim = true;
                    }
                    changed = true;
                }
            });
            if start_anim {
                SetTimer(hw, ANIM_TIMER, ANIM_TICK_MS, None);
            }
            if changed {
                InvalidateRect(hw, null(), 0);
            }
            0
        }
        WM_RBUTTONDOWN => {
            DestroyWindow(hw);
            0
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
            let video = ST.with_borrow(|slot| slot.as_ref().is_some_and(|s| s.video));
            if wp == VK_ESCAPE as usize {
                let had_sel = ST.with_borrow(|slot| slot.as_ref().is_some_and(|s| s.sel.is_some()));
                if had_sel {
                    handle_sel_action(hw, SelAction::Clear);
                } else {
                    DestroyWindow(hw);
                }
            } else if video {
                if wp == VK_RETURN as usize {
                    record(hw);
                }
            } else if ctrl && wp == b'Z' as usize {
                handle_sel_action(hw, SelAction::Undo);
            } else if (ctrl && wp == b'C' as usize) || wp == VK_RETURN as usize {
                complete(hw, CompleteKind::Copy);
            } else if ctrl && wp == b'S' as usize {
                complete(hw, CompleteKind::Save);
            }
            0
        }
        WM_DESTROY => {
            KillTimer(hw, ANIM_TIMER);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hw, msg, wp, lp),
    }
}
