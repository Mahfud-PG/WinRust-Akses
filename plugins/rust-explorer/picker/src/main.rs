//! Optional desktop companion. Listen for standard Open windows in this desktop
//! only. The original stays alive and validates the path after explicit selection.
#![windows_subsystem="windows"]
#![allow(unsafe_op_in_unsafe_fn)]
use std::{io::{Read,Write}, path::PathBuf, process::{ChildStdin,Command,Stdio}, ptr::{null,null_mut}, time::{Duration,Instant}};
use windows_sys::{core::w,Win32::{
    Foundation::*, Security::*, System::Threading::*,
    UI::{Accessibility::*, Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
}};
use winrust_picker::Choice;

const CHECK: u32 = WM_APP+3;
const RESTORE_EVENT_TIMEOUT: Duration = Duration::from_secs(2);

unsafe fn class(h: HWND, expected:&str) -> bool {
    let mut buf=[0;64];
    let n=GetClassNameW(h,buf.as_mut_ptr(),64);
    buf[..n as usize].iter().copied().eq(expected.encode_utf16())
}

// Only request the four standard Open controls. A hung app must never block the listener.
unsafe fn message(h:HWND,msg:u32,wp:usize,lp:isize) -> Option<usize> {
    let mut value=0;
    (SendMessageTimeoutW(h,msg,wp,lp,SMTO_ABORTIFHUNG|SMTO_BLOCK|SMTO_ERRORONEXIT,80,&mut value)!=0).then_some(value)
}

unsafe fn label(h:HWND) -> Option<String> {
    let mut buf=[0u16;1024];
    let cached=GetWindowTextW(h,buf.as_mut_ptr(),buf.len() as _) as usize;
    let n=if cached>0 { cached } else { message(h,WM_GETTEXT,buf.len(),buf.as_mut_ptr() as _)? };
    if n>=buf.len()-1 { return None; }
    String::from_utf16(&buf[..n]).ok()
}

fn open_button(label:&str) -> bool {
    matches!(label.replace('&',"").trim(),"Open"|"Открыть"|"Öffnen"|"Ouvrir"|"Abrir"|"Aç"|"Otevřít"|"開く"|"開く(O)"|"打开"|"打开(O)"|"開啟"|"開啟(O)"|"열기"|"열기(O)")
}

fn directory(address:&str) -> Option<PathBuf> {
    use std::path::{Component,Path,Prefix};
    let p=address.split_once(": ").map_or(address,|(_,s)|s).trim();
    if p.as_bytes().get(1)==Some(&b':') {
        return Path::new(p).is_absolute().then(||PathBuf::from(p));
    }
    // A named Windows folder can be redirected to a network share.
    winrust_picker::named_folder(p).filter(|path|path.is_absolute()
        && matches!(path.components().next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(),Prefix::Disk(_))))
}

fn filter(label:&str) -> Option<String> {
    let spec=label.rsplit_once('(').and_then(|(_,s)|s.strip_suffix(')')).unwrap_or(label);
    let spec=if label.eq_ignore_ascii_case("All files") { "*.*" } else { spec };
    if label.contains(['|','\0']) || !spec.split(';').all(|m| m.trim()=="*" || m.trim().starts_with("*.")) { return None; }
    Some(format!("{label}|{spec}|"))
}

unsafe fn desktop_app(pid:u32) -> bool {
    let p=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,0,pid);
    if p.is_null(){return false;}
    let mut token=null_mut();
    let ok=OpenProcessToken(p,TOKEN_QUERY,&mut token);
    CloseHandle(p);
    if ok==0 { return false; }
    let allowed=[TokenElevation,TokenIsAppContainer].iter().all(|&kind|{
        let (mut value,mut size)=(0u32,0);
        GetTokenInformation(token,kind,&mut value as *mut _ as _,4,&mut size)!=0 && value==0
    });
    CloseHandle(token);
    allowed
}

#[derive(PartialEq)]
struct Dialog {
    pid:u32, thread:u32, name:HWND, ok:HWND, path:PathBuf, spec:String,
}

unsafe fn identify(h:HWND, initial:bool) -> Option<Dialog> {
    if !class(h,"#32770") || (initial && IsWindowVisible(h)==0) || IsWindowEnabled(h)==0 { return None; }
    let owner=GetWindow(h,GW_OWNER);
    if !owner.is_null() && !GetPropW(owner,w!("WinRust.DirectPicker")).is_null() { return None; }
    let ok=GetDlgItem(h,IDOK);
    let combo=GetDlgItem(h,0x47c);
    let types=GetDlgItem(h,0x470);
    if !class(ok,"Button") || !class(combo,"ComboBoxEx32") || !class(types,"ComboBox")
        || !class(GetDlgItem(h,IDCANCEL),"Button") { return None; }
    let mut pid=0;
    let thread=GetWindowThreadProcessId(h,&mut pid);
    if pid==GetCurrentProcessId() || !desktop_app(pid) || !open_button(&label(ok)?) { return None; }
    let child=|parent,c| FindWindowExW(parent,null_mut(),c,null());
    let inner=child(combo,w!("ComboBox"));
    if inner.is_null(){return None;}
    let name=child(inner,w!("Edit"));
    if name.is_null() || IsWindowEnabled(name)==0 || (initial && IsWindowVisible(name)==0)
        || message(name,WM_GETTEXTLENGTH,0,0)?!=0 { return None; }
    let mut crumb=h;
    for c in [w!("WorkerW"),w!("ReBarWindow32"),w!("Address Band Root"),w!("msctls_progress32"),w!("Breadcrumb Parent"),w!("ToolbarWindow32")] {
        crumb=child(crumb,c);
        if crumb.is_null(){return None;}
    }
    let path=directory(&label(crumb)?)?;
    let spec=filter(&label(types)?)?;
    Some(Dialog{pid,thread,name,ok,path,spec})
}

// The property belongs to this window instance and disappears if the HWND is reused.
const MARK: windows_sys::core::PCWSTR = w!("WinRust.HiddenOpen");

unsafe fn restore(h:HWND, token:HANDLE) {
    if GetPropW(h,MARK)!=token { return; }
    ShowWindowAsync(h,SW_SHOWNORMAL);
    RemovePropW(h,MARK);
}

#[derive(Default)]
struct Restored(Vec<(HWND,Instant)>);

impl Restored {
    fn remember(&mut self,h:HWND) { self.remember_at(h,Instant::now()); }
    fn remember_at(&mut self,h:HWND,now:Instant) {
        self.0.retain(|(window,_)| *window!=h);
        self.0.push((h,now+RESTORE_EVENT_TIMEOUT));
    }
    fn consume(&mut self,h:HWND) -> bool { self.consume_at(h,Instant::now()) }
    fn consume_at(&mut self,h:HWND,now:Instant) -> bool {
        self.0.retain(|(_,expires)| *expires>now);
        if let Some(i)=self.0.iter().position(|(window,_)| *window==h) {
            self.0.remove(i);
            true
        } else { false }
    }
}

// The release profile aborts on panic. An independent reader sleeps on the pipe
// and restores the last marked window if the companion exits unexpectedly.
fn recover(token:usize) {
    let mut pipe=std::io::stdin().lock();
    let mut bytes=[0;size_of::<usize>()];
    let mut last=null_mut();
    while pipe.read_exact(&mut bytes).is_ok() { last=usize::from_ne_bytes(bytes) as HWND; }
    if !last.is_null() { unsafe { restore(last,token as HANDLE); } }
}

struct Hidden(HWND,HANDLE);

thread_local! {
    static ACTIVE:std::cell::Cell<(HWND,u8)>=const { std::cell::Cell::new((null_mut(),0)) };
}

impl Drop for Hidden {
    fn drop(&mut self) {
        ACTIVE.set((null_mut(),0));
        unsafe { restore(self.0,self.1); }
    }
}

unsafe fn present(h:HWND, pipe:&mut ChildStdin, restored:&mut Restored) {
    let Some(dialog)=identify(h,true) else { return };
    let token=GetCurrentProcessId() as usize as HANDLE;
    if !GetPropW(h,MARK).is_null() || pipe.write_all(&(h as usize).to_ne_bytes()).is_err()
        || SetPropW(h,MARK,token)==0 { return; }
    let _hidden=Hidden(h,token);
    ACTIVE.set((h,0));
    restored.remember(h);
    // Host initialization can re-show the native window at the first idle cycle.
    // Bound retries and leave a busy application on its own UI.
    let start=std::time::Instant::now();
    while IsWindowVisible(h)!=0 {
        if start.elapsed().as_millis()>=350 || GetPropW(h,MARK)!=token || ShowWindowAsync(h,SW_HIDE)==0 { return; }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    if GetPropW(h,MARK)!=token { return; }
    let result=winrust_picker::open(h,Some(&dialog.path),&dialog.spec,true);
    // A changed folder, a new filename, a different dialog reusing an HWND, or
    // a user choosing the original UI all leave the application in charge.
    if result==Choice::Windows || GetPropW(h,MARK)!=token || identify(h,false).as_ref()!=Some(&dialog) { return; }
    match result {
        Choice::File(path)=>{
            let value:Vec<_>=path.as_os_str().encode_wide().chain(Some(0)).collect();
            if message(dialog.name,WM_SETTEXT,0,value.as_ptr() as _)==Some(1)
                && label(dialog.name).as_deref()==path.to_str()
                && GetDlgItem(h,IDOK)==dialog.ok && GetWindowThreadProcessId(dialog.ok,null_mut())==dialog.thread {
                message(dialog.ok,BM_CLICK,0,0);
            }
        }
        Choice::Cancel=>{ message(h,WM_COMMAND,IDCANCEL as _,0); }
        Choice::Windows=>{}
    }
}

use std::os::windows::ffi::OsStrExt;

unsafe extern "system" fn shown(_:HWINEVENTHOOK,_:u32,h:HWND,obj:i32,id:i32,_:u32,_:u32) {
    if obj==OBJID_WINDOW && id==0 && !h.is_null() && class(h,"#32770") {
        // Some hosts show their dialog a second time on the first idle cycle.
        let (active,n)=ACTIVE.get();
        if active==h {
            if n<3 && IsWindowVisible(h)!=0 && GetPropW(h,MARK)==GetCurrentProcessId() as usize as HANDLE {
                ACTIVE.set((h,n+1));
                ShowWindowAsync(h,SW_HIDE);
            }
            return;
        }
        PostThreadMessageW(GetCurrentThreadId(),CHECK,h as _,0);
    }
}

fn main() {
    if winrust_common::proc::elevated() { return; }
    let mut args=std::env::args().skip(1);
    let command=args.next();
    if command.as_deref()==Some("--recover") {
        if let Some(token)=args.next().and_then(|s|s.parse().ok()).filter(|&t|t!=0) { recover(token); }
        return;
    }
    unsafe {
        // A second invocation with --stop signals this desktop companion. No
        // changes to application registrations, DLL loading or shell settings.
        let stop=CreateEventW(null(),1,0,w!("Local\\WinRust.OpenPicker.Stop"));
        if stop.is_null() { return; }
        let running=GetLastError()==ERROR_ALREADY_EXISTS;
        if command.as_deref()==Some("--stop") {
            SetEvent(stop);
        } else if !running {
            let Ok(mut reader)=std::env::current_exe().and_then(|exe|Command::new(exe)
                .arg("--recover").arg(GetCurrentProcessId().to_string()).stdin(Stdio::piped()).spawn())
                else { CloseHandle(stop);return; };
            let mut restored=Restored::default();
            let hook=SetWinEventHook(EVENT_OBJECT_SHOW,EVENT_OBJECT_SHOW,null_mut(),Some(shown),0,0,WINEVENT_OUTOFCONTEXT|WINEVENT_SKIPOWNPROCESS);
            if !hook.is_null() {
                let mut m=MSG::default();
                'listen: while MsgWaitForMultipleObjectsEx(1,&stop,INFINITE,QS_ALLINPUT,MWMO_INPUTAVAILABLE)==WAIT_OBJECT_0+1 {
                    while PeekMessageW(&mut m,null_mut(),0,0,PM_REMOVE)!=0 {
                        if m.message==WM_QUIT {break 'listen;}
                        if m.hwnd.is_null() && m.message==CHECK {
                            let h=m.wParam as HWND;
                            // Showing a fallback emits the same event as a new Open dialog.
                            if !restored.consume(h) {
                                if let Some(pipe)=reader.stdin.as_mut() { present(h,pipe,&mut restored); }
                            }
                        }
                        else { TranslateMessage(&m);DispatchMessageW(&m); }
                    }
                }
                UnhookWinEvent(hook);
            }
            drop(reader.stdin.take());
            let _=reader.wait();
        }
        CloseHandle(stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_profile_breadcrumb_is_a_local_folder() {
        let profile=PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        let label=profile.file_name().unwrap().to_string_lossy();
        assert_eq!(directory(&format!("Address: {label}")),Some(profile.clone()));
        assert_eq!(directory("Address: Downloads"),directory("Address: DOWNLOADS"));
        for invalid in ["Address: Home","Address: This PC","Address: ..","Address: D:foo",
                        r"Address: Desktop\child",r"Address: \\server\share","Address: "] {
            assert_eq!(directory(invalid),None);
        }
    }

    #[test]
    fn restored_show_suppression_is_one_shot() {
        let h=1usize as HWND;
        let now=Instant::now();
        let mut restored=Restored::default();
        restored.remember_at(h,now);
        assert!(restored.consume_at(h,now+Duration::from_millis(1)));
        assert!(!restored.consume_at(h,now+Duration::from_millis(2)));
    }

    #[test]
    fn restored_show_suppression_expires_and_is_scoped_per_window() {
        let (h,other)=(1usize as HWND,2usize as HWND);
        let now=Instant::now();
        let mut restored=Restored::default();
        restored.remember_at(h,now);
        assert!(!restored.consume_at(other,now+Duration::from_millis(1)));
        assert!(restored.consume_at(h,now+Duration::from_millis(1)));
        restored.remember_at(other,now);
        assert!(!restored.consume_at(other,now+RESTORE_EVENT_TIMEOUT));
    }

    #[test]
    #[ignore="creates an isolated Windows desktop"]
    fn restore_only_the_marked_window() {
        use windows_sys::Win32::System::StationsAndDesktops::*;
        unsafe {
            let name:Vec<u16>=format!("WinRustRecovery{}\0",std::process::id()).encode_utf16().collect();
            let desktop=CreateDesktopW(name.as_ptr(),null(),null(),0,GENERIC_ALL,null());
            assert!(!desktop.is_null());
            let saved=GetThreadDesktop(GetCurrentThreadId());
            assert_ne!(SetThreadDesktop(desktop),0);
            let h=CreateWindowExW(0,w!("STATIC"),null(),WS_POPUP,0,0,32,32,null_mut(),null_mut(),null_mut(),null());
            assert!(!h.is_null());
            let token=GetCurrentProcessId() as usize as HANDLE;
            assert_ne!(SetPropW(h,MARK,token),0);
            restore(h,GetCurrentProcess());
            assert_eq!(GetPropW(h,MARK),token);
            assert_eq!(IsWindowVisible(h),0);
            drop(Hidden(h,token));
            let mut m=MSG::default();
            while PeekMessageW(&mut m,null_mut(),0,0,PM_REMOVE)!=0 { DispatchMessageW(&m); }
            assert_ne!(IsWindowVisible(h),0);
            assert!(GetPropW(h,MARK).is_null());
            DestroyWindow(h);
            SetThreadDesktop(saved);
            CloseDesktop(desktop);
        }
    }

    #[test]
    fn exclude_save_folder_and_unknown_filters() {
        assert!(open_button("&Open"));
        for label in ["Save", "Select Folder", "&Save", "OK", "Save and open"] { assert!(!open_button(label)); }
        assert_eq!(directory(r"Address: D:\Work"),Some(PathBuf::from(r"D:\Work")));
        assert_eq!(directory("Address: This PC"),None);
        assert_eq!(filter("Images (*.png;*.jpg)").as_deref(),Some("Images (*.png;*.jpg)|*.png;*.jpg|"));
        assert_eq!(filter("Special files"),None);
    }
}
