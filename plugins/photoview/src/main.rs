#![windows_subsystem = "windows"]
// photoview [picture]   Fast picture viewer (WIC decoder, GDI window). The other pictures of the folder are one key away.
// Left/Right, Space, Backspace, PgUp/PgDn: previous / next    Home/End: first / last    wheel: zoom    drag: pan
// double click, F: fit <-> 100%    1: 100%    R / Shift+R: turn right / left    Del: to the Recycle Bin    Esc: close
// shortcuts: files sorted by plain case-insensitive name (no "2 before 10" ordering), only the shown picture is decoded
// (no preloading of neighbours). Shown smaller than it is, the picture is scaled by WIC's high-quality filter, once per picture and size.
mod cache;
mod decode;
mod frame;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Arc, atomic::{AtomicU32, Ordering::Relaxed}},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForSystem,
        Input::KeyboardAndMouse::*,
        Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, FOF_ALLOWUNDO, FO_DELETE, HDROP, SHFileOperationW, SHFILEOPSTRUCTW},
        WindowsAndMessaging::*,
    },
};

pub const EXTS: [&str; 11] = winrust_common::assoc::PV_EXTS;
const WM_IMG: u32 = WM_APP + 1; // lparam = Box<(u32, Result<Img, String>)>
const WM_SCALED: u32 = WM_APP + 2; // lparam = Box<(u32, cache::ScaleKey, Vec<u8>)>
const TIMER_HQ: usize = 1;
const HQ_DELAY_MS: u32 = 80;
const FULL_SCALE_MAX_PIXELS: i64 = 4_000_000; // <= 16 MB caches full downscaled copy for instant panning
const BG: [u8; 3] = [24, 22, 22]; // BGR of rgb(22, 22, 24), the shared graphite

static GEN: AtomicU32 = AtomicU32::new(0); // newest load; older decodes that finish late are dropped
static SCALE_GEN: AtomicU32 = AtomicU32::new(0); // newest HQ scale; older results are dropped

#[derive(Default)]
struct App {
    files: Vec<PathBuf>,
    idx: usize,
    img: Option<Arc<decode::Img>>,
    note: String,
    zoom: Option<f64>, // None = fit
    off: (f64, f64),
    drag: Option<(i32, i32)>,
    font: isize,
    dpi: i32,
    small: cache::Scaled, // the picture (or visible slice) scaled by WIC, kept while it matches
    img_gen: u32, // bumped whenever `img` is replaced: the scaled copy is of the old pixels even at the same size (#510)
    pending_scale: Option<cache::ScaleKey>,
    immediate_hq: bool, // refine right away on open/fit/rotate instead of waiting for zoom/pan settle
    scratch: Vec<u8>,   // reused buffer for cropped DIB blits and fast downsampled previews
    last_title: String,
}
thread_local! { static APP: RefCell<App> = RefCell::new(App::default()) }

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn is_pic(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn open(hwnd: HWND, path: &Path) {
    let Some(dir) = path.parent() else { return };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_pic(p)).collect();
    files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let idx = files.iter().position(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str())).unwrap_or_else(|| {
        files.insert(0, path.to_path_buf());
        0
    });
    APP.with_borrow_mut(|a| (a.files, a.idx) = (files, idx));
    load(hwnd);
}

fn load(hwnd: HWND) {
    cancel_hq(hwnd);
    let Some(path) = APP.with_borrow_mut(|a| {
        (a.zoom, a.off) = (None, (0.0, 0.0));
        a.small.clear();
        a.immediate_hq = true;
        a.note = "...".into();
        a.files.get(a.idx).cloned()
    }) else {
        return;
    };
    let g = GEN.fetch_add(1, Relaxed) + 1;
    let h = hwnd as isize;
    std::thread::spawn(move || {
        decode::com_init();
        let r = decode::decode(&path.to_string_lossy(), BG).map_err(|e| e.message());
        unsafe { PostMessageW(h as HWND, WM_IMG, 0, Box::into_raw(Box::new((g, r))) as isize) };
    });
    unsafe { InvalidateRect(hwnd, null(), 0) };
    title(hwnd);
}

fn go(hwnd: HWND, to: impl FnOnce(usize, usize) -> usize) {
    let moved = APP.with_borrow_mut(|a| {
        let n = to(a.idx, a.files.len());
        (!a.files.is_empty() && n != a.idx).then(|| a.idx = n).is_some()
    });
    if moved {
        load(hwnd);
    }
}

/// (scale, x, y) of the picture inside a client area of cw x ch.
fn view(a: &App, cw: f64, ch: f64) -> Option<(f64, f64, f64)> {
    let i = a.img.as_ref()?;
    let z = a.zoom.unwrap_or_else(|| (cw / i.w as f64).min(ch / i.h as f64).min(1.0));
    Some((z, (cw - i.w as f64 * z) / 2.0 + a.off.0, (ch - i.h as f64 * z) / 2.0 + a.off.1))
}

/// File, place in the folder, size and the zoom it is shown at.
fn title(hwnd: HWND) {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(hwnd, &mut rc) };
    let update = APP.with_borrow_mut(|a| {
        let t = match (a.files.get(a.idx), &a.img) {
            (Some(p), img) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let size = img.as_ref().map_or(String::new(), |i| format!("  {}x{}", i.w, i.h));
                let zoom = view(a, rc.right as f64, rc.bottom as f64).map_or(String::new(), |(z, _, _)| format!("  {} %", (z * 100.0).round()));
                format!("{name}  ({}/{}){size}{zoom}  - {}", a.idx + 1, a.files.len(), winrust_common::t!("Просмотр фото", "Photo viewer", ja: "フォト ビューアー", pt: "Visualizador de fotos", zh: "图片查看器", es: "Visor de fotos", de: "Fotoanzeige", fr: "Visionneuse de photos", tr: "Fotoğraf görüntüleyici", tw: "相片檢視器"))
            }
            _ => winrust_common::t!("Просмотр фото", "Photo viewer", ja: "フォト ビューアー", pt: "Visualizador de fotos", zh: "图片查看器", es: "Visor de fotos", de: "Fotoanzeige", fr: "Visionneuse de photos", tr: "Fotoğraf görüntüleyici", tw: "相片檢視器").into(),
        };
        if t == a.last_title {
            None
        } else {
            a.last_title = t.clone();
            Some(t)
        }
    });
    if let Some(t) = update {
        unsafe { SetWindowTextW(hwnd, wide(&t).as_ptr()) };
    }
}

/// Source and destination rectangles for `StretchDIBits`, clipped to the visible client area.
/// `src_y` is top-down; convert with `gdi_src_y(sh)` before passing to `StretchDIBits`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct BlitRect {
    dst_x: i32,
    dst_y: i32,
    dst_w: i32,
    dst_h: i32,
    src_x: i32,
    src_y: i32,
    src_w: i32,
    src_h: i32,
}

impl BlitRect {
    /// StretchDIBits measures ySrc from the bottom of the DIB even when biHeight is negative (top-down).
    const fn gdi_src_y(self, sh: i32) -> i32 {
        sh - (self.src_y + self.src_h)
    }
}

/// Clips a `sw` x `sh` DIB drawn at `(x, y)` with scale `(sx, sy)` to the client area `cw` x `ch`.
/// Keeps `StretchDIBits` near the window size so GDI's `COLORONCOLOR` 32,767 px stretch limit never blanks
/// wide images or deeply zoomed views.
fn clip_blit(cw: i32, ch: i32, sw: i32, sh: i32, x: f64, y: f64, sx: f64, sy: f64) -> Option<BlitRect> {
    if cw <= 0 || ch <= 0 || sw <= 0 || sh <= 0 || sx <= 0.0 || sy <= 0.0 {
        return None;
    }
    let axis = |c: i32, s: i32, origin: f64, scale: f64| -> Option<(i32, i32, i32, i32)> {
        let s0 = ((-origin) / scale).floor().clamp(0.0, s as f64) as i32;
        let s1 = ((c as f64 - origin) / scale).ceil().clamp(0.0, s as f64) as i32;
        if s0 >= s1 {
            return None;
        }
        let d0 = (origin + s0 as f64 * scale + 0.5).floor();
        let d1 = (origin + s1 as f64 * scale + 0.5).floor();
        let dw = (d1 - d0) as i32;
        if dw <= 0 {
            return None;
        }
        Some((d0 as i32, dw, s0, s1 - s0))
    };
    let (dst_x, dst_w, src_x, src_w) = axis(cw, sw, x, sx)?;
    let (dst_y, dst_h, src_y, src_h) = axis(ch, sh, y, sy)?;
    Some(BlitRect { dst_x, dst_y, dst_w, dst_h, src_x, src_y, src_w, src_h })
}

fn wheel_zoom_factor(delta: i16) -> f64 {
    1.15_f64.powf(delta as f64 / 120.0)
}

/// Fast nearest-neighbour sampler into `out` (top-down BGRA) used as an instant preview when the source
/// rectangle exceeds GDI's 32,767 px `COLORONCOLOR` limit before the background WIC copy arrives.
fn nearest_sample(src: &[u8], sw: i32, rx: i32, ry: i32, rw: i32, rh: i32, dw: i32, dh: i32, out: &mut Vec<u8>) {
    if rw <= 0 || rh <= 0 || dw <= 0 || dh <= 0 {
        out.clear();
        return;
    }
    let total = dw as usize * dh as usize * 4;
    out.resize(total, 0);
    let src_stride = sw as usize;
    let dst_w = dw as usize;
    for dy in 0..dh as usize {
        let sy = ry as usize + ((dy as u64 * rh as u64) / dh as u64) as usize;
        let srow = sy * src_stride + rx as usize;
        let drow = dy * dst_w;
        for dx in 0..dst_w {
            let sx = srow + ((dx as u64 * rw as u64) / dw as u64) as usize;
            let s = sx * 4;
            let d = (drow + dx) * 4;
            out[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
}

fn cancel_hq(hwnd: HWND) {
    SCALE_GEN.fetch_add(1, Relaxed);
    APP.with_borrow_mut(|a| a.pending_scale = None);
    unsafe { KillTimer(hwnd, TIMER_HQ) };
}

fn spawn_hq_scale(hwnd: HWND, img: Arc<decode::Img>, key: cache::ScaleKey) {
    let g = SCALE_GEN.fetch_add(1, Relaxed) + 1;
    let h = hwnd as isize;
    std::thread::spawn(move || {
        decode::com_init();
        if g != SCALE_GEN.load(Relaxed) {
            return;
        }
        let Some(px) = decode::scaled_rect(&img, key.src_x, key.src_y, key.src_w, key.src_h, key.dst_w, key.dst_h) else {
            return;
        };
        if g != SCALE_GEN.load(Relaxed) {
            return;
        }
        let ptr = Box::into_raw(Box::new((g, key, px)));
        if unsafe { PostMessageW(h as HWND, WM_SCALED, 0, ptr as isize) } == 0 {
            drop(unsafe { Box::from_raw(ptr) });
        }
    });
}

/// Computes the desired WIC cache key when zoomed out (`z < 1.0`), along with the full-image clipped blit rect
/// and whether the key covers the whole picture (allowing instant panning without re-scaling).
fn wanted_scale(a: &App, cw: i32, ch: i32) -> Option<(cache::ScaleKey, BlitRect, bool)> {
    let (z, x, y) = view(a, cw as f64, ch as f64)?;
    if z >= 1.0 {
        return None;
    }
    let i = a.img.as_ref()?;
    let (dw, dh) = ((i.w as f64 * z).round() as i32, (i.h as f64 * z).round() as i32);
    let r = clip_blit(cw, ch, i.w, i.h, x, y, z, z)?;
    if dw > 0 && dh > 0 && (dw as i64) * (dh as i64) <= FULL_SCALE_MAX_PIXELS {
        Some((cache::ScaleKey::full(a.img_gen, i.w, i.h, dw, dh), r, true))
    } else {
        let key = cache::ScaleKey { shot: a.img_gen, src_x: r.src_x, src_y: r.src_y, src_w: r.src_w, src_h: r.src_h, dst_w: r.dst_w, dst_h: r.dst_h };
        Some((key, r, false))
    }
}

unsafe fn blit_dib(mem: HDC, sw: i32, sh: i32, px: &[u8], dst_x: i32, dst_y: i32, dst_w: i32, dst_h: i32, src_x: i32, src_y_gdi: i32, src_w: i32, src_h: i32) {
    unsafe {
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: sw, biHeight: -sh, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..std::mem::zeroed() };
        SetStretchBltMode(mem, COLORONCOLOR as _);
        SetBrushOrgEx(mem, 0, 0, null_mut());
        StretchDIBits(mem, dst_x, dst_y, dst_w, dst_h, src_x, src_y_gdi, src_w, src_h, px.as_ptr() as _, &bi, DIB_RGB_COLORS, SRCCOPY);
    }
}

unsafe fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (cw, ch) = (rc.right, rc.bottom);
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, cw, ch);
        let old = SelectObject(mem, bmp);
        let b = CreateSolidBrush(BG[2] as u32 | (BG[1] as u32) << 8 | (BG[0] as u32) << 16);
        FillRect(mem, &rc, b);
        DeleteObject(b as _);
        let mut start_hq: Option<(Arc<decode::Img>, cache::ScaleKey)> = None;
        let mut arm_timer = false;
        APP.with_borrow_mut(|a| {
            if let Some((z, x, y)) = view(a, cw as f64, ch as f64) {
                let Some(i) = a.img.clone() else { return };
                if z < 1.0 {
                    let Some((key, r, is_full)) = wanted_scale(a, cw, ch) else { return };
                    if let Some(p) = a.small.get(key) {
                        if is_full {
                            if let Some(fr) = clip_blit(cw, ch, key.dst_w, key.dst_h, x, y, 1.0, 1.0) {
                                blit_dib(mem, key.dst_w, key.dst_h, p, fr.dst_x, fr.dst_y, fr.dst_w, fr.dst_h, fr.src_x, fr.gdi_src_y(key.dst_h), fr.src_w, fr.src_h);
                            }
                        } else {
                            blit_dib(mem, key.dst_w, key.dst_h, p, r.dst_x, r.dst_y, r.dst_w, r.dst_h, 0, 0, key.dst_w, key.dst_h);
                        }
                        return;
                    }
                    // Instant preview while WIC refines off the UI thread.
                    if r.src_w >= 32768 || r.src_h >= 32768 || r.dst_w >= 32768 || r.dst_h >= 32768 {
                        nearest_sample(&i.bgra, i.w, r.src_x, r.src_y, r.src_w, r.src_h, r.dst_w, r.dst_h, &mut a.scratch);
                        blit_dib(mem, r.dst_w, r.dst_h, &a.scratch, r.dst_x, r.dst_y, r.dst_w, r.dst_h, 0, 0, r.dst_w, r.dst_h);
                    } else if i.w > r.src_w * 2 {
                        decode::crop_bgra(&i.bgra, i.w, r.src_x, r.src_y, r.src_w, r.src_h, &mut a.scratch);
                        blit_dib(mem, r.src_w, r.src_h, &a.scratch, r.dst_x, r.dst_y, r.dst_w, r.dst_h, 0, 0, r.src_w, r.src_h);
                    } else {
                        blit_dib(mem, i.w, i.h, &i.bgra, r.dst_x, r.dst_y, r.dst_w, r.dst_h, r.src_x, r.gdi_src_y(i.h), r.src_w, r.src_h);
                    }
                    if a.pending_scale != Some(key) {
                        if a.immediate_hq {
                            a.immediate_hq = false;
                            a.pending_scale = Some(key);
                            start_hq = Some((i, key));
                        } else {
                            arm_timer = true;
                        }
                    }
                } else if let Some(r) = clip_blit(cw, ch, i.w, i.h, x, y, z, z) {
                    if i.w > r.src_w * 2 {
                        decode::crop_bgra(&i.bgra, i.w, r.src_x, r.src_y, r.src_w, r.src_h, &mut a.scratch);
                        blit_dib(mem, r.src_w, r.src_h, &a.scratch, r.dst_x, r.dst_y, r.dst_w, r.dst_h, 0, 0, r.src_w, r.src_h);
                    } else {
                        blit_dib(mem, i.w, i.h, &i.bgra, r.dst_x, r.dst_y, r.dst_w, r.dst_h, r.src_x, r.gdi_src_y(i.h), r.src_w, r.src_h);
                    }
                }
            } else {
                SelectObject(mem, a.font as _);
                SetBkMode(mem, TRANSPARENT as _);
                SetTextColor(mem, 0x93_8e_8e);
                let mut r = rc;
                let t = wide(if a.files.is_empty() { winrust_common::t!("Откройте фото этой программой или перетащите его сюда", "Open a picture with this program, or drop one here", ja: "このプログラムで画像を開くか、ここにドロップしてください", pt: "Abra uma imagem com este programa ou solte uma aqui", zh: "用它打开一张图片，或把图片拖到这里", es: "Abre una imagen con este programa o suéltala aquí", de: "Öffnen Sie ein Bild mit diesem Programm oder ziehen Sie eines hierher", fr: "Ouvrez une image avec ce programme ou déposez-la ici", tr: "Bu programla bir resim aç veya buraya sürükle", tw: "使用此程式開啟圖片，或將圖片拖曳至此") } else { &a.note });
                DrawTextW(mem, t.as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            }
        });
        if let Some((img, key)) = start_hq {
            spawn_hq_scale(hwnd, img, key);
        } else if arm_timer {
            SetTimer(hwnd, TIMER_HQ, HQ_DELAY_MS, None);
        }
        BitBlt(dc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp as _);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
    }
}

/// Moves the current file to the Recycle Bin (Explorer asks first) and shows the next picture.
fn delete_current(hwnd: HWND) {
    let Some(p) = APP.with_borrow(|a| a.files.get(a.idx).cloned()) else { return };
    let mut from = wide(&p.to_string_lossy());
    from.push(0); // the list ends with a double NUL
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    (op.hwnd, op.wFunc, op.pFrom, op.fFlags) = (hwnd, FO_DELETE, from.as_ptr(), FOF_ALLOWUNDO as u16);
    if unsafe { SHFileOperationW(&mut op) } == 0 && op.fAnyOperationsAborted == 0 {
        APP.with_borrow_mut(|a| {
            a.files.remove(a.idx);
            a.idx = a.idx.min(a.files.len().saturating_sub(1));
            a.img = None;
        });
        load(hwnd);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == winrust_common::style::msg() {
            frame::refresh(hwnd);
            winrust_common::icons::apply(hwnd, 1);
            return 0;
        }
        let client = || {
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            (rc.right as f64, rc.bottom as f64)
        };
        match msg {
            WM_CREATE => {
                let dpi = GetDpiForSystem() as i32;
                let f = CreateFontW(-(18 * dpi / 96), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::sans_face()).as_ptr());
                APP.with_borrow_mut(|a| (a.dpi, a.font) = (dpi, f as isize));
                DragAcceptFiles(hwnd, 1);
                0
            }
            WM_THEMECHANGED | WM_SETTINGCHANGE => {
                let result = DefWindowProcW(hwnd, msg, wp, lp);
                frame::refresh(hwnd);
                result
            }
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_ERASEBKGND => 1,
            WM_SIZE => {
                InvalidateRect(hwnd, null(), 0);
                title(hwnd); // a fitted picture changes its zoom with the window
                0
            }
            WM_DROPFILES => {
                let d = wp as HDROP;
                let mut buf = [0u16; 1024];
                let n = DragQueryFileW(d, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
                DragFinish(d);
                open(hwnd, Path::new(&String::from_utf16_lossy(&buf[..n])));
                0
            }
            WM_IMG => {
                let (g, r) = *Box::from_raw(lp as *mut (u32, Result<decode::Img, String>));
                if g == GEN.load(Relaxed) {
                    cancel_hq(hwnd);
                    APP.with_borrow_mut(|a| match r {
                        Ok(i) => {
                            a.img_gen = a.img_gen.wrapping_add(1); // new pixels: the scaled copy is stale even at the same size (#510)
                            a.small.clear();
                            a.immediate_hq = true;
                            (a.img, a.note) = (Some(Arc::new(i)), String::new())
                        }
                        Err(e) => (a.img, a.note) = (None, winrust_common::tf!("Не удалось открыть это изображение: {}", "Cannot open this picture: {}", ja: "この画像を開けません: {}", pt: "Não foi possível abrir esta imagem: {}", zh: "无法打开这张图片：{}", es: "No se puede abrir esta imagen: {}", de: "Dieses Bild kann nicht geöffnet werden: {}", fr: "Impossible d’ouvrir cette image : {}", tr: "Bu resim açılamadı: {}", tw: "無法開啟此圖片：{}", e)),
                    });
                    InvalidateRect(hwnd, null(), 0);
                    title(hwnd);
                }
                0
            }
            WM_SCALED => {
                let (g, key, px) = *Box::from_raw(lp as *mut (u32, cache::ScaleKey, Vec<u8>));
                if g == SCALE_GEN.load(Relaxed) {
                    let applied = APP.with_borrow_mut(|a| {
                        if a.img_gen == key.shot {
                            a.small.set(key, px);
                            a.pending_scale = None;
                            true
                        } else {
                            false
                        }
                    });
                    if applied {
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
                0
            }
            WM_TIMER => {
                if wp == TIMER_HQ {
                    KillTimer(hwnd, TIMER_HQ);
                    let (cw, ch) = client();
                    let job = APP.with_borrow_mut(|a| {
                        let (key, _, _) = wanted_scale(a, cw as i32, ch as i32)?;
                        if a.small.get(key).is_some() || a.pending_scale == Some(key) {
                            return None;
                        }
                        let img = a.img.clone()?;
                        a.pending_scale = Some(key);
                        Some((img, key))
                    });
                    if let Some((img, key)) = job {
                        spawn_hq_scale(hwnd, img, key);
                    }
                }
                0
            }
            WM_MOUSEWHEEL => {
                let mut p = POINT { x: (lp & 0xFFFF) as i16 as i32, y: (lp >> 16) as i16 as i32 };
                ScreenToClient(hwnd, &mut p);
                let (cw, ch) = client();
                let k = wheel_zoom_factor((wp >> 16) as i16);
                cancel_hq(hwnd);
                APP.with_borrow_mut(|a| {
                    a.immediate_hq = false;
                    if let (Some(i), Some((z, x, y))) = (&a.img, view(a, cw, ch)) {
                        let z2 = (z * k).clamp(0.02, 32.0);
                        // keep the image point under the cursor where it is
                        let (u, v) = ((p.x as f64 - x) / z, (p.y as f64 - y) / z);
                        a.off = (p.x as f64 - u * z2 - (cw - i.w as f64 * z2) / 2.0, p.y as f64 - v * z2 - (ch - i.h as f64 * z2) / 2.0);
                        a.zoom = Some(z2);
                    }
                });
                InvalidateRect(hwnd, null(), 0);
                title(hwnd);
                0
            }
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                APP.with_borrow_mut(|a| a.drag = Some(((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32)));
                0
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lp & 0xFFFF) as i16 as i32, (lp >> 16) as i16 as i32);
                let moved = APP.with_borrow_mut(|a| {
                    let Some((px, py)) = a.drag else { return false };
                    a.immediate_hq = false;
                    a.off = (a.off.0 + (x - px) as f64, a.off.1 + (y - py) as f64);
                    a.drag = Some((x, y));
                    true
                });
                if moved {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                APP.with_borrow_mut(|a| a.drag = None);
                0
            }
            WM_LBUTTONDBLCLK => {
                cancel_hq(hwnd);
                APP.with_borrow_mut(|a| {
                    a.immediate_hq = a.zoom.is_some();
                    (a.zoom, a.off) = (a.zoom.is_none().then_some(1.0), (0.0, 0.0));
                });
                InvalidateRect(hwnd, null(), 0);
                title(hwnd);
                0
            }
            m if m == winrust_common::shortcuts::msg() => {
                winrust_common::shortcuts::reload();
                0
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                use winrust_common::shortcuts::{current_mods, snapshot};
                if let Some(act) = photo_key_action(&snapshot(), wp as u32, current_mods()) {
                    match act {
                        KeyAction::Close => { DestroyWindow(hwnd); }
                        KeyAction::Next => go(hwnd, |i, n| (i + 1).min(n.saturating_sub(1))),
                        KeyAction::Prev => go(hwnd, |i, _| i.saturating_sub(1)),
                        KeyAction::First => go(hwnd, |_, _| 0),
                        KeyAction::Last => go(hwnd, |_, n| n.saturating_sub(1)),
                        KeyAction::Delete => delete_current(hwnd),
                        KeyAction::ActualSize | KeyAction::Fit => {
                            let one = act == KeyAction::ActualSize;
                            cancel_hq(hwnd);
                            APP.with_borrow_mut(|a| {
                                a.immediate_hq = !one;
                                (a.zoom, a.off) = (if one { Some(1.0) } else { None }, (0.0, 0.0));
                            });
                            InvalidateRect(hwnd, null(), 0);
                            title(hwnd);
                        }
                        KeyAction::Rotate(cw) => {
                            // R: a quarter turn right (Shift: left); the view fits again
                            cancel_hq(hwnd);
                            APP.with_borrow_mut(|a| {
                                if let Some(i) = a.img.as_ref() {
                                    a.img = Some(Arc::new(decode::turned(i, cw)));
                                    a.img_gen = a.img_gen.wrapping_add(1);
                                    (a.zoom, a.off) = (None, (0.0, 0.0));
                                    a.small.clear();
                                    a.immediate_hq = true;
                                }
                            });
                            InvalidateRect(hwnd, null(), 0);
                            title(hwnd);
                        }
                    }
                }
                0
            }
            WM_DESTROY => {
                cancel_hq(hwnd);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn main() {
    unsafe {
        decode::com_init();
        SetProcessDPIAware();
        let (inst, class) = (GetModuleHandleW(null()), wide("WinRustPhoto"));
        let wc = WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc), cbClsExtra: 0, cbWndExtra: 0, hInstance: inst, hIcon: null_mut(), hCursor: LoadCursorW(null_mut(), IDC_ARROW), hbrBackground: null_mut(), lpszMenuName: null(), lpszClassName: class.as_ptr() };
        RegisterClassW(&wc);
        let p = winrust_common::place::centered(1280, 800);
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide(winrust_common::t!("Просмотр фото", "Photo viewer", ja: "フォト ビューアー", pt: "Visualizador de fotos", zh: "图片查看器", es: "Visor de fotos", de: "Fotoanzeige", fr: "Visionneuse de photos", tr: "Fotoğraf görüntüleyici", tw: "相片檢視器")).as_ptr(), WS_OVERLAPPEDWINDOW, p.x, p.y, p.w, p.h, null_mut(), null_mut(), inst, null());
        if hwnd.is_null() { return; }
        winrust_common::icons::apply(hwnd, 1);
        frame::apply(hwnd);
        ShowWindow(hwnd, SW_SHOW);
        if let Some(p) = std::env::args_os().nth(1) {
            open(hwnd, Path::new(&p));
        }
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum KeyAction { Close, Next, Prev, First, Last, Delete, ActualSize, Fit, Rotate(bool) }

/// Maps a key press in PhotoView to its action, keeping navigation alternatives free from other tools' shortcuts.
fn photo_key_action(table: &winrust_common::shortcuts::Table, vk: u32, mods: u32) -> Option<KeyAction> {
    use winrust_common::shortcuts::{ALL, Action, Tool};
    let is = |a: Action| table[a as usize].matches(mods, vk);
    if vk == VK_ESCAPE as u32 && mods == 0 {
        return Some(KeyAction::Close);
    }
    if is(Action::PhotoNext) { return Some(KeyAction::Next); }
    if is(Action::PhotoPrev) { return Some(KeyAction::Prev); }
    if is(Action::PhotoFirst) { return Some(KeyAction::First); }
    if is(Action::PhotoLast) { return Some(KeyAction::Last); }
    if is(Action::PhotoDelete) { return Some(KeyAction::Delete); }
    if is(Action::PhotoActualSize) { return Some(KeyAction::ActualSize); }
    if is(Action::PhotoFit) { return Some(KeyAction::Fit); }
    if is(Action::PhotoRotateCw) { return Some(KeyAction::Rotate(true)); }
    if is(Action::PhotoRotateCcw) { return Some(KeyAction::Rotate(false)); }
    let taken = |m: u32, k: u32| ALL.iter().any(|&a| a.tool() == Tool::PhotoView && table[a as usize].matches(m, k));
    if mods == 0 {
        return match vk as u16 {
            VK_SPACE | VK_NEXT if !taken(0, vk) => Some(KeyAction::Next),
            VK_BACK | VK_PRIOR if !taken(0, vk) => Some(KeyAction::Prev),
            k if k == b'0' as u16 && !taken(0, vk) => Some(KeyAction::Fit),
            _ => None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use winrust_common::shortcuts::{defaults, Action, Shortcut};

    #[test]
    fn navigation_alternatives_ignore_other_tools_shortcuts() {
        let t = defaults();
        // Explorer uses Space and Backspace, WizTree uses Backspace — PhotoView alternatives still work
        assert_eq!(photo_key_action(&t, VK_SPACE as u32, 0), Some(KeyAction::Next));
        assert_eq!(photo_key_action(&t, VK_NEXT as u32, 0), Some(KeyAction::Next));
        assert_eq!(photo_key_action(&t, VK_BACK as u32, 0), Some(KeyAction::Prev));
        assert_eq!(photo_key_action(&t, VK_PRIOR as u32, 0), Some(KeyAction::Prev));
        assert_eq!(photo_key_action(&t, b'0' as u32, 0), Some(KeyAction::Fit));

        // Rebinding another tool to PgDn / PgUp / 0 does not disable PhotoView's keys
        let mut other = t;
        other[Action::ExplorerRefresh as usize] = Shortcut::new(0, VK_NEXT as u32);
        other[Action::DiskRefresh as usize] = Shortcut::new(0, VK_PRIOR as u32);
        other[Action::TaskmgrRefresh as usize] = Shortcut::new(0, b'0' as u32);
        assert_eq!(photo_key_action(&other, VK_NEXT as u32, 0), Some(KeyAction::Next));
        assert_eq!(photo_key_action(&other, VK_PRIOR as u32, 0), Some(KeyAction::Prev));
        assert_eq!(photo_key_action(&other, b'0' as u32, 0), Some(KeyAction::Fit));
    }

    #[test]
    fn photo_view_shortcuts_override_navigation_alternatives() {
        let mut t = defaults();
        t[Action::PhotoFit as usize] = Shortcut::new(0, VK_SPACE as u32);
        t[Action::PhotoDelete as usize] = Shortcut::new(0, VK_BACK as u32);
        assert_eq!(photo_key_action(&t, VK_SPACE as u32, 0), Some(KeyAction::Fit));
        assert_eq!(photo_key_action(&t, VK_BACK as u32, 0), Some(KeyAction::Delete));
    }

    #[test]
    fn r_and_shift_r_rotate_and_first_last_are_configurable() {
        let mut t = defaults();
        assert_eq!(photo_key_action(&t, 0x52, 0), Some(KeyAction::Rotate(true)));
        assert_eq!(photo_key_action(&t, 0x52, winrust_common::shortcuts::MOD_SHIFT), Some(KeyAction::Rotate(false)));
        assert_eq!(photo_key_action(&t, VK_HOME as u32, 0), Some(KeyAction::First));
        assert_eq!(photo_key_action(&t, VK_END as u32, 0), Some(KeyAction::Last));

        t[Action::PhotoRotateCw as usize] = Shortcut::new(0, b'E' as u32);
        t[Action::PhotoRotateCcw as usize] = Shortcut::new(0, b'Q' as u32);
        t[Action::PhotoFirst as usize] = Shortcut::new(winrust_common::shortcuts::MOD_CONTROL, VK_HOME as u32);
        t[Action::PhotoLast as usize] = Shortcut::new(winrust_common::shortcuts::MOD_CONTROL, VK_END as u32);
        assert_eq!(photo_key_action(&t, b'E' as u32, 0), Some(KeyAction::Rotate(true)));
        assert_eq!(photo_key_action(&t, b'Q' as u32, 0), Some(KeyAction::Rotate(false)));
        assert_eq!(photo_key_action(&t, 0x52, 0), None);
        assert_eq!(photo_key_action(&t, VK_HOME as u32, winrust_common::shortcuts::MOD_CONTROL), Some(KeyAction::First));
        assert_eq!(photo_key_action(&t, VK_END as u32, winrust_common::shortcuts::MOD_CONTROL), Some(KeyAction::Last));
    }

    #[test]
    fn clip_blit_keeps_wide_image_and_high_zoom_within_gdi_stretch_limit() {
        let r = clip_blit(948, 572, 37535, 797, -20000.0, -150.0, 1.0925, 1.0925).expect("visible slice");
        assert!(r.dst_w < 32768 && r.dst_h < 32768 && r.src_w < 32768 && r.src_h < 32768);
        assert!(r.dst_x <= 0 && r.dst_x + r.dst_w >= 948);
        assert!(r.dst_y <= 0 && r.dst_y + r.dst_h >= 572);
        assert_eq!((r.src_x, r.src_w), (18306, 869));
        assert_eq!((r.src_y, r.src_h), (137, 524));
        assert_eq!(r.gdi_src_y(797), 797 - (137 + 524));

        // 4000x3000 at max zoom (32x) would be 128000x96000 unclipped
        let hi = clip_blit(1920, 1080, 4000, 3000, -60000.0, -40000.0, 32.0, 32.0).expect("visible slice");
        assert!(hi.dst_w < 32768 && hi.dst_h < 32768);
        assert!(hi.src_w <= 62 && hi.src_h <= 36);

        // panned completely outside the viewport
        assert_eq!(clip_blit(948, 572, 100, 100, -100.0, 0.0, 1.0, 1.0), None);
        assert_eq!(clip_blit(948, 572, 100, 100, 948.0, 0.0, 1.0, 1.0), None);
        assert_eq!(clip_blit(948, 572, 100, 100, 0.0, -100.0, 1.0, 1.0), None);
        assert_eq!(clip_blit(948, 572, 100, 100, 0.0, 572.0, 1.0, 1.0), None);
    }

    #[test]
    fn clip_blit_keeps_exact_one_to_one_size_across_zero() {
        let r = clip_blit(200, 200, 100, 100, -0.5, -0.5, 1.0, 1.0).expect("visible slice");
        assert_eq!(r.dst_w, r.src_w);
        assert_eq!(r.dst_h, r.src_h);
    }

    #[test]
    fn stretch_dibits_draws_clipped_wide_image_above_100_percent_and_keeps_top_down_order() {
        let make_target = |w: i32, h: i32| unsafe {
            let mem = CreateCompatibleDC(null_mut());
            assert!(!mem.is_null());
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut bits: *mut core::ffi::c_void = null_mut();
            let bmp = CreateDIBSection(mem, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bmp.is_null() && !bits.is_null());
            let old = SelectObject(mem, bmp);
            let buf = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            (mem, bmp, old, buf)
        };
        let fill = |buf: &mut [u8], px: [u8; 4]| {
            for p in buf.chunks_exact_mut(4) {
                p.copy_from_slice(&px);
            }
        };
        let pixel = |buf: &[u8], w: i32, x: i32, y: i32| -> [u8; 3] {
            let o = ((y * w + x) * 4) as usize;
            [buf[o], buf[o + 1], buf[o + 2]]
        };
        let blit = |mem: HDC, cw: i32, ch: i32, sw: i32, sh: i32, px: &[u8], x: f64, y: f64, z: f64| unsafe {
            let r = clip_blit(cw, ch, sw, sh, x, y, z, z).expect("visible slice");
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: sw,
                biHeight: -sh,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            SetStretchBltMode(mem, COLORONCOLOR as _);
            SetBrushOrgEx(mem, 0, 0, null_mut());
            StretchDIBits(mem, r.dst_x, r.dst_y, r.dst_w, r.dst_h, r.src_x, r.gdi_src_y(sh), r.src_w, r.src_h, px.as_ptr() as _, &bi, DIB_RGB_COLORS, SRCCOPY);
        };

        // 37535x16 solid green at 109.25% (COLORONCOLOR blanks this unclipped)
        let (cw, ch) = (948, 572);
        let (mem, bmp, old, buf) = make_target(cw, ch);
        let wide_green = [0u8, 200, 0, 255].repeat(37535 * 16);
        for x in [-20000.0, -40000.0] {
            fill(buf, [0x33, 0x22, 0x11, 0xFF]);
            blit(mem, cw, ch, 37535, 16, &wide_green, x, 0.0, 1.0925);
            assert_eq!(pixel(buf, cw, 100, 8), [0, 200, 0], "green must draw at x={x}");
        }
        unsafe {
            SelectObject(mem, old);
            DeleteObject(bmp as _);
            DeleteDC(mem);
        }

        // 4-band top-down image (Red, Green, Blue, White) panned to y=-50 at 2x
        let (tw, th) = (200, 200);
        let (mem, bmp, old, buf) = make_target(tw, th);
        let mut bands = vec![0u8; 100 * 200 * 4];
        for yy in 0..200 {
            let color = match yy / 50 {
                0 => [0, 0, 255, 255],       // red
                1 => [0, 255, 0, 255],       // green
                2 => [255, 0, 0, 255],       // blue
                _ => [255, 255, 255, 255],   // white
            };
            for xx in 0..100 {
                let o = (yy * 100 + xx) * 4;
                bands[o..o + 4].copy_from_slice(&color);
            }
        }
        fill(buf, [0x33, 0x22, 0x11, 0xFF]);
        blit(mem, tw, th, 100, 200, &bands, 0.0, -50.0, 2.0);
        assert_eq!(pixel(buf, tw, 50, 25), [0, 0, 255], "top band should be red");
        assert_eq!(pixel(buf, tw, 50, 100), [0, 255, 0], "middle band should be green");
        assert_eq!(pixel(buf, tw, 50, 175), [255, 0, 0], "lower band should be blue");
        unsafe {
            SelectObject(mem, old);
            DeleteObject(bmp as _);
            DeleteDC(mem);
        }
    }

    #[test]
    fn wheel_zoom_factor_scales_with_delta() {
        assert!((wheel_zoom_factor(120) - 1.15).abs() < 1e-12);
        assert!((wheel_zoom_factor(-120) - 1.0 / 1.15).abs() < 1e-12);
        assert!((wheel_zoom_factor(0) - 1.0).abs() < 1e-12);
        // 4 fine scroll events of +30 equal one +120 notch
        assert!((wheel_zoom_factor(30).powi(4) - 1.15).abs() < 1e-12);
        assert!((wheel_zoom_factor(-30).powi(4) - 1.0 / 1.15).abs() < 1e-12);
    }

    #[test]
    fn nearest_sample_downsamples_wide_source_without_overflow() {
        let sw = 37535;
        let sh = 4;
        let mut src = vec![0u8; sw as usize * sh as usize * 4];
        for y in 0..sh as usize {
            for x in 0..sw as usize {
                let c = if x < sw as usize / 2 { [0u8, 200, 0, 255] } else { [200u8, 0, 0, 255] };
                let o = (y * sw as usize + x) * 4;
                src[o..o + 4].copy_from_slice(&c);
            }
        }
        let mut out = Vec::new();
        nearest_sample(&src, sw, 0, 0, sw, sh, 1280, 27, &mut out);
        assert_eq!(out.len(), 1280 * 27 * 4);
        assert_eq!(&out[..4], &[0, 200, 0, 255]);
        assert_eq!(&out[(1279 * 4)..(1280 * 4)], &[200, 0, 0, 255]);
    }
}
