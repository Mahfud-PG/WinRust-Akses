//! topbar: shot (split out of main.rs; shares its items through `super::*`).
use super::*;
use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;

/// PrtSc: the whole desktop (all monitors), saved and copied as the settings say. The system's own capture overlay
/// (ms-screenclip:) does not come up without explorer as the shell. Returns the saved file's path ("": clipboard only).
/// `topbar --shot` does the same from a command line.
pub(crate) unsafe fn screenshot() -> Option<String> {
    let prev = windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(-4isize as _); // real pixels of every monitor (#77)
    let (x, y, w, h) = (GetSystemMetrics(76), GetSystemMetrics(77), GetSystemMetrics(78), GetSystemMetrics(79)); // virtual screen
    let bmp = copy_screen(x, y, w, h);
    windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(prev);
    save_bitmap(bmp?, &window_name(GetForegroundWindow()))
}

/// Alt+PrtSc: only the window in front, without its shadow. The whole screen when there is no such window (the desktop).
unsafe fn window_shot() -> Option<String> {
    let win = GetForegroundWindow();
    let mut class = [0u16; 32];
    let n = GetClassNameW(win, class.as_mut_ptr(), 32).max(0) as usize;
    if win.is_null() || ["Progman", "WorkerW"].contains(&String::from_utf16_lossy(&class[..n]).as_str()) {
        return screenshot();
    }
    let prev = windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(-4isize as _);
    let mut r: RECT = zeroed();
    if DwmGetWindowAttribute(win, 9, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32) != 0 {
        GetWindowRect(win, &mut r); // DWMWA_EXTENDED_FRAME_BOUNDS failed
    }
    // a maximized window sticks out of its monitor: keep to what is on a screen
    r.left = r.left.max(GetSystemMetrics(76));
    r.top = r.top.max(GetSystemMetrics(77));
    r.right = r.right.min(GetSystemMetrics(76) + GetSystemMetrics(78));
    r.bottom = r.bottom.min(GetSystemMetrics(77) + GetSystemMetrics(79));
    let bmp = copy_screen(r.left, r.top, r.right - r.left, r.bottom - r.top);
    windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(prev);
    save_bitmap(bmp?, &window_name(win))
}

unsafe fn copy_screen(x: i32, y: i32, w: i32, h: i32) -> Option<HBITMAP> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let scr = GetDC(null_mut());
    if scr.is_null() {
        return None;
    }
    let mem = CreateCompatibleDC(scr);
    let bmp = CreateCompatibleBitmap(scr, w, h);
    if mem.is_null() || bmp.is_null() {
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        if !mem.is_null() {
            DeleteDC(mem);
        }
        ReleaseDC(null_mut(), scr);
        return None;
    }
    let old = SelectObject(mem, bmp);
    BitBlt(mem, 0, 0, w, h, scr, x, y, SRCCOPY | 0x4000_0000); // CAPTUREBLT: layered windows (the wallpaper, overlays) too
    SelectObject(mem, old);
    DeleteDC(mem);
    ReleaseDC(null_mut(), scr);
    Some(bmp)
}

/// The program a window belongs to, as %window names it ("Discord").
pub(crate) unsafe fn window_name(win: HWND) -> String {
    std::path::Path::new(&crate::apps::exe_raw(win)).file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

pub(crate) fn cfg_file() -> PathBuf {
    appdata_file("topbar-shot.txt")
}

pub(crate) fn cfg() -> shotcfg::Cfg {
    shotcfg::parse(&std::fs::read_to_string(cfg_file()).unwrap_or_default())
}

/// The folder screenshots go to.
pub(crate) fn folder(c: &shotcfg::Cfg) -> PathBuf {
    if c.folder.is_empty() { PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(r"Pictures\Screenshots") } else { PathBuf::from(&c.folder) }
}

/// Saves a screen bitmap to the folder, puts it on the clipboard (which then owns it) and uploads it, each as the
/// settings say. Returns the file's path ("": not saved) when anything worked. `app`: what %window stands for.
pub(crate) unsafe fn save_bitmap(bmp: HBITMAP, app: &str) -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    let mut t: SYSTEMTIME = zeroed();
    GetLocalTime(&mut t);
    let c = cfg();
    let (ext, mime) = [("png", "image/png"), ("jpg", "image/jpeg"), ("webp", "image/webp")][opt(Opt::ShotFormat).min(2) as usize];
    let stem = shotcfg::file_name(&c.name, [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond], app);
    let (disk, upload) = (opt(Opt::ShotNoFile) == 0, opt(Opt::ShotUpload) != 0);
    let mut saved = String::new();
    let mut sent = false;
    if disk || upload {
        let dir = if disk { folder(&c) } else { std::env::temp_dir() };
        let _ = std::fs::create_dir_all(&dir);
        // a series within one second must not overwrite itself
        let path = (1..).map(|n| dir.join(if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") })).find(|p| !p.exists()).unwrap_or_default();
        if encode(bmp, &path, ext) {
            if upload && let Ok(bytes) = std::fs::read(&path) {
                send(c, format!("{stem}.{ext}"), mime, bytes);
                sent = true;
            }
            if disk {
                saved = path.to_string_lossy().into_owned();
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    let mut clip = false;
    if (opt(Opt::ShotNoClip) == 0 || !disk) && OpenClipboard(null_mut()) != 0 {
        EmptyClipboard();
        clip = !SetClipboardData(2, bmp as _).is_null(); // CF_BITMAP: the clipboard owns the bitmap from here on
        CloseClipboard();
    }
    if !clip {
        DeleteObject(bmp);
    }
    (!saved.is_empty() || clip || sent).then_some(saved)
}

/// Puts `bmp` directly on the clipboard (`CF_BITMAP`, which takes ownership on success; frees it on failure).
pub(crate) unsafe fn copy_bitmap(bmp: HBITMAP) -> bool {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    let mut ok = false;
    if OpenClipboard(null_mut()) != 0 {
        EmptyClipboard();
        ok = !SetClipboardData(2, bmp as _).is_null();
        CloseClipboard();
    }
    if !ok {
        DeleteObject(bmp);
    }
    ok
}

unsafe fn encode(bmp: HBITMAP, path: &std::path::Path, ext: &str) -> bool {
    use windows_sys::Win32::Graphics::GdiPlus::{EncoderParameter, EncoderParameters, GdipCreateBitmapFromHBITMAP, GdipDisposeImage, GdipSaveImageToFile, GpBitmap, GpImage};
    if ext == "webp" {
        return webp(bmp, path);
    }
    let mut gb: *mut GpBitmap = null_mut();
    if GdipCreateBitmapFromHBITMAP(bmp, null_mut(), &mut gb) != 0 || gb.is_null() {
        return false;
    }
    let jpg = ext == "jpg";
    let codec = windows_sys::core::GUID { data1: if jpg { 0x557c_f401 } else { 0x557c_f406 }, data2: 0x1a04, data3: 0x11d3, data4: [0x9a, 0x73, 0x00, 0x00, 0xf8, 0x1e, 0xf3, 0x2e] };
    let mut quality: u32 = match opt(Opt::ShotQuality) { 0 => 90, q => q };
    let params = EncoderParameters {
        Count: 1,
        Parameter: [EncoderParameter {
            Guid: windows_sys::core::GUID { data1: 0x1d5b_e4b5, data2: 0xfa4a, data3: 0x452d, data4: [0x9c, 0xdd, 0x5d, 0xb3, 0x51, 0x05, 0xe7, 0xeb] }, // quality
            NumberOfValues: 1,
            Type: 4, // a long
            Value: &mut quality as *mut u32 as _,
        }],
    };
    let ok = GdipSaveImageToFile(gb as *mut GpImage, wide(&path.to_string_lossy()).as_ptr(), &codec, if jpg { &params } else { null() }) == 0;
    GdipDisposeImage(gb as *mut GpImage);
    ok
}

/// Lossless WebP (GDI+ has no encoder for it).
unsafe fn webp(bmp: HBITMAP, path: &std::path::Path) -> bool {
    let mut b: BITMAP = zeroed();
    if GetObjectW(bmp as _, size_of::<BITMAP>() as i32, &mut b as *mut _ as *mut _) == 0 {
        return false;
    }
    let (w, h) = (b.bmWidth, b.bmHeight);
    let mut bi: BITMAPINFO = zeroed();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..zeroed() };
    let mut px = vec![0u8; w as usize * h as usize * 4];
    let dc = GetDC(null_mut());
    let lines = GetDIBits(dc, bmp, 0, h as u32, px.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
    ReleaseDC(null_mut(), dc);
    let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    let Ok(file) = std::fs::File::create(path) else { return false };
    lines == h && image_webp::WebPEncoder::new(std::io::BufWriter::new(file)).encode(&rgb, w as u32, h as u32, image_webp::ColorType::Rgb8).is_ok()
}

/// What the last upload gave: the picture's address, or what went wrong.
static UPLOADED: std::sync::Mutex<Option<Result<String, String>>> = std::sync::Mutex::new(None);

/// Uploads with Windows' own curl.exe on its own thread; `upload_notice` says how it went.
fn send(c: shotcfg::Cfg, name: String, mime: &'static str, bytes: Vec<u8>) {
    let run = move || {
        let result = curl(&c, &name, mime, &bytes);
        if let Ok(mut u) = UPLOADED.lock() {
            *u = Some(result);
        }
        unsafe { PostMessageW(BAR.load(Relaxed) as HWND, SNIP, 4, 0) };
    };
    if BAR.load(Relaxed) == 0 {
        run(); // `--shot`: the process ends right after
    } else {
        std::thread::spawn(run);
    }
}

fn curl(c: &shotcfg::Cfg, name: &str, mime: &str, bytes: &[u8]) -> Result<String, String> {
    use std::{io::Write, os::windows::process::CommandExt, process::{Command, Stdio}};
    let (args, input) = shotcfg::upload(c, name, mime, bytes).map_err(|what| format!("topbar-shot.txt: {what}"))?;
    let mut dir = [0u16; 260];
    let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(dir.as_mut_ptr(), 260) } as usize;
    let exe = PathBuf::from(String::from_utf16_lossy(&dir[..n.min(260)])).join("curl.exe"); // not by PATH: the bar runs elevated
    let mut child = Command::new(exe).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(0x0800_0000).spawn().map_err(|e| e.to_string())?;
    let mut pipe = child.stdin.take();
    let writer = std::thread::spawn(move || pipe.take().map(|mut p| p.write_all(&input)));
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    let body = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{} {}", err.trim(), body).chars().take(200).collect());
    }
    let link = if c.link.is_empty() { Some(body.clone()) } else { json_at(&body, &c.link) };
    link.filter(|l| l.starts_with("http") && !l.contains(char::is_whitespace)).ok_or_else(|| body.chars().take(200).collect())
}

/// The string at `path` ("attachments.0.url") of a JSON answer.
fn json_at(body: &str, path: &str) -> Option<String> {
    use windows::{Data::Json::JsonValue, core::HSTRING};
    let mut v = JsonValue::Parse(&HSTRING::from(body)).ok()?;
    for key in path.split('.') {
        v = match key.parse::<u32>() {
            Ok(i) => windows::core::Interface::cast(&v.GetArray().ok()?.GetAt(i).ok()?).ok()?,
            Err(_) => windows::core::Interface::cast(&v.GetObject().ok()?.GetNamedValue(&HSTRING::from(key)).ok()?).ok()?,
        };
    }
    Some(v.GetString().ok()?.to_string())
}

/// The upload is over: the address goes to the clipboard, and either way the bar says so.
pub(crate) unsafe fn upload_notice(bar: HWND) {
    let Some(result) = UPLOADED.lock().ok().and_then(|mut u| u.take()) else { return };
    let msg = match result {
        Ok(link) => {
            hist::set_text(bar, &link);
            tf!("Загружено, ссылка в буфере обмена:\n{link}", "Uploaded, the link is on the clipboard:\n{link}", tw: "已上傳，連結已複製到剪貼簿：\n{link}")
        }
        Err(e) => tf!("Не удалось загрузить скриншот:\n{e}", "Could not upload the screenshot:\n{e}", tw: "無法上傳截圖：\n{e}"),
    };
    say(bar, msg);
}

/// The clipper saved a region (its file is left in `clip::DONE`): say so above the bar for a moment.
pub(crate) unsafe fn clip_notice(bar: HWND) {
    let path = clip::DONE.lock().ok().and_then(|mut d| d.take()).unwrap_or_default();
    notice(bar, &path, saved_text(&path));
}

fn saved_text(path: &str) -> String {
    let n = std::path::Path::new(path).file_name().unwrap_or_default().to_string_lossy();
    if n.is_empty() {
        t!("Скриншот сделан", "Screenshot taken", tw: "已擷取螢幕畫面").to_string()
    } else {
        tf!("Скриншот сохранён: {n}", "Screenshot saved: {n}", ja: "スクリーンショットを保存しました: {n}", pt: "Captura de tela salva: {n}", zh: "截图已保存：{n}", es: "Captura guardada: {n}", de: "Screenshot gespeichert: {n}", fr: "Capture d’écran enregistrée : {n}", tr: "Ekran görüntüsü kaydedildi: {n}", tw: "截圖已儲存：{n}")
    }
}

/// A screen recording ended (how is left in `rec::DONE`): say so above the bar for a moment.
pub(crate) unsafe fn rec_notice(bar: HWND) {
    let Some(result) = rec::DONE.lock().ok().and_then(|mut d| d.take()) else { return };
    match result {
        Ok((path, why)) => {
            let n = std::path::Path::new(&path).file_name().unwrap_or_default().to_string_lossy().into_owned();
            let saved = tf!("Запись сохранена: {n}", "Recording saved: {n}", ja: "録画を保存しました: {n}", pt: "Gravação salva: {n}", zh: "录制已保存：{n}", cs: "Nahrávka uložena: {n}", es: "Grabación guardada: {n}", de: "Aufnahme gespeichert: {n}", fr: "Enregistrement sauvegardé : {n}", tr: "Kayıt kaydedildi: {n}", tw: "錄影已儲存：{n}", ko: "녹화 저장됨: {n}");
            let text = match why {
                // it ended by itself: the file holds only what was recorded until then
                Some(e) => tf!("Запись прервалась: {e}", "The recording broke off: {e}", ja: "録画が中断されました: {e}", pt: "A gravação foi interrompida: {e}", zh: "录制中断：{e}", cs: "Nahrávání se přerušilo: {e}", es: "La grabación se interrumpió: {e}", de: "Die Aufnahme brach ab: {e}", fr: "L’enregistrement s’est interrompu : {e}", tr: "Kayıt yarıda kesildi: {e}", tw: "錄影中斷：{e}", ko: "녹화가 중단됨: {e}") + "\n" + &saved,
                None => saved,
            };
            notice_as(bar, &path, text, true);
        }
        Err(e) => say(bar, tf!("Не удалось записать экран:\n{e}", "Could not record the screen:\n{e}", ja: "画面を録画できませんでした:\n{e}", pt: "Não foi possível gravar a tela:\n{e}", zh: "无法录制屏幕：\n{e}", cs: "Obrazovku se nepodařilo nahrát:\n{e}", es: "No se pudo grabar la pantalla:\n{e}", de: "Der Bildschirm konnte nicht aufgenommen werden:\n{e}", fr: "Impossible d’enregistrer l’écran :\n{e}", tr: "Ekran kaydedilemedi:\n{e}", tw: "無法錄製螢幕：\n{e}", ko: "화면을 녹화할 수 없습니다:\n{e}")),
    }
}

/// A video only plays; a picture can be edited.
fn is_video(file: &std::path::Path) -> bool {
    file.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
}

/// PrtSc pressed (`window`: with Alt): take the screenshot, then say so above the bar for a moment.
pub(crate) unsafe fn screenshot_notice(bar: HWND, window: bool) {
    match if window { window_shot() } else { screenshot() } {
        Some(path) => notice(bar, &path, saved_text(&path)),
        None => say(bar, t!("Не удалось сделать скриншот", "Could not take a screenshot", ja: "スクリーンショットを撮影できませんでした", pt: "Não foi possível capturar a tela", zh: "无法截图", es: "No se pudo hacer la captura de pantalla", de: "Screenshot konnte nicht erstellt werden", fr: "Impossible de prendre une capture d’écran", tr: "Ekran görüntüsü alınamadı", tw: "無法擷取螢幕畫面").to_string()),
    }
}

pub(crate) unsafe fn say(bar: HWND, msg: String) {
    KillTimer(bar, 2);
    if show_tip(msg, crate::barmon::left() + crate::barmon::width() / 2, false) {
        SetTimer(bar, 6, 2500, None); // timer 6 hides the tip
    }
}

struct NoticeShot {
    path: PathBuf,
    time: String, // HH:MM:SS when it was saved
    size: String, // "418 KB"
    title: Option<String>, // a recording's own title ("Recording saved: …"); a picture's is the same for all
    video: bool,           // a recording: it opens in the player and has no picture to copy
}

thread_local! {
    static SHOTS: RefCell<Vec<NoticeShot>> = const { RefCell::new(Vec::new()) }; // the shots the notice's bar still holds, newest first
    static SEL: Cell<usize> = const { Cell::new(0) }; // which of them the bar shows
    static DEADLINE: Cell<Option<std::time::Instant>> = const { Cell::new(None) }; // when the shown one fades away
}

const NOTICE_MAX: usize = 5; // the bar keeps the newest five
const NOTICE_MS: u64 = 8000; // a shot's time on the bar

/// What each button on the screenshot's notice does.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum NoticeBtn { Copy, Edit, Folder, Close, Prev, Next }

/// A picture was taken (`path`, "" when it is on the clipboard only): the notice's bar shows it over the bar —
/// the picture in a card, its time and size, and Copy / Edit / folder / ×. A click on the picture or the text
/// opens it for editing, before it is pasted or sent anywhere. Older shots wait behind ‹ ›, and Shift+× takes
/// them all away at once.
unsafe fn notice(bar: HWND, path: &str, plain: String) {
    notice_as(bar, path, plain, false);
}

/// `notice`, and `video`: a screen recording, whose card is titled `plain` and opens in the video player.
unsafe fn notice_as(bar: HWND, path: &str, plain: String, video: bool) {
    let file = PathBuf::from(path);
    if path.is_empty() || !file.is_file() {
        hide_tip(bar);
        if show_tip(plain, crate::barmon::left() + crate::barmon::width() / 2, false) {
            SetTimer(bar, 6, 2500, None); // timer 6 hides the tip
        }
        return;
    }
    let size = std::fs::metadata(&file).map(|m| size_label(m.len())).unwrap_or_default();
    SHOTS.with_borrow_mut(|s| {
        s.insert(0, NoticeShot { path: file, time: now_hms(), size, title: video.then_some(plain), video });
        s.truncate(NOTICE_MAX);
    });
    SEL.set(0);
    hide_tip(bar);
    arm(bar);
}

/// Lays the notice's bar out again and starts its fade over.
unsafe fn arm(bar: HWND) {
    if show_tip(String::new(), crate::barmon::left() + crate::barmon::width() / 2, true) {
        DEADLINE.set(Some(std::time::Instant::now() + std::time::Duration::from_millis(NOTICE_MS)));
        SetTimer(bar, 6, 50, None); // timer 6 ticks the fade line (twice a second per cent: it slides, not steps) and, in the end, takes the bar away
    } else {
        forget_notice(); // a fullscreen app holds the tip down: nothing is on screen to hold on to
        hide_tip(bar);
    }
}

/// The tip on screen is the notice's bar, and it shows a picture.
pub(crate) fn notice_on() -> bool {
    SHOTS.with_borrow(|s| !s.is_empty())
}

/// The notice is over (something else is said in the tip's place, or every shot was dismissed).
pub(crate) fn forget_notice() {
    SHOTS.set(Vec::new());
    SEL.set(0);
    DEADLINE.set(None);
}

/// The card the bar shows now is a screen recording: Open in place of Edit, and nothing to copy.
pub(crate) fn notice_video() -> bool {
    SHOTS.with_borrow(|s| s.get(SEL.get().min(s.len().saturating_sub(1))).is_some_and(|n| n.video))
}

/// The picture the bar shows now.
pub(crate) fn notice_sel_path() -> Option<PathBuf> {
    SHOTS.with_borrow(|s| s.get(SEL.get().min(s.len().saturating_sub(1))).map(|n| n.path.clone()))
}

/// What the bar paints: its title, its sub-line (time · size · Click to edit), the shown picture's file,
/// and which of how many.
pub(crate) fn notice_data() -> (String, String, String, usize, usize) {
    let title = t!("Скриншот сохранён", "Screenshot saved", ja: "スクリーンショットを保存しました", pt: "Captura de tela salva", zh: "截图已保存", es: "Captura guardada", de: "Screenshot gespeichert", fr: "Capture d’écran enregistrée", tr: "Ekran görüntüsü kaydedildi", tw: "截圖已儲存", ko: "스크린샷 저장됨").to_string();
    let click = t!("Нажмите, чтобы изменить", "Click to edit", tw: "按一下以編輯").to_string();
    SHOTS.with_borrow(|s| {
        let n = s.len();
        let i = SEL.get().min(n.saturating_sub(1));
        match s.get(i) {
            Some(sh) if sh.video => {
                let open = t!("Нажмите, чтобы открыть", "Click to open", ja: "クリックして開く", pt: "Clique para abrir", zh: "点击打开", cs: "Kliknutím otevřete", es: "Haz clic para abrir", de: "Zum Öffnen klicken", fr: "Cliquez pour ouvrir", tr: "Açmak için tıklayın", tw: "按一下以開啟", ko: "클릭하여 열기");
                (sh.title.clone().unwrap_or(title), format!("{} · {} · {}", sh.time, sh.size, open), sh.path.to_string_lossy().into_owned(), i + 1, n)
            }
            Some(sh) => (title, format!("{} · {} · {}", sh.time, sh.size, click), sh.path.to_string_lossy().into_owned(), i + 1, n),
            None => (title, String::new(), String::new(), 0, 0),
        }
    })
}

/// 1.0 — just shown, 0.0 — fading out now: the line along the bar's bottom edge.
pub(crate) fn notice_remaining() -> f32 {
    match DEADLINE.get() {
        Some(t) => ((t - std::time::Instant::now()).as_millis() as f32 / NOTICE_MS as f32).clamp(0.0, 1.0),
        None => 1.0,
    }
}

/// The shown picture leaves the bar (its fade ran out, or a button took it); the next older one, if any,
/// takes its place. Returns the file of the one that left.
fn take_sel() -> Option<PathBuf> {
    SHOTS.with_borrow_mut(|s| {
        let i = SEL.get().min(s.len().saturating_sub(1));
        let path = s.get(i).map(|n| n.path.clone())?;
        s.remove(i);
        SEL.set(i.min(s.len().saturating_sub(1)));
        Some(path)
    })
}

fn now_hms() -> String {
    let mut t: SYSTEMTIME = unsafe { zeroed() };
    unsafe { GetLocalTime(&mut t) };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

fn size_label(len: u64) -> String {
    if len < 1024 {
        format!("{len} B")
    } else if len < 1024 * 1024 {
        format!("{} KB", len / 1024)
    } else {
        format!("{:.1} MB", len as f64 / (1024.0 * 1024.0))
    }
}

/// Timer 6 while the notice is up: the pointer's presence holds the fade, the end of the time shows the next
/// shot or takes the bar away, and the fade line and the hover states repaint as they move.
pub(crate) unsafe fn notice_tick(bar: HWND) {
    if !notice_on() {
        KillTimer(bar, 6);
        hide_tip(bar);
        return;
    }
    if popups::pointer_on_tip() {
        if let Some(t) = DEADLINE.get() {
            DEADLINE.set(Some(t + std::time::Duration::from_millis(120))); // the fade holds while the pointer rests on the bar
        }
    } else if let Some(t) = DEADLINE.get() {
        if std::time::Instant::now() >= t {
            take_sel();
            if notice_on() {
                arm(bar);
            } else {
                hide_tip(bar);
            }
            return;
        }
    }
    popups::repaint_tip();
}

/// The notice's picture was clicked (its card or its text): it opens in an editor and leaves the bar.
pub(crate) unsafe fn notice_click(bar: HWND) {
    let Some(file) = take_sel() else { return };
    open_editor(&file);
    if notice_on() {
        arm(bar);
    } else {
        hide_tip(bar);
    }
}

/// A button on the notice's bar: copy the picture onto the clipboard again, open its folder, edit it, turn to
/// the shot behind or before it, or close it — Shift+Close takes every shot the bar still holds, at once.
pub(crate) unsafe fn notice_btn(bar: HWND, b: NoticeBtn) {
    match b {
        NoticeBtn::Folder => {
            let Some(file) = notice_sel_path() else { return };
            // explorer.exe /select: the folder opens with the new picture highlighted; folder windows are hosted
            // by the user's own shell, so the bar's elevation does not spread to them
            ShellExecuteW(null_mut(), wide("open").as_ptr(), wide("explorer.exe").as_ptr(), wide(&format!("/select,\"{}\"", file.to_string_lossy())).as_ptr(), null(), SW_SHOWNORMAL);
        }
        NoticeBtn::Copy => {
            if notice_video() {
                return; // a recording's card has no Copy
            }
            let Some(file) = notice_sel_path() else { return };
            if copy_image(&file) {
                take_sel();
                if notice_on() {
                    arm(bar);
                } else {
                    hide_tip(bar);
                    say(bar, t!("Снимок на буфере обмена", "Copied to the clipboard", ja: "クリップボードにコピーしました", pt: "Copiado para a área de transferência", zh: "已复制到剪贴板", es: "Copiado al portapapeles", de: "In die Zwischenablage kopiert", fr: "Copié dans le presse-papiers", tr: "Panoya kopyalandı", tw: "已複製到剪貼簿", ko: "클립보드에 복사됨").to_string());
                }
            }
        }
        NoticeBtn::Edit => notice_click(bar),
        NoticeBtn::Close => {
            if GetKeyState(VK_SHIFT as i32) < 0 {
                forget_notice(); // Shift+click on ×: every screenshot the bar still holds goes, at once
                hide_tip(bar);
            } else {
                take_sel();
                if notice_on() {
                    arm(bar);
                } else {
                    hide_tip(bar);
                }
            }
        }
        NoticeBtn::Prev | NoticeBtn::Next => {
            let d = if b == NoticeBtn::Prev { -1i32 } else { 1 };
            SHOTS.with_borrow(|s| {
                let n = s.len() as i32;
                if n > 0 {
                    SEL.set((SEL.get() as i32 + d).rem_euclid(n) as usize);
                }
            });
            arm(bar);
        }
    }
}

/// Puts a picture file on the clipboard as a bitmap (which the clipboard then owns).
unsafe fn copy_image(file: &std::path::Path) -> bool {
    use windows_sys::Win32::Graphics::GdiPlus::{GdipCreateBitmapFromFile, GdipCreateHBITMAPFromBitmap, GdipDisposeImage, GpBitmap};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    let mut bm: *mut GpBitmap = null_mut();
    if GdipCreateBitmapFromFile(wide(&file.to_string_lossy()).as_ptr(), &mut bm) != 0 || bm.is_null() {
        return false;
    }
    let mut hb: HBITMAP = null_mut();
    let ok = GdipCreateHBITMAPFromBitmap(bm as _, &mut hb, 0xFF00_0000) == 0 && !hb.is_null();
    GdipDisposeImage(bm as _);
    if !ok {
        return false;
    }
    let mut ok = false;
    if OpenClipboard(null_mut()) != 0 {
        EmptyClipboard();
        ok = !SetClipboardData(2, hb as _).is_null(); // CF_BITMAP: the clipboard owns the bitmap from here on
        CloseClipboard();
    }
    if !ok {
        DeleteObject(hb);
    }
    ok
}

/// Opens a saved screenshot in the user's session via `--edit` (falls back to direct `edit`).
pub(crate) unsafe fn open_editor(file: &std::path::Path) {
    // The bar runs with admin rights and the editors are store apps, which belong to the user's own session:
    // the bar starts itself again there (`--edit`), with the user's normal token, and that one opens the picture.
    let own = std::env::current_exe().map(|exe| i18n::launch::executable_args(&exe, &["--edit", &file.to_string_lossy()])).unwrap_or(false);
    if !own {
        edit(file);
    }
}

/// Opens a picture for editing: in Snipping Tool (its window is made for marking a screenshot up, copying and sharing
/// it), else in Paint, else in whatever edits or opens such a file. A recording opens in the video player. `topbar --edit <file>` does the same.
pub(crate) unsafe fn edit(file: &std::path::Path) -> bool {
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
    let path = wide(&file.to_string_lossy());
    let video = is_video(file);
    if let Some(class) = if video { None } else { editor_class(&png_apps()) } {
        let (class, verb) = (wide(&class), wide("open"));
        let mut i: SHELLEXECUTEINFOW = zeroed();
        i.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        i.fMask = 0x1 | 0x400; // SEE_MASK_CLASSNAME, and no message box of its own when it fails
        i.lpVerb = verb.as_ptr();
        i.lpFile = path.as_ptr();
        i.lpClass = class.as_ptr();
        i.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut i) != 0 {
            return true;
        }
    }
    let verbs: &[&str] = if video { &["open"] } else { &["edit", "open"] };
    verbs.iter().any(|verb| ShellExecuteW(null_mut(), wide(verb).as_ptr(), path.as_ptr(), null(), null(), SW_SHOWNORMAL) as isize > 32)
}

/// The apps that offer to open PNG files: the class each is registered under, and its app id.
unsafe fn png_apps() -> Vec<(String, String)> {
    use windows_sys::Win32::System::Registry::*;
    let mut k = null_mut();
    if RegOpenKeyExW(HKEY_CLASSES_ROOT, wide(r".png\OpenWithProgids").as_ptr(), 0, KEY_READ, &mut k) != 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 0..64 {
        let (mut name, mut n) = ([0u16; 128], 128u32);
        if RegEnumValueW(k, i, name.as_mut_ptr(), &mut n, null(), null_mut(), null_mut(), null_mut()) != 0 {
            break;
        }
        let class = String::from_utf16_lossy(&name[..n as usize]);
        let (mut app, mut len) = ([0u16; 200], 400u32);
        let key = wide(&format!(r"{class}\Application"));
        if RegGetValueW(HKEY_CLASSES_ROOT, key.as_ptr(), wide("AppUserModelID").as_ptr(), RRF_RT_REG_SZ, null_mut(), app.as_mut_ptr().cast(), &mut len) == 0 {
            let app = String::from_utf16_lossy(&app[..(len as usize / 2).min(200)]);
            out.push((class, app.trim_end_matches('\0').to_string()));
        }
    }
    RegCloseKey(k);
    out
}

/// Which of them edits a screenshot: Snipping Tool before Paint.
pub(crate) fn editor_class(apps: &[(String, String)]) -> Option<String> {
    ["microsoft.screensketch_", "microsoft.paint_"].iter().find_map(|want| apps.iter().find(|(_, app)| app.to_lowercase().starts_with(want)).map(|(class, _)| class.clone()))
}
