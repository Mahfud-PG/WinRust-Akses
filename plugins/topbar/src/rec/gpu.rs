//! Screen recording: the screen taken and handed to the encoder without leaving the graphics card (Desktop Duplication).
//! Copying a 4K screen through GDI takes ~80 ms, so only this one gives 30 pictures a second there.
//! `open` says no when the region is not on one upright monitor or the card cannot do it: `Screen` (GDI) is used then.
use super::{mp4::Mf, plan::Rt};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0},
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
        Media::MediaFoundation::IMFDXGIDeviceManager,
        UI::WindowsAndMessaging::HCURSOR,
    },
    core::{Interface, Result},
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW};

const PATCH: i32 = 256; // the largest pointer Windows draws

pub(super) struct Gpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    output: IDXGIOutput1,
    frames: Option<IDXGIOutputDuplication>, // None: lost (an admin prompt, the lock screen, a new display mode)
    tried: Instant,
    from: (i32, i32), // the region's corner on its monitor
    monitor: (u32, u32),
    size: (i32, i32),
    last: ID3D11Texture2D,  // the region as it was last seen, without the pointer
    patch: ID3D11Texture2D, // GDI can draw on this one: the piece of the picture under the pointer
    pub(super) manager: IMFDXGIDeviceManager,
}

/// The monitor that holds all of `r`, and the card that drives it.
unsafe fn output_of(r: Rt) -> Option<(IDXGIAdapter1, IDXGIOutput1, RECT)> {
    let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
    for a in 0.. {
        let adapter = factory.EnumAdapters1(a).ok()?;
        for o in 0.. {
            let Ok(output) = adapter.EnumOutputs(o) else { break };
            let Ok(d) = output.GetDesc() else { continue };
            let m = d.DesktopCoordinates;
            if r.0 >= m.left && r.1 >= m.top && r.2 <= m.right && r.3 <= m.bottom {
                // a turned monitor is delivered unturned
                let upright = d.Rotation == DXGI_MODE_ROTATION_IDENTITY || d.Rotation == DXGI_MODE_ROTATION_UNSPECIFIED;
                return if upright { Some((adapter, output.cast().ok()?, m)) } else { None };
            }
        }
    }
    None
}

unsafe fn create_device(adapter: &IDXGIAdapter1) -> Option<(ID3D11Device, ID3D11DeviceContext)> {
    // looked up by hand: the bar must not load Direct3D at every start
    let dll = LoadLibraryExW(crate::wide("d3d11.dll").as_ptr(), std::ptr::null_mut(), 0x800);
    if dll.is_null() {
        return None;
    }
    type Create = unsafe extern "system" fn(*mut std::ffi::c_void, i32, isize, u32, *const i32, u32, u32, *mut Option<ID3D11Device>, *mut i32, *mut Option<ID3D11DeviceContext>) -> windows::core::HRESULT;
    let create: Create = std::mem::transmute(GetProcAddress(dll, c"D3D11CreateDevice".as_ptr().cast())?);
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    let level = D3D_FEATURE_LEVEL_11_0.0;
    let (mut device, mut ctx) = (None, None);
    create(adapter.as_raw(), D3D_DRIVER_TYPE_UNKNOWN.0, 0, flags.0, &level, 1, D3D11_SDK_VERSION, &mut device, std::ptr::null_mut(), &mut ctx).ok().ok()?;
    let (device, ctx) = (device?, ctx?);
    // the encoder uses the device from its own threads
    let _ = ctx.cast::<ID3D11Multithread>().ok()?.SetMultithreadProtected(true);
    Some((device, ctx))
}

fn area(x: i32, y: i32, w: i32, h: i32) -> D3D11_BOX {
    D3D11_BOX { left: x as u32, top: y as u32, front: 0, right: (x + w) as u32, bottom: (y + h) as u32, back: 1 }
}

impl Gpu {
    pub(super) unsafe fn open(mf: &Mf, r: Rt, size: (i32, i32)) -> Option<Gpu> {
        let mut g = Gpu::prepare(mf, r, size)?;
        g.frames = Some(g.output.DuplicateOutput(&g.device).ok()?);
        // the first one is the whole screen as it is; some drivers announce an empty one before it
        (0..5).any(|_| g.update(200)).then_some(g)
    }

    /// Everything but the screen itself (the lock screen refuses that).
    pub(super) unsafe fn prepare(mf: &Mf, r: Rt, size: (i32, i32)) -> Option<Gpu> {
        if size != ((r.2 - r.0) & !1, (r.3 - r.1) & !1) {
            return None; // has to be scaled down
        }
        let (adapter, output, m) = output_of(r)?;
        let (device, ctx) = create_device(&adapter)?;
        let manager = mf.device_manager(&device).ok()?;
        let last = texture(&device, size, 0).ok()?;
        let patch = texture(&device, (PATCH, PATCH), D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32).ok()?;
        let monitor = ((m.right - m.left) as u32, (m.bottom - m.top) as u32);
        Some(Gpu { device, ctx, output, frames: None, tried: Instant::now(), from: (r.0 - m.left, r.1 - m.top), monitor, size, last, patch, manager })
    }

    /// Takes what changed on the screen into `last`. False when nothing did.
    unsafe fn update(&mut self, wait_ms: u32) -> bool {
        let Some(frames) = self.frames.clone() else {
            if self.tried.elapsed() > Duration::from_millis(250) {
                self.tried = Instant::now();
                // another display mode: the region may lie outside, so the last picture stays until it is as before
                self.frames = self.output.DuplicateOutput(&self.device).ok().filter(|f| {
                    let d = f.GetDesc().ModeDesc;
                    (d.Width, d.Height) == self.monitor
                });
            }
            return false;
        };
        let (mut info, mut res) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
        if let Err(e) = frames.AcquireNextFrame(wait_ms, &mut info, &mut res) {
            if e.code() != DXGI_ERROR_WAIT_TIMEOUT {
                self.frames = None;
            }
            return false;
        }
        let mut new = false;
        // LastPresentTime 0: only the pointer moved
        if info.LastPresentTime != 0 {
            if let Some(t) = res.and_then(|r: IDXGIResource| r.cast::<ID3D11Texture2D>().ok()) {
                self.ctx.CopySubresourceRegion(&self.last, 0, 0, 0, 0, &t, 0, Some(&area(self.from.0, self.from.1, self.size.0, self.size.1)));
                new = true;
            }
        }
        if frames.ReleaseFrame().is_err() {
            self.frames = None;
        }
        new
    }

    /// The region as it is now, in a texture of its own: the encoder keeps it for as long as it needs.
    /// `pointer`: the pointer to draw, and where its picture begins in the region.
    pub(super) unsafe fn grab(&mut self, pointer: Option<(HCURSOR, i32, i32)>) -> Result<ID3D11Texture2D> {
        self.update(0);
        let t = texture(&self.device, self.size, 0)?;
        self.ctx.CopyResource(&t, &self.last);
        if let Some((cursor, x, y)) = pointer {
            self.draw_pointer(&t, cursor, x, y)?;
        }
        Ok(t)
    }

    /// A picture from memory, for the test of the colours.
    #[cfg(test)]
    pub(super) unsafe fn upload(&self, px: &[u8]) -> Result<ID3D11Texture2D> {
        let t = texture(&self.device, self.size, 0)?;
        self.ctx.UpdateSubresource(&t, 0, None, px.as_ptr().cast(), self.size.0 as u32 * 4, 0);
        Ok(t)
    }

    /// The piece under the pointer goes to `patch`, GDI draws there (it knows every kind of pointer), and it goes back.
    unsafe fn draw_pointer(&self, t: &ID3D11Texture2D, cursor: HCURSOR, x: i32, y: i32) -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx};
        let (l, u) = (x.max(0), y.max(0));
        let (w, h) = ((x + PATCH).min(self.size.0) - l, (y + PATCH).min(self.size.1) - u);
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        self.ctx.CopySubresourceRegion(&self.patch, 0, 0, 0, 0, t, 0, Some(&area(l, u, w, h)));
        let s: IDXGISurface1 = self.patch.cast()?;
        let dc = s.GetDC(false)?;
        let _ = DrawIconEx(dc, x - l, y - u, cursor.into(), 0, 0, 0, None, DI_NORMAL);
        s.ReleaseDC(None)?;
        self.ctx.CopySubresourceRegion(t, 0, l as u32, u as u32, 0, &self.patch, 0, Some(&area(0, 0, w, h)));
        Ok(())
    }
}

unsafe fn texture(device: &ID3D11Device, size: (i32, i32), misc: u32) -> Result<ID3D11Texture2D> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: size.0 as u32,
        Height: size.1 as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: misc,
    };
    let mut t = None;
    device.CreateTexture2D(&d, None, Some(&mut t))?;
    t.ok_or_else(windows::core::Error::empty)
}
