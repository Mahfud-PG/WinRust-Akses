//! topbar flyouts: drawing the flyouts.
//! (split out of fly.rs; shares its items through `super::*`).

mod pages;
use pages::*;
mod mac;
use mac::*;
use super::*;

/// A raised rounded surface: a hairline edge (a soft shadow on the light style) around `base`.
pub(super) unsafe fn surface(dc: HDC, rc: RECT, base: u32, rad: i32) {
    let light = style().light();
    if light {
        fill(dc, RECT { top: rc.top + sc(1), bottom: rc.bottom + sc(2), ..rc }, mix(pal().bg, pal().dim, 0.16), rad);
    }
    fill(dc, rc, if light { mix(pal().bg, pal().line, 0.9) } else { mix(base, pal().text, 0.07) }, rad);
    fill(dc, RECT { left: rc.left + 1, top: rc.top + 1, right: rc.right - 1, bottom: rc.bottom - 1 }, base, (rad - 2).max(0));
}

/// The hairline edge of a card: the light style draws a line, the dark one lifts the base a little.
pub(super) fn edge(base: u32) -> u32 {
    if style().light() { mix(pal().bg, pal().line, 0.9) } else { mix(base, pal().text, 0.07) }
}

/// A raised rounded surface with an explicit edge: the tiles of the quick panel turn their edge accent-coloured
/// when the switch is on.
pub(super) unsafe fn panel(dc: HDC, rc: RECT, base: u32, edge: u32, rad: i32) {
    if style().light() {
        fill(dc, RECT { top: rc.top + sc(1), bottom: rc.bottom + sc(2), ..rc }, mix(pal().bg, pal().dim, 0.16), rad);
    }
    fill(dc, rc, edge, rad);
    fill(dc, inset(rc, 1), base, (rad - 2).max(2));
}

pub(super) fn inset(rc: RECT, d: i32) -> RECT {
    RECT { left: rc.left + d, top: rc.top + d, right: rc.right - d, bottom: rc.bottom - d }
}

/// Fills a rounded rect with a semi-transparent ARGB colour through GDI+ (used for overlays and drag highlights).
pub(super) unsafe fn fill_alpha(dc: HDC, rc: RECT, argb: u32, rad: i32) {
    fill_outline_alpha(dc, rc, argb, 0, 0.0, rad);
}

/// Fills and/or outlines a rounded rect with semi-transparent ARGB colours through GDI+.
pub(super) unsafe fn fill_outline_alpha(dc: HDC, rc: RECT, fill_argb: u32, stroke_argb: u32, stroke_w: f32, rad: i32) {
    let rad = if style().square() { 0 } else { rad };
    let (w, h) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let mut g: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    let (x, y, d) = (rc.left as f32, rc.top as f32, (rad as f32).min(w).min(h).max(1.0));
    let mut path: *mut GpPath = null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
        GdipDeleteGraphics(g);
        return;
    }
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    if fill_argb != 0 {
        let mut br: *mut GpSolidFill = null_mut();
        if GdipCreateSolidFill(fill_argb, &mut br) == 0 && !br.is_null() {
            GdipFillPath(g, br as *mut GpBrush, path);
            GdipDeleteBrush(br as *mut GpBrush);
        }
    }
    if stroke_argb != 0 && stroke_w > 0.0 {
        let mut pen: *mut GpPen = null_mut();
        if GdipCreatePen1(stroke_argb, stroke_w, UnitPixel, &mut pen) == 0 && !pen.is_null() {
            windows_sys::Win32::Graphics::GdiPlus::GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
    }
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

pub(super) unsafe fn paint(hw: HWND, k: Kind) {
    let _t = crate::liquid::Span::new("panel-frame");
    let mut ps: PAINTSTRUCT = zeroed();
    let wdc = BeginPaint(hw, &mut ps);
    let mut cr: RECT = zeroed();
    GetClientRect(hw, &mut cr);
    if cr.right <= 0 || cr.bottom <= 0 {
        EndPaint(hw, &ps);
        return;
    }
    BUSY.set(false);
    // Keep the many antialiased GDI+ writes in a CPU-accessible DIB.
    let needs_dib = matches!(k, Kind::Start | Kind::Menu) || style().glass();
    let (bmp, bits) = if needs_dib { crate::mac::dib(wdc, cr.right, cr.bottom) } else { (CreateCompatibleBitmap(wdc, cr.right, cr.bottom), null_mut()) };
    let dc = CreateCompatibleDC(wdc);
    if dc.is_null() || bmp.is_null() || (needs_dib && bits.is_null()) {
        if !bmp.is_null() { DeleteObject(bmp); }
        if !dc.is_null() { DeleteDC(dc); }
        EndPaint(hw, &ps);
        return;
    }
    let old = SelectObject(dc, bmp);
    let _frame = style().glass().then(|| crate::liquid::frame(dc, bits, cr.right, cr.bottom));
    let _pb = crate::liquid::Span::new("  p-base");
    if style().glass() {
        crate::liquid::base(hw, bits, cr.right, cr.bottom, glass_radius(k), crate::liquid::Mat::Panel, false);
    } else {
        fill(dc, cr, if style().light() { mix(pal().bg, pal().dim, 0.3) } else { mix(pal().bg, pal().text, 0.12) }, sc(16));
        fill(dc, inset(cr, 1), pal().bg, sc(16));
    }
    if !style().glass() {
        winrust_common::style::backdrop(dc, inset(cr, 1), sc(100) as f32 / 100.0); // the style's pattern; glass has its own surface
    }
    drop(_pb);
    let _pc = crate::liquid::Span::new("  p-content");
    SetBkMode(dc, TRANSPARENT as i32);
    let (face, gface) = (wide(ui_face()), wide(winrust_common::style::icon_face()));
    // the island's month alone is drawn larger, its text too (mz() leaves every other panel as it is)
    let font = |f: &[u16], px: i32, wt: i32| CreateFontW(-sc(if k == Kind::Cal { mz(px) } else { px }), 0, 0, 0, wt, 0, 0, 0, 1, 0, 0, 5, 0, f.as_ptr());
    let (f_txt, f_small, f_glyph, f_title, f_big) = (font(&face, 13, 400), font(&face, 12, 400), font(&gface, 16, 400), font(&face, 15, 600), font(&face, 34, 600));
    let (f_semi, f_head, f_gs, f_label, f_tiny) = (font(&face, 13, 600), font(&face, 18, 700), font(&gface, 11, 400), font(&face, 12, 600), font(&face, 11, 400));
    let of = SelectObject(dc, f_txt);
    let (w, h) = size(k);
    // hover highlight that fades; the key is the element's position (flyout keys start at 1_000_000)

    let over = OVER.get();
    let hot = |a: Act| over == Some(a);
    match k {
        Kind::Quick if crate::mac() => mac_quick(dc, w, h, &hot, [f_txt, f_small, f_glyph, f_gs, f_semi]),
        Kind::Quick => paint_quick(dc, k, w, h, f_txt, f_small, f_glyph, f_semi, f_gs, f_tiny),
        Kind::Cal => paint_cal(dc, w, f_txt, f_small, f_glyph, f_title, f_semi, f_gs, f_label),
        Kind::Wifi => paint_wifi(dc, k, w, f_txt, f_small, f_glyph, f_title, f_semi, f_gs),
        Kind::Bt => paint_bt(dc, k, w, f_txt, f_small, f_glyph, f_title, f_semi, f_gs),
        Kind::Menu => paint_menu(dc, k, w, f_txt, f_small, f_glyph, f_title, f_semi, f_gs),
        Kind::Start if crate::mac() => mac_start(dc, w, h, &hot, [f_txt, f_small, f_glyph, f_gs, f_semi]),
        Kind::Start => paint_start(dc, k, w, h, f_txt, f_small, f_glyph, f_semi, f_title, f_label),
    }

    drop(_pc);
    if style().glass() {
        crate::liquid::present(hw, dc, bits, cr.right, cr.bottom);
    } else {
        BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    }
    SelectObject(dc, of);
    for f in [f_txt, f_small, f_glyph, f_title, f_big, f_semi, f_head, f_gs, f_label, f_tiny] {
        DeleteObject(f);
    }
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    if BUSY.get() {
        SetTimer(hw, 2, 16, None); // next animation frame
    } else {
        KillTimer(hw, 2);
    }
    EndPaint(hw, &ps);
    super::a11y::update(); // the screen reader gets the panel as painted
}

/// The section captions of the open menu (a jump list's "Tasks", "Recently closed"): small dim text over their rows, a
/// line above when they start a new section. They have no rect of their own, so they are drawn from the row layout.
pub(super) unsafe fn menu_heads(dc: HDC, f_small: HFONT, line: u32) {
    MITEMS.with_borrow(|items| {
        if !items.iter().any(|it| it.head) {
            return;
        }
        let w = mw();
        SelectObject(dc, f_small);
        for (it, (t, b)) in items.iter().zip(menu_rows().0).filter(|(it, _)| it.head) {
            if it.sep {
                fill(dc, r(12, t - 5, w - 12, t - 4), line, 0);
            }
            text(dc, &it.label, r(20, t + 8, w - 14, b), pal().dim, DT_LEFT | DT_END_ELLIPSIS);
        }
    });
}

/// A slider: a thick rounded track filled in the accent up to `frac`, and a white knob with a soft shadow.
/// What the nine tiles show now: the Wi-Fi signal (-1: not connected), which are switched on, and of each its icon,
/// name and state line.
pub(super) unsafe fn tile_faces() -> (i32, [bool; TILES as usize], [(&'static str, String, String); TILES as usize]) {
    let q = WIFI.get();
    let ssid = NETS.with_borrow(|n| n.iter().find(|n| n.connected).map(|n| n.ssid.clone()));
    let wsub = match (q >= 0, ssid) {
        (true, Some(s)) => s,
        (true, None) => t!("Подключено", "Connected", ja: "接続済み", pt: "Conectado", zh: "已连接", es: "Conectado", de: "Verbunden", fr: "Connecté", tr: "Bağlı", tw: "已連線").into(),
        _ if NETS.with_borrow(|n| n.is_empty()) => t!("Выключен", "Off", ja: "オフ", pt: "Desligado", zh: "关", es: "Desactivado", de: "Aus", fr: "Désactivé", tr: "Kapalı", tw: "關閉").into(),
        _ => t!("Не подключено", "Not connected", ja: "未接続", pt: "Não conectado", zh: "未连接", es: "No conectado", de: "Nicht verbunden", fr: "Non connecté", tr: "Bağlı değil", tw: "未連線").into(),
    };
    let QuickState { access: acc, saver: eco, night_light: night, night_k } = QUICK_CACHE.get();
    let (bt, air) = (crate::quick::bluetooth(), crate::quick::airplane());
    let onoff = |b: Option<bool>| match b {
        Some(true) => t!("Вкл.", "On", ja: "オン", pt: "Ligado", zh: "开", es: "Activado", de: "Ein", fr: "Activé", tr: "Açık", tw: "開啟").to_string(),
        Some(false) => t!("Выкл.", "Off", ja: "オフ", pt: "Desligado", zh: "关", es: "Desactivado", de: "Aus", fr: "Désactivé", tr: "Kapalı", tw: "關閉").to_string(),
        None => t!("Нет", "None", ja: "なし", pt: "Nenhum", zh: "无", es: "Ninguno", de: "Keine", fr: "Aucun", tr: "Yok", tw: "無").to_string(),
    };
    let (hot, vpn) = (crate::quick::hotspot(), crate::quick::vpn());
    let states = [q >= 0, bt == Some(true), air == Some(true), acc, eco, false, hot == Some(true), night == Some(true), false, vpn == Some(true)];
    let vpn_sub = if crate::quick::vpn_connecting() { t!("Подключение…", "Connecting…", ja: "接続中…", pt: "Conectando…", zh: "正在连接…", es: "Conectando…", de: "Verbindung wird hergestellt…", fr: "Connexion…", tr: "Bağlanıyor…", tw: "正在連線…").to_string() } else { onoff(vpn) };
    let tiles = [
        ("\u{E701}", "Wi‑Fi".to_string(), wsub),
        ("\u{E702}", t!("Bluetooth", "Bluetooth", ja: "Bluetooth", pt: "Bluetooth", zh: "蓝牙", tw: "藍牙").to_string(), onoff(bt)),
        ("\u{E709}", t!("Авиарежим", "Airplane mode", ja: "機内モード", pt: "Modo avião", zh: "飞行模式", es: "Modo avión", de: "Flugzeugmodus", fr: "Mode avion", tr: "Uçak modu", tw: "飛航模式").to_string(), onoff(air)),
        ("\u{E776}", t!("Спец. возможности", "Accessibility", ja: "アクセシビリティ", pt: "Acessibilidade", zh: "辅助功能", es: "Accesibilidad", de: "Barrierefreiheit", fr: "Accessibilité", tr: "Erişilebilirlik", tw: "協助工具").to_string(), onoff(Some(acc))),
        ("\u{E945}", t!("Экономия энергии", "Energy saver", ja: "省エネ", pt: "Economia de energia", zh: "节能模式", es: "Modo ahorro", de: "Energiesparmodus", fr: "Économiseur d’énergie", tr: "Enerji tasarrufu", tw: "省電模式").to_string(), onoff(Some(eco))),
        ("\u{E7F0}", t!("Субтитры", "Live captions", ja: "ライブ キャプション", pt: "Legendas ao vivo", zh: "实时字幕", es: "Subtítulos", de: "Live-Untertitel", fr: "Sous-titres en direct", tr: "Canlı altyazılar", tw: "即時字幕").to_string(), String::new()),
        ("\u{E704}", t!("Точка доступа", "Mobile hotspot", ja: "モバイル ホットスポット", pt: "Hotspot móvel", zh: "移动热点", es: "Zona Wi-Fi", de: "Mobiler Hotspot", fr: "Point d’accès mobile", tr: "Mobil erişim noktası", tw: "行動熱點").to_string(), onoff(hot)),
        ("\u{E708}", t!("Ночной свет", "Night light", ja: "夜間モード", pt: "Luz noturna", zh: "夜间模式", es: "Luz nocturna", de: "Nachtlicht", fr: "Éclairage nocturne", tr: "Gece ışığı", tw: "夜間光線", ko: "야간 모드").to_string(), if night == Some(true) && night_k > 0 { format!("{night_k} K") } else { onoff(night) }),
        ("\u{E7F4}", t!("Проецировать", "Project", ja: "表示", pt: "Projetar", zh: "投影", es: "Proyectar", de: "Projizieren", fr: "Projeter", tr: "Yansıt", tw: "投影").to_string(), String::new()),
        ("\u{E705}", "VPN".to_string(), vpn_sub),
    ];
    (q, states, tiles)
}

unsafe fn track(dc: HDC, rc: RECT, frac: f32) {
    let (l, rr, m, th) = (rc.left + sc(10), rc.right - sc(10 + SL_PCT_W), (rc.top + rc.bottom) / 2, sc(3));
    fill(dc, RECT { left: l, top: m - th, right: rr, bottom: m + th }, mix(card(), pal().text, 0.12), 2 * th);
    let x = l + ((rr - l) as f32 * frac.clamp(0.0, 1.0)) as i32;
    fill(dc, RECT { left: l, top: m - th, right: x.max(l + 2 * th), bottom: m + th }, pal().accent, 2 * th);
    let kr = sc(10);
    fill(dc, RECT { left: x - kr - 1, top: m - kr, right: x + kr + 1, bottom: m + kr + sc(2) }, mix(card(), 0, 0.22), 2 * kr + 2);
    fill(dc, RECT { left: x - kr, top: m - kr, right: x + kr, bottom: m + kr }, if style().light() { rgb(255, 255, 255) } else { mix(pal().text, card(), 0.04) }, 2 * kr);
}

/// Corner radius of a panel of glass: menus are tighter, like a Mac's.
fn glass_radius(k: Kind) -> i32 {
    match k {
        Kind::Menu => sc(12),
        Kind::Quick => sc(28), // rounder: what is in it is capsules and circles
        _ => sc(20),
    }
}
