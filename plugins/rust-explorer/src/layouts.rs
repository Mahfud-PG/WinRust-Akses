// Desktop icon recovery. Independent of the roaming settings and of file-operation Undo.
use super::*;
use std::{collections::{HashMap, HashSet}, io::{self, Write}, time::{SystemTime, UNIX_EPOCH}};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

const LIMIT: usize = 20;
const FIRST: i32 = 1000;
const SAVE: i32 = 90;
const UNDO: i32 = 91;
const MAX: u64 = 8 * 1024 * 1024;
type Points = HashMap<String, (i32, i32)>;

fn bad() -> io::Error { io::Error::new(io::ErrorKind::InvalidData, "Invalid icon layout") }

// Unlike the legacy reader, reject partial lines and ambiguous or stacked positions.
fn validate(text: &str) -> io::Result<((i32, i32), Points)> {
    if text.len() as u64 > MAX || !text.ends_with('\n') || text.contains('\0') { return Err(bad()); }
    let mut lines = text.lines();
    let number = |s: &str| s.parse::<i32>().map_err(|_| bad());
    // Native desktop-icons.txt has no header. Accept an optional spacing header from
    // other builds without interpreting it as an icon or changing the native writer.
    let mut grid = (0, 0);
    if text.starts_with("#cell\t") {
        let mut head = lines.next().ok_or_else(bad)?.split('\t').skip(1);
        grid = (number(head.next().ok_or_else(bad)?)?, number(head.next().ok_or_else(bad)?)?);
        if head.next().is_some() || ![grid.0, grid.1].iter().all(|n| (16..=8192).contains(n)) { return Err(bad()); }
    }
    let mut points = Points::new();
    let mut taken = HashSet::new();
    for row in lines {
        let mut fields = row.splitn(3, '\t');
        let p = (number(fields.next().ok_or_else(bad)?)?, number(fields.next().ok_or_else(bad)?)?);
        let name = fields.next().ok_or_else(bad)?;
        if name.is_empty() || name.contains('\r') ||
            p.0.unsigned_abs() > 1_000_000 || p.1.unsigned_abs() > 1_000_000 ||
            !taken.insert(p) || points.insert(name.to_owned(), p).is_some() { return Err(bad()); }
    }
    if points.is_empty() { return Err(bad()); }
    Ok((grid, points))
}

fn unique() -> String {
    static SERIAL: AtomicUsize = AtomicUsize::new(0);
    format!("{}-{}-{}", SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos(),
        std::process::id(), SERIAL.fetch_add(1, Relaxed))
}

fn atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or_else(bad)?;
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".icons-{}.tmp", unique()));
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = f.write_all(data).and_then(|_| f.sync_all());
    drop(f);
    let result = written.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() { let _ = fs::remove_file(tmp); }
    result
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(m) if m.is_file() && m.len() <= MAX + 128 => fs::read(path).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        _ => Err(bad()),
    }
}

fn stamp() -> String {
    let mut t = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut t) };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[derive(Clone)]
struct CopyPoint { seq: u64, date: String, data: String, count: usize }

impl CopyPoint {
    fn new(seq: u64, data: &str) -> io::Result<Self> {
        let count = validate(data)?.1.len();
        Ok(Self { seq, date: stamp(), data: data.to_owned(), count })
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        let body = format!("{}\t{}\n{}", self.seq, self.date, self.data);
        atomic(path, format!("{:08x}\n{body}", zipx::crc32(0, body.as_bytes())).as_bytes())
    }

    fn decode(bytes: &[u8]) -> io::Result<Self> {
        let (crc, body) = std::str::from_utf8(bytes).map_err(|_| bad())?.split_once('\n').ok_or_else(bad)?;
        if crc != format!("{:08x}", zipx::crc32(0, body.as_bytes())) { return Err(bad()); }
        let (header, data) = body.split_once('\n').ok_or_else(bad)?;
        let (seq, date) = header.split_once('\t').ok_or_else(bad)?;
        if date.len() != 19 || !date.bytes().all(|b| b.is_ascii_digit() || b"- :".contains(&b)) { return Err(bad()); }
        Ok(Self { seq: seq.parse().map_err(|_| bad())?, date: date.to_owned(), data: data.to_owned(), count: validate(data)?.1.len() })
    }
}

pub struct Store { live: PathBuf, root: PathBuf }
impl Store {
    pub fn local() -> io::Result<Self> {
        let local = env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute()).ok_or_else(bad)?;
        let live = desk::pos_file();
        if !live.is_absolute() { return Err(bad()); }
        Ok(Self { live, root: local.join(r"WinRust\IconLayouts") })
    }

    fn current(&self) -> io::Result<Option<String>> {
        let Some(bytes) = read(&self.live)? else { return Ok(None) };
        if let Some(s) = std::str::from_utf8(&bytes).ok().filter(|s| validate(s).is_ok()) { return Ok(Some(s.to_owned())); }
        // Never promote damaged bytes to history. Preserve them before replacing a bad file.
        let path = self.root.join(format!("unreadable-{}.bin", unique()));
        atomic(&path, &bytes)?;
        Ok(None)
    }

    fn slot(&self, i: usize) -> PathBuf { self.root.join(format!("auto-{i:02}.layout")) }
    fn undo(&self) -> PathBuf { self.root.join("undo.layout") }

    fn history(&self) -> io::Result<Vec<CopyPoint>> {
        let mut v = Vec::new();
        for i in 0..LIMIT {
            let path = self.slot(i);
            match read(&path) {
                Ok(Some(raw)) => if let Ok(p) = CopyPoint::decode(&raw) { v.push(p); },
                Ok(None) => {}
                Err(e) if e.kind() == io::ErrorKind::InvalidData => continue,
                Err(e) => return Err(e),
            }
        }
        v.sort_by_key(|p| std::cmp::Reverse(p.seq));
        Ok(v)
    }

    fn remember(&self, text: &str) -> io::Result<()> {
        let snapshot = validate(text)?;
        let history = self.history()?;
        let mut seq = 0;
        if let Some(last) = history.first() {
            if validate(&last.data)? == snapshot { return Ok(()); }
            seq = last.seq.checked_add(1).ok_or_else(bad)?;
        }
        CopyPoint::new(seq, text)?.write(&self.slot((seq % LIMIT as u64) as usize))
    }

    fn manual(&self, text: &str) -> io::Result<()> {
        CopyPoint::new(0, text)?.write(&self.root.join(format!("save-{}.layout", unique())))
    }

    fn saved(&self) -> io::Result<Vec<CopyPoint>> {
        let mut v = Vec::new();
        if !self.root.try_exists()? { return Ok(v); }
        for item in fs::read_dir(&self.root)? {
            let item = item?;
            let name = item.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("save-") && name.ends_with(".layout") {
                if let Ok(Some(raw)) = read(&item.path()) {
                    if let Ok(p) = CopyPoint::decode(&raw) { v.push(p); }
                }
            }
        }
        v.sort_by(|a, b| b.date.cmp(&a.date));
        Ok(v)
    }

    fn persist(&self, text: &str) -> io::Result<()> {
        validate(text)?;
        let old = self.current()?;
        if let Some(old) = &old {
            if old == text { return self.remember(text); }
            self.remember(old)?;
        }
        atomic(&self.live, text.as_bytes())?;
        self.remember(text)
    }

    fn arrange(&self) -> io::Result<()> {
        if let Some(data) = self.current()? { self.remember(&data)?; }
        match fs::remove_file(&self.live) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }

    fn restore(&self, chosen: &CopyPoint, visible: &str, names: &[String]) -> io::Result<()> {
        let (_, points) = validate(&chosen.data)?;
        if !names.iter().any(|name| points.contains_key(name)) {
            return Err(io::Error::other(t!("Нет совпадающих значков.", "No matching icons on this desktop.", tw: "此桌面上沒有相符的圖示。")));
        }
        let previous = self.current()?.unwrap_or_else(|| visible.to_owned());
        let rollback = CopyPoint::new(0, &previous)?;
        self.remember(&previous)?;

        // A locked live file must not consume the previous Undo restore point.
        let undo = self.undo();
        let old_undo = read(&undo)?;
        rollback.write(&undo)?;
        let data = if chosen.data.starts_with("#cell\t") {
            chosen.data.split_once('\n').ok_or_else(bad)?.1
        } else { &chosen.data };
        if let Err(e) = atomic(&self.live, data.as_bytes()) {
            if let Some(raw) = old_undo { atomic(&undo, &raw)?; } else { fs::remove_file(undo)?; }
            return Err(e);
        }
        Ok(())
    }
}

fn report(h: HWND, error: io::Error) {
    warn(h, &format!("{}\n{error}", t!("Не удалось сохранить или восстановить расположение значков.", "Could not save or restore the icon layout.", tw: "無法儲存或還原圖示配置。")));
}

pub fn on_first_fill(list: HWND) {
    static SEEN: AtomicBool = AtomicBool::new(false);
    if SEEN.swap(true, Relaxed) { return; }
    let result = Store::local().and_then(|s| {
        if let Some(raw) = read(&s.live)? {
            if let Some(text) = std::str::from_utf8(&raw).ok().filter(|t| validate(t).is_ok()) { s.remember(text)?; }
        }
        Ok(())
    });
    if let Err(e) = result { report(unsafe { GetParent(list) }, e); }
}

pub fn persist(list: HWND, text: &str) {
    static REPORTED: AtomicBool = AtomicBool::new(false);
    match Store::local().and_then(|s| s.persist(text)) {
        Ok(()) => REPORTED.store(false, Relaxed),
        Err(e) if !REPORTED.swap(true, Relaxed) => report(unsafe { GetParent(list) }, e),
        Err(_) => {}
    }
}

pub fn before_arrange(h: HWND) -> bool {
    if let Err(e) = Store::local().and_then(|s| s.arrange()) { report(h, e); return false; }
    true
}

#[derive(Default)]
pub struct Menu { choices: Vec<CopyPoint>, undo: Option<CopyPoint> }
impl Menu {
    // Bind commands to the exact copies shown. The desktop can refresh during TrackPopupMenu.
    pub unsafe fn append(&mut self, parent: HMENU, store: io::Result<Store>) {
        unsafe {
            let m = CreatePopupMenu();
            menu::item(m, SAVE as usize, "\u{E74E}", t!("Сохранить расположение", "Save layout", tw: "儲存配置"), false);
            let mut failed = true;
            if let Ok(s) = store {
                self.undo = read(&s.undo()).ok().flatten().and_then(|v| CopyPoint::decode(&v).ok());
                if let (Ok(manual), Ok(auto)) = (s.saved(), s.history()) {
                    failed = false;
                    for (title, items) in [(t!("Восстановить сохранённое", "Restore saved layout", tw: "還原已儲存的配置"), manual),
                                           (t!("Восстановить автоматическую копию", "Restore automatic backup", tw: "還原自動備份"), auto)] {
                        if items.is_empty() { menu::item_off(m, 0, "\u{E8B5}", title); continue; }
                        let sub = CreatePopupMenu();
                        for p in items {
                            let label = format!("{}   ({})", p.date, p.count);
                            menu::item(sub, FIRST as usize + self.choices.len(), "\u{E8B5}", &label, false);
                            self.choices.push(p);
                        }
                        menu::submenu(m, "\u{E8B5}", title, sub);
                    }
                }
            }
            if failed { menu::item_off(m, 0, "", t!("История недоступна", "History unavailable", tw: "無法取得歷史記錄")); }
            let title = t!("Отменить восстановление", "Undo restore", tw: "復原還原動作");
            if self.undo.is_some() { menu::item(m, UNDO as usize, "\u{E7A7}", title, false); }
            else { menu::item_off(m, UNDO as usize, "\u{E7A7}", title); }
            menu::submenu(parent, "\u{E8A9}", t!("Расположение значков", "Icon layout", tw: "圖示配置"), m);
        }
    }

    pub fn run(&self, h: HWND, id: i32) {
        let list = ST.with_borrow(|st| st.list);
        let (visible, names) = desk::snapshot(list);
        let result = Store::local().and_then(|s| {
            if id == SAVE {
                // A manual save follows the visible desktop except when this is a temporary fit.
                let current = if desk::temporary_fit(list, &names) { s.current()?.unwrap_or(visible) } else { visible };
                return s.manual(&current);
            }
            let p = if id == UNDO { self.undo.as_ref() } else { self.choices.get((id - FIRST) as usize) };
            s.restore(p.ok_or_else(bad)?, &visible, &names)
        });
        match result {
            Err(e) => report(h, e),
            Ok(()) if id == SAVE => unsafe {
                MessageBoxW(h, w(t!("Расположение значков сохранено.", "Icon layout saved.", tw: "已儲存圖示配置。")).as_ptr(),
                    w("WinRust Explorer").as_ptr(), MB_OK | MB_ICONINFORMATION);
            },
            Ok(()) => {
                desk::relayout(list);
                if let Err(e) = Store::local().and_then(|s| {
                    if let Some(data) = s.current()? { s.remember(&data)?; }
                    Ok(())
                }) { report(h, e); }
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "-200\t300\t\u{3b1}\n0\t0\tB\n";
    const B: &str = "100\t0\tB\n0\t100\t\u{3b1}\n";
    fn names() -> Vec<String> { vec!["B".into(), "\u{3b1}".into()] }
    fn isolated(test: impl FnOnce(&Store)) {
        let dir = env::temp_dir().join(format!("layout-test-{}", unique()));
        fs::create_dir(&dir).unwrap();
        let store = Store { live: dir.join("roaming").join("desktop-icons.txt"), root: dir.join("local") };
        test(&store);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_old_and_headered_layouts_but_restores_native_rows() {
        isolated(|s| {
            let rows = "-100\t0\tname\twith tab\n0\t100\tB\n";
            let headered = format!("#cell\t100\t100\n{rows}");
            for text in [rows, headered.as_str()] {
                assert_eq!(validate(text).unwrap().1["name\twith tab"], (-100, 0));
                assert!(validate(text.trim_end()).is_err());
                s.persist(A).unwrap();
                s.restore(&CopyPoint::new(0, text).unwrap(), A, &names()).unwrap();
                assert_eq!(fs::read_to_string(&s.live).unwrap(), rows);
            }
            s.arrange().unwrap();
            assert_eq!(s.history().unwrap()[0].data, rows);
        });
    }

    #[test]
    fn ring_is_bounded_and_manual_saves_survive() {
        isolated(|s| {
            s.persist(A).unwrap();
            s.manual(A).unwrap();
            s.manual(A).unwrap();
            s.remember("0\t0\tB\n-200\t300\t\u{3b1}\n").unwrap();
            assert_eq!(s.history().unwrap().len(), 1);
            for i in 1..=25 { s.persist(&format!("{i}\t0\tB\n")).unwrap(); }
            let history = s.history().unwrap();
            assert_eq!(history.len(), 20);
            for (i,p) in history.iter().enumerate() {
                assert_eq!(p.data, format!("{}\t0\tB\n",25-i));
            }
            assert_eq!(s.saved().unwrap().len(), 2);
            assert_eq!(s.saved().unwrap()[0].data,A);
        });
    }

    #[test]
    fn reset_restart_restore_and_undo() {
        isolated(|s| {
            s.persist(A).unwrap();
            s.manual(A).unwrap();
            s.arrange().unwrap();
            assert!(!s.live.exists());
            let reopened = Store { live: s.live.clone(), root: s.root.clone() };
            reopened.persist(B).unwrap();
            let saved = reopened.saved().unwrap().pop().unwrap();
            reopened.restore(&saved,B,&names()).unwrap();
            assert_eq!(fs::read_to_string(&s.live).unwrap(),A);
            let undo = CopyPoint::decode(&fs::read(s.undo()).unwrap()).unwrap();
            assert_eq!(undo.data,B);
            reopened.restore(&undo,A,&names()).unwrap();
            assert_eq!(fs::read_to_string(&s.live).unwrap(),B);
            assert_eq!(CopyPoint::decode(&fs::read(s.undo()).unwrap()).unwrap().data,A);
            assert!(s.restore(&saved,B,&["missing".into()]).is_err());
            assert_eq!(fs::read_to_string(&s.live).unwrap(),B);
        });
    }

    #[test]
    fn malformed_snapshots_cannot_replace_the_live_layout() {
        isolated(|s| {
            s.persist(A).unwrap();
            for text in ["", "#cell\t112\t146\n", "#cell\t1\t1\n0\t0\tB\n", "#cell\t112\t146\n0\t0\tB",
                "#cell\t112\t146\n0\t0\tB\n1\t2\tB\n", "#cell\t112\t146\n0\t0\tA\n0\t0\tB\n",
                "#cell\t112\t146\n0\t0\tB\nbroken\n"] {
                assert!(s.persist(text).is_err());
                assert!(s.manual(text).is_err());
                assert_eq!(fs::read_to_string(&s.live).unwrap(),A);
            }
            let file = s.slot(0);
            let mut raw = fs::read(&file).unwrap();
            raw.truncate(raw.len()-4);
            fs::write(file, raw).unwrap();
            assert!(s.history().unwrap().is_empty());
            s.persist(B).unwrap();
            assert_eq!(s.history().unwrap()[0].data,B);
            fs::write(&s.live, [0xff, 0x02]).unwrap();
            s.restore(&s.history().unwrap()[1], B, &names()).unwrap();
            assert_eq!(fs::read_to_string(&s.live).unwrap(),A);
            assert!(fs::read_dir(&s.root).unwrap().flatten().any(|e| fs::read(e.path()).unwrap() == [0xff, 0x02]));
        });
    }

    #[test]
    fn interrupted_replace_keeps_previous_undo_and_live() {
        use std::os::windows::fs::OpenOptionsExt;
        isolated(|s| {
            s.persist(A).unwrap();
            let b = CopyPoint::new(0,B).unwrap();
            s.restore(&b,A,&names()).unwrap();
            let undo = fs::read(s.undo()).unwrap();
            let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&s.live).unwrap();
            assert!(s.restore(&CopyPoint::new(0,A).unwrap(),B,&names()).is_err());
            assert_eq!(fs::read(&s.live).unwrap(), B.as_bytes());
            assert_eq!(fs::read(s.undo()).unwrap(),undo);
            assert_eq!(s.history().unwrap().first().unwrap().data, B);
            drop(lock);
            s.restore(&CopyPoint::new(0,A).unwrap(),B,&names()).unwrap();
            assert_eq!(fs::read_to_string(&s.live).unwrap(),A);
        });
    }

    #[test]
    fn native_menu_ids_bind_to_the_selected_version() {
        isolated(|s| unsafe {
            s.persist(A).unwrap();
            s.manual(A).unwrap();
            s.persist(B).unwrap();
            let mut menu = Menu::default();
            let root = CreatePopupMenu();
            menu.append(root,Ok(Store { live: s.live.clone(), root: s.root.clone() }));
            let m = GetSubMenu(root,0);
            assert_eq!(GetMenuItemCount(m),4);
            assert_eq!(GetMenuItemID(m,0), SAVE as u32);
            assert_eq!(GetMenuItemID(GetSubMenu(m,1),0),FIRST as u32);
            assert_eq!(GetMenuItemID(GetSubMenu(m,2),0),FIRST as u32+1);
            assert_ne!(GetMenuState(m,UNDO as u32,MF_BYCOMMAND) & MF_DISABLED,0);
            assert_eq!(menu.choices[0].data,A);
            assert_eq!(menu.choices[1].data,B);
            assert_eq!(menu.choices[2].data,A);
            DestroyMenu(root);
        });
    }
}
