//! Personalization: the WinRust look (a gallery of styles, own colours, the bar) over the files in %ProgramData%\WinRust
//! that every WinRust program reads. The bar creates most of them elevated; it lets users write them (topbar/src/shared.rs),
//! an older bar does not, and then a change is refused with a note.
use super::*;
use winrust_common::style::{self as st, ALL, AUTOHIDES, ICON_SIZES, OPACITIES, PALS, SIDES};

/// The gallery: GALLERY_COLS cards a line, each line two rows tall.
pub(super) const GALLERY_COLS: usize = 4;
pub(super) const GALLERY_SLOTS: u8 = (ALL.len().div_ceil(GALLERY_COLS) * 2) as u8;
pub(super) const SWATCHES: usize = 7;

fn write_denied_note() {
    note(t!("Этот параметр пока закрыт для записи: обновите и перезапустите панель задач WinRust.", "This setting cannot be written yet: update and restart the WinRust taskbar.", ja: "この設定はまだ書き込めません。WinRust タスクバーを更新して再起動してください。", pt: "Ainda não é possível gravar: atualize e reinicie a barra WinRust.", zh: "暂时无法写入：请更新并重启 WinRust 任务栏。", es: "Aún no se puede guardar: actualiza y reinicia la barra de WinRust.", de: "Noch nicht beschreibbar: WinRust-Taskleiste aktualisieren und neu starten.", fr: "Écriture impossible : mettez à jour et relancez la barre WinRust.", tr: "Henüz yazılamıyor: WinRust çubuğunu güncelleyip yeniden başlatın.", tw: "暫時無法寫入：請更新並重新啟動 WinRust 工作列。", ko: "아직 쓸 수 없습니다. WinRust 작업 표시줄을 업데이트하고 다시 시작하세요.").to_string());
}

/// The icons' variant and the rows of the bar's settings, `Op::Look(N)`.
pub(super) fn bar_rows() -> Vec<Row> {
    fn row(label: &str, value: fn() -> String, id: u8) -> Row {
        Row::Cycle(label.into(), value, Op::Look(id))
    }
    vec![
        row(t!("Значки программ", "App icons", ja: "アプリのアイコン", pt: "Ícones dos aplicativos", zh: "应用图标", es: "Iconos de las apps", de: "App-Symbole", fr: "Icônes des applications", tr: "Uygulama simgeleri", tw: "應用程式圖示", ko: "앱 아이콘"), value::<7>, 7),
        Row::Header(t!("Панель задач WinRust", "WinRust taskbar", ja: "WinRust タスクバー", pt: "Barra de tarefas WinRust", zh: "WinRust 任务栏", es: "Barra de WinRust", de: "WinRust-Taskleiste", fr: "Barre WinRust", tr: "WinRust görev çubuğu", tw: "WinRust 工作列", ko: "WinRust 작업 표시줄").into()),
        row(t!("Положение", "Position", ja: "位置", pt: "Posição", zh: "位置", es: "Posición", tr: "Konum", tw: "位置", ko: "위치"), value::<0>, 0),
        row(t!("Прятать панель, пока она не нужна", "Hide the bar until needed", ja: "必要なときだけバーを表示", pt: "Esconder a barra até ser necessária", zh: "不用时隐藏任务栏", es: "Ocultar la barra hasta que haga falta", de: "Leiste ausblenden, bis sie gebraucht wird", fr: "Masquer la barre jusqu’à ce qu’elle soit nécessaire", tr: "Gerekene kadar çubuğu gizle", tw: "不使用時自動隱藏工作列", ko: "필요할 때까지 작업 표시줄 숨기기"), value::<1>, 1),
        row(t!("Размер панели", "Bar size", ja: "バーのサイズ", pt: "Tamanho da barra", zh: "任务栏大小", es: "Tamaño de la barra", de: "Größe der Leiste", fr: "Taille de la barre", tr: "Çubuk boyutu", tw: "工作列大小", ko: "작업 표시줄 크기"), value::<2>, 2),
        row(t!("Размер значков", "Icon size", ja: "アイコンのサイズ", pt: "Tamanho dos ícones", zh: "图标大小", es: "Tamaño de los iconos", de: "Symbolgröße", fr: "Taille des icônes", tr: "Simge boyutu", tw: "圖示大小", ko: "아이콘 크기"), value::<3>, 3),
        row(t!("Непрозрачность панели", "Bar opacity", ja: "バーの不透明度", pt: "Opacidade da barra", zh: "任务栏不透明度", es: "Opacidad de la barra", de: "Deckkraft der Leiste", fr: "Opacité de la barre", tr: "Çubuk opaklığı", tw: "工作列不透明度", ko: "작업 표시줄 불투명도"), value::<4>, 4),
        row(t!("Кнопки программ", "App buttons", ja: "アプリのボタン", pt: "Botões dos aplicativos", zh: "应用按钮", es: "Botones de las apps", de: "App-Schaltflächen", fr: "Boutons des applications", tr: "Uygulama düğmeleri", tw: "應用程式按鈕", ko: "앱 버튼"), value::<5>, 5),
        row(t!("Кнопка Пуск", "Start button", ja: "スタート ボタン", pt: "Botão Iniciar", zh: "开始按钮", es: "Botón Inicio", de: "Start-Schaltfläche", fr: "Bouton Démarrer", tr: "Başlat düğmesi", tw: "「開始」按鈕", ko: "시작 버튼"), value::<6>, 6),
    ]
}

fn value<const N: u8>() -> String {
    let (mut list, cur) = choices(N);
    cur.filter(|&i| i < list.len()).map(|i| list.swap_remove(i)).unwrap_or_default()
}

/// The values of bar setting `id` and the current one.
pub(super) fn choices(id: u8) -> (Vec<String>, Option<usize>) {
    let off = || t!("Нет", "Off", ja: "オフ", pt: "Não", zh: "关闭", es: "No", de: "Aus", fr: "Non", tr: "Kapalı", tw: "關閉", ko: "끔").to_string();
    let always = || t!("Всегда", "Always", ja: "常に", pt: "Sempre", zh: "始终", es: "Siempre", de: "Immer", fr: "Toujours", tr: "Her zaman", tw: "一律", ko: "항상").to_string();
    let pct = |v: &[u8]| v.iter().map(|v| format!("{v} %")).collect::<Vec<_>>();
    match id {
        0 => (vec![
            t!("Снизу", "Bottom", ja: "下", pt: "Embaixo", zh: "底部", es: "Abajo", de: "Unten", fr: "Bas", tr: "Alt", tw: "底部", ko: "아래").into(),
            t!("Сверху", "Top", ja: "上", pt: "Em cima", zh: "顶部", es: "Arriba", de: "Oben", fr: "Haut", tr: "Üst", tw: "頂端", ko: "위").into(),
            t!("Слева", "Left", ja: "左", pt: "Esquerda", zh: "左侧", es: "Izquierda", de: "Links", fr: "Gauche", tr: "Sol", tw: "左側", ko: "왼쪽").into(),
            t!("Справа", "Right", ja: "右", pt: "Direita", zh: "右侧", es: "Derecha", de: "Rechts", fr: "Droite", tr: "Sağ", tw: "右側", ko: "오른쪽").into(),
        ], SIDES.iter().position(|&s| s == st::side())),
        1 => (vec![off(), t!("Под окном", "Under windows", ja: "重なる時", pt: "Sob janelas", zh: "被遮挡时", es: "Bajo ventanas", de: "Bei Fenstern", fr: "Sous fenêtre", tr: "Pencerede", tw: "被遮擋時", ko: "창에 가릴 때").into(), always()], AUTOHIDES.iter().position(|&h| h == st::autohide_mode())),
        2 => (vec![
            t!("Очень маленькая", "Very small", ja: "極小", pt: "Muito pequena", zh: "极小", es: "Muy pequeña", de: "Sehr klein", fr: "Très petit", tr: "Çok küçük", tw: "極小", ko: "아주 작게").into(),
            t!("Маленькая", "Small", ja: "小", pt: "Pequena", zh: "小", es: "Pequeña", de: "Klein", fr: "Petit", tr: "Küçük", tw: "小", ko: "작게").into(),
            t!("Обычная", "Normal", ja: "通常", pt: "Normal", zh: "正常", tw: "標準", ko: "보통").into(),
            t!("Большая", "Large", ja: "大", pt: "Grande", zh: "大", es: "Grande", de: "Groß", fr: "Grand", tr: "Büyük", tw: "大", ko: "크게").into(),
        ], st::BAR_SIZES.iter().position(|&v| v == st::bar_size())),
        3 => (pct(&ICON_SIZES), ICON_SIZES.iter().position(|&v| v == st::icon_size())),
        4 => (pct(&OPACITIES), OPACITIES.iter().position(|&v| v == st::bar_opacity())),
        5 => (vec![t!("По центру", "Centered", ja: "中央", pt: "No centro", zh: "居中", es: "Al centro", de: "Zentriert", fr: "Au centre", tr: "Ortada", tw: "置中", ko: "가운데").into(), t!("Слева", "Left", ja: "左", pt: "Esquerda", zh: "左侧", es: "Izquierda", de: "Links", fr: "Gauche", tr: "Sol", tw: "左側", ko: "왼쪽").into()], Some(st::align_left() as usize)),
        7 => (vec![
            t!("A: стекло", "A: glass", ja: "A: ガラス", pt: "A: vidro", zh: "A：玻璃", es: "A: cristal", de: "A: Glas", fr: "A : verre", tr: "A: cam", tw: "A：玻璃", ko: "A: 유리").into(),
            t!("B: плитки", "B: tiles", ja: "B: タイル", pt: "B: blocos", zh: "B：磁贴", es: "B: mosaicos", de: "B: Kacheln", fr: "B : tuiles", tr: "B: karolar", tw: "B：磚", ko: "B: 타일").into(),
            t!("C: грани", "C: bevel", ja: "C: 面取り", pt: "C: chanfro", zh: "C：斜角", es: "C: bisel", de: "C: Fase", fr: "C : biseau", tr: "C: pah", tw: "C：斜角", ko: "C: 베벨").into(),
        ], Some(winrust_common::icons::variant() as usize)),
        _ => (vec![t!("Вместе с программами", "With the apps", ja: "アプリと一緒", pt: "Com os aplicativos", zh: "与应用在一起", es: "Con las apps", de: "Bei den Apps", fr: "Avec les applications", tr: "Uygulamalarla", tw: "與應用程式一起", ko: "앱과 함께").into(), t!("В самом углу", "In the corner", ja: "隅に配置", pt: "No canto", zh: "放在角落", es: "En la esquina", de: "In der Ecke", fr: "Dans le coin", tr: "Köşede", tw: "放在角落", ko: "모서리").into()], Some(st::start_left() as usize)),
    }
}

pub(super) fn choose(id: u8, i: usize) {
    let res = match id {
        0 => SIDES.get(i).copied().map_or(Ok(()), st::try_set_side),
        1 => AUTOHIDES.get(i).copied().map_or(Ok(()), st::try_set_autohide_mode),
        2 => st::BAR_SIZES.get(i).copied().map_or(Ok(()), st::try_set_bar_size),
        3 => ICON_SIZES.get(i).copied().map_or(Ok(()), st::try_set_icon_size),
        4 => OPACITIES.get(i).copied().map_or(Ok(()), st::try_set_bar_opacity),
        5 => st::try_set_align_left(i == 1),
        6 => st::try_set_start_left(i == 1),
        7 => winrust_common::icons::try_set_variant(i as u8),
        _ => return,
    };
    if res.is_err() {
        write_denied_note();
    } else {
        st::broadcast();
    }
}

/// The column of `n` under `x` in a band from `left` to `right`.
pub(super) fn column(x: i32, left: i32, right: i32, n: usize) -> Option<usize> {
    (x >= left && x < right).then(|| ((x - left) as i64 * n as i64 / (right - left) as i64) as usize)
}

/// A click on the gallery's row `slot`.
pub(super) fn pick_style(x: i32, left: i32, right: i32, slot: u8) {
    let card = column(x, left, right, GALLERY_COLS).map(|c| slot as usize / 2 * GALLERY_COLS + c);
    if let Some(&s) = card.and_then(|i| ALL.get(i)) {
        if st::try_set_style(s).is_err() {
            write_denied_note();
        }
    }
}

/// A click on a colour circle: Windows' colour dialog, starting at the colour shown.
pub(super) unsafe fn pick_color(hwnd: HWND, x: i32, left: i32, right: i32) {
    use windows_sys::Win32::UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW};
    let Some(i) = column(x, left, right, SWATCHES) else { return };
    if !st::is_writable("colors.txt") {
        write_denied_note();
        return;
    }
    let mut own = [0x00FF_FFFFu32; 16];
    let mut cc: CHOOSECOLORW = unsafe { std::mem::zeroed() };
    cc.lStructSize = size_of::<CHOOSECOLORW>() as u32;
    cc.hwndOwner = hwnd;
    cc.rgbResult = shown()[i];
    cc.lpCustColors = own.as_mut_ptr();
    cc.Flags = CC_RGBINIT | CC_FULLOPEN;
    if unsafe { ChooseColorW(&mut cc) } != 0 && st::try_set_custom_color(i, Some(cc.rgbResult)).is_err() {
        write_denied_note();
    }
}

pub(super) fn reset_colors() {
    if st::try_reset_custom().is_err() {
        write_denied_note();
    }
}

fn shown() -> [u32; SWATCHES] {
    let p = st::pal();
    [p.bg, p.line, p.hover, p.active, p.accent, p.text, p.dim]
}

fn color_name(i: usize) -> &'static str {
    match i {
        0 => t!("Фон", "Background", ja: "背景", pt: "Fundo", zh: "背景", es: "Fondo", de: "Hintergrund", fr: "Arrière-plan", tr: "Arka plan", tw: "背景", ko: "배경"),
        1 => t!("Линии", "Lines", ja: "線", pt: "Linhas", zh: "线条", es: "Líneas", de: "Linien", fr: "Lignes", tr: "Çizgiler", tw: "線條", ko: "선"),
        2 => t!("Наведение", "Hover", ja: "ホバー", pt: "Passar o mouse", zh: "悬停", es: "Al pasar", fr: "Survol", tr: "Üzerinde", tw: "懸停", ko: "마우스 오버"),
        3 => t!("Нажатие", "Pressed", ja: "押下", pt: "Pressionado", zh: "按下", es: "Presionado", de: "Gedrückt", fr: "Enfoncé", tr: "Basılı", tw: "按下", ko: "눌림"),
        4 => t!("Акцент", "Accent", ja: "アクセント", pt: "Destaque", zh: "强调色", es: "Énfasis", de: "Akzent", fr: "Accent", tr: "Vurgu", tw: "強調色", ko: "강조색"),
        5 => t!("Текст", "Text", ja: "テキスト", pt: "Texto", zh: "文本", es: "Texto", fr: "Texte", tr: "Metin", tw: "文字", ko: "텍스트"),
        _ => t!("Подписи", "Captions", ja: "補助テキスト", pt: "Legendas", zh: "次要文本", es: "Secundario", de: "Nebentext", fr: "Secondaire", tr: "İkincil", tw: "次要文字", ko: "보조 텍스트"),
    }
}

/// One card of the gallery in `r`: a little screen in the style's own colours, its name under it, a ring around the current one.
pub(super) unsafe fn card(dc: HDC, r: RECT, i: usize, font: isize, t: &Theme, dpi: i32) {
    let Some(&s) = ALL.get(i) else { return };
    let p = |v: i32| (v as f64 * (dpi as f64 / 96.0)) as i32;
    let pal = if s == st::Style::Mac && st::mac_light() { &st::MAC_LIGHT } else { &PALS[i] };
    let corner = |v: i32| if s.square() { 0 } else { p(v) * 2 };
    let inset = |r: RECT, d: i32| RECT { left: r.left + d, top: r.top + d, right: r.right - d, bottom: r.bottom - d };
    let view = RECT { left: r.left + p(8), top: r.top + p(8), right: r.right - p(8), bottom: r.top + p(76) };
    unsafe {
        if s == st::style() {
            draw::shape(dc, inset(view, -p(3)), t.accent, corner(11));
            draw::shape(dc, inset(view, -p(1)), t.card, corner(9));
        }
        draw::shape(dc, view, pal.bg, corner(8));
        let line = |top: i32, w: i32, h: i32, c: u32| draw::shape(dc, RECT { left: view.left + p(10), top: view.top + p(top), right: view.left + p(10) + w, bottom: view.top + p(top + h) }, c, corner(2));
        let w = view.right - view.left - p(20);
        line(10, w * 2 / 3, 6, pal.text);
        line(22, w / 2, 4, pal.dim);
        line(33, w, 8, pal.hover);
        // the bar at the bottom with its buttons
        let bar = RECT { left: view.left + p(5), top: view.bottom - p(17), right: view.right - p(5), bottom: view.bottom - p(5) };
        draw::shape(dc, bar, pal.active, corner(5));
        for (k, c) in [pal.accent, pal.text, pal.dim, pal.line].into_iter().enumerate() {
            let x = (bar.left + bar.right) / 2 - p(22) + p(12) * k as i32;
            draw::shape(dc, RECT { left: x, top: bar.top + p(3), right: x + p(7), bottom: bar.bottom - p(2) }, c, corner(3));
        }
        let name = RECT { left: r.left, top: view.bottom + p(4), right: r.right, bottom: r.bottom };
        draw::text(dc, font, s.title(), name, if s == st::style() { t.fg } else { t.dim }, DT_CENTER);
    }
}

/// The colour circles, a ring around the user's own ones.
pub(super) unsafe fn swatches(dc: HDC, r: RECT, font: isize, t: &Theme, dpi: i32) {
    let p = |v: i32| (v as f64 * (dpi as f64 / 96.0)) as i32;
    let mine = st::custom_colors().unwrap_or([u32::MAX; SWATCHES]);
    let step = (r.right - r.left) / SWATCHES as i32;
    for (i, c) in shown().into_iter().enumerate() {
        let cx = r.left + step * i as i32 + step / 2;
        let dot = |d: i32| RECT { left: cx - p(d), top: r.top + p(36 - d), right: cx + p(d), bottom: r.top + p(36 + d) };
        unsafe {
            draw::shape(dc, dot(21), if mine[i] != u32::MAX { t.accent } else { t.sep }, p(42));
            draw::shape(dc, dot(19), t.card, p(38));
            draw::shape(dc, dot(16), c, p(32));
            draw::text(dc, font, color_name(i), RECT { left: cx - step / 2, top: r.top + p(64), right: cx + step / 2, bottom: r.top + p(90) }, t.dim, DT_CENTER);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_and_gallery() {
        assert_eq!(column(0, 0, 400, 4), Some(0));
        assert_eq!(column(399, 0, 400, 4), Some(3));
        assert_eq!(column(400, 0, 400, 4), None);
        assert!(GALLERY_SLOTS as usize / 2 * GALLERY_COLS >= ALL.len());
        const { assert!(PALS.len() == ALL.len()) };
    }
}
