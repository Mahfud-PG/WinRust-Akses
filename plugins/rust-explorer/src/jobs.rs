//! Background file jobs, faster than the shell's: copying (several files at once on SSDs, unbuffered I/O for big files),
//! ZIP packing (files compressed on all cores, by our own deflate) and unpacking ZIP / 7z. Progress shows in the status line (`status_text`),
//! the end comes to the window as WM_JOB.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicU32, Ordering::Relaxed},
    },
    time::Instant,
};
use winrust_common::{t, tf};
use super::undo::UndoAction;

pub struct Progress {
    pub what: String, // "Copying", "Packing x.zip"...
    pub current: Mutex<String>, // the file being worked on now
    pub files: Arc<AtomicU64>,
    pub total_files: Arc<AtomicU64>,
    pub bytes: AtomicU64,
    pub total_bytes: AtomicU64,
    cancel: Arc<AtomicBool>, // the dialog's Cancel button / Esc: every job stops at its next step
    pause: Arc<AtomicBool>, // the dialog's Pause button: workers wait at the next step
    started: Instant,
    paused_at_ms: AtomicU64, // when the pause began (milliseconds since `started`; 0 = running)
    paused_total_ms: AtomicU64, // all completed pauses, so speed and ETA ignore paused time
}

impl Progress {
    fn new(what: String) -> Arc<Progress> {
        Arc::new(Progress {
            what, current: Mutex::new(String::new()),
            files: Arc::new(0.into()), total_files: Arc::new(0.into()),
            bytes: 0.into(), total_bytes: 0.into(),
            cancel: Arc::new(AtomicBool::new(false)), pause: Arc::new(AtomicBool::new(false)),
            started: Instant::now(), paused_at_ms: 0.into(), paused_total_ms: 0.into(),
        })
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }

    fn is_paused(&self) -> bool {
        self.pause.load(Relaxed)
    }

    /// Blocks while the job is paused; false when it was cancelled. Workers call this at every step, and file
    /// callbacks call it to hold a copy in place.
    pub(super) fn wait(&self) -> bool {
        loop {
            if self.cancelled() { return false; }
            if !self.pause.load(Relaxed) { return true; }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    }

    fn set_current(&self, p: &Path) {
        if let Ok(mut s) = self.current.lock() {
            *s = p.file_name().map_or_else(|| p.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
        }
    }

    /// Time the job was actually running (pauses excluded), in seconds.
    fn active_secs(&self) -> f64 {
        let elapsed = self.started.elapsed().as_millis() as u64;
        let running_pause = if self.pause.load(Relaxed) { elapsed.saturating_sub(self.paused_at_ms.load(Relaxed)) } else { 0 };
        let active = elapsed.saturating_sub(self.paused_total_ms.load(Relaxed)).saturating_sub(running_pause);
        active as f64 / 1000.0
    }
}

static JOB: Mutex<Option<Arc<Progress>>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST_CANCELLED: AtomicBool = AtomicBool::new(false); // the last finished job was cancelled: the dialog says so
static LAST_FAILED: AtomicBool = AtomicBool::new(false); // the last finished job failed: the dialog says so
static FINISHED: Mutex<Option<Snapshot>> = Mutex::new(None); // the last job's final counts, kept after JOB is cleared

/// The file number shown while a job runs: the file being worked on is the next one after those already finished, so
/// a single file being copied reads "1 of 1" rather than "0 of 1". Never above the total.
fn shown_files(done: u64, total: u64) -> u64 {
    if total == 0 { done } else { (done + 1).min(total) }
}

/// The status line text while a job runs.
pub fn status_text() -> Option<String> {
    let p = JOB.lock().unwrap().clone()?;
    let (b, tb, f, tf) = (p.bytes.load(Relaxed), p.total_bytes.load(Relaxed), p.files.load(Relaxed), p.total_files.load(Relaxed));
    let secs = p.active_secs().max(0.1);
    let mut s = p.what.clone();
    if tf > 0 {
        let count = tf!("файлов: {} из {}", "{} of {} files", ja: "{} 個中 {}", pt: "{} de {} arquivos", zh: "第 {} 个文件，共 {} 个", es: "{} de {} archivos", de: "{} von {} Dateien", fr: "{} sur {} fichiers", tr: "{} / {} dosya", tw: "第 {} 個檔案，共 {} 個", shown_files(f, tf), tf);
        s += &format!("  \u{00B7}  {count}");
    }
    if tb > 0 {
        s += &format!("  \u{00B7}  {}", tf!("{} из {} ({}%)  \u{00B7}  {}/с", "{} of {} ({}%)  \u{00B7}  {}/s", ja: "{}/{} ({}%)  \u{00B7}  {}/秒", pt: "{} de {} ({}%)  \u{00B7}  {}/s", zh: "{} / {}（{}%）  \u{00B7}  {}/秒", es: "{} de {} ({}%)  \u{00B7}  {}/s", de: "{} von {} ({}%)  ·  {}/s", fr: "{} sur {} ({} %)  ·  {}/s", tr: "{} / {} (%{})  ·  {}/sn", tw: "{} / {}（{}%）  \u{00B7}  {}/秒", super::size_text(b), super::size_text(tb), b * 100 / tb.max(1), super::size_text((b as f64 / secs) as u64)));
    }
    if p.is_paused() {
        s += &format!("  \u{00B7}  {}", t!("пауза", "Paused", ja: "一時停止中", pt: "Pausado", zh: "已暂停", es: "En pausa", de: "Angehalten", fr: "En pause", tr: "Duraklatıldı", tw: "已暫停"));
    }
    Some(s + "\u{2026}")
}

pub fn busy() -> bool {
    RUNNING.load(Relaxed)
}

/// Puts a job thread into background mode: its disk I/O gets the lowest priority and its CPU priority is lowered, so a
/// long copy or delete yields to the window, the taskbar and other programs instead of starving them.
fn background_io() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

/// What the progress dialog shows: operation, current file, counts, speed and remaining time.
#[derive(Clone)]
pub struct Snapshot {
    pub what: String,
    pub current: String,
    pub files: u64,
    pub total_files: u64,
    pub bytes: u64,
    pub total_bytes: u64,
    pub pct: u32,
    pub paused: bool,
    pub speed: u64, // bytes per second
    pub eta: Option<u64>, // seconds
}

/// `live`: while the job runs the file being worked on is shown as the next number (`shown_files`); a final
/// snapshot uses the raw count of finished items, so a cancelled job reports what it really removed.
fn snapshot_of(p: &Progress, live: bool) -> Snapshot {
    let (b, tb) = (p.bytes.load(Relaxed), p.total_bytes.load(Relaxed));
    let (f, tf) = (p.files.load(Relaxed), p.total_files.load(Relaxed));
    let pct = if tb > 0 { (b * 100 / tb) as u32 } else if tf > 0 { (f * 100 / tf) as u32 } else { 0 };
    let active = p.active_secs();
    let (mut speed, mut eta) = (0u64, None);
    if active >= 0.15 {
        if tb > 0 {
            speed = (b as f64 / active) as u64;
            if speed > 0 { eta = Some(((tb.saturating_sub(b) as f64 / speed as f64).ceil() as u64).min(359_999)); }
        } else if tf > 0 && f > 0 {
            let rate = f as f64 / active;
            if rate > 0.0 { eta = Some(((tf.saturating_sub(f) as f64 / rate).ceil() as u64).min(359_999)); }
        }
    }
    Snapshot {
        what: p.what.clone(),
        current: p.current.lock().ok().map(|s| s.clone()).unwrap_or_default(),
        files: if live { shown_files(f, tf) } else { f }, total_files: tf, bytes: b, total_bytes: tb,
        pct: pct.min(100), paused: p.is_paused(), speed, eta,
    }
}

/// A snapshot of the running job for the progress dialog; None while nothing runs.
pub fn progress() -> Option<Snapshot> {
    let j = JOB.lock().unwrap();
    j.as_ref().map(|p| snapshot_of(p, true))
}

/// The final snapshot of the job that just ended (taken before JOB was cleared), so a very short job still shows
/// its real counts and completion instead of the last polled state.
pub fn finished() -> Option<Snapshot> {
    FINISHED.lock().unwrap().clone()
}

/// Asks the running job to stop (copy/move, delete, pack, unpack). Half-made files or archives are cleaned up.
pub fn cancel() {
    if let Some(p) = JOB.lock().unwrap().as_ref() {
        p.cancel.store(true, Relaxed);
    }
}

/// Whether the last finished job stopped because it was cancelled.
pub fn last_cancelled() -> bool {
    LAST_CANCELLED.load(Relaxed)
}

pub fn last_failed() -> bool {
    LAST_FAILED.load(Relaxed)
}

/// Whether the running job is paused.
pub fn paused() -> bool {
    JOB.lock().unwrap().as_ref().is_some_and(|p| p.is_paused())
}

/// Pauses or resumes the running job.
pub fn set_paused(on: bool) {
    let j = JOB.lock().unwrap();
    let Some(p) = j.as_ref() else { return };
    let was = p.pause.swap(on, Relaxed);
    let elapsed = p.started.elapsed().as_millis() as u64;
    if on && !was {
        p.paused_at_ms.store(elapsed, Relaxed);
    } else if !on && was {
        let at = p.paused_at_ms.load(Relaxed);
        p.paused_total_ms.fetch_add(elapsed.saturating_sub(at), Relaxed);
        p.paused_at_ms.store(0, Relaxed);
    }
}

/// Flips pause on the running job and returns the new state.
pub fn toggle_pause() -> bool {
    let on = !paused();
    set_paused(on);
    on
}

/// What a job posts back to the window as WM_JOB: the error (if any), an undo record for a finished file
/// operation, and whether a failed job already changed the disk (so older undo entries must be blocked).
/// `cut`: a cut that fully arrived, with its clipboard sequence number (the clipboard may be emptied now).
pub(super) struct JobDone { pub err: Option<String>, pub undo: Option<UndoAction>, pub invalidate_undo: bool, pub cut: Option<u32> }

pub(super) enum JobProduct { Undo(UndoAction), Moved(UndoAction, u32), Invalidate, None }

struct JobError { message: String, invalidate_undo: bool }

impl From<String> for JobError {
    fn from(message: String) -> Self { Self { message, invalidate_undo: false } }
}

/// Runs `f` on a worker thread; its error and undo record are posted to `h` as WM_JOB (wp = Box<JobDone>).
fn spawn(h: isize, what: String, f: impl FnOnce(&Progress) -> Result<JobProduct, JobError> + Send + 'static) -> bool {
    if RUNNING.swap(true, Relaxed) {
        // one job at a time; a confirmed delete or pack must not just vanish
        super::warn(h as _, t!("Дождитесь окончания текущей операции и повторите.", "Wait for the running operation to finish, then try again.", ja: "実行中の操作が終わってから、もう一度お試しください。", pt: "Aguarde o término da operação atual e tente novamente.", zh: "请等待当前操作完成后重试。", es: "Espera a que termine la operación en curso y vuelve a intentarlo.", de: "Warten Sie, bis der laufende Vorgang beendet ist, und versuchen Sie es erneut.", fr: "Attendez la fin de l’opération en cours, puis réessayez.", tr: "Süren işlemin bitmesini bekleyip tekrar deneyin.", tw: "請等目前的作業完成後再試一次。"));
        return false;
    }
    let p = Progress::new(what);
    LAST_CANCELLED.store(false, Relaxed);
    LAST_FAILED.store(false, Relaxed);
    *FINISHED.lock().unwrap() = None; // a new job: the previous final snapshot is no longer relevant
    *JOB.lock().unwrap() = Some(p.clone());
    unsafe { super::progress::show(&p.what); } // the progress dialog reads JOB on its own timer
    let ticker = std::thread::spawn({
        let p = p.clone();
        move || {
            // repaint the status line a few times a second while the job runs
            while RUNNING.load(Relaxed) {
                unsafe { super::ui::status_dirty(h as _) };
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            drop(p);
        }
    });
    std::thread::spawn(move || {
        background_io(); // the whole job (walking, copying, deleting) stays friendly to the UI and other apps
        let r = f(&p);
        let last = snapshot_of(&p, false);
        LAST_CANCELLED.store(p.cancelled(), Relaxed);
        LAST_FAILED.store(r.is_err(), Relaxed);
        *FINISHED.lock().unwrap() = Some(last);
        *JOB.lock().unwrap() = None;
        RUNNING.store(false, Relaxed);
        unsafe { super::progress::job_ended(); } // wake the dialog now: it shows the result and closes without a wait for its timer
        let _ = ticker.join();
        let mut cut = None;
        let (err, undo, invalidate_undo) = match r {
            Ok(JobProduct::Undo(undo)) => (None, Some(undo), false),
            Ok(JobProduct::Moved(undo, seq)) => { cut = Some(seq); (None, Some(undo), false) }
            Ok(JobProduct::Invalidate) => (None, None, true),
            Ok(JobProduct::None) => (None, None, false),
            Err(e) => (Some(e.message), None, e.invalidate_undo),
        };
        let msg = Box::new(JobDone { err, undo, invalidate_undo, cut });
        let raw = Box::into_raw(msg);
        unsafe {
            if windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(h as _, super::WM_JOB, raw as usize, 0) == 0 {
                drop(Box::from_raw(raw)); // the window is gone: reclaim the payload instead of leaking it
            }
        }
    });
    true
}

// ---------- walking ----------

/// A file or folder to create: (source, path relative to the destination, size; None = folder).
type Entry = (PathBuf, PathBuf, Option<u64>);

fn is_folder_link(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| std::os::windows::fs::FileTypeExt::is_symlink_dir(&m.file_type()))
}

/// The first junction or folder link directly inside `dir` (walk skips them: following could loop or copy a whole drive).
fn folder_link_in(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| is_folder_link(p))
}

/// Everything under `src`, folders before their contents. Links and junctions to folders are not followed (no loops).
fn walk(src: &Path, rel: PathBuf, out: &mut Vec<Entry>) -> std::io::Result<()> {
    walk_in(src, rel, out, None, false)
}

/// Like `walk`, but stops early (returning no error) as soon as `stop` is set, so cancelling a huge tree is quick.
/// `links`: folder links are listed as folders (never entered), so a delete removes the link itself.
fn walk_in(src: &Path, rel: PathBuf, out: &mut Vec<Entry>, stop: Option<&AtomicBool>, links: bool) -> std::io::Result<()> {
    if stop.is_some_and(|s| s.load(Relaxed)) {
        return Ok(());
    }
    let md = fs::symlink_metadata(src)?;
    if links && is_folder_link(src) {
        out.push((src.to_path_buf(), rel, None));
    } else if md.is_dir() {
        out.push((src.to_path_buf(), rel.clone(), None));
        for e in fs::read_dir(src)? {
            let e = e?;
            if stop.is_some_and(|s| s.load(Relaxed)) {
                break;
            }
            walk_in(&e.path(), rel.join(e.file_name()), out, stop, links)?;
        }
    } else if md.file_type().is_symlink() && fs::metadata(src).is_ok_and(|m| m.is_dir()) {
        // a directory link: skipped on purpose
    } else {
        out.push((src.to_path_buf(), rel, Some(fs::metadata(src).map_or(md.len(), |m| m.len()))));
    }
    Ok(())
}

/// `name`, or "name (2).ext", "name (3).ext"... the first that does not exist in `dir`.
pub fn free_name(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    free_name_beside(dir, name, is_dir, &mut std::collections::HashSet::new())
}

/// Like `free_name`, but also skips the names already handed out to this batch (`taken`, lowercased), so pasting two
/// sources from different folders that share a name never gives both the same destination.
fn free_name_beside(dir: &Path, name: &str, is_dir: bool, taken: &mut std::collections::HashSet<String>) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !is_dir && !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    for n in 1.. {
        let candidate = if n == 1 { name.to_string() } else { format!("{stem} ({n}){ext}") };
        let key = candidate.to_lowercase();
        if !taken.contains(&key) {
            let p = dir.join(&candidate);
            if fs::symlink_metadata(&p).is_err() {
                taken.insert(key);
                return p;
            }
        }
    }
    unreachable!()
}

/// Whether `path` is `base` or lies under it, comparing components the way Windows does (case aside).
fn path_inside(path: &Path, base: &Path) -> bool {
    let mut path = path.components();
    for b in base.components() {
        match path.next() {
            Some(p) if p.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase() => {}
            _ => return false,
        }
    }
    true
}

/// Whether `to` is `src` or lies under it, comparing both lexical spellings and canonical targets (junctions, mapped
/// drives, UNC aliases, `\\?\` prefixes).
fn same_or_inside(to: &Path, src: &Path) -> bool {
    if path_inside(to, src) {
        return true;
    }
    fs::canonicalize(to)
        .ok()
        .zip(fs::canonicalize(src).ok())
        .is_some_and(|(to_c, src_c)| path_inside(&to_c, &src_c))
}

/// Plain paths on a drive (not shell items like a phone or a library), and the destination not inside a source.
pub fn can_fast_copy(from: &[PathBuf], to: &Path) -> bool {
    to.is_dir() && to.has_root() && !from.is_empty() && from.iter().all(|p| p.has_root() && fs::symlink_metadata(p).is_ok() && !same_or_inside(to, p))
}

/// `p` is the very item sitting at `dst` (same folder, maybe spelled differently: clipboard and address bar can differ).
fn is_itself(p: &Path, dst: &Path) -> bool {
    fs::canonicalize(p).ok().zip(fs::canonicalize(dst).ok()).is_some_and(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
}

/// Some source's name is already taken in `to` by another item. Copying a file into the folder it sits in is no clash:
/// our copier gives the new file " (2)" (Explorer's " - Copy"), while the shell refuses with "source and destination names
/// are the same". A file from elsewhere with a taken name still goes to the shell, which asks what to do (#433).
pub fn clashes(from: &[PathBuf], to: &Path) -> bool {
    from.iter().any(|p| {
        let Some(name) = p.file_name() else { return false };
        let dst = to.join(name);
        fs::symlink_metadata(&dst).is_ok() && !is_itself(p, &dst)
    })
}

/// The destination accepts new files without elevation (otherwise the shell copy asks for it).
pub fn writable(dir: &Path) -> bool {
    let t = dir.join(format!(".winrust-{}.tmp", std::process::id()));
    let ok = fs::File::create(&t).is_ok();
    let _ = fs::remove_file(&t);
    ok
}

/// Same volume: a move is a rename there, the shell does that instantly.
pub fn same_volume(a: &Path, b: &Path) -> bool {
    let root = |p: &Path| p.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    root(a).is_some() && root(a) == root(b)
}

// ---------- copying ----------

static SEEK_CACHE: [AtomicU8; 26] = [const { AtomicU8::new(0) }; 26]; // 0 unknown, 1 SSD, 2 spinning HDD
static DEVICE_CACHE: [AtomicU32; 26] = [const { AtomicU32::new(u32::MAX) }; 26]; // physical disk number per drive letter

/// Opens `\\.\X:` for a device query (no read/write access needed).
fn open_volume(slot: usize) -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::{Foundation::*, Storage::FileSystem::*};
    let letter = (b'A' + slot as u8) as char;
    let dev: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().chain([0]).collect();
    unsafe {
        let h = CreateFileW(dev.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        (h != INVALID_HANDLE_VALUE).then_some(h)
    }
}

fn drive_slot(p: &Path) -> Option<usize> {
    use std::path::{Component, Prefix};
    let b = match p.components().next()? {
        Component::Prefix(pre) => match pre.kind() {
            Prefix::Disk(b) | Prefix::VerbatimDisk(b) => b,
            _ => return None,
        },
        _ => return None,
    };
    let u = b.to_ascii_uppercase();
    u.is_ascii_uppercase().then(|| (u - b'A') as usize)
}

/// Drops cached seek-penalty results (e.g. when drives arrive or leave).
pub(crate) fn clear_seek_cache() {
    for c in &SEEK_CACHE {
        c.store(0, Relaxed);
    }
    for c in &DEVICE_CACHE {
        c.store(u32::MAX, Relaxed);
    }
}

/// Whether the volume is spinning: Some(true) HDD, Some(false) SSD, None when the probe could not tell
/// (not a drive letter, or the device query was refused).
fn seek_probe(p: &Path) -> Option<bool> {
    use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::*};
    let slot = drive_slot(p)?;
    match SEEK_CACHE[slot].load(Relaxed) {
        1 => return Some(false),
        2 => return Some(true),
        _ => {}
    }
    let h = open_volume(slot)?;
    let q = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceSeekPenaltyProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
    let mut d: DEVICE_SEEK_PENALTY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let mut n = 0u32;
    let ok = unsafe {
        DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, &q as *const _ as _, size_of::<STORAGE_PROPERTY_QUERY>() as u32, &mut d as *mut _ as _, size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32, &mut n, std::ptr::null_mut()) != 0
    };
    unsafe { windows_sys::Win32::Foundation::CloseHandle(h) };
    if !ok {
        return None;
    }
    SEEK_CACHE[slot].store(if d.IncursSeekPenalty { 2 } else { 1 }, Relaxed);
    Some(d.IncursSeekPenalty)
}

/// Whether the volume of `p` is a spinning disk (seeking costs time: avoid parallel I/O and background tree walks).
pub(crate) fn seek_penalty(p: &Path) -> bool {
    seek_probe(p) == Some(true)
}

/// The physical disk behind the drive letter of `p` (two partitions of one disk share their bandwidth).
fn physical_disk(p: &Path) -> Option<u32> {
    use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::*};
    let slot = drive_slot(p)?;
    let cached = DEVICE_CACHE[slot].load(Relaxed);
    if cached != u32::MAX {
        return Some(cached);
    }
    let h = open_volume(slot)?;
    let mut d: STORAGE_DEVICE_NUMBER = unsafe { std::mem::zeroed() };
    let mut n = 0u32;
    let ok = unsafe {
        DeviceIoControl(h, IOCTL_STORAGE_GET_DEVICE_NUMBER, std::ptr::null(), 0, &mut d as *mut _ as _, size_of::<STORAGE_DEVICE_NUMBER>() as u32, &mut n, std::ptr::null_mut()) != 0
    };
    unsafe { windows_sys::Win32::Foundation::CloseHandle(h) };
    if !ok {
        return None;
    }
    DEVICE_CACHE[slot].store(d.DeviceNumber, Relaxed);
    Some(d.DeviceNumber)
}

/// How many copy/delete threads the disks can take without starving the rest of the machine: one at a time on a
/// spinning disk (or between two partitions of one physical disk), two when a probe could not tell, and the usual
/// up-to-8 only when both ends are separate SSDs. A failed probe must never turn a slow disk into 8 parallel I/O
/// streams, which is what made moving a big folder freeze the window and the taskbar.
fn io_threads(from: &[PathBuf], to: Option<&Path>) -> usize {
    let probes: Vec<Option<bool>> = from.iter().map(|p| seek_probe(p)).collect();
    let dest = to.map(seek_probe);
    if probes.contains(&Some(true)) || dest == Some(Some(true)) {
        return 1;
    }
    if probes.iter().any(Option::is_none) || matches!(dest, Some(None)) {
        return 2;
    }
    if let Some(to) = to {
        // both ends are known SSDs: are they the same physical disk anyway?
        let (Some(a), Some(b)) = (from.first().and_then(|p| physical_disk(p)), physical_disk(to)) else { return 2 };
        if a == b {
            return 1;
        }
    }
    // two separate SSDs: eight parallel streams, as before, at the background priority set on each worker
    8
}

const BIG: u64 = 256 << 20;

/// CopyFileExW; big files without the cache (faster for them, and they do not push everything else out of memory).
/// Only on separate SSDs (`unbuffered`): on a spinning disk unbuffered I/O makes the head seek between the small
/// alternating reads of the source and writes of the copy, cutting a same-disk copy to ~58 MB/s where the cached
/// copy reaches ~120 MB/s (and a read-a-big-block-then-write-it loop ~140 MB/s).
fn copy_file(src: &Path, dst: &Path, size: u64, unbuffered: bool, p: &Progress) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{COPY_FILE_FAIL_IF_EXISTS, COPY_FILE_NO_BUFFERING, CopyFileExW};
    unsafe extern "system" fn cb(_total: i64, done: i64, _st: i64, _sd: i64, _id: u32, _r: u32, _s: *mut core::ffi::c_void, _d: *mut core::ffi::c_void, data: *const core::ffi::c_void) -> u32 {
        let (prog, last) = unsafe { &mut *(data as *mut (&Progress, u64)) };
        prog.bytes.fetch_add(done as u64 - *last, Relaxed);
        *last = done as u64;
        // PROGRESS_CANCEL (1) or PROGRESS_CONTINUE (0); while paused the callback holds the copy in place
        if !prog.wait() { 1 } else { 0 }
    }
    let w = |p: &Path| -> Vec<u16> { std::os::windows::ffi::OsStrExt::encode_wide(p.as_os_str()).chain([0]).collect() };
    let run = |flags: u32, state: &mut (&Progress, u64)| -> std::io::Result<()> {
        let ok = unsafe { CopyFileExW(w(src).as_ptr(), w(dst).as_ptr(), Some(cb), state as *mut _ as _, std::ptr::null_mut(), flags) } != 0;
        if ok { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    };
    let existed = dst.symlink_metadata().is_ok(); // a file that was there before is never removed below
    let mut state: (&Progress, u64) = (p, 0);
    let raw = unbuffered && size >= BIG;
    let mut result = run(COPY_FILE_FAIL_IF_EXISTS | if raw { COPY_FILE_NO_BUFFERING } else { 0 }, &mut state);
    // Unbuffered CopyFileEx is not supported by every file system or removable reader (exFAT SD cards report an OS
    // error): retry the same file with the system cache (#1015). Never retry when the destination exists
    // (ERROR_FILE_EXISTS 80 or ERROR_ALREADY_EXISTS 183): removing it would delete someone else's file.
    if raw && !existed && result.as_ref().is_err_and(|e| !matches!(e.raw_os_error(), Some(80 | 183)) && !p.cancelled()) {
        p.bytes.fetch_sub(state.1, Relaxed); // the first attempt's callback progress is counted again below
        let _ = fs::remove_file(dst); // no half file from the failed unbuffered attempt
        state = (p, 0);
        result = run(COPY_FILE_FAIL_IF_EXISTS, &mut state);
    }
    match result {
        Ok(()) => {
            p.bytes.fetch_add(size.saturating_sub(state.1), Relaxed); // empty files and anything the callback did not report
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// Copies `from` into `to` (names that exist there get " (2)"); `cut` (the clipboard sequence number) = a move across
/// drives: the sources go away only when every file arrived.
pub fn copy(h: isize, from: Vec<PathBuf>, to: PathBuf, cut: Option<u32>) -> bool {
    let then_delete = cut.is_some();
    let what = if then_delete { t!("Перемещение", "Moving", ja: "移動中", pt: "Movendo", zh: "正在移动", es: "Moviendo", de: "Verschieben", fr: "Déplacement", tr: "Taşınıyor", tw: "正在移動") } else { t!("Копирование", "Copying", ja: "コピー中", pt: "Copiando", zh: "正在复制", es: "Copiando", de: "Kopieren", fr: "Copie", tr: "Kopyalanıyor", tw: "正在複製") }.to_string();
    spawn(h, what, move |p| {
        let pairs = match copy_now(&from, &to, then_delete, p).map_err(|(message, invalidate_undo)| JobError { message, invalidate_undo })? {
            Copied::Done(pairs) => pairs,
            Copied::Cancelled => return Ok(JobProduct::Invalidate), // the destination was rolled back, the list just refreshes
            Copied::PartiallyMoved(moved) => return Ok(JobProduct::Undo(UndoAction::Move(moved))), // the items already moved stay undoable
        };
        Ok(match cut {
            Some(seq) => JobProduct::Moved(UndoAction::Move(pairs), seq),
            None => JobProduct::Undo(UndoAction::Copy(pairs)),
        })
    })
}

/// Outcome of a copy that did not fail: finished, cancelled and rolled back (the destination is as it was), or a
/// multi-item move cancelled during its final delete phase.
#[derive(Debug)]
enum Copied {
    Done(Vec<(PathBuf, PathBuf)>),
    Cancelled,
    /// A move cancelled after the copy finished: `moved` items were already removed from the source and stay at the
    /// destination; every other item is still at its source and its destination copy was removed again.
    PartiallyMoved(Vec<(PathBuf, PathBuf)>),
}

/// Removes whatever a cancelled copy already made at the destination tops.
fn rollback_tops(tops: &[(PathBuf, PathBuf)]) {
    for (_, dst) in tops {
        if let Ok(m) = fs::symlink_metadata(dst) {
            let _ = if m.is_dir() { fs::remove_dir_all(dst) } else { fs::remove_file(dst) };
        }
    }
}

/// Removes the sources of a cross-volume move whose copy phase finished, one top-level item at a time.
/// Only what was copied is removed: a file that arrived or grew during the copy stays, with its folders.
/// Cancel (and Pause) are checked before each top-level item, so a move with several items stops at the next item
/// boundary. On cancel the items already removed from the source stay moved at the destination (and are returned
/// as undoable), while the remaining items stay at their source and the copies made for them at the destination are
/// removed again, so nothing stays duplicated.
fn finish_move(tops: &[(PathBuf, PathBuf)], entries: &[Entry], p: &Progress) -> Result<Copied, String> {
    finish_move_with(tops, entries, p, || p.wait())
}

/// `remove_file` / `remove_dir` that also takes read-only items.
#[allow(clippy::permissions_set_readonly_false)] // Windows only: it clears the read-only attribute
fn remove_entry(p: &Path, dir: bool) -> std::io::Result<()> {
    let remove = || if dir { fs::remove_dir(p) } else { fs::remove_file(p) };
    remove().or_else(|e| {
        if e.kind() != std::io::ErrorKind::PermissionDenied { return Err(e); }
        let mut perm = fs::symlink_metadata(p)?.permissions();
        perm.set_readonly(false);
        fs::set_permissions(p, perm)?;
        remove()
    })
}

/// The source no longer matches its copy (which kept its time): another size, or written to since. FAT rounds times to 2 s.
fn changed_since_copy(src: &Path, copy: &Path) -> bool {
    let Ok(a) = fs::metadata(src) else { return false };
    let Ok(b) = fs::metadata(copy) else { return true };
    let apart = match (a.modified(), b.modified()) {
        (Ok(x), Ok(y)) => x.duration_since(y).unwrap_or_else(|e| e.duration()),
        _ => Default::default(),
    };
    a.len() != b.len() || apart > std::time::Duration::from_secs(2)
}

/// Removes from the source what was copied to `dst`; what could not be removed goes into `left`.
fn remove_copied(dst: &Path, entries: &[Entry], left: &mut Vec<(PathBuf, std::io::Error)>) {
    let (Some(to), Some(top)) = (dst.parent(), dst.file_name()) else { return };
    // reversed: contents before their folders
    for (src, rel, size) in entries.iter().rev().filter(|e| e.1.starts_with(top)) {
        let r = if size.is_some() && changed_since_copy(src, &to.join(rel)) {
            Err(std::io::Error::other(t!("файл изменился во время копирования", "the file changed while it was being copied", ja: "コピー中にファイルが変更されました", pt: "o arquivo mudou durante a cópia", zh: "文件在复制过程中发生了变化", es: "el archivo cambió durante la copia", de: "die Datei wurde während des Kopierens geändert", fr: "le fichier a changé pendant la copie", tr: "dosya kopyalanırken değişti", tw: "檔案在複製期間已變更")))
        } else {
            remove_entry(src, size.is_none())
        };
        if let Err(e) = r {
            if e.kind() != std::io::ErrorKind::NotFound { left.push((src.clone(), e)); }
        }
    }
}

fn finish_move_with(tops: &[(PathBuf, PathBuf)], entries: &[Entry], p: &Progress, mut wait: impl FnMut() -> bool) -> Result<Copied, String> {
    let mut left = Vec::new();
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (i, (src, dst)) in tops.iter().enumerate() {
        if !wait() {
            rollback_tops(&tops[i..]);
            return Ok(if moved.is_empty() { Copied::Cancelled } else { Copied::PartiallyMoved(moved) });
        }
        p.set_current(src);
        remove_copied(dst, entries, &mut left);
        moved.push((src.clone(), dst.clone()));
    }
    if let Some((path, e)) = left.first() {
        return Err(tf!("Скопировано, но не удалось удалить {}: {}", "Copied, but {} could not be removed: {}", ja: "コピーしましたが、{} を削除できませんでした: {}", pt: "Copiado, mas não foi possível remover {}: {}", zh: "已复制，但无法删除 {}：{}", es: "Copiado, pero no se pudo eliminar {}: {}", de: "Kopiert, aber {} konnte nicht entfernt werden: {}", fr: "Copié, mais impossible de supprimer {} : {}", tr: "Kopyalandı, ancak {} kaldırılamadı: {}", tw: "已複製，但無法刪除 {}：{}", path.display(), e));
    }
    Ok(Copied::Done(moved))
}

fn keep_attributes(src: &Path, dst: &Path) {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use windows_sys::Win32::Storage::FileSystem::*;
    let Ok(m) = fs::metadata(src) else { return };
    let marks = m.file_attributes() & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
    if marks != 0 {
        let path: Vec<u16> = dst.as_os_str().encode_wide().chain([0]).collect();
        unsafe { SetFileAttributesW(path.as_ptr(), marks) };
    }
}

fn copy_now(from: &[PathBuf], to: &Path, then_delete: bool, p: &Progress) -> Result<Copied, (String, bool)> {
    let mutated = AtomicBool::new(false);
    let result = (|| -> Result<Copied, String> {
    let mut entries = vec![];
    let mut tops = Vec::new();
    let mut taken = std::collections::HashSet::new();
    if then_delete {
        let to_c = fs::canonicalize(to).map_err(|e| format!("{}: {e}", to.display()))?;
        for src in from {
            let src_c = fs::canonicalize(src).map_err(|e| format!("{}: {e}", src.display()))?;
            if path_inside(&to_c, &src_c) {
                return Err(tf!("Нельзя переместить {} в себя или свою подпапку", "Cannot move {} into itself or its subfolder", ja: "{} を自身またはサブフォルダーに移動できません", pt: "Não é possível mover {} para dentro de si mesmo ou de uma subpasta", zh: "无法将 {} 移动到其自身或其子文件夹中", es: "No se puede mover {} dentro de sí mismo o de una subcarpeta", de: "{} kann nicht in sich selbst oder einen Unterordner verschoben werden", fr: "Impossible de déplacer {} dans lui-même ou un sous-dossier", tr: "{} kendisinin veya alt klasörünün içine taşınamaz", tw: "無法將 {} 移動至其自身或其子資料夾中", src.display()));
            }
        }
    }
    for src in from {
        if !p.wait() { return Ok(Copied::Cancelled); }
        let name = src.file_name().ok_or_else(|| format!("{}: no name", src.display()))?.to_string_lossy().into_owned();
        let top = free_name_beside(to, &name, src.is_dir(), &mut taken);
        tops.push((src.clone(), top.clone()));
        walk_in(src, PathBuf::from(top.file_name().unwrap()), &mut entries, Some(&p.cancel), false).map_err(|e| format!("{}: {e}", src.display()))?;
        if !p.wait() { return Ok(Copied::Cancelled); }
    }
    p.total_files.store(entries.iter().filter(|e| e.2.is_some()).count() as u64, Relaxed);
    p.total_bytes.store(entries.iter().filter_map(|e| e.2).sum(), Relaxed);
    for (_, rel, size) in &entries {
        if !p.wait() {
            rollback_tops(&tops);
            return Ok(Copied::Cancelled);
        }
        if size.is_none() {
            fs::create_dir_all(to.join(rel)).map_err(|e| format!("{}: {e}", to.join(rel).display()))?;
            mutated.store(true, Relaxed);
        }
    }
    let mut files: Vec<&Entry> = entries.iter().filter(|e| e.2.is_some()).collect();
    files.sort_by_key(|e| std::cmp::Reverse(e.2)); // big ones first: the small ones fill the gaps at the end
    let threads = io_threads(from, Some(to));
    let separate_ssds = threads == 8; // io_threads gives 8 only when both ends are different SSDs
    let next = AtomicU64::new(0);
    let errors: Mutex<Vec<String>> = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                background_io(); // the copy threads themselves, not only the job thread, must yield the disks
                while p.wait() {
                    let Some(e) = files.get(next.fetch_add(1, Relaxed) as usize) else { break; };
                    if !p.wait() { break; }
                    p.set_current(&e.1);
                    let dst = to.join(&e.1);
                    match copy_file(&e.0, &dst, e.2.unwrap(), separate_ssds, p) {
                        Ok(()) => {
                            mutated.store(true, Relaxed);
                            _ = p.files.fetch_add(1, Relaxed);
                        }
                        Err(_) if p.cancelled() => {
                            let _ = fs::remove_file(&dst); // CopyFileEx stopped in the middle: no half file left behind
                        }
                        Err(err) => {
                            if fs::symlink_metadata(&dst).is_ok() { mutated.store(true, Relaxed); } // a partial file may remain
                            errors.lock().unwrap().push(format!("{}: {err}", e.0.display()));
                        }
                    }
                }
            });
        }
    });
    if p.cancelled() {
        rollback_tops(&tops);
        return Ok(Copied::Cancelled);
    }
    let errors = errors.into_inner().unwrap();
    if !errors.is_empty() {
        let more = if errors.len() > 5 { tf!("\n… и ещё {}", "\n… and {} more", ja: "\n… ほか {} 件", pt: "\n… e mais {}", zh: "\n… 还有 {} 个", es: "\n… y {} más", de: "\n… und {} weitere", fr: "\n… et {} de plus", tr: "\n… ve {} tane daha", tw: "\n… 還有 {} 個", errors.len() - 5) } else { String::new() };
        let kept = if then_delete { t!("\nИз источника ничего не удалено.", "\nNothing was deleted from the source.", ja: "\nコピー元からは何も削除されていません。", pt: "\nNada foi excluído da origem.", zh: "\n源位置未删除任何内容。", es: "\nNo se eliminó nada del origen.", de: "\nAus der Quelle wurde nichts gelöscht.", fr: "\nRien n’a été supprimé de la source.", tr: "\nKaynaktan hiçbir şey silinmedi.", tw: "\n來源未刪除任何項目。") } else { "" };
        return Err(tf!("Не скопировано файлов: {}\n{}{}{}", "{} file(s) were not copied:\n{}{}{}", ja: "{} 個のファイルをコピーできませんでした:\n{}{}{}", pt: "{} arquivo(s) não copiado(s):\n{}{}{}", zh: "{} 个文件未复制：\n{}{}{}", es: "{} archivo(s) sin copiar:\n{}{}{}", de: "{} Datei(en) nicht kopiert:\n{}{}{}", fr: "{} fichier(s) non copié(s) :\n{}{}{}", tr: "{} dosya kopyalanmadı:\n{}{}{}", tw: "{} 個檔案未複製：\n{}{}{}", errors.len(), errors[..errors.len().min(5)].join("\n"), more, kept));
    }
    if then_delete {
        if !p.wait() {
            rollback_tops(&tops);
            return Ok(Copied::Cancelled);
        }
        if let Some(l) = entries.iter().filter(|e| e.2.is_none()).find_map(|e| folder_link_in(&e.0)).or_else(|| from.iter().find(|s| is_folder_link(s)).cloned()) {
            return Err(tf!("Скопировано, но ссылки на папки не переносятся: {}", "Copied, but folder links are not moved: {}", ja: "コピーしましたが、フォルダー リンクは移動されません: {}", pt: "Copiado, mas links de pasta não são movidos: {}", zh: "已复制，但文件夹链接不会移动：{}", es: "Copiado, pero los vínculos a carpetas no se mueven: {}", de: "Kopiert, aber Ordnerverknüpfungen werden nicht verschoben: {}", fr: "Copié, mais les liens de dossier ne sont pas déplacés : {}", tr: "Kopyalandı, ancak klasör bağlantıları taşınmaz: {}", tw: "已複製，但資料夾連結不會移動：{}", l.display()) + t!("\nИз источника ничего не удалено.", "\nNothing was deleted from the source.", ja: "\nコピー元からは何も削除されていません。", pt: "\nNada foi excluído da origem.", zh: "\n源位置未删除任何内容。", es: "\nNo se eliminó nada del origen.", de: "\nAus der Quelle wurde nichts gelöscht.", fr: "\nRien n’a été supprimé de la source.", tr: "\nKaynaktan hiçbir şey silinmedi.", tw: "\n來源未刪除任何項目。"));
        }
    }
    // hidden / system / read-only marks of the folders (files keep theirs through CopyFileExW)
    for (src, rel, _) in entries.iter().filter(|e| e.2.is_none()) {
        keep_attributes(src, &to.join(rel));
    }
    if then_delete {
        return finish_move(&tops, &entries, p);
    }
    Ok(Copied::Done(tops))
    })();
    result.map_err(|message| (message, mutated.load(Relaxed)))
}

/// Deletes files and folders on the background thread instead of blocking the UI on a huge tree. Files are removed
/// on several threads (big ones first), then the empty folders are removed deepest-first. Folder links are removed
/// as links, never followed. Used for permanent deletes of large trees.
pub fn delete(h: isize, from: Vec<PathBuf>) -> bool {
    let what = t!("Удаление", "Deleting", ja: "削除中", pt: "Excluindo", zh: "正在删除", es: "Eliminando", de: "Löschen", fr: "Suppression", tr: "Siliniyor", tw: "正在刪除").to_string();
    spawn(h, what, move |p| {
        let mut entries = vec![];
        for src in &from {
            if !p.wait() { return Ok(JobProduct::Invalidate); }
            walk_in(src, PathBuf::new(), &mut entries, Some(&p.cancel), true).map_err(|e| JobError { message: format!("{}: {e}", src.display()), invalidate_undo: false })?;
            if p.cancelled() { return Ok(JobProduct::Invalidate); } // nothing was removed yet
        }
        let files: Vec<PathBuf> = entries.iter().filter(|e| e.2.is_some()).map(|e| e.0.clone()).collect();
        let folders: Vec<PathBuf> = entries.iter().filter(|e| e.2.is_none()).map(|e| e.0.clone()).collect();
        p.total_files.store(files.len() as u64, Relaxed);
        p.total_bytes.store(files.iter().filter_map(|p| fs::symlink_metadata(p).ok().map(|m| m.len())).sum(), Relaxed);
        let threads = io_threads(&from, None);
        let next = AtomicU64::new(0);
        let errors: Mutex<Vec<String>> = Mutex::new(vec![]);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    background_io();
                    while p.wait() {
                        let Some(path) = files.get(next.fetch_add(1, Relaxed) as usize) else { break; };
                        if !p.wait() { break; }
                        p.set_current(path);
                        let len = fs::symlink_metadata(path).ok().map(|m| m.len()).unwrap_or(0);
                        match remove_entry(path, false) {
                            Ok(()) => {
                                p.bytes.fetch_add(len, Relaxed);
                                p.files.fetch_add(1, Relaxed);
                            }
                            Err(e) => errors.lock().unwrap().push(format!("{}: {e}", path.display())),
                        }
                    }
                });
            }
        });
        if p.cancelled() {
            return Ok(JobProduct::Invalidate); // stop: the list refreshes to show what is already gone
        }
        // deepest first so children are gone before their parent
        let mut folders = folders;
        folders.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for dir in &folders {
            if !p.wait() { return Ok(JobProduct::Invalidate); }
            p.set_current(dir);
            if let Err(e) = remove_entry(dir, true) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    errors.lock().unwrap().push(format!("{}: {e}", dir.display()));
                }
            }
            p.files.fetch_add(1, Relaxed);
        }
        let errors = errors.into_inner().unwrap();
        if !errors.is_empty() {
            return Err(JobError { message: tf!("Не удалено: {}", "Could not delete: {}", ja: "削除できませんでした: {}", pt: "Não foi possível excluir: {}", zh: "无法删除：{}", es: "No se pudo eliminar: {}", de: "Konnte nicht löschen: {}", fr: "Impossible de supprimer : {}", tr: "Silinemedi: {}", tw: "無法刪除：{}", errors[..errors.len().min(5)].join("\n")), invalidate_undo: true });
        }
        Ok(JobProduct::Invalidate)
    })
}

/// Delete to the Recycle Bin on a background thread, so a huge folder never freezes the file manager. The shell's
/// IFileOperation runs in its own apartment; the undo record is built from the items the shell reports.
pub fn recycle_delete(h: isize, from: Vec<PathBuf>) -> bool {
    let what = t!("Удаление в корзину", "Deleting to the Recycle Bin", ja: "ごみ箱へ削除中", pt: "Excluindo para a Lixeira", zh: "正在删除到回收站", es: "Eliminando a la Papelera de reciclaje", de: "In den Papierkorb löschen", fr: "Suppression vers la Corbeille", tr: "Geri Dönüşüm Kutusuna siliniyor", tw: "正在刪除至資源回收筒").to_string();
    spawn(h, what, move |p| {
        super::sh::init(); // the shell's file operation needs an STA of its own
        // the cancel / pause flags are shared with the shell's progress sink: Cancel returns E_ABORT between items,
        // Pause blocks the callback, and PostDeleteItem counts the items actually removed (the shell's own
        // UpdateProgress counts copy units, two per file, not items)
        p.total_files.store(from.len() as u64, Relaxed);
        let r = super::sh::delete_recycle(h as *mut _, &from, p.cancel.clone(), p.pause.clone(), p.files.clone());
        let cancelled = matches!(r.outcome, super::sh::Outcome::Cancelled) || p.cancelled();
        let mut fresh: Vec<super::recycle::Item> = r.new_paths.iter().filter_map(|p| super::recycle::item_for_data(p)).collect();
        if fresh.is_empty() && !r.deleted.is_empty() {
            fresh = super::recycle::list_for(&r.deleted);
        }
        p.files.fetch_max(r.deleted.len() as u64, Relaxed);
        if !fresh.is_empty() {
            Ok(JobProduct::Undo(UndoAction::Recycle(fresh))) // whatever reached the bin before the cancel can still be put back
        } else if cancelled {
            Ok(JobProduct::Invalidate)
        } else if !r.deleted.is_empty() || (matches!(r.outcome, super::sh::Outcome::Done) && from.iter().any(|p| fs::symlink_metadata(p).is_err())) {
            Ok(JobProduct::Invalidate) // went somewhere we cannot put back (a phone, a permanent delete)
        } else if let super::sh::Outcome::Failed(e) = &r.outcome {
            Err(JobError { message: e.clone(), invalidate_undo: true })
        } else {
            Ok(JobProduct::None)
        }
    })
}

// ---------- ZIP / 7z ----------

/// Files at most this big are compressed on worker threads in memory; bigger ones are streamed by the writer itself.
const PAR_MAX: u64 = 64 << 20;

pub fn zip(h: isize, from: Vec<PathBuf>, dest: PathBuf) -> bool {
    let what = tf!("Упаковка {}", "Packing {}", ja: "{} を圧縮中", pt: "Compactando {}", zh: "正在压缩 {}", es: "Comprimiendo {}", de: "{} wird gepackt", fr: "Création de l’archive {}", tr: "{} paketleniyor", tw: "正在壓縮 {}", dest.file_name().unwrap_or_default().to_string_lossy());
    spawn(h, what, move |p| {
        let r = zip_now(&from, &dest, p).inspect_err(|_| _ = fs::remove_file(&dest));
        if p.cancelled() { return Ok(JobProduct::None); }
        r.map(|_| JobProduct::Invalidate).map_err(Into::into)
    })
}

/// Archive name of an entry: forward slashes, as ZIP wants.
fn zip_name(rel: &Path) -> String {
    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn zip_now(from: &[PathBuf], dest: &Path, p: &Progress) -> Result<(), String> {
    use crate::zipx::{self, Prepared, Writer};
    let mut entries = vec![];
    for src in from {
        let name = src.file_name().ok_or_else(|| format!("{}: no name", src.display()))?;
        walk(src, PathBuf::from(name), &mut entries).map_err(|e| format!("{}: {e}", src.display()))?;
    }
    entries.retain(|e| e.0 != dest); // packing the folder the archive is written into
    p.total_files.store(entries.iter().filter(|e| e.2.is_some()).count() as u64, Relaxed);
    p.total_bytes.store(entries.iter().filter_map(|e| e.2).sum(), Relaxed);
    let file = fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut w = Writer::new(std::io::BufWriter::with_capacity(1 << 20, file));
    let err = |e: &dyn std::fmt::Display, path: &Path| format!("{}: {e}", path.display());
    for (src, rel, size) in &entries {
        if size.is_none() {
            w.add_dir(&zip_name(rel), zipx::dos_time(src)).map_err(|e| err(&e, src))?;
        }
    }
    let small: Vec<&Entry> = entries.iter().filter(|e| e.2.is_some_and(|s| s <= PAR_MAX)).collect();
    let hdd = from.iter().any(|p| seek_penalty(p)) || seek_penalty(dest);
    let threads = if hdd { 1 } else { std::thread::available_parallelism().map_or(4, |n| n.get()) };
    let next = AtomicU64::new(0);
    let (tx, rx) = std::sync::mpsc::sync_channel::<Result<Prepared, String>>(threads * 2); // bounded: memory stays small
    let written: Result<(), String> = std::thread::scope(|s| {
        for _ in 0..threads {
            let tx = tx.clone();
            let (small, next) = (&small, &next);
            s.spawn(move || {
                while let Some(e) = small.get(next.fetch_add(1, Relaxed) as usize) {
                    if !p.wait() { break; }
                    let r = zipx::prepare(zip_name(&e.1), &e.0).map_err(|x| format!("{}: {x}", e.0.display()));
                    if tx.send(r).is_err() {
                        break; // the writer gave up
                    }
                }
            });
        }
        drop(tx);
        for r in rx {
            if !p.wait() {
                return Err(t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消").to_string());
            }
            let f = r?;
            let n = f.uncompressed_size();
            w.add_prepared(f).map_err(|e| e.to_string())?;
            p.bytes.fetch_add(n, Relaxed);
            p.files.fetch_add(1, Relaxed);
        }
        Ok(())
    });
    written?;
    for (src, rel, _) in entries.iter().filter(|e| e.2.is_some_and(|s| s > PAR_MAX)) {
        if !p.wait() { return Err(t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消").to_string()); }
        p.set_current(rel);
        w.add_stream(zip_name(rel), src, |n| { p.bytes.fetch_add(n, Relaxed); p.wait() }).map_err(|e| err(&e, src))?;
        p.files.fetch_add(1, Relaxed);
    }
    w.finish().map_err(|e| err(&e, dest))?;
    Ok(())
}

pub fn is_archive(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("7z"))
}

/// Unpacks each archive into a new folder named after it, next to it.
pub fn extract(h: isize, archives: Vec<PathBuf>, dir: PathBuf) -> bool {
    let what = tf!("Распаковка {}", "Extracting {}", ja: "{} を展開中", pt: "Extraindo {}", zh: "正在解压 {}", es: "Extrayendo {}", de: "{} wird entpackt", fr: "Extraction de {}", tr: "{} çıkarılıyor", tw: "正在解壓縮 {}", archives.iter().map(|a| a.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>().join(", "));
    spawn(h, what, move |p| {
        p.total_files.store(archives.len() as u64, Relaxed);
        for a in &archives {
            if !p.wait() { return Ok(JobProduct::None); }
            p.set_current(a);
            let stem = a.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let out = free_name(&dir, &stem, true);
            let r = extract_with(a, &out, p);
            if r.is_err() && p.cancelled() {
                let _ = fs::remove_dir_all(&out); // the folder is the one just made for this archive
                return Ok(JobProduct::None);
            }
            r.map_err(|e| format!("{}: {e}", a.display()))?;
            p.files.fetch_add(1, Relaxed);
        }
        Ok(JobProduct::Invalidate)
    })
}

/// Takes the chosen things of a browsed archive out into `out`, a folder that does not exist yet.
pub fn extract_names(h: isize, archive: PathBuf, names: Vec<String>, out: PathBuf) -> bool {
    let what = tf!("Распаковка {}", "Extracting {}", ja: "{} を展開中", pt: "Extraindo {}", zh: "正在解压 {}", es: "Extrayendo {}", de: "{} wird entpackt", fr: "Extraction de {}", tr: "{} çıkarılıyor", tw: "正在解壓縮 {}", archive.file_name().unwrap_or_default().to_string_lossy());
    spawn(h, what, move |p| {
        p.set_current(&archive);
        let r = crate::zipx::extract_some_with(&archive, &names, &out, |t| _ = p.total_bytes.fetch_add(t, Relaxed), |n| { p.bytes.fetch_add(n, Relaxed); p.wait() });
        if r.is_err() && p.cancelled() {
            let _ = fs::remove_dir_all(&out); // made just now, for this
            return Ok(JobProduct::None);
        }
        r.map_err(|e| format!("{}: {e}", archive.display()))?;
        Ok(JobProduct::Invalidate)
    })
}

/// A 7z entry's data that stops when the job is cancelled (and waits while it is paused).
struct Stoppable<'a>(&'a mut dyn std::io::Read, &'a Progress);

impl std::io::Read for Stoppable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // not `Interrupted`: io::copy would just try again
        if !self.1.wait() { return Err(std::io::Error::other("cancelled")); }
        self.0.read(buf)
    }
}

/// Entry names that would land outside `out` are refused (zip-slip).
#[cfg(test)]
fn extract_one(archive: &Path, out: &Path) -> Result<(), String> {
    extract_with(archive, out, &Progress::new(String::new()))
}

fn extract_with(archive: &Path, out: &Path, p: &Progress) -> Result<(), String> {
    if !p.wait() { return Err(t!("Отменено", "Cancelled", ja: "キャンセルされました", pt: "Cancelado", zh: "已取消", es: "Cancelado", de: "Abgebrochen", fr: "Annulé", tr: "İptal edildi", tw: "已取消").to_string()); }
    let is7z = archive.extension().is_some_and(|e| e.eq_ignore_ascii_case("7z"));
    if is7z {
        let r = sevenz_rust2::decompress_file_with_extract_fn(archive, out, |entry, data, path| {
            if !p.wait() { return Ok(false); }
            sevenz_rust2::default_entry_extract_fn(entry, &mut Stoppable(data, p), path)
        });
        if p.cancelled() { return Err("cancelled".into()); }
        return r.map_err(|e| e.to_string());
    }
    crate::zipx::extract(archive, out, |t| _ = p.total_bytes.fetch_add(t, Relaxed), |n| { p.bytes.fetch_add(n, Relaxed); p.wait() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt; // creation_flags: the test exe has no console, so a console child would open a window

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rx-jobs-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn tree(root: &Path) {
        fs::create_dir_all(root.join("src/a/b")).unwrap();
        fs::write(root.join("src/one.txt"), "hello").unwrap();
        fs::write(root.join("src/a/two.bin"), vec![7u8; 300_000]).unwrap();
        fs::write(root.join("src/a/b/empty"), "").unwrap();
    }

    #[test]
    fn the_shown_file_number_is_the_one_in_progress() {
        assert_eq!(shown_files(0, 1), 1, "a single file being copied is the first one");
        assert_eq!(shown_files(0, 5), 1);
        assert_eq!(shown_files(3, 5), 4);
        assert_eq!(shown_files(5, 5), 5, "never past the total");
        assert_eq!(shown_files(0, 0), 0, "no count while the tree is still being walked");
    }

    #[test]
    fn free_names() {
        let d = tmp("names");
        fs::write(d.join("x.txt"), "").unwrap();
        fs::create_dir(d.join("dir.v2")).unwrap();
        assert_eq!(free_name(&d, "x.txt", false), d.join("x (2).txt"));
        assert_eq!(free_name(&d, "y.txt", false), d.join("y.txt"));
        assert_eq!(free_name(&d, "dir.v2", true), d.join("dir.v2 (2)"));
        assert_eq!(free_name(&d, ".gitignore", false), d.join(".gitignore"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_taken_name_is_a_clash() {
        let (src, dst) = (tmp("clash-src"), tmp("clash-dst"));
        fs::write(src.join("a.txt"), "src").unwrap();
        fs::write(src.join("b.txt"), "b").unwrap();
        fs::create_dir(src.join("sub")).unwrap();
        assert!(!clashes(&[src.join("a.txt"), src.join("b.txt"), src.join("sub")], &dst), "an empty destination");
        fs::write(dst.join("A.TXT"), "dst").unwrap(); // names are compared the way NTFS does: case aside
        assert!(clashes(&[src.join("b.txt"), src.join("a.txt")], &dst));
        assert!(!clashes(&[src.join("b.txt")], &dst));
        fs::create_dir(dst.join("sub")).unwrap();
        assert!(clashes(&[src.join("sub")], &dst), "a folder of the same name");
        assert!(!clashes(&[src.join("b.txt"), src.join("sub")], &src), "a paste into the folder it came from is not a clash");
        assert!(clashes(&[dst.join("A.TXT")], &src), "another folder's file of the same name is");
        let _ = (fs::remove_dir_all(&src), fs::remove_dir_all(&dst));
    }

    #[test]
    fn a_copy_in_its_own_folder_gets_a_free_name() {
        let d = tmp("in-place");
        fs::write(d.join("a.txt"), "x").unwrap();
        fs::write(d.join("b.txt"), "y").unwrap();
        let from = vec![d.join("a.txt"), d.join("b.txt")];
        assert!(!clashes(&from, &d));
        copy_now(&from, &d, false, &Progress::new(String::new())).unwrap();
        assert_eq!((fs::read_to_string(d.join("a.txt")).unwrap(), fs::read_to_string(d.join("b.txt")).unwrap()), ("x".into(), "y".into()));
        assert_eq!((fs::read_to_string(d.join("a (2).txt")).unwrap(), fs::read_to_string(d.join("b (2).txt")).unwrap()), ("x".into(), "y".into()));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn same_named_sources_get_separate_destinations() {
        let (a, b, dst) = (tmp("samename-a"), tmp("samename-b"), tmp("samename-dst"));
        fs::write(a.join("a.txt"), "first").unwrap();
        fs::write(b.join("a.txt"), "second").unwrap();
        fs::write(a.join("Photo.jpg"), "big").unwrap();
        fs::write(b.join("photo.jpg"), "small").unwrap();
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::write(a.join("sub/one.txt"), "one").unwrap();
        fs::create_dir_all(b.join("sub")).unwrap();
        fs::write(b.join("sub/two.txt"), "two").unwrap();
        let from = vec![a.join("a.txt"), b.join("a.txt"), a.join("Photo.jpg"), b.join("photo.jpg"), a.join("sub"), b.join("sub")];
        copy_now(&from, &dst, false, &Progress::new(String::new())).unwrap();
        assert_eq!((fs::read_to_string(dst.join("a.txt")).unwrap(), fs::read_to_string(dst.join("a (2).txt")).unwrap()), ("first".into(), "second".into()));
        // Windows names compare case aside: Photo.jpg and photo.jpg collide too
        assert_eq!((fs::read_to_string(dst.join("Photo.jpg")).unwrap(), fs::read_to_string(dst.join("photo (2).jpg")).unwrap()), ("big".into(), "small".into()));
        assert!(dst.join("sub/one.txt").is_file() && dst.join("sub (2)/two.txt").is_file());
        let _ = (fs::remove_dir_all(&a), fs::remove_dir_all(&b), fs::remove_dir_all(&dst));
    }

    #[test]
    fn a_folder_cannot_be_pasted_into_itself_through_another_case() {
        let d = tmp("inside");
        fs::create_dir_all(d.join("src/sub")).unwrap();
        fs::create_dir_all(d.join("other")).unwrap();
        assert!(!can_fast_copy(&[d.join("src")], &d.join("SRC").join("sub")), "another spelling of the source path is still inside it");
        assert!(!can_fast_copy(&[d.join("src")], &d.join("SRC")), "the same folder under another case");
        assert!(can_fast_copy(&[d.join("src")], &d.join("other")), "a real destination");
        assert!(path_inside(Path::new(r"c:\Data\Sub"), Path::new(r"C:\data")));
        assert!(!path_inside(Path::new(r"C:\database"), Path::new(r"C:\data")));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_cannot_be_moved_into_itself_through_a_junction_or_verbatim_prefix() {
        let d = tmp("inside-alias");
        let src = d.join("src");
        let sub = src.join("sub");
        let other = d.join("other");
        let alias = d.join("alias");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(src.join("keep.txt"), "safe").unwrap();
        let ok = std::process::Command::new("cmd")
            .creation_flags(0x0800_0000)
            .args(["/c", "mklink", "/J"])
            .arg(&alias)
            .arg(&src)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "mklink /J");

        assert!(!can_fast_copy(std::slice::from_ref(&src), &alias.join("sub")), "junction alias to subfolder");
        assert!(!can_fast_copy(std::slice::from_ref(&alias), &sub), "source is junction alias of destination parent");
        let verbatim_sub = fs::canonicalize(&sub).unwrap();
        assert!(!can_fast_copy(std::slice::from_ref(&src), &verbatim_sub), "verbatim prefix spelling");
        assert!(can_fast_copy(std::slice::from_ref(&src), &other), "sibling folder remains allowed");

        let err = copy_now(std::slice::from_ref(&src), &alias.join("sub"), true, &Progress::new(String::new())).unwrap_err();
        assert!(!err.1, "move refused before modifying anything");
        assert_eq!(fs::read_to_string(src.join("keep.txt")).unwrap(), "safe");

        let _ = fs::remove_dir(&alias);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_rewritten_at_the_same_size_counts_as_changed() {
        let d = tmp("changed");
        let (a, b) = (d.join("a"), d.join("b"));
        fs::write(&a, "old").unwrap();
        fs::copy(&a, &b).unwrap();
        assert!(!changed_since_copy(&a, &b));
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
        fs::File::options().write(true).open(&a).unwrap().set_modified(later).unwrap();
        assert!(changed_since_copy(&a, &b));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn copies_a_tree_and_moves_it() {
        let d = tmp("copy");
        tree(&d);
        fs::create_dir(d.join("dst")).unwrap();
        let p = Progress::new(String::new());
        copy_now(&[d.join("src")], &d.join("dst"), false, &p).unwrap();
        assert_eq!(fs::read_to_string(d.join("dst/src/one.txt")).unwrap(), "hello");
        assert_eq!(fs::read(d.join("dst/src/a/two.bin")).unwrap().len(), 300_000);
        assert!(d.join("dst/src/a/b/empty").is_file());
        assert_eq!((p.files.load(Relaxed), p.total_files.load(Relaxed)), (3, 3));
        assert_eq!(p.bytes.load(Relaxed), p.total_bytes.load(Relaxed));
        // again: the existing name gets " (2)", and as a move the source goes away
        copy_now(&[d.join("src")], &d.join("dst"), true, &Progress::new(String::new())).unwrap();
        assert!(d.join("dst/src (2)/a/two.bin").is_file() && !d.join("src").exists());
        assert!(!can_fast_copy(&[d.join("dst")], &d.join("dst/src")), "into itself");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_large_copy_does_not_delete_a_destination_that_appeared() {
        let d = tmp("exists");
        let (src, dst) = (d.join("src.bin"), d.join("dst.bin"));
        fs::write(&src, b"new").unwrap();
        fs::write(&dst, b"old").unwrap();
        let p = Progress::new(String::new());
        assert!(copy_file(&src, &dst, BIG, true, &p).is_err());
        assert_eq!(fs::read(&dst).unwrap(), b"old", "the existing destination must stay untouched");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_move_cancelled_during_source_cleanup_stops_at_the_item_boundary() {
        let d = tmp("movecancel");
        let (src1, src2, dst) = (d.join("src1"), d.join("src2"), d.join("dst"));
        fs::create_dir_all(&src1).unwrap();
        fs::create_dir_all(&src2).unwrap();
        fs::write(src1.join("a.txt"), "a").unwrap();
        fs::write(src2.join("b.txt"), "b").unwrap();
        // the copy phase is over: both items are at the destination and both sources still exist
        fs::create_dir_all(dst.join("src1")).unwrap();
        fs::create_dir_all(dst.join("src2")).unwrap();
        fs::write(dst.join("src1/a.txt"), "a").unwrap();
        fs::write(dst.join("src2/b.txt"), "b").unwrap();
        let tops = vec![(src1.clone(), dst.join("src1")), (src2.clone(), dst.join("src2"))];
        let p = Progress::new(String::new());
        // let the first item finish, then cancel before the second
        let mut calls = 0;
        let mut entries = vec![];
        walk(&src1, "src1".into(), &mut entries).unwrap();
        walk(&src2, "src2".into(), &mut entries).unwrap();
        let outcome = finish_move_with(&tops, &entries, &p, || { calls += 1; calls == 1 }).unwrap();
        match outcome {
            Copied::PartiallyMoved(moved) => assert_eq!(moved, vec![(src1.clone(), dst.join("src1"))]),
            _ => panic!("expected a partial move"),
        }
        assert!(!src1.exists() && dst.join("src1/a.txt").is_file(), "the first item was moved");
        assert!(src2.join("b.txt").is_file() && !dst.join("src2").exists(), "the second item stayed at its source, its copy was removed");

        // cancelling before the first item rolls the whole destination back
        fs::create_dir_all(&src1).unwrap();
        fs::write(src1.join("a.txt"), "a").unwrap();
        fs::remove_dir_all(&dst).unwrap();
        fs::create_dir_all(dst.join("src1")).unwrap();
        fs::write(dst.join("src1/a.txt"), "a").unwrap();
        let tops = vec![(src1.clone(), dst.join("src1"))];
        match finish_move_with(&tops, &entries, &Progress::new(String::new()), || false).unwrap() {
            Copied::Cancelled => {}
            _ => panic!("expected a cancelled move"),
        }
        assert!(src1.join("a.txt").is_file() && !dst.join("src1").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_move_keeps_what_arrived_after_the_copy() {
        let d = tmp("movelate");
        tree(&d);
        fs::create_dir_all(d.join("dst")).unwrap();
        copy_now(&[d.join("src")], &d.join("dst"), false, &Progress::new(String::new())).unwrap();
        let mut entries = vec![];
        walk(&d.join("src"), "src".into(), &mut entries).unwrap();
        fs::write(d.join("src/a/late.txt"), "late").unwrap();
        fs::write(d.join("src/one.txt"), "grown since").unwrap();
        let tops = [(d.join("src"), d.join("dst/src"))];
        assert!(finish_move_with(&tops, &entries, &Progress::new(String::new()), || true).is_err());
        assert!(d.join("src/a/late.txt").is_file() && d.join("src/one.txt").is_file());
        assert!(!d.join("src/a/two.bin").exists() && !d.join("src/a/b").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn same_named_sources_get_their_own_targets() {
        let d = tmp("samename");
        for s in ["x", "y", "dst"] { fs::create_dir(d.join(s)).unwrap(); }
        fs::write(d.join("x/a.txt"), "x").unwrap();
        fs::write(d.join("y/a.txt"), "y").unwrap();
        copy_now(&[d.join("x/a.txt"), d.join("y/a.txt")], &d.join("dst"), false, &Progress::new(String::new())).unwrap();
        assert_eq!(fs::read_to_string(d.join("dst/a.txt")).unwrap(), "x");
        assert_eq!(fs::read_to_string(d.join("dst/a (2).txt")).unwrap(), "y");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_move_with_a_folder_link_keeps_the_source() {
        let d = tmp("movelink");
        tree(&d);
        fs::create_dir_all(d.join("dst")).unwrap();
        fs::create_dir_all(d.join("elsewhere")).unwrap();
        let ok = std::process::Command::new("cmd").creation_flags(0x0800_0000).args(["/c", "mklink", "/J"]).arg(d.join("src").join("a").join("link")).arg(d.join("elsewhere")).output().unwrap().status.success();
        assert!(ok, "mklink /J");
        let failed = copy_now(&[d.join("src")], &d.join("dst"), true, &Progress::new(String::new())).unwrap_err();
        assert!(failed.1, "a partial copy must invalidate older undo entries");
        assert!(d.join("src/one.txt").is_file() && d.join("dst/src/one.txt").is_file());
        let _ = fs::remove_dir(d.join("src/a/link"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn zip_round_trip() {
        let d = tmp("zip");
        tree(&d);
        let z = d.join("out.zip");
        zip_now(&[d.join("src")], &z, &Progress::new(String::new())).unwrap();
        extract_one(&z, &d.join("back")).unwrap();
        assert_eq!(fs::read_to_string(d.join("back/src/one.txt")).unwrap(), "hello");
        assert_eq!(fs::read(d.join("back/src/a/two.bin")).unwrap(), vec![7u8; 300_000]);
        assert!(d.join("back/src/a/b/empty").is_file());
        assert!(extract_one(&d.join("src/one.txt"), &d.join("bad")).is_err(), "not an archive");
        let _ = fs::remove_dir_all(&d);
    }

    /// Our ZIP against an independent implementation, both ways, and against Windows' own tar.
    #[test]
    fn zip_agrees_with_other_implementations() {
        use std::io::{Read, Write};
        let d = tmp("xzip");
        tree(&d);
        let z = d.join("ours.zip");
        zip_now(&[d.join("src")], &z, &Progress::new(String::new())).unwrap();
        let mut a = zip::ZipArchive::new(fs::File::open(&z).unwrap()).unwrap();
        let mut two = vec![];
        a.by_name("src/a/two.bin").unwrap().read_to_end(&mut two).unwrap(); // the crate checks the CRC itself
        assert_eq!(two, vec![7u8; 300_000]);
        assert!(a.by_name("src/a/b/").is_ok() && a.by_name("src/one.txt").is_ok());
        let t = std::process::Command::new("tar").creation_flags(0x0800_0000).arg("-xf").arg(&z).arg("-C").arg(&d).current_dir(&d).status();
        if let Ok(t) = t {
            assert!(t.success(), "tar could not read our zip");
            assert_eq!(fs::read(d.join("src/a/two.bin")).unwrap().len(), 300_000);
        }
        // theirs, with deflate and with stored entries
        let theirs = d.join("theirs.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&theirs).unwrap());
        let (def, sto) = (zip::write::SimpleFileOptions::default(), zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored));
        w.start_file("a/x.txt", def).unwrap();
        w.write_all(&b"hello hello hello ".repeat(5000)).unwrap();
        w.start_file("raw.bin", sto).unwrap();
        w.write_all(&[1, 2, 3]).unwrap();
        w.add_directory("empty/", def).unwrap();
        w.finish().unwrap();
        extract_one(&theirs, &d.join("theirs")).unwrap();
        assert_eq!(fs::read(d.join("theirs/a/x.txt")).unwrap().len(), 90_000);
        assert_eq!(fs::read(d.join("theirs/raw.bin")).unwrap(), [1, 2, 3]);
        assert!(d.join("theirs/empty").is_dir());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn unpacks_7z() {
        let d = tmp("7z");
        tree(&d);
        let a = d.join("t.7z");
        sevenz_rust2::compress_to_path(d.join("src"), &a).unwrap();
        extract_one(&a, &d.join("back")).unwrap();
        let found: Vec<PathBuf> = {
            let mut v = vec![];
            walk(&d.join("back"), PathBuf::new(), &mut v).unwrap();
            v.into_iter().filter(|e| e.2.is_some()).map(|e| e.1).collect()
        };
        assert_eq!(found.len(), 3, "{found:?}");
        let two = found.iter().find(|p| p.ends_with("two.bin")).unwrap();
        assert_eq!(fs::read(d.join("back").join(two)).unwrap(), vec![7u8; 300_000]);
        let _ = fs::remove_dir_all(&d);
    }

    /// By hand, on real data: `set RX_LIVE=<folder>` then `cargo test -p rust-explorer --release live_zip -- --ignored --nocapture`.
    /// Packs the folder with our engine, unpacks it with Windows' tar, PowerShell's Expand-Archive and our own, and compares every file.
    #[test]
    #[ignore]
    fn live_zip() {
        let Some(src) = std::env::var_os("RX_LIVE").map(PathBuf::from) else { return };
        let d = tmp("live");
        let z = d.join("live.zip");
        let t = Instant::now();
        zip_now(std::slice::from_ref(&src), &z, &Progress::new(String::new())).unwrap();
        let mut files = vec![];
        walk(&src, PathBuf::new(), &mut files).unwrap();
        let raw: u64 = files.iter().filter_map(|e| e.2).sum();
        println!("LIVE packed {} files, {} -> {} bytes in {:?}", files.iter().filter(|e| e.2.is_some()).count(), raw, fs::metadata(&z).unwrap().len(), t.elapsed());
        let name = src.file_name().unwrap();
        let (a, b, c) = (d.join("tar"), d.join("ps"), d.join("ours"));
        for o in [&a, &b] {
            fs::create_dir_all(o).unwrap();
        }
        let t = Instant::now();
        assert!(std::process::Command::new("tar").creation_flags(0x0800_0000).arg("-xf").arg(&z).arg("-C").arg(&a).status().unwrap().success());
        println!("LIVE tar unpacked in {:?}", t.elapsed());
        let t = Instant::now();
        let ps = std::process::Command::new("powershell").creation_flags(0x0800_0000).args(["-NoProfile", "-Command", &format!("Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force", z.display(), b.display())]).status().unwrap();
        println!("LIVE Expand-Archive {} in {:?}", ps.success(), t.elapsed());
        assert!(ps.success());
        let t = Instant::now();
        extract_one(&z, &c).unwrap();
        println!("LIVE ours unpacked in {:?}", t.elapsed());
        let mut bad = 0;
        for (path, rel, size) in &files {
            if size.is_none() {
                continue;
            }
            let want = fs::read(path).unwrap();
            for root in [&a, &b, &c] {
                let got = fs::read(root.join(name).join(rel.strip_prefix(name).unwrap_or(rel)));
                let got = got.or_else(|_| fs::read(root.join(rel)));
                if got.as_deref().ok() != Some(&want[..]) {
                    bad += 1;
                    println!("LIVE MISMATCH {} in {}", rel.display(), root.display());
                }
            }
        }
        println!("LIVE compared {} files x 3 unpackers, {bad} mismatches", files.iter().filter(|e| e.2.is_some()).count());
        let _ = fs::remove_dir_all(&d);
        assert_eq!(bad, 0);
    }

    /// Old path (IFileOperation, Explorer's engine) against ours on the same data. By hand:
    /// `set RX_BENCH=<empty dir on the disk to test>` and `cargo test -p rust-explorer --release bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench() {
        let Some(root) = std::env::var_os("RX_BENCH").map(PathBuf::from) else { return };
        let small = root.join("small");
        fs::create_dir_all(&small).unwrap();
        for i in 0..5000 {
            fs::write(small.join(format!("f{i}.bin")), vec![(i % 251) as u8; 4096 + (i * 37) % 60_000]).unwrap();
        }
        let big = root.join("big");
        fs::create_dir_all(&big).unwrap();
        let chunk: Vec<u8> = (0..1u32 << 20).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
        let mut f = fs::File::create(big.join("1gb.bin")).unwrap();
        for _ in 0..1024 {
            std::io::Write::write_all(&mut f, &chunk).unwrap();
        }
        drop(f);
        super::super::sh::init();
        for src in [&small, &big] {
            let dst_old = root.join("out-old");
            let dst_new = root.join("out-new");
            let _ = fs::remove_dir_all(&dst_old);
            let _ = fs::remove_dir_all(&dst_new);
            fs::create_dir_all(&dst_old).unwrap();
            fs::create_dir_all(&dst_new).unwrap();
            let t = Instant::now();
            assert!(matches!(super::super::sh::fileop(std::ptr::null_mut(), super::super::sh::Op::Copy, std::slice::from_ref(src), &dst_old), super::super::sh::Outcome::Done));
            let old = t.elapsed();
            let t = Instant::now();
            copy_now(std::slice::from_ref(src), &dst_new, false, &Progress::new(String::new())).unwrap();
            let new = t.elapsed();
            println!("BENCH copy {}: IFileOperation {:.2} s, ours {:.2} s", src.file_name().unwrap().to_string_lossy(), old.as_secs_f64(), new.as_secs_f64());
        }
        let t = Instant::now();
        zip_now(std::slice::from_ref(&small), &root.join("ours.zip"), &Progress::new(String::new())).unwrap();
        println!("BENCH zip small: ours {:.2} s", t.elapsed().as_secs_f64());
    }

    #[test]
    fn volumes_and_names() {
        assert!(same_volume(Path::new(r"C:\a"), Path::new(r"c:\b\c")));
        assert!(!same_volume(Path::new(r"C:\a"), Path::new(r"D:\a")));
        assert_eq!(zip_name(Path::new(r"a\b\c.txt")), "a/b/c.txt");
        assert!(is_archive(Path::new("x.ZIP")) && is_archive(Path::new("y.7z")) && !is_archive(Path::new("z.rar")));
    }

    #[test]
    fn drive_slot_and_seek_cache() {
        assert_eq!(drive_slot(Path::new(r"C:\Windows")), Some(2));
        assert_eq!(drive_slot(Path::new(r"d:\Games")), Some(3));
        assert_eq!(drive_slot(Path::new(r"\\?\E:\data")), Some(4));
        assert_eq!(drive_slot(Path::new(r"\\server\share\file")), None);
        assert_eq!(drive_slot(Path::new(r"relative\path")), None);
        SEEK_CACHE[3].store(2, Relaxed);
        assert!(seek_penalty(Path::new(r"D:\Games")));
        clear_seek_cache();
        assert_eq!(SEEK_CACHE[3].load(Relaxed), 0);
    }
}
