#![allow(unsafe_op_in_unsafe_fn)]
//! A Windows 11 style file-operation dialog for background jobs (copy, move, delete, packing, unpacking). It reads
//! `jobs::progress()` on a timer, shows the percentage, progress bar, speed, remaining time and current file, and has
//! Pause / Resume and Cancel buttons. It sits in the taskbar like any top-level window, opens above the foreground
//! window (new operations stack in order) and closes itself shortly after the job completes.
use super::*;
use std::{cell::{Cell, RefCell}, ptr, mem::zeroed, sync::atomic::{AtomicIsize, Ordering}, time::{Duration, Instant}};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::{
    Foundation::{HWND, LRESULT, RECT},
    Graphics::Gdi::{BeginPaint, DeleteObject, EndPaint, GetSysColorBrush, HDC, HFONT, PAINTSTRUCT, SelectObject, SetBkMode, InvalidateRect, DT_LEFT, DT_RIGHT, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DT_END_ELLIPSIS, TRANSPARENT},
    UI::{Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent}, WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
        IsWindow, KillTimer, LoadCursorW, LoadIconW, PostMessageW, RegisterClassW, SetTimer, ShowWindow, SetWindowTextW,
        SetForegroundWindow, SetWindowPos, SystemParametersInfoW, WNDCLASSW, SW_SHOW, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND,
        WM_PAINT, WM_TIMER, WM_LBUTTONDOWN, WM_MOUSEMOVE, WS_CAPTION, WS_EX_APPWINDOW,
        WS_OVERLAPPED, WS_SYSMENU, IDC_ARROW, SPI_GETWORKAREA, HWND_TOPMOST, HWND_NOTOPMOST,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOACTIVATE,
    }},
};

const CLASS: &str = "RxProgress";
const TIMER: usize = 1;
const LINGER_MS: u64 = 250; // the completed state stays this long before the window closes itself
const WM_MOUSELEAVE: u32 = 0x02A3; // not exported under the enabled features
const WM_JOB_ENDED: u32 = 0x8000 + 0x51; // posted by a job's worker when it finishes, so the dialog does not wait for its timer

#[derive(Clone)]
struct Snap {
    what: String,
    current: String,
    files: u64,
    total_files: u64,
    bytes: u64,
    total_bytes: u64,
    pct: u32,
    done: bool,
    failed: bool,
    cancelled: bool,
    paused: bool,
    speed: u64,
    eta: Option<u64>,
}

// The window handle is read from the job's worker thread too (to wake the dialog when the job ends), so it is static
// rather than thread-local.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
thread_local! {
    static SNAP: RefCell<Option<Snap>> = const { RefCell::new(None) };
    static HOVER: Cell<u8> = const { Cell::new(0) }; // 0 none, 1 Pause/Resume, 2 Cancel/Close
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static DONE_AT: Cell<Option<Instant>> = const { Cell::new(None) }; // when the job finished and the countdown to close began
}

/// Raises the dialog in front of the current foreground window. A plain SetForegroundWindow from a background process can
/// be refused by the foreground lock (the dialog would open at the bottom of the stack), so it briefly goes topmost and
/// back — that keeps the stacking order natural, newest window on top, without leaving it always-on-top.
unsafe fn bring_to_front(h: HWND) {
    SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
    SetForegroundWindow(h);
}

/// Show the dialog for a new job. Resets the completed state and brings the window to the front.
pub(super) unsafe fn show(what: &str) {
    SNAP.replace(Some(Snap { what: what.to_string(), current: String::new(), files: 0, total_files: 0, bytes: 0, total_bytes: 0, pct: 0, done: false, failed: false, cancelled: false, paused: false, speed: 0, eta: None }));
    HOVER.set(0);
    DONE_AT.set(None);
    let old = WINDOW.load(Ordering::Relaxed) as HWND;
    if !old.is_null() && IsWindow(old) != 0 {
        SetWindowTextW(old, w(what).as_ptr());
        ShowWindow(old, SW_SHOW);
        bring_to_front(old);
        InvalidateRect(old, ptr::null(), 0);
        SetTimer(old, TIMER, 120, None);
        return;
    }
    let inst = GetModuleHandleW(ptr::null());
    let cls = w(CLASS);
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: cls.as_ptr(),
        hCursor: LoadCursorW(0 as _, IDC_ARROW), hIcon: LoadIconW(inst, 1 as _),
        hbrBackground: GetSysColorBrush(1) as _, ..std::mem::zeroed()
    });
    let (ww, wh) = (ui::sc(500), ui::sc(236));
    let mut rc: RECT = zeroed();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut _ as _, 0);
    let (x, y) = ((rc.right - rc.left - ww) / 2 + rc.left, (rc.bottom - rc.top - wh) / 2 + rc.top);
    // WS_EX_APPWINDOW (not a tool window): the dialog gets its own taskbar button while the operation runs
    let hw = CreateWindowExW(WS_EX_APPWINDOW, cls.as_ptr(), w(what).as_ptr(),
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU, x, y, ww, wh, 0 as _, 0 as _, inst, ptr::null());
    if hw.is_null() { return; }
    WINDOW.store(hw as isize, Ordering::Relaxed);
    ui::dark_title(hw);
    SetTimer(hw, TIMER, 120, None);
    ShowWindow(hw, SW_SHOW);
    bring_to_front(hw);
}

/// Called from a job's worker thread when the job is over: wakes the dialog at once instead of letting it notice on its
/// next 120 ms timer tick.
pub(super) unsafe fn job_ended() {
    let h = WINDOW.load(Ordering::Relaxed) as HWND;
    if !h.is_null() {
        PostMessageW(h, WM_JOB_ENDED, 0, 0);
    }
}

/// Refresh the snapshot from the running job; when the job is gone, latch the completed state (once); the caller then
/// closes the window after a short pause.
unsafe fn tick() -> bool {
    if let Some(s) = jobs::progress() {
        let changed = SNAP.with_borrow(|old| old.as_ref().is_none_or(|o| {
            o.pct != s.pct || o.files != s.files || o.bytes != s.bytes || o.done || o.paused != s.paused
                || o.eta != s.eta || o.speed != s.speed || o.current != s.current
        }));
        SNAP.replace(Some(Snap {
            what: s.what, current: s.current, files: s.files, total_files: s.total_files, bytes: s.bytes, total_bytes: s.total_bytes,
            pct: s.pct, done: false, failed: false, cancelled: false, paused: s.paused, speed: s.speed, eta: s.eta,
        }));
        changed
    } else {
        let mut changed = false;
        let cancelled = jobs::last_cancelled();
        let last = jobs::finished();
        SNAP.with_borrow_mut(|s| {
            if let Some(snap) = s.as_mut() {
                if !snap.done {
                    if let Some(f) = last {
                        // the job's real final counts: the dialog may never have polled it while it ran
                        snap.what = f.what;
                        snap.files = f.files;
                        snap.total_files = f.total_files;
                        snap.bytes = f.bytes;
                        snap.total_bytes = f.total_bytes;
                        snap.pct = f.pct;
                    }
                    snap.done = true;
                    let failed = jobs::last_failed();
                    if cancelled { snap.cancelled = true; }
                    else if failed { snap.failed = true; } // keep the partial percentage on failure
                    else { snap.pct = 100; }
                    snap.paused = false;
                    snap.current.clear();
                    snap.eta = None;
                    snap.speed = 0;
                    changed = true;
                }
            }
        });
        changed
    }
}

struct Lay { pause: RECT, cancel: RECT }

/// Bottom-right buttons: Pause/Resume next to Cancel/Close, tight to the bottom edge so the detail lines above
/// (in particular a long "current file" name) never run under them.
fn lay(w: i32, h: i32) -> Lay {
    let pad = ui::sc(24);
    let (bw, bh) = (ui::sc(92), ui::sc(32));
    let bottom = h - ui::sc(12);
    let cancel = RECT { left: w - pad - bw, top: bottom - bh, right: w - pad, bottom };
    let pause = RECT { left: cancel.left - ui::sc(8) - bw, top: cancel.top, right: cancel.left - ui::sc(8), bottom: cancel.bottom };
    Lay { pause, cancel }
}

/// Remaining time in short units ("1 min 5 s", "30 s", "1 h 2 min"), localized.
fn fmt_duration(secs: u64) -> String {
    let s = secs.max(1);
    if s < 60 {
        tf!("{} с", "{} s", ja: "{} 秒", pt: "{} s", zh: "{} 秒", es: "{} s", de: "{} s", fr: "{} s", tr: "{} sn", tw: "{} 秒", s)
    } else if s < 3600 {
        let (m, rest) = (s / 60, s % 60);
        if rest == 0 {
            tf!("{} мин", "{} min", ja: "{} 分", pt: "{} min", zh: "{} 分钟", es: "{} min", de: "{} Min.", fr: "{} min", tr: "{} dk", tw: "{} 分鐘", m)
        } else {
            tf!("{} мин {} с", "{} min {} s", ja: "{} 分 {} 秒", pt: "{} min {} s", zh: "{} 分 {} 秒", es: "{} min {} s", de: "{} Min. {} s", fr: "{} min {} s", tr: "{} dk {} sn", tw: "{} 分 {} 秒", m, rest)
        }
    } else {
        let (hrs, m) = (s / 3600, s % 3600 / 60);
        tf!("{} ч {} мин", "{} h {} min", ja: "{} 時間 {} 分", pt: "{} h {} min", zh: "{} 小时 {} 分钟", es: "{} h {} min", de: "{} Std. {} Min.", fr: "{} h {} min", tr: "{} sa {} dk", tw: "{} 小時 {} 分鐘", hrs, m)
    }
}

fn speed_text(bps: u64) -> String {
    tf!("{} /с", "{} /s", ja: "{} /秒", pt: "{} /s", zh: "{} /秒", es: "{} /s", de: "{} /s", fr: "{} /s", tr: "{} /sn", tw: "{} /秒", super::size_text(bps))
}

fn pause_label(paused: bool) -> &'static str {
    if paused {
        t!("Продолжить", "Resume", ja: "再開", pt: "Retomar", zh: "继续", es: "Reanudar", de: "Fortsetzen", fr: "Reprendre", tr: "Sürdür", tw: "繼續")
    } else {
        t!("Пауза", "Pause", ja: "一時停止", pt: "Pausar", zh: "暂停", es: "Pausar", de: "Anhalten", fr: "Suspendre", tr: "Duraklat", tw: "暫停")
    }
}

unsafe fn draw_button(dc: HDC, r: RECT, label: &str, primary: bool, hot: bool) {
    let p = ui::pal();
    let bg = if primary {
        if hot { winrust_common::style::mix(p.accent, p.text, 0.15) } else { p.accent }
    } else if hot {
        winrust_common::style::mix(p.bg, p.text, 0.14)
    } else {
        winrust_common::style::mix(p.bg, p.text, 0.08)
    };
    ui::fill(dc, r, bg, ui::sc(16));
    let f = ui::font(14, 400, ui::ui_face()) as HFONT;
    let old = SelectObject(dc, f);
    let fg = if primary { winrust_common::style::rgb(255, 255, 255) } else { p.text };
    ui::text(dc, label, r, fg, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
    SelectObject(dc, old);
    DeleteObject(f as _);
}

unsafe fn paint(hw: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(hw, &mut ps);
    let mut rc: RECT = zeroed();
    GetClientRect(hw, &mut rc);
    let p = ui::pal();
    ui::fill(dc, rc, p.bg, 0);
    let (f_head, f_body, f_small) = (ui::font(17, 600, ui::ui_face()) as HFONT, ui::font(13, 400, ui::ui_face()) as HFONT, ui::font(12, 400, ui::ui_face()) as HFONT);
    let snap = SNAP.with_borrow(|s| s.clone()).unwrap_or(Snap {
        what: t!("Выполнение операции", "Working…", ja: "処理中…", pt: "Trabalhando…", zh: "正在执行操作…", es: "Trabajando…", de: "Arbeiten…", fr: "Opération en cours…", tr: "Çalışılıyor…", tw: "正在執行操作…").to_string(),
        current: String::new(), files: 0, total_files: 0, bytes: 0, total_bytes: 0, pct: 0, done: false, failed: false, cancelled: false, paused: false, speed: 0, eta: None,
    });
    let pad = ui::sc(24);
    let top = ui::sc(10);
    // Heading (operation name) and the big percentage at the right, like Windows 11's file dialog.
    let ofh = SelectObject(dc, f_head);
    let title = if snap.done && snap.cancelled {
        t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消").to_string()
    } else if snap.done && snap.failed {
        t!("Не удалось", "Failed", ja: "失敗", pt: "Falhou", zh: "失败", es: "Falló", de: "Fehlgeschlagen", fr: "Échec", tr: "Başarısız", tw: "失敗").to_string()
    } else if snap.done {
        t!("Готово", "Completed", ja: "完了", pt: "Concluído", zh: "已完成", es: "Completado", de: "Abgeschlossen", fr: "Terminé", tr: "Tamamlandı", tw: "已完成").to_string()
    } else {
        snap.what.clone()
    };
    SetBkMode(dc, TRANSPARENT as i32);
    ui::text(dc, &title, RECT { left: pad, top, right: rc.right - pad - ui::sc(84), bottom: top + ui::sc(28) }, p.text, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
    let pct_txt = format!("{}%", snap.pct);
    ui::text(dc, &pct_txt, RECT { left: rc.right - pad - ui::sc(120), top, right: rc.right - pad, bottom: top + ui::sc(28) }, p.accent, DT_RIGHT | DT_SINGLELINE | DT_VCENTER);
    SelectObject(dc, ofh);
    DeleteObject(f_head as _);

    // Progress bar: rounded track with an accent fill (dimmed while paused).
    let bar_top = top + ui::sc(38);
    let bar = RECT { left: pad, top: bar_top, right: rc.right - pad, bottom: bar_top + ui::sc(8) };
    ui::fill(dc, bar, winrust_common::style::mix(p.bg, p.text, 0.14), ui::sc(4));
    let w = (bar.right - bar.left) * snap.pct as i32 / 100;
    if w > 0 {
        let fill = if snap.paused || snap.cancelled { winrust_common::style::mix(p.accent, p.bg, 0.45) } else { p.accent };
        ui::fill(dc, RECT { left: bar.left, top: bar.top, right: bar.left + w.max(ui::sc(8)), bottom: bar.bottom }, fill, ui::sc(4));
    }

    // Remaining time on the left, transfer speed on the right.
    let status_top = bar_top + ui::sc(16);
    SelectObject(dc, f_body);
    let eta_lbl = if snap.done {
        String::new()
    } else if snap.paused {
        t!("Приостановлено", "Paused", ja: "一時停止中", pt: "Pausado", zh: "已暂停", es: "En pausa", de: "Angehalten", fr: "En pause", tr: "Duraklatıldı", tw: "已暫停").to_string()
    } else if let Some(secs) = snap.eta {
        tf!("Осталось примерно: {}", "About {} remaining", ja: "残り約 {}", pt: "Cerca de {} restante", zh: "剩余时间：约 {}", es: "Quedan aprox. {}", de: "Noch etwa {}", fr: "Environ {} restant", tr: "Yaklaşık {} kaldı", tw: "剩餘時間：約 {}", fmt_duration(secs))
    } else {
        t!("Расчёт оставшегося времени…", "Calculating remaining time…", ja: "残り時間を計算しています…", pt: "Calculando tempo restante…", zh: "正在计算剩余时间…", es: "Calculando el tiempo restante…", de: "Verbleibende Zeit wird berechnet…", fr: "Calcul du temps restant…", tr: "Kalan süre hesaplanıyor…", tw: "正在計算剩餘時間…").to_string()
    };
    let eta_color = if snap.paused { p.accent } else { p.dim };
    ui::text(dc, &eta_lbl, RECT { left: pad, top: status_top, right: rc.right - pad - ui::sc(160), bottom: status_top + ui::sc(22) }, eta_color, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
    if !snap.done && !snap.paused && snap.speed > 0 {
        let spd = speed_text(snap.speed);
        ui::text(dc, &spd, RECT { left: rc.right - pad - ui::sc(170), top: status_top, right: rc.right - pad, bottom: status_top + ui::sc(22) }, p.dim, DT_RIGHT | DT_SINGLELINE | DT_VCENTER);
    }

    // Detail lines: files, bytes, current file — one row each, in flow, well above the buttons.
    SelectObject(dc, f_small);
    let mut dy = status_top + ui::sc(22);
    if snap.total_files > 0 {
        let line1 = tf!("файлов: {} из {}", "{} of {} files", ja: "{} / {} ファイル", pt: "{} de {} arquivos", zh: "第 {} 个文件，共 {} 个", es: "{} de {} archivos", de: "{} von {} Dateien", fr: "{} sur {} fichiers", tr: "{} / {} dosya", tw: "第 {} 個檔案，共 {} 個", snap.files, snap.total_files);
        ui::text(dc, &line1, RECT { left: pad, top: dy, right: rc.right - pad, bottom: dy + ui::sc(18) }, p.dim, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
        dy += ui::sc(18);
    }
    if snap.total_bytes > 0 {
        let line2 = format!("{} / {}", super::size_text(snap.bytes), super::size_text(snap.total_bytes));
        ui::text(dc, &line2, RECT { left: pad, top: dy, right: rc.right - pad, bottom: dy + ui::sc(18) }, p.dim, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
        dy += ui::sc(18);
    }
    if !snap.done && !snap.current.is_empty() {
        let cur = tf!("Текущий файл: {}", "Current file: {}", ja: "現在のファイル: {}", pt: "Arquivo atual: {}", zh: "当前文件：{}", es: "Archivo actual: {}", de: "Aktuelle Datei: {}", fr: "Fichier actuel : {}", tr: "Geçerli dosya: {}", tw: "目前檔案：{}", snap.current);
        ui::text(dc, &cur, RECT { left: pad, top: dy, right: rc.right - pad, bottom: dy + ui::sc(20) }, p.dim, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
    }

    // Buttons: Pause/Resume (running) and Cancel/Close.
    let l = lay(rc.right, rc.bottom);
    let hot = HOVER.get();
    if !snap.done {
        draw_button(dc, l.pause, pause_label(snap.paused), false, hot == 1);
    }
    let close_label = if snap.done {
        t!("Закрыть", "Close", ja: "閉じる", pt: "Fechar", zh: "关闭", es: "Cerrar", de: "Schließen", fr: "Fermer", tr: "Kapat", tw: "關閉")
    } else {
        t!("Отмена", "Cancel", ja: "キャンセル", pt: "Cancelar", zh: "取消", es: "Cancelar", de: "Abbrechen", fr: "Annuler", tr: "İptal", tw: "取消")
    };
    draw_button(dc, l.cancel, close_label, true, hot == 2);

    SelectObject(dc, f_body);
    DeleteObject(f_body as _);
    DeleteObject(f_small as _);
    EndPaint(hw, &ps);
}

/// Refreshes the dialog from the job: repaints when anything changed, and once the job is over closes the window when
/// the short completed state has been shown (a one-shot timer wakes it at that moment instead of polling).
unsafe fn refresh(hw: HWND) {
    if tick() {
        InvalidateRect(hw, ptr::null(), 0);
    }
    if SNAP.with_borrow(|s| s.as_ref().is_some_and(|s| s.done)) {
        let since = match DONE_AT.get() {
            Some(t) => t,
            None => {
                let t = Instant::now();
                DONE_AT.set(Some(t));
                t
            }
        };
        let linger = Duration::from_millis(LINGER_MS);
        let elapsed = since.elapsed();
        if elapsed >= linger {
            DestroyWindow(hw);
        } else {
            SetTimer(hw, TIMER, (linger - elapsed).as_millis().max(1) as u32, None);
        }
    }
}

unsafe extern "system" fn proc(hw: HWND, msg: u32, wp: usize, lp: isize) -> LRESULT {
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    match msg {
        WM_PAINT => { paint(hw); 0 },
        WM_ERASEBKGND => 1,
        WM_TIMER | WM_JOB_ENDED => { refresh(hw); 0 },
        WM_MOUSEMOVE => {
            let mut rc: RECT = zeroed();
            GetClientRect(hw, &mut rc);
            let l = lay(rc.right, rc.bottom);
            let done = SNAP.with_borrow(|s| s.as_ref().is_some_and(|s| s.done));
            let hit = if inside(&l.cancel) { 2 } else if !done && inside(&l.pause) { 1 } else { 0 };
            if HOVER.replace(hit) != hit {
                InvalidateRect(hw, ptr::null(), 0);
            }
            if !TRACKING.replace(true) {
                TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hw, dwHoverTime: 0 });
            }
            0
        }
        WM_MOUSELEAVE => {
            TRACKING.set(false);
            if HOVER.replace(0) != 0 { InvalidateRect(hw, ptr::null(), 0); }
            0
        }
        WM_LBUTTONDOWN => {
            let mut rc: RECT = zeroed();
            GetClientRect(hw, &mut rc);
            let l = lay(rc.right, rc.bottom);
            let done = SNAP.with_borrow(|s| s.as_ref().is_some_and(|s| s.done));
            if inside(&l.cancel) {
                if done {
                    DestroyWindow(hw);
                } else {
                    jobs::cancel();
                }
            } else if !done && inside(&l.pause) {
                jobs::toggle_pause();
                InvalidateRect(hw, ptr::null(), 0);
            }
            0
        }
        WM_CLOSE => {
            let done = SNAP.with_borrow(|s| s.as_ref().is_some_and(|s| s.done));
            if !done { jobs::cancel(); }
            DestroyWindow(hw);
            0
        }
        WM_DESTROY => {
            KillTimer(hw, TIMER);
            WINDOW.store(0, Ordering::Relaxed);
            SNAP.replace(None);
            DONE_AT.set(None);
            0
        }
        _ => DefWindowProcW(hw, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_time_formats_in_short_units() {
        let text = fmt_duration(75);
        assert!(text.contains("1") && text.contains("15"), "{text}");
        assert!(!fmt_duration(5).is_empty());
        assert!(!fmt_duration(3725).is_empty());
    }
}
