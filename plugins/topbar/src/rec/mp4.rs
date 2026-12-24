//! Screen recording: the MP4 file (H.264 and AAC) through Media Foundation, Windows' own encoders.
use super::plan::{FPS, HZ, bitrate};
use std::{ffi::c_void, path::Path, ptr::null_mut};
use windows::{
    Win32::{Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D}, Media::MediaFoundation::*},
    core::{GUID, HRESULT, Interface, PCWSTR, Result},
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW};

type Create = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;

/// The few free functions, looked up by hand: the "N" editions of Windows have no Media Foundation, and an import of a
/// missing DLL would keep the whole bar from starting there.
pub(super) struct Mf {
    media_type: Create,
    sample: Create,
    buffer: unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT,
    attributes: unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT,
    writer: unsafe extern "system" fn(PCWSTR, *mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
    manager: unsafe extern "system" fn(*mut u32, *mut *mut c_void) -> HRESULT,
    surface: unsafe extern "system" fn(*const GUID, *mut c_void, u32, i32, *mut *mut c_void) -> HRESULT,
    shutdown: unsafe extern "system" fn() -> HRESULT,
}

/// Calls a "create" function and takes the object it returns.
unsafe fn made<T: Interface>(f: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Result<T> {
    let mut p = null_mut();
    f(&mut p).ok()?;
    Ok(T::from_raw(p))
}

impl Mf {
    pub(super) unsafe fn load() -> Option<Mf> {
        // from System32 only: the bar runs elevated
        let dll = |name: &str| LoadLibraryExW(crate::wide(name).as_ptr(), null_mut(), 0x800);
        let (plat, rw) = (dll("mfplat.dll"), dll("mfreadwrite.dll"));
        if plat.is_null() || rw.is_null() {
            return None;
        }
        let startup: unsafe extern "system" fn(u32, u32) -> HRESULT = std::mem::transmute(GetProcAddress(plat, c"MFStartup".as_ptr().cast())?);
        let mf = Mf {
            media_type: std::mem::transmute(GetProcAddress(plat, c"MFCreateMediaType".as_ptr().cast())?),
            sample: std::mem::transmute(GetProcAddress(plat, c"MFCreateSample".as_ptr().cast())?),
            buffer: std::mem::transmute(GetProcAddress(plat, c"MFCreateMemoryBuffer".as_ptr().cast())?),
            attributes: std::mem::transmute(GetProcAddress(plat, c"MFCreateAttributes".as_ptr().cast())?),
            writer: std::mem::transmute(GetProcAddress(rw, c"MFCreateSinkWriterFromURL".as_ptr().cast())?),
            manager: std::mem::transmute(GetProcAddress(plat, c"MFCreateDXGIDeviceManager".as_ptr().cast())?),
            surface: std::mem::transmute(GetProcAddress(plat, c"MFCreateDXGISurfaceBuffer".as_ptr().cast())?),
            shutdown: std::mem::transmute(GetProcAddress(plat, c"MFShutdown".as_ptr().cast())?),
        };
        if startup(MF_VERSION, MFSTARTUP_NOSOCKET).is_err() {
            std::mem::forget(mf); // nothing to shut down
            return None;
        }
        Some(mf)
    }

    /// What shares the graphics card between the recorder and the encoder.
    pub(super) unsafe fn device_manager(&self, device: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
        let mut token = 0;
        let m: IMFDXGIDeviceManager = made(|p| (self.manager)(&mut token, p))?;
        m.ResetDevice(device, token)?;
        Ok(m)
    }

    unsafe fn kind(&self, major: &GUID, sub: &GUID) -> Result<IMFMediaType> {
        let t: IMFMediaType = made(|p| (self.media_type)(p))?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        Ok(t)
    }

    unsafe fn picture(&self, sub: &GUID, w: i32, h: i32) -> Result<IMFMediaType> {
        let t = self.kind(&MFMediaType_Video, sub)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, (w as u64) << 32 | h as u64)?;
        t.SetUINT64(&MF_MT_FRAME_RATE, (FPS as u64) << 32 | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(t)
    }

    unsafe fn sound(&self, sub: &GUID) -> Result<IMFMediaType> {
        let t = self.kind(&MFMediaType_Audio, sub)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, HZ as u32)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        Ok(t)
    }
}

impl Drop for Mf {
    fn drop(&mut self) {
        let _ = unsafe { (self.shutdown)() };
    }
}

/// When picture number `n` is shown, 100 ns.
fn time_of(n: i64) -> i64 {
    n * 10_000_000 / FPS
}

/// One file being written.
pub(super) struct Mp4<'a> {
    mf: &'a Mf,
    out: IMFSinkWriter,
    video: u32,
    audio: Option<u32>,
}

impl<'a> Mp4<'a> {
    /// `gpu`: let the graphics card encode, and take pictures that are on it (`frame_on_gpu`). Pictures are `w` x `h` (even) 32-bit BGRX, the top row first.
    pub(super) unsafe fn create(mf: &'a Mf, path: &Path, w: i32, h: i32, sound: bool, gpu: Option<&IMFDXGIDeviceManager>) -> Result<Mp4<'a>> {
        let a: IMFAttributes = made(|p| (mf.attributes)(p, 2))?;
        if let Some(gpu) = gpu {
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            a.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, gpu)?;
        }
        let url = crate::wide(&path.to_string_lossy());
        let out: IMFSinkWriter = made(|p| (mf.writer)(PCWSTR(url.as_ptr()), null_mut(), a.as_raw(), p))?;

        let coded = mf.picture(&MFVideoFormat_H264, w, h)?;
        coded.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(w, h))?;
        coded.SetUINT32(&MF_MT_MPEG2_PROFILE, 100)?; // High
        let video = out.AddStream(&coded)?;
        let raw = mf.picture(&MFVideoFormat_RGB32, w, h)?;
        raw.SetUINT32(&MF_MT_DEFAULT_STRIDE, w as u32 * 4)?; // positive: the top row first
        out.SetInputMediaType(video, &raw, None)?;

        let mut audio = None;
        if sound {
            let coded = mf.sound(&MFAudioFormat_AAC)?;
            coded.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 20_000)?; // 160 kbit/s
            let i = out.AddStream(&coded)?;
            let raw = mf.sound(&MFAudioFormat_PCM)?;
            raw.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            raw.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, HZ as u32 * 4)?;
            out.SetInputMediaType(i, &raw, None)?;
            audio = Some(i);
        }
        out.BeginWriting()?;
        Ok(Mp4 { mf, out, video, audio })
    }

    /// Times in 100 ns.
    unsafe fn write(&self, stream: u32, data: &[u8], at: i64, len: i64) -> Result<()> {
        let b: IMFMediaBuffer = made(|p| (self.mf.buffer)(data.len() as u32, p))?;
        let mut to = null_mut();
        b.Lock(&mut to, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
        b.Unlock()?;
        b.SetCurrentLength(data.len() as u32)?;
        self.send(stream, &b, at, len)
    }

    unsafe fn send(&self, stream: u32, b: &IMFMediaBuffer, at: i64, len: i64) -> Result<()> {
        let s: IMFSample = made(|p| (self.mf.sample)(p))?;
        s.AddBuffer(b)?;
        s.SetSampleTime(at)?;
        s.SetSampleDuration(len)?;
        self.out.WriteSample(stream, &s)
    }

    /// Picture number `n`, counted at FPS.
    pub(super) unsafe fn frame(&self, px: &[u8], n: i64) -> Result<()> {
        self.write(self.video, px, time_of(n), time_of(n + 1) - time_of(n))
    }

    pub(super) unsafe fn frame_on_gpu(&self, t: &ID3D11Texture2D, n: i64) -> Result<()> {
        let b: IMFMediaBuffer = made(|p| (self.mf.surface)(&ID3D11Texture2D::IID, t.as_raw(), 0, 0, p))?;
        b.SetCurrentLength(b.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
        self.send(self.video, &b, time_of(n), time_of(n + 1) - time_of(n))
    }

    /// 16-bit stereo, `from` sound frames after the start.
    pub(super) unsafe fn sound(&self, pcm: &[u8], from: i64) -> Result<()> {
        let Some(i) = self.audio else { return Ok(()) };
        let at = |n: i64| n * 10_000_000 / HZ;
        self.write(i, pcm, at(from), at(pcm.len() as i64 / 4))
    }

    /// Writes the index: without it no player opens the file.
    pub(super) unsafe fn finish(self) -> Result<()> {
        self.out.Finalize()
    }
}

/// Reads a file back, for the recording tests: its size, the picture shown at `at` (100 ns) as BGRX from the top row, the
/// time of the last picture, how many there are, and how many sound frames.
#[cfg(test)]
pub(super) struct Played {
    pub(super) size: (usize, usize),
    pub(super) px: Vec<u8>,
    pub(super) end: i64,
    pub(super) frames: usize,
    pub(super) sound: usize,
}

#[cfg(test)]
pub(super) unsafe fn play(mf: &Mf, path: &Path, at: i64) -> Result<Played> {
    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    let rw = LoadLibraryExW(crate::wide("mfreadwrite.dll").as_ptr(), null_mut(), 0x800);
    let open: unsafe extern "system" fn(PCWSTR, *mut c_void, *mut *mut c_void) -> HRESULT = std::mem::transmute(GetProcAddress(rw, c"MFCreateSourceReaderFromURL".as_ptr().cast()).unwrap());
    let a: IMFAttributes = made(|p| (mf.attributes)(p, 1))?;
    a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
    let url = crate::wide(&path.to_string_lossy());
    let r: IMFSourceReader = made(|p| open(PCWSTR(url.as_ptr()), a.as_raw(), p))?;
    r.SetCurrentMediaType(VIDEO, None, &mf.kind(&MFMediaType_Video, &MFVideoFormat_RGB32)?)?;
    let t = r.GetCurrentMediaType(VIDEO)?;
    let wh = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
    let mut out = Played { size: ((wh >> 32) as usize, wh as u32 as usize), px: Vec::new(), end: 0, frames: 0, sound: 0 };
    let next = |stream: u32| -> Result<Option<(i64, Vec<u8>)>> {
        loop {
            let (mut flags, mut time, mut s) = (0u32, 0i64, None);
            r.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut s))?;
            if let Some(s) = s {
                let b = s.ConvertToContiguousBuffer()?;
                let (mut p, mut n) = (null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n))?;
                let v = std::slice::from_raw_parts(p, n as usize).to_vec();
                b.Unlock()?;
                return Ok(Some((time, v)));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    };
    while let Some((time, px)) = next(VIDEO)? {
        if time <= at {
            out.px = px;
        }
        out.end = time;
        out.frames += 1;
    }
    // the decoder hands out whole blocks of 16 pixels: the picture is their upper left part
    let ((w, h), up) = (out.size, |v: usize| v.next_multiple_of(16));
    if out.px.len() == up(w) * up(h) * 4 {
        out.px = out.px.chunks(up(w) * 4).take(h).flat_map(|row| &row[..w * 4]).copied().collect();
    }
    assert!(out.px.is_empty() || out.px.len() == w * h * 4, "{} bytes for {w}x{h}", out.px.len());
    if r.SetCurrentMediaType(AUDIO, None, &mf.kind(&MFMediaType_Audio, &MFAudioFormat_PCM)?).is_ok() {
        while let Some((_, pcm)) = next(AUDIO)? {
            out.sound += pcm.len() / 4;
        }
    }
    Ok(out)
}
