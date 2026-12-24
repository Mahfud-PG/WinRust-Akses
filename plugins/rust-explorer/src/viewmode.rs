//! rust-explorer: the views of a folder window, named as in Explorer: extra large, large, medium and small icons, details.

use super::*;

/// The picture of "Small icons": a 16 px icon with the name beside it, no thumbnail.
pub(super) const SMALL: i32 = 16;
/// Menu ids: `FIRST + i` is `VIEWS[i]`, the one after them Details.
pub(super) const FIRST: usize = 50;
pub(super) const DETAILS: usize = FIRST + VIEWS.len();
/// Picture sizes of the named icon views, in logical pixels.
const VIEWS: [i32; 4] = [256, 96, 48, SMALL];

static SMALL_ON: AtomicBool = AtomicBool::new(false);
/// The icon view shows small icons (no pictures).
pub(super) fn small() -> bool { SMALL_ON.load(Relaxed) }
/// The icon view's picture size, in logical pixels, is now `size`.
pub(super) fn size_set(size: i32) { SMALL_ON.store(size == SMALL, Relaxed); }

/// Which named view a picture of `size` logical pixels is: Ctrl+wheel also stops between the named sizes.
fn named(size: i32) -> usize {
    match size { 192.. => 0, 81.. => 1, 17.. => 2, _ => 3 }
}

pub(super) fn title() -> &'static str { t!("Просмотр", "View", ja: "表示", pt: "Exibir", zh: "查看", es: "Ver", de: "Ansicht", fr: "Affichage", tr: "Görünüm", tw: "檢視", ko: "보기") }
pub(super) fn large_label() -> &'static str { t!("Крупные значки", "Large icons", ja: "大きいアイコン", pt: "Ícones grandes", zh: "大图标", es: "Íconos grandes", de: "Große Symbole", fr: "Grandes icônes", tr: "Büyük simgeler", tw: "大圖示", ko: "큰 아이콘") }
pub(super) fn medium_label() -> &'static str { t!("Обычные значки", "Medium icons", ja: "中アイコン", pt: "Ícones médios", zh: "中等图标", es: "Íconos medianos", de: "Mittelgroße Symbole", fr: "Icônes moyennes", tr: "Orta boy simgeler", tw: "中圖示", ko: "보통 아이콘") }
pub(super) fn small_label() -> &'static str { t!("Мелкие значки", "Small icons", ja: "小さいアイコン", pt: "Ícones pequenos", zh: "小图标", es: "Íconos pequeños", de: "Kleine Symbole", fr: "Petites icônes", tr: "Küçük simgeler", tw: "小圖示", ko: "작은 아이콘") }

/// Adds the views to menu `m`, the one shown now ticked.
pub(super) unsafe fn append(m: HMENU) {
    let size = saved_thumb_size();
    let now = if ST.with_borrow(|st| st.thumbs) { FIRST + named(size) } else { DETAILS };
    let rows = [
        (0, "\u{E91B}", t!("Огромные значки", "Extra large icons", ja: "特大アイコン", pt: "Ícones extra grandes", zh: "超大图标", es: "Íconos muy grandes", de: "Extra große Symbole", fr: "Très grandes icônes", tr: "Çok büyük simgeler", tw: "超大圖示", ko: "아주 큰 아이콘")),
        (1, "\u{E80A}", large_label()),
        (2, "\u{E8A9}", medium_label()),
        (3, "\u{E8FD}", small_label()),
        (4, "\u{EA37}", t!("Таблица", "Details", ja: "詳細", pt: "Detalhes", zh: "详细信息", es: "Detalles", de: "Details", fr: "Détails", tr: "Ayrıntılar", tw: "詳細資料", ko: "자세히")),
    ];
    for (i, glyph, label) in rows { unsafe { menu::item(m, FIRST + i, glyph, &format!("{label}\tCtrl+Shift+{}", if i == 4 { 6 } else { i + 1 }), FIRST + i == now) }; }
}

/// The view picked as menu id `id`.
pub(super) fn pick(h: HWND, id: usize) {
    match id.checked_sub(FIRST).and_then(|i| VIEWS.get(i)) {
        Some(&size) => set_thumb_size(h, size),
        None => set_thumbs(h, false),
    }
}

/// The toolbar's View button: its menu under it.
pub(super) fn drop_down(h: HWND) {
    if showing_drives() { return; } // This PC has the one view
    let id = unsafe {
        let m = CreatePopupMenu();
        append(m);
        menu::track_at(h, m, ui::view_menu_anchor())
    };
    if id > 0 { pick(h, id as usize); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_has_a_name() {
        assert_eq!(VIEWS.map(named), [0, 1, 2, 3]);
        assert_eq!(THUMB_SIZES.map(named), [3, 2, 2, 2, 1, 1, 1, 0, 0]);
        assert!(VIEWS.iter().all(|s| THUMB_SIZES.contains(s)));
    }
}
