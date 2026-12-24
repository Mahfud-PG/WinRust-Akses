//! Screen recording: a region of the screen into an MP4 file. `start` opens a frame around the region and a small window
//! with the time and Stop, both left out of the picture; a second thread copies the screen and hands it to `mp4`.
//! Nothing here touches the bar's thread: it only gets SNIP 7 when the file is there (`rec_notice`).
use super::*;
use std::{path::Path, sync::atomic::AtomicI64, time::{Duration, Instant}};
use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext};

mod gpu;
mod mp4;
pub(crate) mod plan;
mod sound;
use plan::Rt;

/// A finished recording: its file, and why it ended when nobody stopped it.
pub(crate) type Film = (String, Option<String>);

/// How the last recording ended (taken by `rec_notice`).
pub(crate) static DONE: Mutex<Option<Result<Film, String>>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static TIME: AtomicI64 = AtomicI64::new(0); // length so far, 100 ns
const OVER: u32 = WM_APP + 1; // to the small window: the file is written

pub(crate) fn running() -> bool {
    RUNNING.load(Relaxed)
}

pub(crate) fn stop() {
    STOP.store(true, Relaxed);
}

/// The bar is closing: end the recording and give the file a moment to be written.
pub(crate) fn finish() {
    stop();
    for _ in 0..80 {
        if !running() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Records `r` (physical screen pixels) until `stop`.
pub(crate) fn start(r: Rt, sound: bool) {
    if RUNNING.swap(true, Relaxed) {
        return;
    }
    STOP.store(false, Relaxed);
    TIME.store(0, Relaxed);
    thread::spawn(move || {
        let result = unsafe { session(r, sound) };
        if let Ok(mut d) = DONE.lock() {
            *d = Some(result);
        }
        RUNNING.store(false, Relaxed);
        unsafe { PostMessageW(BAR.load(Relaxed) as HWND, SNIP, 7, 0) };
    });
}

/// Videos\Screen Recordings, where Windows' own recorder puts them.
fn new_file() -> Result<PathBuf, String> {
    let dir = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(r"Videos\Screen Recordings");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut t: SYSTEMTIME = unsafe { zeroed() };
    unsafe { GetLocalTime(&mut t) };
    let stem = shotcfg::file_name("Recording %Y-%m-%d %H-%M-%S", [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond], "");
    (1..).map(|n| dir.join(if n == 1 { format!("{stem}.mp4") } else { format!("{stem} ({n}).mp4") })).find(|p| !p.exists()).ok_or_else(String::new)
}

unsafe fn session(r: Rt, sound: bool) -> Result<Film, String> {
    SetThreadDpiAwarenessContext(-4isize as _);
    let path = new_file()?;
    let (ring, pill) = windows(r);
    if pill.is_null() {
        return Err("CreateWindowEx".into()); // nothing to stop it with
    }
    let (file, to) = (path.clone(), pill as isize);
    let worker = thread::spawn(move || {
        let result = capture(r, sound, &file, &STOP, true);
        PostMessageW(to as HWND, OVER, 0, 0);
        result
    });
    let mut m: MSG = zeroed();
    while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
        TranslateMessage(&m);
        DispatchMessageW(&m);
    }
    stop();
    if !ring.is_null() {
        DestroyWindow(ring);
    }
    let why = worker.join().unwrap_or_else(|_| Err(String::new()))?;
    Ok((path.to_string_lossy().into_owned(), why))
}

// ---------- the picture ----------

/// The mouse pointer: no copy of the screen has it, so it is drawn on top.
struct Pointer {
    r: Rt,
    known: (HCURSOR, i32, i32), // the last one and its hot spot
}

impl Pointer {
    fn new(r: Rt) -> Pointer {
        Pointer { r, known: (null_mut(), 0, 0) }
    }

    /// The pointer and where its picture begins in the region. None while it is hidden or elsewhere.
    unsafe fn now(&mut self) -> Option<(windows::Win32::UI::WindowsAndMessaging::HCURSOR, i32, i32)> {
        let mut c: CURSORINFO = zeroed();
        c.cbSize = size_of::<CURSORINFO>() as u32;
        if GetCursorInfo(&mut c) == 0 || c.flags != CURSOR_SHOWING || c.hCursor.is_null() {
            return None;
        }
        if self.known.0 != c.hCursor {
            let mut i: ICONINFO = zeroed();
            if GetIconInfo(c.hCursor, &mut i) == 0 {
                return None;
            }
            DeleteObject(i.hbmMask);
            DeleteObject(i.hbmColor);
            self.known = (c.hCursor, i.xHotspot as i32, i.yHotspot as i32);
        }
        let (x, y) = (c.ptScreenPos.x - self.r.0 - self.known.1, c.ptScreenPos.y - self.r.1 - self.known.2);
        let near = x > -256 && y > -256 && x < self.r.2 - self.r.0 && y < self.r.3 - self.r.1;
        near.then_some((windows::Win32::UI::WindowsAndMessaging::HCURSOR(c.hCursor), x, y))
    }
}

/// The screen copied into memory through GDI. Works everywhere, also across monitors, but slowly on a large one.
struct Screen {
    r: Rt,
    size: (i32, i32),
    dc: HDC,
    old: HGDIOBJ,
    bmp: HBITMAP,
    bits: *mut u8,
}

impl Screen {
    unsafe fn new(r: Rt, size: (i32, i32)) -> Option<Screen> {
        let scr = GetDC(null_mut());
        let dc = CreateCompatibleDC(scr);
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size.0, biHeight: -size.1, biPlanes: 1, biBitCount: 32, ..zeroed() };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(scr, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        ReleaseDC(null_mut(), scr);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bmp);
        SetStretchBltMode(dc, COLORONCOLOR as _); // the smooth one takes far too long for a video
        Some(Screen { r, size, dc, old, bmp, bits: bits.cast() })
    }

    /// The region as it is now. When the screen cannot be copied (locked, an admin prompt) the last picture stays.
    unsafe fn grab(&mut self, pointer: &mut Pointer) -> &[u8] {
        let ((l, t, r, b), (w, h)) = (self.r, self.size);
        let scr = GetDC(null_mut());
        if w == (r - l) & !1 && h == (b - t) & !1 {
            BitBlt(self.dc, 0, 0, w, h, scr, l, t, SRCCOPY);
        } else {
            StretchBlt(self.dc, 0, 0, w, h, scr, l, t, r - l, b - t, SRCCOPY);
        }
        ReleaseDC(null_mut(), scr);
        if let Some((cursor, x, y)) = pointer.now() {
            DrawIconEx(self.dc, x * w / (r - l), y * h / (b - t), cursor.0, 0, 0, 0, null_mut(), DI_NORMAL);
        }
        GdiFlush();
        std::slice::from_raw_parts(self.bits, w as usize * h as usize * 4)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

// ---------- the recording ----------

/// The pictures: from the graphics card where that works, else through GDI.
enum Source {
    Gpu(gpu::Gpu),
    Gdi(Screen),
}

impl Source {
    unsafe fn send(&mut self, out: &mp4::Mp4, pointer: &mut Pointer, n: i64) -> windows::core::Result<()> {
        match self {
            Source::Gpu(g) => out.frame_on_gpu(&g.grab(pointer.now())?, n),
            Source::Gdi(s) => out.frame(s.grab(pointer), n),
        }
    }
}

/// Opens the file and puts the first picture in. The graphics card first; a driver that refuses says so by then.
unsafe fn open<'a>(mf: &'a mp4::Mf, r: Rt, sound: bool, path: &Path, gpu: bool) -> Result<(Source, mp4::Mp4<'a>), String> {
    let (w, h) = plan::video_size(r.2 - r.0, r.3 - r.1);
    let first = |mut s: Source, out: mp4::Mp4<'a>| s.send(&out, &mut Pointer::new(r), 0).map(|()| (s, out));
    if gpu {
        if let Some(g) = gpu::Gpu::open(mf, r, (w, h)) {
            let out = mp4::Mp4::create(mf, path, w, h, sound, Some(&g.manager));
            if let Ok(opened) = out.and_then(|out| first(Source::Gpu(g), out)) {
                return Ok(opened);
            }
        }
    }
    let screen = Screen::new(r, (w, h)).ok_or("CreateDIBSection")?;
    let out = mp4::Mp4::create(mf, path, w, h, sound, None).map_err(|e| e.message())?;
    first(Source::Gdi(screen), out).map_err(|e| e.message())
}

/// Records until `until` is set. Ok: the file plays; with a reason in it when the recording broke off by itself (the disk
/// is full). A file that could not be finished is removed.
unsafe fn capture(r: Rt, sound: bool, path: &Path, until: &AtomicBool, gpu: bool) -> Result<Option<String>, String> {
    SetThreadDpiAwarenessContext(-4isize as _);
    let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED); // ends with the thread
    let Some(mf) = mp4::Mf::load() else {
        return Err(t!("В этой Windows нет Media Foundation: установите Media Feature Pack", "This Windows has no Media Foundation: install the Media Feature Pack", ja: "この Windows には Media Foundation がありません。Media Feature Pack をインストールしてください", pt: "Este Windows não tem o Media Foundation: instale o Media Feature Pack", zh: "此 Windows 缺少 Media Foundation：请安装媒体功能包", tw: "此 Windows 缺少 Media Foundation：請安裝媒體功能套件").into());
    };
    let result = open(&mf, r, sound, path, gpu).and_then(|(mut source, out)| {
        #[cfg(test)]
        tests::ON_GPU.store(matches!(source, Source::Gpu(_)), Relaxed);
        let recorded = record(&mut source, &out, r, sound, until);
        let closed = out.finish();
        match (recorded, closed) {
            (Err(why), Err(_)) | (Ok(()), Err(why)) => Err(why.message()),
            (recorded, Ok(())) => Ok(recorded.err().map(|e| e.message())),
        }
    });
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

unsafe fn record(source: &mut Source, out: &mp4::Mp4, r: Rt, sound: bool, until: &AtomicBool) -> windows::core::Result<()> {
    let mut pointer = Pointer::new(r);
    let mut device = if sound { sound::Loopback::open() } else { None };
    let mut tried = Instant::now();
    let (begin, mut clock) = (Instant::now(), plan::Clock::default());
    let (mut last, mut written, mut pcm) = (0i64, 0i64, Vec::new());
    while !until.load(Relaxed) {
        let round = Instant::now();
        let now = clock.tick(((round - begin).as_nanos() / 100) as i64);
        TIME.store(now, Relaxed);
        let n = now * plan::FPS / 10_000_000;
        if n > last {
            source.send(out, &mut pointer, n)?;
            last = n;
        }
        if sound {
            if device.as_ref().is_some_and(|d| !d.read(&mut pcm)) {
                device = None; // another output now: open that one
            }
            if device.is_none() && tried.elapsed() > Duration::from_secs(1) {
                tried = Instant::now();
                device = sound::Loopback::open();
            }
            let hole = plan::silence(now, written + pcm.len() as i64 / 4);
            pcm.resize(pcm.len() + hole as usize * 4, 0);
            if !pcm.is_empty() {
                out.sound(&pcm, written)?;
                written += pcm.len() as i64 / 4;
                pcm.clear();
            }
        }
        // +1: just past the next picture's time, not just before it
        let next = (last + 1) * 10_000_000 / plan::FPS + 1 - now;
        thread::sleep(Duration::from_nanos(next.max(0) as u64 * 100).saturating_sub(round.elapsed()));
    }
    Ok(())
}

// ---------- the frame and the small window ----------

#[derive(Clone, Copy)]
struct Pill {
    dpi: i32,
    stop: RECT,
    hot: bool,
}

thread_local! {
    static PILL: Cell<Pill> = const { Cell::new(Pill { dpi: 96, stop: RECT { left: 0, top: 0, right: 0, bottom: 0 }, hot: false }) };
}

pub(crate) fn stop_text() -> &'static str {
    t!("Стоп", "Stop", ja: "停止", pt: "Parar", zh: "停止", cs: "Zastavit", es: "Detener", de: "Stopp", fr: "Arrêter", tr: "Durdur", tw: "停止", ko: "중지")
}

unsafe fn font(dpi: i32) -> HFONT {
    CreateFontW(-13 * dpi / 96, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, wide(ui_face()).as_ptr())
}

/// The frame (none around a whole monitor: there is no room for it) and the small window, both invisible to the recording.
unsafe fn windows(r: Rt) -> (HWND, HWND) {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    let mon = MonitorFromRect(&RECT { left: r.0, top: r.1, right: r.2, bottom: r.3 }, MONITOR_DEFAULTTONEAREST);
    GetMonitorInfoW(mon, &mut mi);
    let (m, work) = (mi.rcMonitor, mi.rcWork);
    let (mut dpi, mut dy) = (96u32, 96u32);
    GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
    let dpi = dpi.max(96) as i32;
    let px = |v: i32| v * dpi / 96;

    let hi = GetModuleHandleW(null());
    let (ring_cls, pill_cls) = (wide("WinRustRecFrame"), wide("WinRustRec"));
    let mut wc: WNDCLASSW = zeroed();
    wc.hInstance = hi;
    wc.lpfnWndProc = Some(DefWindowProcW);
    wc.hbrBackground = CreateSolidBrush(BAD);
    wc.lpszClassName = ring_cls.as_ptr();
    if RegisterClassW(&wc) == 0 {
        DeleteObject(wc.hbrBackground); // the class is there since the last recording, with its own brush
    }
    wc.lpfnWndProc = Some(pill_proc);
    wc.hbrBackground = null_mut();
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    wc.lpszClassName = pill_cls.as_ptr();
    RegisterClassW(&wc);

    let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let mut ring = null_mut();
    if r != (m.left, m.top, m.right, m.bottom) {
        let b = px(2).max(2);
        let (w, h) = (r.2 - r.0 + 2 * b, r.3 - r.1 + 2 * b);
        ring = CreateWindowExW(ex | WS_EX_LAYERED | WS_EX_TRANSPARENT, ring_cls.as_ptr(), null(), WS_POPUP, r.0 - b, r.1 - b, w, h, null_mut(), null_mut(), hi, null());
        if !ring.is_null() {
            let (all, hole) = (CreateRectRgn(0, 0, w, h), CreateRectRgn(b, b, w - b, h - b));
            CombineRgn(all, all, hole, RGN_DIFF);
            DeleteObject(hole);
            SetWindowRgn(ring, all, 0); // the window owns the region from here on
            SetLayeredWindowAttributes(ring, 0, 255, LWA_ALPHA);
            SetWindowDisplayAffinity(ring, WDA_EXCLUDEFROMCAPTURE);
            ShowWindow(ring, SW_SHOWNOACTIVATE);
        }
    }

    // [ dot  0:00  (square Stop) ]
    let scr = GetDC(null_mut());
    let f = font(dpi);
    let old = SelectObject(scr, f);
    let (text, mut s) = (wide(stop_text()), SIZE { cx: 0, cy: 0 });
    GetTextExtentPoint32W(scr, text.as_ptr(), text.len() as i32 - 1, &mut s);
    SelectObject(scr, old);
    DeleteObject(f);
    ReleaseDC(null_mut(), scr);
    let (h, button) = (px(40), px(12 + 10 + 8 + 12) + s.cx);
    let w = px(14 + 10 + 8 + 56 + 8) + button + px(6);
    PILL.set(Pill { dpi, stop: RECT { left: w - px(6) - button, top: px(6), right: w - px(6), bottom: h - px(6) }, hot: false });
    let (x, y) = plan::pill_at(r, (work.left, work.top, work.right, work.bottom), w, h, px(12));
    let pill = CreateWindowExW(ex, pill_cls.as_ptr(), null(), WS_POPUP, x, y, w, h, null_mut(), null_mut(), hi, null());
    if !pill.is_null() {
        let round: i32 = if style().square() { 1 } else { 2 };
        DwmSetWindowAttribute(pill, 33, &round as *const _ as *const _, 4); // DWMWA_WINDOW_CORNER_PREFERENCE (Windows 11)
        SetWindowDisplayAffinity(pill, WDA_EXCLUDEFROMCAPTURE);
        ShowWindow(pill, SW_SHOWNOACTIVATE);
        SetTimer(pill, 1, 250, None);
    }
    (ring, pill)
}

unsafe fn paint_pill(hw: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let wdc = BeginPaint(hw, &mut ps);
    let mut c: RECT = zeroed();
    GetClientRect(hw, &mut c);
    let (dc, bmp) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, c.right, c.bottom));
    let old = SelectObject(dc, bmp);
    draw_pill(dc, c, PILL.get(), TIME.load(Relaxed), STOP.load(Relaxed));
    BitBlt(wdc, 0, 0, c.right, c.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    EndPaint(hw, &ps);
}

unsafe fn draw_pill(dc: HDC, c: RECT, pill: Pill, time: i64, saving: bool) {
    let px = |v: i32| v * pill.dpi / 96;
    let p = pal();
    let bg = CreateSolidBrush(p.bg);
    FillRect(dc, &c, bg);
    DeleteObject(bg);
    let f = font(pill.dpi);
    let of = SelectObject(dc, f);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, p.text);
    let one = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
    if saving || time == 0 {
        let s = if !saving { t!("Запуск…", "Starting…", ja: "開始中…", pt: "Iniciando…", zh: "正在启动…", cs: "Spouštění…", es: "Iniciando…", de: "Startet…", fr: "Démarrage…", tr: "Başlatılıyor…", tw: "正在啟動…", ko: "시작 중…") } else { t!("Сохранение…", "Saving…", ja: "保存中…", pt: "Salvando…", zh: "正在保存…", cs: "Ukládání…", es: "Guardando…", de: "Wird gespeichert…", fr: "Enregistrement…", tr: "Kaydediliyor…", tw: "正在儲存…", ko: "저장 중…") };
        let mut tr = c;
        DrawTextW(dc, wide(s).as_ptr(), -1, &mut tr, one | DT_CENTER);
    } else {
        let d = px(10) as f32;
        mac::fill_round(dc, px(14) as f32, (c.bottom as f32 - d) / 2.0, d, d, d / 2.0, BAD, 1.0);
        let mut tr = RECT { left: px(14 + 10 + 8), top: 0, right: pill.stop.left - px(4), bottom: c.bottom };
        DrawTextW(dc, wide(&plan::time_text((time / 10_000_000) as u64)).as_ptr(), -1, &mut tr, one);
        let b = pill.stop;
        let rad = if style().square() { 0 } else { px(6) };
        mac::fill_round(dc, b.left as f32, b.top as f32, (b.right - b.left) as f32, (b.bottom - b.top) as f32, rad as f32, if pill.hot { p.active } else { p.hover }, 1.0);
        let q = px(10);
        let top = (c.bottom - q) / 2;
        let square = CreateSolidBrush(BAD);
        FillRect(dc, &RECT { left: b.left + px(12), top, right: b.left + px(12) + q, bottom: top + q }, square);
        DeleteObject(square);
        let mut tr = RECT { left: b.left + px(12 + 8) + q, top: b.top, right: b.right, bottom: b.bottom };
        DrawTextW(dc, wide(stop_text()).as_ptr(), -1, &mut tr, one);
    }
    SelectObject(dc, of);
    DeleteObject(f);
}

/// Is the screen point in lParam on Stop?
unsafe fn on_stop(hw: HWND, lp: LPARAM) -> bool {
    let mut w: RECT = zeroed();
    GetWindowRect(hw, &mut w);
    let (x, y) = ((lp & 0xffff) as i16 as i32 - w.left, (lp >> 16 & 0xffff) as i16 as i32 - w.top);
    let s = PILL.get().stop;
    x >= s.left && x < s.right && y >= s.top && y < s.bottom
}

unsafe fn set_hot(hw: HWND, hot: bool) {
    let pill = PILL.get();
    if pill.hot != hot {
        PILL.set(Pill { hot, ..pill });
        InvalidateRect(hw, null(), 0);
    }
}

unsafe extern "system" fn pill_proc(hw: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => paint_pill(hw),
        WM_TIMER => {
            InvalidateRect(hw, null(), 0);
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        // the rest of the window moves it
        WM_NCHITTEST => return if on_stop(hw, lp) { HTCLIENT as LRESULT } else { HTCAPTION as LRESULT },
        WM_MOUSEMOVE => {
            set_hot(hw, true);
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hw, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
        }
        WM_MOUSELEAVE => set_hot(hw, false),
        WM_LBUTTONUP => {
            stop();
            InvalidateRect(hw, null(), 0);
        }
        OVER => {
            DestroyWindow(hw);
        }
        WM_ENDSESSION if wp != 0 => {
            // signing out: Windows waits only for this answer, so the file has to be written before it
            stop();
            let mut m: MSG = zeroed();
            for _ in 0..80 {
                if PeekMessageW(&mut m, hw, OVER, OVER, PM_REMOVE) != 0 {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            DestroyWindow(hw);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hw, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) static ON_GPU: AtomicBool = AtomicBool::new(false); // which way the last recording went

    /// Records a window of its own for `secs` and reads the file back. The window has a red, a green, a blue and a white
    /// quarter and a black bar that moves; the small window with the time lies over it and must not be in the picture.
    /// Needs a desktop and shows something on it, so it is not part of the check:
    /// `cargo test -p topbar --bin topbar recording_ -- --ignored --test-threads 1`
    unsafe fn record_a_window(name: &str, gpu: bool, secs: f32) {
        let path = std::env::temp_dir().join(format!("winrust-{name}.mp4"));
        SetThreadDpiAwarenessContext(-4isize as _);
        let (x, y, w, h) = (80, 80, 643, 361); // odd on purpose
        let hw = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, wide("STATIC").as_ptr(), null(), WS_POPUP | WS_VISIBLE, x, y, w, h, null_mut(), null_mut(), null_mut(), null());
        let begin = Instant::now();
        let draw = || {
            let mut m: MSG = zeroed();
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&m);
            }
            let dc = GetDC(hw);
            let at = (begin.elapsed().as_millis() as i32 / 10) % w;
            for (i, c) in [rgb(255, 0, 0), rgb(0, 255, 0), rgb(0, 0, 255), rgb(255, 255, 255)].into_iter().enumerate() {
                let (l, t) = (i as i32 % 2 * w / 2, i as i32 / 2 * h / 2);
                let br = CreateSolidBrush(c);
                FillRect(dc, &RECT { left: l, top: t, right: l + w / 2 + 1, bottom: t + h / 2 + 1 }, br);
                DeleteObject(br);
            }
            FillRect(dc, &RECT { left: at, top: 0, right: at + 8, bottom: h }, GetStockObject(BLACK_BRUSH));
            ReleaseDC(hw, dc);
            thread::sleep(Duration::from_millis(15));
        };
        for _ in 0..10 {
            draw();
        }
        let (ring, pill) = windows((x, y, x + w, y + h));
        SetWindowPos(pill, HWND_TOPMOST, x + 350, y + 200, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        TIME.store(0, Relaxed);
        let until: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let file = path.clone();
        let asked = Instant::now();
        let worker = thread::spawn(move || capture((x, y, x + w, y + h), true, &file, until, gpu));
        while TIME.load(Relaxed) == 0 && asked.elapsed() < Duration::from_secs(20) && !worker.is_finished() {
            draw();
        }
        let opened = asked.elapsed();
        while (TIME.load(Relaxed) as f32) < secs * 1e7 && !worker.is_finished() {
            draw();
        }
        until.store(true, Relaxed);
        let result = worker.join().unwrap();
        for w in [pill, ring, hw] {
            DestroyWindow(w);
        }
        assert_eq!(result, Ok(None));
        assert_eq!(ON_GPU.load(Relaxed), gpu, "the other way was taken (is the computer locked?)");

        let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        let mf = mp4::Mf::load().unwrap();
        let film = mp4::play(&mf, &path, (secs * 0.5e7) as i64).unwrap();
        println!("{name}: opened in {opened:?}, {} pictures, ends at {} ms, {} sound frames, {} bytes", film.frames, film.end / 10_000, film.sound, std::fs::metadata(&path).unwrap().len());
        assert_eq!(film.size, (642, 360));
        assert!((film.end as f32 / 1e7 - secs).abs() < 0.2, "as long as it was recorded");
        assert!(film.frames as f32 > secs * 27.0, "{} pictures in {secs} s", film.frames);
        assert!((film.sound as f32 / 48_000.0 - secs).abs() < 0.3, "sound as long as the picture");
        // of 9 points in each quarter most have its colour (the moving bar and the real pointer may cover some)
        for (q, want) in QUARTERS.into_iter().enumerate() {
            let good = (0..9).filter(|i| {
                let (px, py) = (q % 2 * 321 + 60 + i % 3 * 90, q / 2 * 180 + 40 + i / 3 * 50);
                let at = (py * 642 + px) * 4;
                (0..3).all(|c| (film.px[at + c] as i32 - want[c]).abs() < 24)
            });
            let good = good.count();
            assert!(good >= 5, "{name}: quarter {q}: {good} of 9 points have the colour {want:?}");
        }
        let _ = std::fs::remove_file(&path);
    }

    const QUARTERS: [[i32; 3]; 4] = [[0, 0, 255], [0, 255, 0], [255, 0, 0], [255, 255, 255]]; // BGR

    /// Pictures made in memory keep their colours and their way up, on both ways into the encoder. Nothing is shown, but
    /// it needs Windows' encoders, which a build server may lack.
    #[test]
    #[ignore]
    fn recording_keeps_the_colours() {
        unsafe {
            SetThreadDpiAwarenessContext(-4isize as _);
            let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            let mf = mp4::Mf::load().unwrap();
            for (w, h, on_gpu) in [(642usize, 360usize, false), (642, 360, true), (1282, 720, false), (1282, 720, true)] {
                let px: Vec<u8> = (0..w * h).flat_map(|i| { let q = QUARTERS[i / w * 2 / h * 2 + i % w * 2 / w]; [q[0] as u8, q[1] as u8, q[2] as u8, 255] }).collect();
                let path = std::env::temp_dir().join(format!("winrust-colours-{h}-{on_gpu}.mp4"));
                let gpu = on_gpu.then(|| gpu::Gpu::prepare(&mf, (0, 0, w as i32, h as i32), (w as i32, h as i32)).expect("Direct3D 11"));
                let out = mp4::Mp4::create(&mf, &path, w as i32, h as i32, false, gpu.as_ref().map(|g| &g.manager)).unwrap();
                for n in 0..30 {
                    match &gpu {
                        Some(g) => out.frame_on_gpu(&g.upload(&px).unwrap(), n).unwrap(),
                        None => out.frame(&px, n).unwrap(),
                    }
                }
                out.finish().unwrap();
                let film = mp4::play(&mf, &path, 5_000_000).unwrap();
                let _ = std::fs::remove_file(&path);
                assert_eq!((film.size, film.frames), ((w, h), 30));
                // everywhere but close to the borders between the colours: rows read at a wrong width would come out slanted
                for (x, y) in (0..h).step_by(7).flat_map(|y| (0..w).step_by(7).map(move |x| (x, y))) {
                    if x.abs_diff(w / 2) < 8 || y.abs_diff(h / 2) < 8 {
                        continue;
                    }
                    let (want, got) = (QUARTERS[y * 2 / h * 2 + x * 2 / w], &film.px[(y * w + x) * 4..][..3]);
                    assert!((0..3).all(|c| (got[c] as i32 - want[c]).abs() < 24), "{w}x{h} gpu={on_gpu} at {x},{y}: {got:?} for {want:?}");
                }
            }
        }
    }

    #[test]
    #[ignore]
    fn recording_on_the_graphics_card() {
        unsafe { record_a_window("gpu", true, 3.0) }
    }

    #[test]
    #[ignore]
    fn recording_through_gdi() {
        unsafe { record_a_window("gdi", false, 3.0) }
    }

    /// The whole main screen: how many pictures a second this computer manages.
    #[test]
    #[ignore]
    fn recording_the_whole_screen_keeps_up() {
        unsafe {
            SetThreadDpiAwarenessContext(-4isize as _);
            let path = std::env::temp_dir().join("winrust-screen.mp4");
            let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            TIME.store(0, Relaxed);
            static UNTIL: AtomicBool = AtomicBool::new(false);
            let (file, asked) = (path.clone(), Instant::now());
            let worker = thread::spawn(move || capture((0, 0, w, h), true, &file, &UNTIL, true));
            while TIME.load(Relaxed) < 40_000_000 && !worker.is_finished() && asked.elapsed() < Duration::from_secs(30) {
                thread::sleep(Duration::from_millis(20));
            }
            UNTIL.store(true, Relaxed);
            let result = worker.join().unwrap();
            let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            let film = mp4::play(&mp4::Mf::load().unwrap(), &path, 0).unwrap();
            println!("screen {w}x{h}: {} pictures in {} ms, on the graphics card: {}, {result:?}", film.frames, film.end / 10_000, ON_GPU.load(Relaxed));
            let _ = std::fs::remove_file(&path);
            assert!(ON_GPU.load(Relaxed), "GDI was used (is the computer locked?)");
            assert!(film.frames >= 108, "{} pictures in 4 s", film.frames);
        }
    }
}
