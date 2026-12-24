//! Actual window on a private, never switched-to desktop. Only a test fixture is ever opened.
use std::{env,fs,ptr::{null,null_mut},thread,time::{Instant,Duration}};
use windows_sys::{core::w, Win32::{Foundation::*,System::{ProcessStatus::*,StationsAndDesktops::*,Threading::*},UI::WindowsAndMessaging::*}};
use winrust_picker::{Choice,open};

#[link(name="user32")]
unsafe extern "system" { fn GetGuiResources(h: HANDLE, kind:u32)->u32; }

#[test]
#[ignore="creates an isolated Windows desktop"]
fn native_open() {
    let root=env::temp_dir().join(format!("winrust-picker-{}-files",std::process::id()));
    fs::create_dir(&root).unwrap();
    let n=env::var("PICKER_FILES").ok().and_then(|s|s.parse::<usize>().ok()).unwrap_or(24);
    let count=env::var("PICKER_RUNS").ok().and_then(|s|s.parse::<usize>().ok()).unwrap_or(16);
    let (ext,spec)=match env::var("PICKER_FILTER").as_deref() {
        Ok("programs")=>("exe","Programs|*.exe;*.bat;*.cmd;*.com;*.lnk|All|*.*|"),
        Ok("images")=>("jpg","Images|*.jpg;*.jpeg;*.png;*.bmp;*.gif;*.tif;*.tiff;*.webp|"),
        Ok("media")=>("wav","Media|*.mp3;*.wav;*.wma;*.m4a;*.aac;*.flac;*.ogg;*.opus;*.mp4;*.m4v;*.mkv;*.avi;*.wmv;*.3gp|*.*|*.*|"),
        Ok("registry")=>("reg","*.reg|*.reg|"),
        Ok("subtitles")=>("srt","*.srt|*.srt|"),
        Ok("video")=>("mp4","Video\0*.mp4;*.m4v;*.mov;*.wmv"),
        Ok("exe")=>("exe","Programs (*.exe)|*.exe|"),
        _=>("txt","Text (*.txt)|*.txt|All files|*.*|"),
    };
    for i in 1..=n { fs::write(root.join(format!("File {i:02}.{ext}")),b"sample").unwrap(); }
    let target=root.join(format!("File 02.{ext}"));
    fs::write(root.join("not-a-match.bin"),b"sample").unwrap();
    unsafe {
        let name:Vec<u16>=format!("PickerTest{}\0",std::process::id()).encode_utf16().collect();
        let desk=CreateDesktopW(name.as_ptr(),null(),null(),0,GENERIC_ALL,null());
        assert!(!desk.is_null());
        let saved=GetThreadDesktop(GetCurrentThreadId());
        assert_ne!(SetThreadDesktop(desk),0);
        let owner=CreateWindowExW(0,w!("STATIC"),w!("Test"),WS_POPUP|WS_VISIBLE,0,0,400,400,null_mut(),null_mut(),null_mut(),null());
        assert!(!owner.is_null());
        let desktop=desk as isize;
        println!("index,ready_ms,listed_ms,closed_ms,handles,gdi,user,peak_kib");
        for i in 0..count {
            let (tx,rx)=std::sync::mpsc::channel::<Instant>();
            let test=thread::spawn(move ||{
                assert_ne!(SetThreadDesktop(desktop as _),0);
                let t=rx.recv().unwrap();
                let h=loop {
                    let h=FindWindowW(w!("WinRust.OpenPicker"),null());
                    if !h.is_null() && IsWindowVisible(h)!=0 { break h; }
                    if t.elapsed().as_secs()>=5 { return None; }
                    thread::sleep(Duration::from_millis(1));
                };
                SendMessageW(h,WM_NULL,0,0);
                let ready=t.elapsed();
                let rows=GetDlgItem(h,1003);
                while SendMessageW(rows,LB_GETCOUNT,0,0)!=n as isize {
                    if t.elapsed().as_secs()>=8 { PostMessageW(h,WM_CLOSE,0,0);return None; }
                    thread::sleep(Duration::from_millis(1));
                }
                let listed=t.elapsed();
                match i%4 {
                    0=>{PostMessageW(h,WM_COMMAND,IDCANCEL as _,0);}
                    1=>{PostMessageW(h,WM_COMMAND,1007,0);}
                    2=>{
                        SendMessageW(rows,LB_SETCURSEL,1,0);
                        PostMessageW(h,WM_COMMAND,1003|((LBN_DBLCLK as usize)<<16),rows as _);
                    }
                    _=>{
                        let name:Vec<u16>=format!("File 02.{ext}\0").encode_utf16().collect();
                        SendDlgItemMessageW(h,1004,WM_SETTEXT,0,name.as_ptr() as _);
                        PostMessageW(h,WM_COMMAND,IDOK as _,0);
                    }
                }
                Some((ready,listed))
            });
            let t=Instant::now();
            tx.send(t).unwrap();
            let result=open(owner,Some(&root),spec,false);
            let elapsed=t.elapsed();
            let (ready,listed)=test.join().unwrap().expect("dialog ready and filtered");
            assert_eq!(result,match i%4 {0=>Choice::Cancel,1=>Choice::Windows,_=>Choice::File(target.clone())});
            let p=GetCurrentProcess();
            let mut handles=0;
            GetProcessHandleCount(p,&mut handles);
            let mut mem=PROCESS_MEMORY_COUNTERS::default();
            GetProcessMemoryInfo(p,&mut mem,size_of::<PROCESS_MEMORY_COUNTERS>() as u32);
            println!("{i},{:.3},{:.3},{:.3},{handles},{},{},{}",ready.as_secs_f64()*1e3,listed.as_secs_f64()*1e3,elapsed.as_secs_f64()*1e3,GetGuiResources(p,0),GetGuiResources(p,1),mem.PeakWorkingSetSize/1024);
        }
        DestroyWindow(owner);
        SetThreadDesktop(saved);
        CloseDesktop(desk);
    }
    fs::remove_dir_all(root).unwrap();
}
