use crate::paint::{destroy_fonts, frame, paint, refresh_fonts};
use crate::state::*;
use crate::{wide, APP};
use std::{mem::zeroed, ptr::null};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{ClientToScreen, InvalidateRect},
    System::DataExchange::COPYDATASTRUCT,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
use winrust_common::shortcuts::{self as sc, Action, Shortcut, Tool, TOOLS};

const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_SEARCH_ANIM: usize = 1;
const TIMER_SEARCH_CARET: usize = 2;

unsafe fn set_search_focus(hwnd: HWND, focused: bool) {
    let target = if focused { 1.0 } else { 0.0 };
    let need_anim = APP.with_borrow_mut(|a| {
        a.search_focused = focused;
        a.search_caret_on = focused;
        (a.search_anim - target).abs() > 1e-4
    });
    if focused {
        SetTimer(hwnd, TIMER_SEARCH_CARET, 530, None);
    } else {
        KillTimer(hwnd, TIMER_SEARCH_CARET);
    }
    if need_anim {
        SetTimer(hwnd, TIMER_SEARCH_ANIM, 16, None);
    }
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn reset_caret_blink(hwnd: HWND) {
    APP.with_borrow_mut(|a| a.search_caret_on = true);
    SetTimer(hwnd, TIMER_SEARCH_CARET, 530, None);
}

fn stop_recording() {
    APP.with_borrow_mut(|a| {
        a.recording = None;
        a.rec_mods = 0;
        a.rec_win = false;
    });
}

fn start_recording(hwnd: HWND, act: Action) {
    unsafe { set_search_focus(hwnd, false) };
    stop_recording();
    APP.with_borrow_mut(|a| {
        a.recording = Some(act);
        a.rec_mods = sc::current_mods();
        a.rec_win = false;
        a.armed_reset = false;
        a.status = None;
    });
    unsafe { InvalidateRect(hwnd, null(), 0) };
}

fn apply_shortcut(hwnd: HWND, act: Action, s: Shortcut) {
    let current = sc::snapshot();
    if let Err(other) = check_assignment(act, s, &current, act.tool().is_installed()) {
        APP.with_borrow_mut(|a| {
            a.status = Some((
                tf!(
                    "Конфликт: уже занято действием «{}» ({})",
                    "Conflict: already used by \"{}\" ({})",
                    ja: "競合: 「{}」({}) で使用中",
                    pt: "Conflito: já usado por \"{}\" ({})",
                    zh: "冲突：已被「{}」({}) 占用",
                    tw: "衝突：已被「{}」({}) 使用",
                    other.label(),
                    other.tool().name()
                ),
                true,
            ));
        });
        unsafe { InvalidateRect(hwnd, null(), 0) };
        return;
    }
    let msg = match sc::set(act, s) {
        Ok(()) => {
            let t = sc::snapshot();
            APP.with_borrow_mut(|a| a.table = t);
            Some((
                tf!(
                    "Сохранено: {} -> {}",
                    "Saved: {} -> {}",
                    ja: "保存しました: {} -> {}",
                    pt: "Salvo: {} -> {}",
                    zh: "已保存：{} -> {}",
                    tw: "已儲存：{} -> {}",
                    act.label(),
                    s.display()
                ),
                false,
            ))
        }
        Err(e) => Some((e, true)),
    };
    APP.with_borrow_mut(|a| a.status = msg);
    unsafe { InvalidateRect(hwnd, null(), 0) };
}

unsafe fn show_row_menu(hwnd: HWND, act: Action, x: i32, y: i32) {
    let m = CreatePopupMenu();
    AppendMenuW(m, MF_STRING, 1, wide(t!("Изменить клавишу", "Change shortcut", ja: "ショートカットを変更", pt: "Alterar atalho", zh: "修改快捷键", tw: "變更快速鍵")).as_ptr());
    AppendMenuW(m, MF_STRING, 2, wide(t!("Отключить", "Disable", ja: "無効にする", pt: "Desativar", zh: "禁用快捷键", tw: "停用")).as_ptr());
    AppendMenuW(m, MF_STRING, 3, wide(t!("Сбросить по умолчанию", "Reset to default", ja: "既定に戻す", pt: "Restaurar padrão", zh: "恢复默认", tw: "重設為預設值")).as_ptr());
    let mut pt = POINT { x, y };
    ClientToScreen(hwnd, &mut pt);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
    DestroyMenu(m);
    match cmd {
        1 => start_recording(hwnd, act),
        2 => apply_shortcut(hwnd, act, sc::NONE),
        3 => apply_shortcut(hwnd, act, act.default()),
        _ => {}
    }
}

unsafe fn record_key(hwnd: HWND, act: Action, vk: u32) {
    let mods = APP.with_borrow_mut(|a| {
        let m = sc::current_mods() | if a.rec_win { sc::MOD_WIN } else { 0 };
        a.rec_mods = m;
        m
    });
    if sc::is_modifier_vk(vk) {
        InvalidateRect(hwnd, null(), 0);
        return;
    }
    if vk == VK_ESCAPE as u32 && mods == 0 {
        stop_recording();
        InvalidateRect(hwnd, null(), 0);
        return;
    }
    let s = Shortcut::new(mods, vk);
    if act.global() && !s.valid_global() {
        APP.with_borrow_mut(|a| {
            a.status = Some((t!("Глобальной клавише нужен модификатор (Win / Ctrl / Alt / Shift)", "A global shortcut needs Win, Ctrl, Alt or Shift", ja: "グローバルショートカットには Win / Ctrl / Alt / Shift が必要です", pt: "Um atalho global precisa de Win, Ctrl, Alt ou Shift", zh: "全局快捷键需要包含 Win / Ctrl / Alt / Shift 修饰键", tw: "全域快速鍵必須包含修飾鍵（Win / Ctrl / Alt / Shift）").into(), true));
        });
        InvalidateRect(hwnd, null(), 0);
        return;
    }
    stop_recording();
    apply_shortcut(hwnd, act, s);
}

unsafe fn reload_state(hwnd: HWND) {
    sc::reload();
    let t = sc::snapshot();
    let inst = TOOLS.map(Tool::is_installed);
    APP.with_borrow_mut(|a| {
        a.table = t;
        a.installed = inst;
        if !any_installed(&inst) {
            a.show_all = true;
        }
    });
    InvalidateRect(hwnd, null(), 0);
}

pub(crate) unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == winrust_common::style::msg() {
        winrust_common::style::reload();
        frame(hwnd);
        InvalidateRect(hwnd, null(), 0);
        return 0;
    }
    if msg == sc::msg() {
        reload_state(hwnd);
        return 0;
    }
    match msg {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_GETMINMAXINFO => {
            if lp != 0 {
                let dpi = APP.with_borrow(|a| a.dpi.max(96));
                let m = &mut *(lp as *mut MINMAXINFO);
                m.ptMinTrackSize = POINT { x: 820 * dpi / 96, y: 540 * dpi / 96 };
            }
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wp & 0xFFFF) as i32;
            if new_dpi > 0 {
                APP.with_borrow_mut(|a| a.dpi = new_dpi);
                refresh_fonts();
                if lp != 0 {
                    let r = &*(lp as *const RECT);
                    SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_COPYDATA => {
            if lp == 0 {
                return 0;
            }
            let cds = &*(lp as *const COPYDATASTRUCT);
            if !cds.lpData.is_null() && cds.cbData > 0 {
                let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                if let Ok(arg) = std::str::from_utf8(bytes) {
                    let (tool, all) = parse_cli_arg(arg);
                    APP.with_borrow_mut(|a| {
                        if let Some(tl) = tool {
                            a.nav = Some(tl);
                            if !a.installed[tool_idx(tl)] {
                                a.show_all = true;
                            }
                        } else if all {
                            a.show_all = true;
                        }
                        a.scroll = 0;
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            1
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            let changed = APP.with_borrow_mut(|a| {
                let s = a.dpi as f64 / 96.0;
                let h = hit_test(a, (rc.right as f64 / s).round() as i32, (rc.bottom as f64 / s).round() as i32, (x as f64 / s).round() as i32, (y as f64 / s).round() as i32);
                let c = a.hover != h;
                a.hover = h;
                c
            });
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            0
        }
        WM_SETCURSOR if (lp & 0xFFFF) as u32 == HTCLIENT => {
            let cur = APP.with_borrow(|a| match a.hover {
                Some(Hit::Search) => IDC_IBEAM,
                Some(_) => IDC_HAND,
                None => IDC_ARROW,
            });
            SetCursor(LoadCursorW(std::ptr::null_mut(), cur));
            1
        }
        WM_MOUSELEAVE => {
            APP.with_borrow_mut(|a| a.hover = None);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_MOUSEWHEEL => {
            let d = ((wp >> 16) as i16) as i32;
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            APP.with_borrow_mut(|a| {
                let ch_log = (rc.bottom as f64 * 96.0 / a.dpi as f64).round() as i32;
                let m = max_scroll(&visible_items(a), ch_log);
                a.scroll = (a.scroll - d / 3).clamp(0, m);
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        winrust_common::touch::WM_GESTURENOTIFY => {
            winrust_common::touch::allow_vertical_pan(hwnd);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        winrust_common::touch::WM_GESTURE => {
            let dpi = APP.with_borrow(|a| a.dpi.max(96) as u32);
            if let Some(dy) = winrust_common::touch::vertical_pan_logical(hwnd, lp, dpi) {
                if dy != 0 {
                    let mut rc: RECT = zeroed();
                    GetClientRect(hwnd, &mut rc);
                    APP.with_borrow_mut(|a| {
                        let ch_log = (rc.bottom as f64 * 96.0 / a.dpi as f64).round() as i32;
                        let m = max_scroll(&visible_items(a), ch_log);
                        a.scroll = a.scroll.saturating_add(dy).clamp(0, m);
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_LBUTTONUP => {
            let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            let h = APP.with_borrow(|a| {
                let s = a.dpi as f64 / 96.0;
                hit_test(a, (rc.right as f64 / s).round() as i32, (rc.bottom as f64 / s).round() as i32, (x as f64 / s).round() as i32, (y as f64 / s).round() as i32)
            });
            match h {
                Some(Hit::Search) => {
                    stop_recording();
                    APP.with_borrow_mut(|a| a.armed_reset = false);
                    set_search_focus(hwnd, true);
                }
                Some(Hit::RecWin) => {
                    set_search_focus(hwnd, false);
                    APP.with_borrow_mut(|a| a.rec_win = !a.rec_win);
                    InvalidateRect(hwnd, null(), 0);
                }
                Some(Hit::RecDisable) => {
                    set_search_focus(hwnd, false);
                    if let Some(act) = APP.with_borrow(|a| a.recording) {
                        stop_recording();
                        apply_shortcut(hwnd, act, sc::NONE);
                    }
                }
                Some(Hit::RecCancel) => {
                    set_search_focus(hwnd, false);
                    stop_recording();
                    InvalidateRect(hwnd, null(), 0);
                }
                Some(Hit::Row(act)) => start_recording(hwnd, act),
                Some(Hit::RowReset(act)) => {
                    set_search_focus(hwnd, false);
                    stop_recording();
                    apply_shortcut(hwnd, act, act.default());
                }
                Some(Hit::Nav(idx)) => {
                    set_search_focus(hwnd, false);
                    stop_recording();
                    APP.with_borrow_mut(|a| {
                        let tools = sidebar_tools(&a.installed, a.show_all);
                        a.nav = if idx == 0 { None } else { tools.get(idx - 1).copied() };
                        a.scroll = 0;
                        a.armed_reset = false;
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
                Some(Hit::ShowAll) => {
                    set_search_focus(hwnd, false);
                    stop_recording();
                    APP.with_borrow_mut(|a| {
                        a.show_all = !a.show_all;
                        if let Some(tl) = a.nav {
                            if !a.show_all && !a.installed[tool_idx(tl)] {
                                a.nav = None;
                            }
                        }
                        a.scroll = 0;
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
                Some(Hit::ResetScope) => {
                    set_search_focus(hwnd, false);
                    stop_recording();
                    let armed = APP.with_borrow_mut(|a| {
                        let was = a.armed_reset;
                        a.armed_reset = !was;
                        was
                    });
                    if armed {
                        let nav = APP.with_borrow(|a| a.nav);
                        let res = match nav {
                            Some(tl) => sc::reset_tool(tl),
                            None => sc::reset_all(),
                        };
                        let t = sc::snapshot();
                        APP.with_borrow_mut(|a| {
                            a.table = t;
                            a.status = Some(match res {
                                Ok(()) => (t!("Горячие клавиши сброшены", "Shortcuts reset to defaults", ja: "ショートカットを既定に戻しました", pt: "Atalhos restaurados para o padrão", zh: "已恢复默认快捷键", tw: "已將快速鍵重設為預設值").into(), false),
                                Err(e) => (e, true),
                            });
                        });
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
                _ => {
                    set_search_focus(hwnd, false);
                    stop_recording();
                    APP.with_borrow_mut(|a| a.armed_reset = false);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_RBUTTONUP => {
            set_search_focus(hwnd, false);
            stop_recording();
            let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            let h = APP.with_borrow(|a| {
                let s = a.dpi as f64 / 96.0;
                hit_test(a, (rc.right as f64 / s).round() as i32, (rc.bottom as f64 / s).round() as i32, (x as f64 / s).round() as i32, (y as f64 / s).round() as i32)
            });
            if let Some(Hit::Row(act)) = h {
                show_row_menu(hwnd, act, x, y);
            }
            0
        }
        WM_TIMER => {
            match wp {
                TIMER_SEARCH_ANIM => {
                    let keep = APP.with_borrow_mut(|a| {
                        let (next, keep) = step_search_anim(a.search_anim, a.search_focused, 0.11);
                        a.search_anim = next;
                        keep
                    });
                    if !keep {
                        KillTimer(hwnd, TIMER_SEARCH_ANIM);
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
                TIMER_SEARCH_CARET => {
                    let focused = APP.with_borrow_mut(|a| {
                        if a.search_focused {
                            a.search_caret_on = !a.search_caret_on;
                            true
                        } else {
                            a.search_caret_on = false;
                            false
                        }
                    });
                    if !focused {
                        KillTimer(hwnd, TIMER_SEARCH_CARET);
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
                _ => {}
            }
            0
        }
        WM_CHAR => {
            if !APP.with_borrow(accepts_search_char) {
                return 0;
            }
            let ch = char::from_u32(wp as u32);
            match ch {
                Some('\x08') => {
                    APP.with_borrow_mut(|a| { a.query.pop(); a.scroll = 0; });
                    reset_caret_blink(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
                Some('\x7F') => {
                    APP.with_borrow_mut(|a| { a.query.clear(); a.scroll = 0; });
                    reset_caret_blink(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
                Some(c) if !c.is_control() => {
                    APP.with_borrow_mut(|a| { if a.query.len() < 48 { a.query.push(c); } a.scroll = 0; });
                    reset_caret_blink(hwnd);
                    InvalidateRect(hwnd, null(), 0);
                }
                _ => {}
            }
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(act) = APP.with_borrow(|a| a.recording) {
                record_key(hwnd, act, wp as u32);
                return 0;
            }
            if msg == WM_SYSKEYDOWN {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            if wp as u32 == b'F' as u32 && sc::current_mods() == sc::MOD_CONTROL {
                set_search_focus(hwnd, true);
                return 0;
            }
            let mut rc: RECT = zeroed();
            GetClientRect(hwnd, &mut rc);
            match wp as u16 {
                VK_ESCAPE => {
                    let (focused, had_query) = APP.with_borrow_mut(|a| {
                        let focused = a.search_focused;
                        let had = !a.query.is_empty();
                        if had {
                            a.query.clear();
                            a.scroll = 0;
                        }
                        (focused, had)
                    });
                    if focused {
                        if had_query {
                            reset_caret_blink(hwnd);
                            InvalidateRect(hwnd, null(), 0);
                        } else {
                            set_search_focus(hwnd, false);
                        }
                    } else if had_query {
                        InvalidateRect(hwnd, null(), 0);
                    } else {
                        DestroyWindow(hwnd);
                    }
                    0
                }
                VK_NEXT | VK_PRIOR => {
                    let dir = if wp as u16 == VK_NEXT { 1 } else { -1 };
                    APP.with_borrow_mut(|a| {
                        let ch_log = (rc.bottom as f64 * 96.0 / a.dpi as f64).round() as i32;
                        let m = max_scroll(&visible_items(a), ch_log);
                        a.scroll = (a.scroll + dir * 220).clamp(0, m);
                    });
                    InvalidateRect(hwnd, null(), 0);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
        WM_KEYUP | WM_SYSKEYUP => {
            if let Some(act) = APP.with_borrow(|a| a.recording) {
                if wp as u32 == VK_SNAPSHOT as u32 {
                    // Windows only delivers WM_KEYUP (not WM_KEYDOWN) for PrintScreen
                    record_key(hwnd, act, VK_SNAPSHOT as u32);
                } else {
                    APP.with_borrow_mut(|a| a.rec_mods = sc::current_mods());
                    InvalidateRect(hwnd, null(), 0);
                }
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ACTIVATE if (wp & 0xFFFF) as u32 == WA_INACTIVE => {
            if APP.with_borrow(|a| a.recording.is_some()) {
                stop_recording();
                InvalidateRect(hwnd, null(), 0);
            }
            if APP.with_borrow(|a| a.search_focused) {
                set_search_focus(hwnd, false);
            }
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_SEARCH_ANIM);
            KillTimer(hwnd, TIMER_SEARCH_CARET);
            stop_recording();
            destroy_fonts();
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
