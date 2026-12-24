//! The welcome page: the five choices that shape the dock most, a few things that are good to know, and the dock's
//! preview under them. The bar opens it once after a first install (`oxid-settings --welcome`); "Welcome page" in the
//! sidebar of the settings brings it back.
//!
//! Nothing is written until something is chosen: what the page shows first is what the dock already is, the defaults
//! of `st::GLASS_DEFAULT`.

use super::*;
use rust_glass::context::HostCommand;

/// The window the page opens in: room for every choice without scrolling.
pub(crate) const WINDOW: (f32, f32) = (880.0, 680.0);

/// The three sizes offered here, as places in `st::DOCK_HEIGHTS` and `st::DOCK_ICONS`: S, M and XL of the settings.
const SIZES: [usize; 3] = [1, 2, 4];

fn tips() -> [(Icon, Color, &'static str); 5] {
    [
        (Icon::Gear, Color::INDIGO, t!("Нажмите правой кнопкой по доку и выберите «Настройки Oxid», чтобы вернуться к этим параметрам.", "Right-click the dock and choose Oxid settings to come back to all of this.", tw: "在 Dock 上按右鍵並選擇「Oxid 設定」，即可隨時回到這些設定。")),
        (Icon::Camera, Color::BLUE, t!("Print Screen позволяет выбрать область экрана. Нажмите на уведомление после снимка, чтобы сделать пометки.", "Print Screen lets you pick an area. Click the notice that follows to mark the picture up.", tw: "按下 Print Screen 可選取擷取區域。點選隨後出現的通知即可在圖片上加上標記。")),
        (Icon::Layers, Color::PURPLE, t!("Наведите курсор на приложение на доке, чтобы увидеть его окна, и нажмите на нужное.", "Point at an app on the dock to see its windows, then click the one you want.", tw: "將游標移至 Dock 上的應用程式即可檢視其視窗，點選即可切換。")),
        (Icon::Window, Color::TEAL, t!("Нажмите в правый нижний угол экрана, чтобы показать рабочий стол.", "Click the bottom right corner of the screen to show the desktop.", tw: "點選螢幕右下角即可顯示桌面。")),
        (Icon::Info, Color::ORANGE, t!("Не подошло? Переключите стиль через контекстное меню панели или удалите WinRust через WinRust.exe или Параметры Windows -> Установленные приложения.", "Not for you? Switch style from the bar's right-click menu, or uninstall via WinRust.exe or Windows Settings -> Installed apps.", tw: "不習慣嗎？可從工作列的右鍵功能表切換樣式，或透過 WinRust.exe 或「Windows 設定 → 已安裝的應用程式」解除安裝。")),
    ]
}

/// Which of the three sizes a dock `dock` logical px high is nearest to.
pub(crate) fn size_of(dock: u8) -> usize {
    st::nearest_size(&SIZES.map(|i| st::DOCK_HEIGHTS[i]), dock as f32)
}

/// What a maximized window does, in the user's words.
fn maximized(fill: usize, float: usize) -> &'static str {
    match (fill, float) {
        (0, _) => t!("Развёрнутые окна останавливаются над доком, поэтому он всегда на виду.", "Windows you maximize stop above the dock, so it is always in view.", tw: "最大化視窗會停留在 Dock 上方，讓 Dock 始終保持可見。"),
        (_, 0) => t!("Развёрнутые окна занимают весь экран. Док сворачивается в небольшой выступ у нижнего края: наведите на него, и док поднимется.", "Windows you maximize take the whole screen. The dock folds into a small notch on the bottom edge: point at it and the dock stands up.", tw: "最大化視窗會佔滿整個螢幕。Dock 會收合為螢幕底部的精簡底座：將游標移至上方即可展開 Dock。"),
        (_, 1) => t!("Развёрнутые окна занимают весь экран. Док скрывается, пока курсор не коснётся нижнего края экрана.", "Windows you maximize take the whole screen. The dock hides until the pointer reaches the bottom edge.", tw: "最大化視窗會佔滿整個螢幕。Dock 會完全隱藏，直到游標移至螢幕底部邊緣時才顯示。"),
        _ => t!("Развёрнутые окна занимают весь экран, а док остаётся поверх них.", "Windows you maximize take the whole screen, and the dock stays on top of them.", tw: "最大化視窗會佔滿整個螢幕，而 Dock 會持續顯示於上方。"),
    }
}

impl Glass {
    pub(crate) fn welcome(&mut self, ctx: &mut Context) {
        let screen = ctx.screen;
        let preview_h = 112.0;
        let body = Rect { min: vec2(16.0, 16.0), max: vec2(screen.max.x - 16.0, screen.max.y - 16.0 - preview_h) };
        let split = (body.min.x + (body.width() - 16.0) * 0.62).round();
        let left = Rect { min: body.min, max: vec2(split, body.max.y) };
        let right = Rect { min: vec2(split + 16.0, body.min.y), max: body.max };

        let logo = self.logo_id;
        let (mut appearance, mut accent, mut search, mut fill) = (self.appearance, self.accent, self.search, self.fill);
        let float = self.float;
        let was = size_of(self.cfg.dock);
        let mut size = was;
        Panel::new("welcome", left).padding(18.0).show(ctx, |ui| {
            ScrollArea::new().show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(id) = logo {
                        ui.image(id, vec2(46.0, 46.0), 0.0);
                        ui.space(4.0);
                    }
                    let w = ui.available_width();
                    ui.vertical(w, |ui| {
                        ui.spacing = 2.0;
                        ui.heading(t!("Добро пожаловать в Oxid", "Welcome to Oxid", tw: "歡迎使用 Oxid"));
                        ui.secondary(t!("Пять настроек задают вид дока. Изменения применяются сразу.", "Five choices set up your dock. It changes as you pick.", tw: "五個選項即可設定您的 Dock，變更會即時套用。"));
                    });
                });
                ui.space(4.0);
                section(ui, t!("Внешний вид", "Look", tw: "外觀"), |ui| {
                    ui.spacing = 4.0;
                    SettingsRow::new(t!("Тема", "Appearance", tw: "外觀")).icon(Icon::Moon, Color::PURPLE).show(ui, |ui| {
                        ui.add(Segmented::new(&mut appearance, &[t!("Светлая", "Light", tw: "淺色"), t!("Тёмная", "Dark", tw: "深色"), t!("Авто", "Auto", tw: "自動")]).width(280.0));
                    });
                    ui.caption(t!("Режим «Авто» следует светлой или тёмной теме Windows.", "Auto follows the light or dark mode of Windows.", tw: "「自動」會跟隨 Windows 的淺色或深色模式。"));
                    ui.separator();
                    SettingsRow::new(t!("Акцент", "Accent", tw: "強調色")).icon(Icon::Palette, Color::PINK).show(ui, |ui| swatches(ui, &mut accent));
                });
                section(ui, t!("Док", "Dock", tw: "Dock"), |ui| {
                    ui.spacing = 4.0;
                    SettingsRow::new(t!("Размер", "Size", tw: "大小")).icon(Icon::Grid, Color::BLUE).show(ui, |ui| {
                        ui.add(Segmented::new(&mut size, &[t!("Маленький", "Small", tw: "小"), t!("Средний", "Medium", tw: "中"), t!("Большой", "Large", tw: "大")]).width(280.0));
                    });
                    ui.separator();
                    SettingsRow::new(t!("Поиск", "Search", tw: "搜尋")).icon(Icon::Search, Color::ORANGE).show(ui, |ui| {
                        ui.add(Segmented::new(&mut search, &[t!("Выкл", "Off", tw: "關閉"), t!("Значок", "Icon", tw: "圖示"), t!("Поле", "Pill", tw: "搜尋列")]).width(280.0));
                    });
                    ui.separator();
                    SettingsRow::new(t!("Развёрнутые окна", "Maximized windows", tw: "最大化視窗")).icon(Icon::Window, Color::TEAL).show(ui, |ui| {
                        ui.add(Segmented::new(&mut fill, &[t!("Над доком", "Above the dock", tw: "停留在 Dock 上方"), t!("Весь экран", "Whole screen", tw: "全螢幕")]).width(280.0));
                    });
                    ui.caption(maximized(fill, float));
                });
            });
        });

        let mut go = None; // Some(true): done, the window closes; Some(false): on to the settings
        Panel::new("welcome-tips", right).padding(18.0).show(ctx, |ui| {
            ui.subheading(t!("Полезно знать", "Good to know", tw: "實用小提示"));
            ui.space(6.0);
            let w = ui.available_width();
            for (icon, color, text) in tips() {
                ui.horizontal(|ui| {
                    let r = ui.allocate(vec2(28.0, 28.0));
                    {
                        let mut p = ui.painter();
                        p.gradient(r, 8.0, color.lerp(Color::WHITE, 0.14), color, vec2(0.0, 1.0));
                        p.icon(r.center(), 17.0, icon, Color::WHITE);
                    }
                    ui.space(4.0);
                    ui.vertical(w - 44.0, |ui| {
                        ui.label(text);
                    });
                });
                ui.space(8.0);
            }
            let row = Rect { min: vec2(right.min.x + 18.0, right.max.y - 18.0 - 34.0), max: vec2(right.max.x - 18.0, right.max.y - 18.0) };
            let half = ((row.width() - 8.0) / 2.0).floor();
            ui.row_in_rect("go", row, |ui| {
                if ui.add(Button::new(t!("Все настройки", "More settings", tw: "更多設定")).width(half)).clicked() {
                    go = Some(false);
                }
                if ui.add(Button::new(t!("Готово", "Done", tw: "完成")).prominent().width(half)).clicked() {
                    go = Some(true);
                }
            });
        });

        (self.appearance, self.accent, self.search, self.fill) = (appearance, accent, search, fill);
        if size != was {
            self.icon = SIZES[size];
            self.cfg.dock = st::DOCK_HEIGHTS[SIZES[size]];
        }
        self.preview(ctx, Rect { min: vec2(screen.min.x, screen.max.y - preview_h), max: screen.max });

        match go {
            Some(true) => ctx.host_commands.push(HostCommand::Close),
            Some(false) => {
                self.welcome = false;
                ctx.request_relayout();
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_sizes_are_sizes_the_settings_offer() {
        // each one a dock the settings also have, with an icon that fits it (7 px of the height stay free)
        for i in SIZES {
            let (icon, dock) = st::dock_sizes(st::DOCK_ICONS[i], st::DOCK_HEIGHTS[i], 0.0);
            assert_eq!((icon, dock), (st::DOCK_ICONS[i] as f32, st::DOCK_HEIGHTS[i] as f32));
        }
        // every size offered is found again
        assert_eq!(size_of(47), 2);
        assert_eq!(SIZES.map(|i| size_of(st::DOCK_HEIGHTS[i])), [0, 1, 2]);
        assert_eq!((size_of(34), size_of(44)), (0, 1)); // XS and L of the settings: the nearest of the three
    }

    #[test]
    fn a_first_install_is_greeted_once() {
        assert!(st::welcome_due_of(false, false)); // nothing shown, nothing chosen
        assert!(!st::welcome_due_of(true, false)); // shown
        assert!(!st::welcome_due_of(false, true)); // settings from before the page existed: an update, not a first install
    }

    #[test]
    fn maximized_windows_are_said_as_they_behave() {
        assert!(maximized(0, 0).contains("над доком"));
        assert!(maximized(1, 0).contains("выступ") && maximized(1, 1).contains("скрывается") && maximized(1, 2).contains("поверх них"));
    }
}
