//! topbar flyouts: macOS-style flyout painting (Control Center, Spotlight Start, menu rows).
//! (split out of fly.rs; shares its items through `super::*`).

use super::*;

/// Start in the macOS style, laid out like Spotlight: a big search line over a hairline, the apps as plain rows on the
/// glass with their icons scaled smoothly, the chosen row filled in the system blue, quiet power buttons at the foot.
/// The rows sit where rects() puts them, so clicks, keys and scrolling work as in the other styles.
/// The Control Center on glass (the layout is described at QW).
pub(super) unsafe fn mac_quick(dc: HDC, w: i32, h: i32, hot: &dyn Fn(Act) -> bool, [f_txt, f_small, f_glyph, f_gs, f_semi]: [HFONT; 5]) {
    use crate::mac::{fill_round, wash};
    let rs = rects(Kind::Quick);
    let at = |a: Act| rs.iter().find(|x| x.1 == a).map(|x| x.0);
    let (q, states, tiles) = { let _t = crate::liquid::Span::new("    q-state"); tile_faces() };
    let light = style().light();
    let white = rgb(255, 255, 255);
    let soft = mix(pal().text, pal().dim, 0.45); // names under the round buttons, icons that do nothing
    let f_tiny = CreateFontW(-sc(11), 0, 0, 0, 500, 0, 0, 0, 1, 0, 0, 5, 0, wide(ui_face()).as_ptr());
    // a round icon button: lit in the accent when on, a patch of lighter glass when off
    let badge = |rc: RECT, on: bool, over: bool| {
        if on {
            fill(dc, rc, if over { mix(pal().accent, white, 0.1) } else { pal().accent }, rc.right - rc.left);
        } else {
            wash(dc, rc, if over { 0.2 } else { 0.12 }, (rc.right - rc.left) / 2);
        }
    };

    let drawn = tiles_drawn();
    let vis = visible_tiles();
    let grab = TILE_GRAB.get().filter(|&g| dragging(g) && vis.contains(&g.0));
    let lifted = grab.map(|g| g.0 as usize);
    // the place each tile is in, or is making for while one is dragged over the others; the dragged one keeps the
    // shape of the place it was taken from until it is dropped
    let to = visible_order(
        match grab {
            Some((t, _, (x, y))) => tile_under(x, y).map_or(order(), |u| moved(order(), t, u)),
            None => order(),
        },
        tile_caps(),
    );
    let mut ids: Vec<usize> = vis.into_iter().map(|i| i as usize).filter(|&i| Some(i) != lifted).collect();
    ids.extend(lifted); // last, so it passes over the others
    for i in ids {
        let (glyph, label, sub) = &tiles[i];
        let up = lifted == Some(i);
        let p = if up { place_of(i as u8) } else { to.iter().position(|&x| x as usize == i).unwrap_or(0) };
        let ((tl, tt), (tw, th)) = (drawn[i], slot_size(p));
        let (on, over) = (states[i], hot(Act::Tile(i as u8)) && lifted.is_none());
        let ink = if on { on_accent() } else { pal().text };
        let icon = |rc: RECT| {
            if i == 0 {
                // the same arcs as the dock: lit by the signal, a cross when not connected
                let faint = mix(ink, if on { pal().accent } else if light { rgb(225, 227, 232) } else { rgb(70, 72, 80) }, 0.55);
                wifi_glyph(dc, (rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2 - sc(1), sc(15), if q >= 0 { arcs_lit(q) } else { 0 }, ink, faint, if q < 0 { 1 } else { 0 });
            } else {
                SelectObject(dc, f_glyph);
                text(dc, glyph, rc, ink, DT_CENTER);
            }
        };
        if p < 4 {
            let full = r(tl, tt, tl + tw, tt + th);
            wash(dc, full, if up { 0.22 } else if over { 0.14 } else { 0.09 }, sc(20));
            let b = r(tl + 10, tt + 12, tl + 46, tt + 48);
            badge(b, on, false);
            icon(b);
            let arrow = if up { None } else { more_rect(i as u8) };
            let right = tl + tw - if arrow.is_some() { 36 } else { 10 };
            SelectObject(dc, f_semi);
            if sub.is_empty() {
                text(dc, label.as_str(), r(tl + 54, tt, right, tt + th), pal().text, DT_LEFT);
            } else {
                text(dc, label.as_str(), r(tl + 54, tt + 12, right, tt + 30), pal().text, DT_LEFT);
                SelectObject(dc, f_small);
                text(dc, sub, r(tl + 54, tt + 30, right, tt + 47), pal().dim, DT_LEFT);
            }
            if let Some((mr, ma)) = arrow {
                wash(dc, mr, if hot(ma) { 0.14 } else { 0.0 }, sc(15));
                SelectObject(dc, f_gs);
                text(dc, "\u{E76C}", mr, if hot(ma) { pal().text } else { pal().dim }, DT_CENTER);
            }
        } else {
            let cx = tl + tw / 2;
            let b = r(cx - 22, tt + 2, cx + 22, tt + 46);
            if up {
                wash(dc, RECT { left: b.left - sc(3), top: b.top - sc(3), right: b.right + sc(3), bottom: b.bottom + sc(3) }, 0.14, sc(25));
            }
            badge(b, on, over);
            icon(b);
            // the name in up to two lines, centred under the button
            SelectObject(dc, f_tiny);
            SetTextColor(dc, if on || over { pal().text } else { soft });
            let mut lr = r(tl + 1, tt + 50, tl + tw - 1, tt + 80);
            DrawTextW(dc, wide(label).as_ptr(), -1, &mut lr, DT_CENTER | DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS | 0x2000 /* DT_EDITCONTROL: no half line */);
        }
    }

    // the sliders: a capsule that fills up to a white knob, the icon in a round button at its left
    let (vol, muted) = VOL.get();
    let slider = |y: i32, frac: f32, glyph: &str, ink: u32, press: Option<Act>| {
        let b = r(QM, y + 4, QM + 32, y + 36);
        if let Some(a) = press {
            wash(dc, b, if hot(a) { 0.18 } else { 0.09 }, sc(16));
        }
        SelectObject(dc, f_glyph);
        text(dc, glyph, b, ink, DT_CENTER);
        let c = r(QM + 38, y + 5, w - QM, y + 35);
        let (cw, kd) = ((c.right - c.left) as f32, (c.bottom - c.top) as f32);
        wash(dc, c, 0.12, (kd / 2.0) as i32);
        let end = kd + (cw - kd) * frac.clamp(0.0, 1.0);
        let (x, yy) = (c.left as f32, c.top as f32);
        fill_round(dc, x, yy, end, kd, kd / 2.0, if light { pal().accent } else { rgb(236, 237, 240) }, 1.0);
        // the knob: white, with a faint dark ring that sets it off from the fill
        fill_round(dc, x + end - kd - 1.0, yy - 1.0, kd + 2.0, kd + 2.0, kd / 2.0 + 1.0, rgb(0, 0, 0), 0.16);
        fill_round(dc, x + end - kd, yy, kd, kd, kd / 2.0, white, 1.0);
    };
    let mut y = sl_top();
    let b = BRIGHT.get();
    if b >= 0 {
        slider(y, b as f32 / 100.0, "\u{E706}", soft, None);
        y += 44;
    }
    slider(y, if muted { 0.0 } else { vol.max(0) as f32 / 100.0 }, if muted || vol == 0 { "\u{E74F}" } else { "\u{E767}" }, if muted { BAD } else { pal().text }, Some(Act::Mute));
    // where the sound goes: the device's name in a capsule, a click lists the others to switch to
    if let Some(row) = at(Act::Outputs) {
        wash(dc, row, if hot(Act::Outputs) { 0.17 } else { 0.08 }, (row.bottom - row.top) / 2);
        SelectObject(dc, f_gs);
        text(dc, "\u{E7F5}", RECT { right: row.left + sc(38), ..row }, soft, DT_CENTER);
        SelectObject(dc, f_small);
        crate::OUTPUT_NAME.with_borrow(|name| {
            let label = if name.is_empty() { output_title() } else { name.as_str() };
            text(dc, label, RECT { left: row.left + sc(38), right: row.right - sc(32), ..row }, pal().text, DT_LEFT);
        });
        SelectObject(dc, f_gs);
        text(dc, "\u{E76C}", RECT { left: row.right - sc(32), ..row }, soft, DT_CENTER);
    }

    // the player: what plays now, previous / play or pause / next
    let mc = media_card(w);
    wash(dc, mc, 0.09, sc(20));
    let m = crate::quick::MEDIA.lock().unwrap().clone();
    let tr = RECT { left: mc.left + sc(16), top: mc.top + sc(11), right: mc.right - sc(12 + 40 * 3 + 6), bottom: mc.top + sc(31) };
    match &m {
        Some(m) => {
            SelectObject(dc, f_semi);
            let named = !m.artist.is_empty();
            let title = if m.title.is_empty() { t!("Без названия", "Untitled", ja: "タイトルなし", pt: "Sem título", zh: "无标题", tw: "未命名") } else { m.title.as_str() };
            text(dc, title, if named { tr } else { RECT { top: mc.top, bottom: mc.bottom, ..tr } }, pal().text, DT_LEFT);
            SelectObject(dc, f_small);
            text(dc, &m.artist, RECT { top: tr.bottom, bottom: tr.bottom + sc(18), ..tr }, pal().dim, DT_LEFT);
        }
        None => {
            SelectObject(dc, f_txt);
            text(dc, t!("Ничего не воспроизводится", "Nothing playing", ja: "再生中のメディアはありません", pt: "Nada em reprodução", zh: "没有正在播放的内容", tw: "目前沒有播放任何內容"), RECT { top: mc.top, bottom: mc.bottom, ..tr }, pal().dim, DT_LEFT);
        }
    }
    SelectObject(dc, f_glyph);
    for (rc, a) in rs.iter().filter(|(_, a)| matches!(a, Act::Media(_))) {
        let Act::Media(j) = *a else { continue };
        if m.is_some() && hot(*a) {
            wash(dc, *rc, 0.16, (rc.right - rc.left) / 2);
        }
        let glyph = match j { 0 => "\u{E892}", 2 => "\u{E893}", _ if m.as_ref().is_some_and(|m| m.playing) => "\u{E769}", _ => "\u{E768}" };
        text(dc, glyph, *rc, if m.is_some() { pal().text } else { mix(pal().dim, pal().bg, 0.35) }, DT_CENTER);
    }

    // the foot: the battery in a capsule, the gear in a circle
    let (pct, ac) = BAT.get();
    if pct >= 0 {
        let pill = r(QM, h - QM - 36, QM + 94, h - QM);
        wash(dc, pill, 0.09, sc(18));
        SelectObject(dc, f_glyph);
        text(dc, if ac { "\u{E83E}" } else { "\u{E83F}" }, r(QM + 10, h - QM - 36, QM + 38, h - QM), if ac { GOOD } else if pct <= 15 { BAD } else { pal().text }, DT_CENTER);
        SelectObject(dc, f_semi);
        text(dc, &format!("{pct}%"), r(QM + 44, h - QM - 36, QM + 90, h - QM), pal().text, DT_LEFT);
    }
    if let Some(gear) = at(Act::Settings("ms-settings:")) {
        wash(dc, gear, if hot(Act::Settings("ms-settings:")) { 0.18 } else { 0.09 }, sc(18));
        SelectObject(dc, f_glyph);
        text(dc, "\u{E713}", gear, pal().text, DT_CENTER);
    }
    SelectObject(dc, f_txt);
    DeleteObject(f_tiny);
}

pub(super) unsafe fn mac_start(dc: HDC, w: i32, h: i32, hot: &dyn Fn(Act) -> bool, [f_txt, f_small, f_glyph, f_gs, f_semi]: [HFONT; 5]) {
    let k = Kind::Start;
    let rs = rects(k);
    let white = rgb(255, 255, 255);
    let line = crate::mac::hair();
    // the search line
    let big = CreateFontW(-sc(20), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(ui_face()).as_ptr());
    let gbig = CreateFontW(-sc(18), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::icon_face()).as_ptr());
    SelectObject(dc, gbig);
    text(dc, "\u{E721}", r(18, 18, 50, 58), pal().dim, DT_CENTER);
    SelectObject(dc, big);
    let q = QUERY.with_borrow(|q| q.clone());
    let field = r(58, 18, w - 64, 58);
    if !ime::paint(dc, &q, field) {
        text(dc, t!("Поиск приложений", "Search apps", ja: "アプリを検索", pt: "Pesquisar apps", zh: "搜索应用", tw: "搜尋應用程式"), field, mix(pal().dim, pal().bg, 0.2), DT_LEFT);
    }
    SelectObject(dc, f_txt);
    DeleteObject(big);
    DeleteObject(gbig);
    if let Some((kr, ka)) = rs.iter().copied().find(|(_, a)| *a == Act::Keyboard) {
        crate::mac::wash(dc, kr, if hot(ka) { 0.1 } else { 0.0 }, sc(8));
        SelectObject(dc, f_gs);
        text(dc, "\u{E765}", kr, if hot(ka) { pal().text } else { mix(pal().dim, pal().bg, 0.3) }, DT_CENTER);
    }
    fill(dc, r(0, 66 - 4, w, 66 - 4 + 1), line, 0);
    let sel = SEL.get();
    // the mod store: a row like an app's, its tile in the accent
    if let Some((sr, sa)) = rs.iter().copied().find(|(_, a)| *a == Act::Store) {
        let sr = RECT { top: sr.top + sc(4), bottom: sr.bottom - sc(4), ..sr };
        crate::mac::wash(dc, sr, if hot(sa) { 0.08 } else { 0.0 }, sc(10));
        let tile = RECT { left: sr.left + sc(10), top: (sr.top + sr.bottom) / 2 - sc(14), right: sr.left + sc(38), bottom: (sr.top + sr.bottom) / 2 + sc(14) };
        fill(dc, tile, pal().accent, sc(14));
        SelectObject(dc, f_glyph);
        text(dc, "\u{E719}", tile, white, DT_CENTER);
        SelectObject(dc, f_semi);
        text(dc, t!("Магазин модов", "Mod store", ja: "MOD ストア", pt: "Loja de mods", zh: "模组商店", tw: "模組商店"), RECT { left: sr.left + sc(50), top: sr.top, right: sr.right - sc(30), bottom: (sr.top + sr.bottom) / 2 + sc(1) }, pal().text, DT_LEFT);
        SelectObject(dc, f_small);
        text(dc, t!("Фишки от сообщества", "Features from the community", ja: "コミュニティ製の機能", pt: "Recursos da comunidade", zh: "社区制作的功能", tw: "社群製作的功能"), RECT { left: sr.left + sc(50), top: (sr.top + sr.bottom) / 2 - sc(1), right: sr.right - sc(30), bottom: sr.bottom }, pal().dim, DT_LEFT);
        SelectObject(dc, f_gs);
        text(dc, "\u{E76C}", RECT { left: sr.right - sc(30), right: sr.right - sc(8), ..sr }, pal().dim, DT_CENTER);
    }
    let f = filtered();
    SelectObject(dc, f_txt);
    if f.is_empty() {
        let msg = if q.is_empty() { t!("Здесь пока пусто", "Nothing here yet", ja: "まだ何もありません", pt: "Nada aqui ainda", zh: "这里还什么都没有", tw: "這裡目前沒有任何項目") } else { t!("Приложения не найдены", "No apps found", ja: "アプリが見つかりません", pt: "Nenhum app encontrado", zh: "未找到应用", tw: "找不到應用程式") };
        text(dc, msg, r(24, list_y() + 4, w - 24, list_y() + 40), pal().dim, DT_LEFT);
    }
    // quick access: the favourites as tiles, a hairline under them
    if fav_on() {
        let names: Vec<(String, Vec<u16>)> = { let a = APPS.lock().unwrap(); rs.iter().filter_map(|(_, x)| if let Act::Fav(i) = x { a.get(*i).map(|e| (e.name.clone(), e.path.clone())) } else { None }).collect() };
        let mut n = 0;
        for (rc, a) in &rs {
            let Act::Fav(_) = *a else { continue };
            let Some(app) = names.get(n) else { break };
            n += 1;
            crate::mac::wash(dc, *rc, if hot(*a) { 0.09 } else { 0.0 }, sc(14));
            let sz = sc(44);
            let ic = ICONS.with_borrow_mut(|m| *m.entry(app.1.clone()).or_insert_with(|| lnk_icon_at(&app.1, sz.max(sc(48)).max(icon_px()))));
            let ix = (rc.left + rc.right - sz) / 2;
            if !ic.is_null() {
                crate::mac::draw_icon(dc, ic, ix as f32, (rc.top + sc(10)) as f32, sz as f32, 0.0);
            }
            SelectObject(dc, f_small);
            text(dc, &app.0, RECT { left: rc.left + sc(4), top: rc.top + sc(58), right: rc.right - sc(4), bottom: rc.bottom - sc(4) }, pal().text, DT_CENTER | DT_END_ELLIPSIS);
        }
        let y = fav_y() + fav_h() - 3;
        fill(dc, r(20, y, w - 20, y + 1), line, 0);
    }
    let lead = favs_lead(); // until a row is explicitly chosen, the macOS-style favourites lead
    // the recent apps lead the list: a caption says which part is on top, a hairline closes it
    let seg = SEG.get();
    let top = SCROLL.get();
    if cap_h() > 0 && !f.is_empty() {
        let cap = if top < seg.at {
            t!("Закреплённые", "Pinned", tw: "已釘選")
        } else if top < seg.at + seg.n {
            t!("Недавние", "Recent", tw: "最近使用")
        } else {
            t!("Все приложения", "All apps", tw: "所有應用程式")
        };
        SelectObject(dc, f_small);
        text(dc, cap, r(24, list_y() - cap_h() + 4, w - 24, list_y() - 2), pal().dim, DT_LEFT);
    }
    // the places and tools at the right: a symbol and a name, lit under the pointer
    if links_on() {
        let side = w - SIDE_W;
        let f_link = CreateFontW(-sc(14), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::icon_face()).as_ptr());
        fill(dc, r(side - 5, fav_y() + fav_h() + 12, side - 4, h - 64 - 12), line, 0);
        for (rc, a) in &rs {
            let Act::Link(i) = *a else { continue };
            let Some(&(glyph, ru, en, ja, pt, zh, _)) = i18n::style::START_LINKS.get(i as usize) else { continue };
            let rc = RECT { top: rc.top + sc(1), bottom: rc.bottom - sc(1), ..*rc };
            crate::mac::wash(dc, rc, if hot(*a) { 0.08 } else { 0.0 }, sc(8));
            SelectObject(dc, f_link);
            text(dc, glyph, RECT { left: rc.left + sc(6), right: rc.left + sc(28), ..rc }, if hot(*a) { pal().text } else { mix(pal().text, pal().dim, 0.6) }, DT_CENTER);
            SelectObject(dc, f_small);
            text(dc, winrust_common::tables::extra(en, t!(ru, en, ja: ja, pt: pt, zh: zh)), RECT { left: rc.left + sc(34), right: rc.right - sc(4), ..rc }, if hot(*a) { pal().text } else { mix(pal().text, pal().dim, 0.25) }, DT_LEFT | DT_END_ELLIPSIS);
        }
        SelectObject(dc, f_txt);
        DeleteObject(f_link);
    }
    let apps = APPS.lock().unwrap();
    let open_group = OPEN_GROUP.lock().unwrap().clone();
    for (rc, a) in &rs {
        let Act::App(i) = *a else { continue };
        let Some(app) = f.get(i).and_then(|&ai| apps.get(ai)) else { continue };
        if q.is_empty() && i > top && (i == seg.at || i == seg.at + seg.n) {
            fill(dc, RECT { left: rc.left + sc(10), top: rc.top, right: rc.right - sc(10), bottom: rc.top + sc(1).max(1) }, line, 0);
        }
        let fresh = q.is_empty() && i >= seg.at && i < seg.at + seg.new; // installed lately, not opened yet
        let rc = RECT { top: rc.top + sc(2), bottom: rc.bottom - sc(2), ..*rc };
        let chosen = i == sel && !lead;
        let pulse = JUST.with_borrow(|j| {
            if !winrust_common::motion::enabled() {
                return 0.0; // no pulse with animation effects off
            }
            let age = now_ms().saturating_sub(j.1) as f32 / 1200.0;
            if age < 1.0 && !j.0.is_empty() && app.path == wide(&j.0) { (1.0 - age) * (1.0 - age) } else { 0.0 }
        });
        if pulse > 0.0 {
            BUSY.set(true);
        }
        if chosen {
            fill(dc, rc, mix(pal().accent, white, 0.25 * pulse), sc(12));
        } else {
            crate::mac::wash(dc, rc, if hot(*a) { 0.07 } else { 0.0 } + 0.2 * pulse, sc(12));
        }
        let ink = |c: u32| if chosen { white } else { c };
        let id = app.path_str.as_str();
        let icon = RECT { left: rc.left + sc(10), top: (rc.top + rc.bottom) / 2 - sc(12), right: rc.left + sc(34), bottom: (rc.top + rc.bottom) / 2 + sc(12) };
        if let Some(folder) = id.strip_prefix(GROUP) {
            // a Start menu folder: a folder glyph that turns when it is open
            SelectObject(dc, f_glyph);
            text(dc, if folder == open_group { "\u{E838}" } else { "\u{E8B7}" }, icon, ink(mix(pal().accent, white, 0.15)), DT_CENTER);
        } else {
            let ic = ICONS.with_borrow_mut(|m| {
                *m.entry(app.path.clone()).or_insert_with(|| {
                    let t = lnk_target(&app.path);
                    lnk_icon(&app.path, &t)
                })
            });
            if !ic.is_null() {
                crate::mac::draw_icon(dc, ic, icon.left as f32, icon.top as f32, sc(24) as f32, 0.0);
            }
        }
        // at the right: what Enter does, or that the app is new; the name has the rest of the row
        let kind = if chosen { "↵" } else if fresh { t!("Новое", "New", tw: "新增") } else { "" };
        let tag = if kind.is_empty() { sc(14) } else { sc(58) };
        SelectObject(dc, f_txt);
        text(dc, &app.name, RECT { left: rc.left + sc(46), top: rc.top, right: rc.right - tag, bottom: rc.bottom }, ink(pal().text), DT_LEFT | DT_END_ELLIPSIS);
        SelectObject(dc, f_small);
        text(dc, kind, RECT { left: rc.right - tag, top: rc.top, right: rc.right - sc(14), bottom: rc.bottom }, if chosen { mix(white, pal().accent, 0.25) } else if fresh { pal().accent } else { pal().dim }, DT_RIGHT);
    }
    drop(apps);
    // the foot: who is signed in (or a note), and the power buttons, quiet until pointed at
    fill(dc, r(0, h - 64, w, h - 63), line, 0);
    let update = update_at_power();
    for (rc, a) in &rs {
        let Act::Power(p) = *a else { continue };
        let armed = CONFIRM.get() == p as i32;
        if armed {
            fill(dc, *rc, BAD, sc(10));
        } else {
            crate::mac::wash(dc, *rc, if hot(*a) { 0.1 } else { 0.0 }, sc(10));
        }
        SelectObject(dc, f_glyph);
        text(dc, power_face(p).0, *rc, if armed { white } else if hot(*a) { pal().text } else { pal().dim }, DT_CENTER);
        if update && matches!(p, 2 | 3) && !armed {
            // a Windows update waits for this button: a dot in the accent at its corner
            let d = sc(6) as f32;
            crate::mac::fill_round(dc, rc.right as f32 - sc(9) as f32 - d, rc.top as f32 + sc(7) as f32, d, d, d / 2.0, pal().accent, 1.0);
        }
    }
    SelectObject(dc, f_small);
    let note = NOTE.with_borrow(|n| n.clone());
    let hint = match CONFIRM.get() {
        2 if update => t!("Нажмите ещё раз: обновить и перезагрузить", "Click again to update and restart", tw: "再按一下即可更新並重新啟動").to_string(),
        3 if update => t!("Нажмите ещё раз: обновить и выключить", "Click again to update and shut down", tw: "再按一下即可更新並關機").to_string(),
        2 => t!("Нажмите ещё раз для перезагрузки", "Click again to restart", ja: "もう一度クリックで再起動", pt: "Clique de novo para reiniciar", zh: "再次点击以重启", tw: "再按一下即可重新啟動").to_string(),
        3 => t!("Нажмите ещё раз для выключения", "Click again to shut down", ja: "もう一度クリックでシャットダウン", pt: "Clique de novo para desligar", zh: "再次点击以关机", tw: "再按一下即可關機").to_string(),
        _ if !note.is_empty() => note,
        // the buttons are bare icons: the one under the pointer says what it does
        _ => match rs.iter().find_map(|(_, a)| if let Act::Power(p) = *a { hot(*a).then_some(p) } else { None }) {
            Some(2) if update => t!("Обновить и перезагрузить", "Update and restart", tw: "更新並重新啟動").to_string(),
            Some(3) if update => t!("Обновить и выключить", "Update and shut down", tw: "更新並關機").to_string(),
            Some(p) => power_face(p).1.to_string(),
            None => String::new(),
        },
    };
    // who is signed in: the account's picture (a plain disc without one) and its name; a click opens the account's
    // page. A hint (what a power button does, a note) takes the name's place while there is one.
    let me = rs.iter().copied().find(|(_, a)| matches!(a, Act::Settings(_)));
    if let Some((rc, a)) = me {
        crate::mac::wash(dc, rc, if hot(a) && hint.is_empty() { 0.08 } else { 0.0 }, sc(12));
    }
    let (ax, ay, d) = (sc(20), sc(h - 32) - sc(14), sc(28));
    if !crate::mac::draw_avatar(dc, ax as f32, ay as f32, d as f32) {
        crate::mac::fill_round(dc, ax as f32, ay as f32, d as f32, d as f32, d as f32 / 2.0, pal().text, 0.12);
        SelectObject(dc, f_gs);
        text(dc, "\u{E77B}", RECT { left: ax, top: ay, right: ax + d, bottom: ay + d }, pal().dim, DT_CENTER);
    }
    let named = hint.is_empty();
    SelectObject(dc, if named { f_txt } else { f_small });
    let who = if named { crate::mac::user_name() } else { hint };
    text(dc, &who, r(58, h - 52, w - 16 - 44 * power_order().len() as i32 - 8, h - 12), if named { pal().text } else { pal().dim }, DT_LEFT | DT_END_ELLIPSIS);
}

/// The menu rows of the macOS style: plain text on the glass; the row under the pointer filled in the system blue with
/// white text (at once, as on a Mac), a check mark in front of the current choice, shortcuts in grey at the right.
pub(super) unsafe fn mac_menu_rows(dc: HDC, rs: &[(RECT, Act)], hot: &dyn Fn(Act) -> bool, [f_txt, f_small, f_gs]: [HFONT; 3]) {
    menu_heads(dc, f_small, crate::mac::hair());
    MITEMS.with_borrow(|items| {
        let checks = items.iter().any(|it| it.on);
        for (rc, a) in rs.iter() {
            let Act::Menu(i) = *a else { continue };
            let it = &items[i as usize];
            let rc = RECT { left: rc.left, right: rc.right, top: rc.top + sc(1), bottom: rc.bottom - sc(1) };
            if it.sep {
                fill(dc, RECT { left: rc.left + sc(8), top: rc.top - sc(5), right: rc.right - sc(8), bottom: rc.top - sc(5) + sc(1).max(1) }, crate::mac::hair(), 0);
            }
            let lit = hot(*a) || hot(Act::MenuClose(i));
            if lit {
                fill(dc, rc, if it.danger { BAD } else { pal().accent }, sc(10));
            }
            let ink = |c: u32| if lit { rgb(255, 255, 255) } else { c };
            let mut lx = rc.left + if checks { sc(26) } else { sc(12) };
            if it.on {
                SelectObject(dc, f_gs);
                text(dc, "\u{E73E}", RECT { left: rc.left + sc(6), right: rc.left + sc(24), ..rc }, ink(pal().text), DT_CENTER);
            }
            if !it.icon.is_null() {
                crate::mac::draw_icon(dc, it.icon, lx as f32, ((rc.top + rc.bottom) / 2 - sc(8)) as f32, sc(16) as f32, 0.0);
                lx += sc(24);
            }
            let mut rx = rc.right - sc(12);
            if let Some(&(xr, xa)) = rs.iter().find(|(_, b)| *b == Act::MenuClose(i)) {
                if lit {
                    SelectObject(dc, f_gs);
                    text(dc, "\u{E711}", xr, if hot(xa) { rgb(255, 255, 255) } else { mix(rgb(255, 255, 255), pal().accent, 0.35) }, DT_CENTER);
                }
                rx = xr.left - sc(6);
            }
            SelectObject(dc, f_small);
            if !it.hint.is_empty() {
                text(dc, &it.hint, RECT { left: lx, right: rx, ..rc }, if lit { mix(rgb(255, 255, 255), pal().accent, 0.25) } else { pal().dim }, DT_RIGHT);
            }
            SelectObject(dc, f_txt);
            let col = if it.danger { BAD } else { pal().text };
            text(dc, &it.label, RECT { left: lx, right: rx - match it.hint.chars().count() { 0 => 0, 1..=2 => sc(20), _ => sc(96) }, ..rc }, ink(col), DT_LEFT);
        }
    });
}
