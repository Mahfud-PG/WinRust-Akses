//! WinRust's file-only Open dialog. The caller keeps its original picker as a fallback.
#![allow(unsafe_op_in_unsafe_fn)]
mod listing;
mod paint;

use std::{cell::RefCell, path::{Path, PathBuf}, ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::*, Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
use winrust_common::{style::{pal, style, ui_face, icon_face}, t};

const READY: u32 = WM_APP+1;
const ACTION: u32 = WM_APP+2;
const UP: i32 = 1000;
const LOCATION: i32 = 1001;
const QUERY: i32 = 1002;
const LIST: i32 = 1003;
const NAME: i32 = 1004;
const TYPES: i32 = 1005;
const STATUS: i32 = 1006;
const NATIVE: i32 = 1007;
const BACK: i32 = 1008;
const PLACE: i32 = 1010;
const CLASS: &str = "WinRust.OpenPicker";

fn w(text: &str) -> Vec<u16> { text.encode_utf16().chain(Some(0)).collect() }

#[derive(Debug, PartialEq)]
pub enum Choice {
    File(PathBuf),
    Cancel,
    Windows,
}

struct View {
    dpi: i32,
    font: HFONT,
    glyphs: HFONT,
    surface: HBRUSH,
    rows: RefCell<Vec<listing::Row>>,
    visible: RefCell<Vec<usize>>,
}

impl View {
    fn px(&self, x: i32) -> i32 { (x*self.dpi+48)/96 }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.font);
            DeleteObject(self.glyphs);
            DeleteObject(self.surface);
        }
    }
}

unsafe fn text(h: HWND) -> String {
    let mut b = vec![0u16; (GetWindowTextLengthW(h)+1).clamp(1,32768) as usize];
    let n = GetWindowTextW(h, b.as_mut_ptr(), b.len() as i32);
    String::from_utf16_lossy(&b[..n as usize])
}

unsafe extern "system" fn wnd(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    let state = GetWindowLongPtrW(h, GWLP_USERDATA) as *const View;
    if state.is_null() { return DefWindowProcW(h,msg,wp,lp); }
    let v = &*state;
    match msg {
        WM_NCDESTROY => { SetWindowLongPtrW(h, GWLP_USERDATA, 0); }
        WM_CLOSE => { PostMessageW(h, ACTION, IDCANCEL as _, 0); return 0; }
        WM_COMMAND => { PostMessageW(h, ACTION, wp, 0); return 0; }
        WM_SIZE if wp != SIZE_MINIMIZED as usize => { layout(h, v); return 0; }
        WM_ERASEBKGND => {
            let mut r = RECT::default();
            GetClientRect(h,&mut r);
            FillRect(wp as _, &r,v.surface);
            return 1;
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            SetTextColor(wp as _, if GetDlgCtrlID(lp as _) == STATUS { pal().dim } else { pal().text });
            SetBkColor(wp as _, pal().bg);
            return v.surface as _;
        }
        WM_DRAWITEM if lp != 0 => { paint::draw(v, &*(lp as *const DRAWITEMSTRUCT)); return 1; }
        WM_GETMINMAXINFO if lp != 0 => {
            (* (lp as *mut MINMAXINFO)).ptMinTrackSize = POINT { x:v.px(640), y:v.px(420) };
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(h,msg,wp,lp)
}

unsafe fn layout(h: HWND,v: &View) {
    let mut r = RECT::default();
    GetClientRect(h,&mut r);
    let (width,height)=(r.right*96/v.dpi,r.bottom*96/v.dpi);
    let place = |id,x,y,w,hgt| {
        let c = GetDlgItem(h,id);
        if !c.is_null() { MoveWindow(c,v.px(x),v.px(y),v.px(w),v.px(hgt),1); }
    };
    place(BACK,12,12,34,32);
    place(UP,50,12,34,32);
    place(LOCATION,94,12,width-306,32);
    place(QUERY,width-202,12,190,32);
    for i in 0..5 { place(PLACE+i,12,58+i*39,142,34); }
    place(LIST,164,56,width-176,height-153);
    place(STATUS,14,height-91,width-28,19);
    place(NAME,14,height-67,width-245,28);
    place(TYPES,width-220,height-67,208,240);
    place(NATIVE,12,height-35,168,29);
    place(IDOK,width-220,height-35,98,29);
    place(IDCANCEL,width-114,height-35,102,29);
}

unsafe fn controls(h: HWND,v:&View, filters:&[(&str,&str)]) -> bool {
    let mut ok = true;
    let mut add = |id,class:&str,label:&str,flags:u32| {
        let c=CreateWindowExW(0,w(class).as_ptr(),w(label).as_ptr(),WS_CHILD|WS_VISIBLE|flags,0,0,1,1,h,id as usize as _,GetModuleHandleW(null()),null());
        if c.is_null() { ok=false; } else { SendMessageW(c,WM_SETFONT,v.font as _,0); }
        c
    };
    let button = WS_TABSTOP | BS_OWNERDRAW as u32;
    add(BACK,"BUTTON","←",button);
    add(UP,"BUTTON","↑",button);
    let edit = WS_TABSTOP|WS_BORDER|ES_AUTOHSCROLL as u32;
    let search=t!("Поиск","Search",ja:"検索",pt:"Pesquisar",zh:"搜索",tw:"搜尋");
    let filename=t!("Имя файла","File name",ja:"ファイル名",pt:"Nome do arquivo",zh:"文件名",tw:"檔案名稱");
    add(LOCATION,"EDIT","",edit);
    let query = add(QUERY,"EDIT","",edit);
    SendMessageW(query,EM_SETCUEBANNER,1,w(search).as_ptr() as _);
    for (i,label) in [
        t!("Главная","Home",ja:"ホーム",pt:"Início",zh:"主页",tw:"首頁"),
        t!("Рабочий стол","Desktop",ja:"デスクトップ",pt:"Área de trabalho",zh:"桌面",tw:"桌面"),
        t!("Загрузки","Downloads",ja:"ダウンロード",pt:"Downloads",zh:"下载",tw:"下載"),
        t!("Документы","Documents",ja:"ドキュメント",pt:"Documentos",zh:"文档",tw:"文件"),
        t!("Изображения","Pictures",ja:"画像",pt:"Imagens",zh:"图片",tw:"圖片"),
    ].into_iter().enumerate() { add(PLACE+i as i32,"BUTTON",label,button); }
    let list=add(LIST,"LISTBOX","",WS_TABSTOP|WS_VSCROLL|WS_BORDER|(LBS_NODATA|LBS_OWNERDRAWFIXED|LBS_NOINTEGRALHEIGHT|LBS_NOTIFY) as u32);
    SendMessageW(list,LB_SETITEMHEIGHT,0,v.px(30) as _);
    add(STATUS,"STATIC","",0);
    let name=add(NAME,"EDIT","",edit);
    SendMessageW(name,EM_SETCUEBANNER,1,w(filename).as_ptr() as _);
    let types=add(TYPES,"COMBOBOX","",WS_VSCROLL|WS_TABSTOP|CBS_DROPDOWNLIST as u32);
    for &(label,_) in filters { SendMessageW(types,CB_ADDSTRING,0,w(label).as_ptr() as _); }
    SendMessageW(types,CB_SETCURSEL,0,0);
    add(IDOK,"BUTTON",t!("Открыть","Open",ja:"開く",pt:"Abrir",zh:"打开",tw:"開啟"),button);
    add(IDCANCEL,"BUTTON",t!("Отмена","Cancel",ja:"キャンセル",pt:"Cancelar",zh:"取消",tw:"取消"),button);
    add(NATIVE,"BUTTON",t!("Диалог Windows","Windows dialog",ja:"Windows ダイアログ",pt:"Diálogo do Windows",zh:"Windows 对话框",tw:"Windows 對話方塊"),button);
    for id in [NAME,QUERY,LOCATION] {
        SendDlgItemMessageW(h,id,EM_SETMARGINS,(EC_LEFTMARGIN|EC_RIGHTMARGIN) as usize,(v.px(7)*0x10001) as _);
    }
    if !style().light() {
        for id in [LIST, TYPES] { SetWindowTheme(GetDlgItem(h,id),windows_sys::core::w!("DarkMode_Explorer"),null()); }
    }
    layout(h,v);
    ok
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\"))
}

fn place(index: i32) -> PathBuf {
    use windows_sys::Win32::UI::Shell::*;
    let id = match index { 1=>FOLDERID_Desktop,2=>FOLDERID_Downloads,3=>FOLDERID_Documents,4=>FOLDERID_Pictures,_=>return home() };
    known_folder(&id).unwrap_or_else(home)
}

// The common dialog can display just the profile name or a known folder,
// including when Vivaldi opens its file chooser at the user's home directory.
// Resolve only explicit filesystem locations, never an arbitrary relative path.
pub fn named_folder(label: &str) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::*;
    if label.is_empty() || label.contains(['\\','/',':']) { return None; }
    if let Some(profile)=std::env::var_os("USERPROFILE").map(PathBuf::from)
        && profile.file_name().is_some_and(|name|name.eq_ignore_ascii_case(label)) {
        return Some(profile);
    }
    [("Desktop",FOLDERID_Desktop),("Downloads",FOLDERID_Downloads),("Documents",FOLDERID_Documents),
     ("Pictures",FOLDERID_Pictures),("Music",FOLDERID_Music),("Videos",FOLDERID_Videos)]
        .iter().find(|(name,_)|name.eq_ignore_ascii_case(label)).and_then(|(_,id)|known_folder(id))
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use windows_sys::Win32::{System::Com::CoTaskMemFree,UI::Shell::*};
    unsafe {
        let mut ptr=null_mut();
        if SHGetKnownFolderPath(id,KF_FLAG_DONT_VERIFY as u32,null_mut(),&mut ptr)<0 || ptr.is_null() { return None; }
        let mut len=0;
        while *ptr.add(len)!=0 { len+=1; }
        let path=PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(ptr,len)));
        CoTaskMemFree(ptr as _);
        Some(path)
    }
}

unsafe fn refresh(h: HWND,v:&View,filters:&[(&str,&str)]) {
    let query=text(GetDlgItem(h,QUERY)).to_lowercase();
    let index=SendDlgItemMessageW(h,TYPES,CB_GETCURSEL,0,0) as usize;
    let mask=filters.get(index).map_or("*.*",|pair|pair.1);
    let mut visible=v.visible.borrow_mut();
    visible.clear();
    for (i,row) in v.rows.borrow().iter().enumerate() {
        if (row.dir || listing::matches(&row.name,mask)) && (query.is_empty() || row.name.to_lowercase().contains(&query)) { visible.push(i); }
    }
    let count=visible.len();
    drop(visible);
    let list=GetDlgItem(h,LIST);
    SendMessageW(list,LB_SETCURSEL,usize::MAX,0);
    SendMessageW(list,LB_SETCOUNT,count,0);
    InvalidateRect(list,null(),1);
    SetDlgItemTextW(h,STATUS,w(&format!("{}  ·  {count}",t!("Элементы","Items",ja:"項目",pt:"Itens",zh:"项目",tw:"項目"))).as_ptr());
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PickerKey { Up, Refresh, Address, Search }

fn picker_shortcut(table: &winrust_common::shortcuts::Table, vk: u32, mods: u32, on_list: bool) -> Option<PickerKey> {
    use winrust_common::shortcuts::{Action, MOD_ALT, MOD_CONTROL, MOD_WIN};
    let allow_in_edit = mods & (MOD_CONTROL | MOD_ALT | MOD_WIN) != 0 || matches!(vk, 0x70..=0x87);
    if on_list && table[Action::ExplorerParent as usize].matches(mods, vk) {
        return Some(PickerKey::Up);
    }
    if (on_list || allow_in_edit) && table[Action::ExplorerRefresh as usize].matches(mods, vk) {
        return Some(PickerKey::Refresh);
    }
    if (on_list || allow_in_edit) && table[Action::ExplorerAddress as usize].matches(mods, vk) {
        return Some(PickerKey::Address);
    }
    if (on_list || allow_in_edit) && table[Action::ExplorerSearch as usize].matches(mods, vk) {
        return Some(PickerKey::Search);
    }
    None
}

unsafe fn run(h: HWND,v: &View,folder: PathBuf, filters:&[(&str,&str)], host:HWND) -> Choice {
    let Ok(reader)=listing::Reader::new(h as isize) else { return Choice::Windows };
    let control=|id| GetDlgItem(h,id);
    let set=|id,s:&str| { SetDlgItemTextW(h,id,w(s).as_ptr()); };
    let load=|path:PathBuf,accept:bool| {
        if path.as_os_str().is_empty() { return false; }
        set(STATUS,t!("Загрузка…","Loading…",ja:"読み込み中…",pt:"Carregando…",zh:"加载中…",tw:"載入中…"));
        EnableWindow(control(LIST),0);
        reader.request(path,accept)
    };
    let mut history=Vec::<PathBuf>::new();
    let mut current=PathBuf::new();
    let mut back=false;
    if !load(folder,false) { return Choice::Windows; }
    if !host.is_null() {
        // A second native Show can arrive while we are creating the controls.
        if IsWindowVisible(host)!=0 {
            let start=std::time::Instant::now();
            if ShowWindowAsync(host,SW_HIDE)==0 { return Choice::Windows; }
            while IsWindowVisible(host)!=0 {
                if start.elapsed().as_millis()>=100 { return Choice::Windows; }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        if IsWindow(host)==0 || SetTimer(h,1,500,None)==0 { return Choice::Windows; }
    }
    ShowWindow(h,SW_SHOWNORMAL);
    SetForegroundWindow(h);
    SetFocus(control(NAME));
    let mut m=MSG::default();
    while IsWindow(h)!=0 {
        let result=GetMessageW(&mut m,null_mut(),0,0);
        if result <= 0 {
            if result==0 { PostQuitMessage(m.wParam as i32); return Choice::Windows; }
            return Choice::Cancel;
        }
        if m.hwnd==h && m.message==READY {
            let Some(answer)=reader.next() else { continue };
            EnableWindow(control(LIST),1);
            match answer {
                listing::Result::File(p)=>return Choice::File(p),
                listing::Result::Folder(p,rows)=>{
                    if back { history.pop(); }
                    else if !current.as_os_str().is_empty() && current!=p { history.push(current); }
                    current=p;
                    set(LOCATION,&current.to_string_lossy());
                    set(NAME,"");
                    if GetWindowTextLengthW(control(QUERY))>0 { set(QUERY,""); }
                    *v.rows.borrow_mut()=rows;
                    refresh(h,v,filters);
                    EnableWindow(control(BACK),!history.is_empty() as _);
                }
                listing::Result::Failed=>{
                    if current.as_os_str().is_empty() { return Choice::Windows; }
                    set(LOCATION,&current.to_string_lossy());
                    set(STATUS,t!("Файл или папка недоступны","File or folder unavailable",ja:"ファイルまたはフォルダーが利用できません",pt:"Arquivo ou pasta indisponível",zh:"文件或文件夹不可用",tw:"檔案或資料夾無法使用"));
                }
            }
            back=false;
            continue;
        }
        let key=(m.message==WM_KEYDOWN || m.message==WM_SYSKEYDOWN) && (m.hwnd==h || IsChild(h,m.hwnd)!=0);
        let action=if m.message==ACTION && m.hwnd==h {
            Some(((m.wParam & 0xffff) as i32,(m.wParam>>16) as u32))
        } else if key && m.hwnd != control(TYPES) {
            let vk=m.wParam as u32;
            let mods=winrust_common::shortcuts::current_mods();
            let on_list=m.hwnd==control(LIST);
            match m.wParam as u16 {
                VK_ESCAPE=>Some((IDCANCEL,0)),
                VK_RETURN if m.lParam & (1<<30)!=0=>continue,
                VK_RETURN if m.hwnd==control(LOCATION)=>Some((LOCATION,0)),
                VK_RETURN if on_list=>Some((LIST,LBN_DBLCLK)),
                VK_RETURN if matches!(GetDlgCtrlID(m.hwnd),BACK|UP|NATIVE|IDCANCEL|1010..=1014)=>Some((GetDlgCtrlID(m.hwnd),0)),
                VK_RETURN=>Some((IDOK,0)),
                _=>match picker_shortcut(&winrust_common::shortcuts::snapshot(), vk, mods, on_list) {
                    Some(PickerKey::Up)=>Some((UP,0)),
                    Some(PickerKey::Refresh)=>Some((LOCATION,0)),
                    k @ Some(PickerKey::Address | PickerKey::Search)=>{
                        let c=control(if k==Some(PickerKey::Address) { LOCATION } else { QUERY });
                        SetFocus(c);SendMessageW(c,EM_SETSEL,0,-1);continue;
                    }
                    None=>None,
                },
            }
        } else { None };
        if let Some((id,event))=action {
            let path=match id {
                IDCANCEL=>return Choice::Cancel,
                NATIVE=>return Choice::Windows,
                QUERY if event==EN_CHANGE => { refresh(h,v,filters);continue; }
                TYPES if event==CBN_SELCHANGE => { refresh(h,v,filters);continue; }
                LIST if event==LBN_SELCHANGE || event==LBN_DBLCLK=>{
                    let idx=SendMessageW(control(LIST),LB_GETCURSEL,0,0) as usize;
                    let Some(&i)=v.visible.borrow().get(idx) else { continue };
                    let p=current.join(&v.rows.borrow()[i].name);
                    if event==LBN_SELCHANGE { set(NAME,&v.rows.borrow()[i].name);continue; }
                    Some((p,true))
                }
                BACK=>history.last().cloned().map(|p|(p,false)),
                UP=>current.parent().map(|p|(p.to_owned(),false)),
                1010..=1014=>Some((place(id-PLACE),false)),
                LOCATION|IDOK if event==0=>{
                    let value=text(control(if id==IDOK { NAME }else{ LOCATION }));
                    let target=value.trim().trim_matches('"');
                    if target.is_empty() || current.as_os_str().is_empty() { continue; }
                    Some((current.join(target),id==IDOK))
                }
                _=>None,
            };
            if let Some((path,accept))=path {
                back=id==BACK;
                if !load(path,accept) { return Choice::Windows; }
            }
        } else {
            if m.message==WM_TIMER && !host.is_null() && (IsWindow(host)==0 || IsWindowVisible(host)!=0) { return Choice::Windows; }
            if IsDialogMessageW(h,&m)==0 { TranslateMessage(&m);DispatchMessageW(&m); }
        }
    }
    Choice::Windows
}

/// Keep the last folder in this UI thread only. Do not feed an explicit switch
/// to the Windows dialog back into the companion.
pub fn choose(owner: HWND, spec: &str, fallback: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    thread_local! { static LAST: RefCell<Option<PathBuf>> = const { RefCell::new(None) }; }
    let start=LAST.with_borrow(Clone::clone);
    let file=match open(owner,start.as_deref(),spec,false) {
        Choice::Cancel=>return None,
        Choice::File(path)=>path,
        Choice::Windows=>{
            let prop=windows_sys::core::w!("WinRust.DirectPicker");
            let marked=!owner.is_null() && unsafe { SetPropW(owner,prop,owner) }!=0;
            let file=fallback();
            if marked { unsafe { RemovePropW(owner,prop); } }
            file?
        }
    };
    LAST.set(file.parent().map(Path::to_owned));
    Some(file)
}

// GetDpiForWindow first shipped in Windows 10 1607. The host tools still
// support earlier Windows 10 builds, so do not add a load-time dependency.
unsafe fn owner_dpi(owner: HWND) -> i32 {
    use windows_sys::{core::{s,w}, Win32::System::LibraryLoader::GetProcAddress};
    if let Some(f) = GetProcAddress(GetModuleHandleW(w!("user32.dll")), s!("GetDpiForWindow")) {
        let dpi = std::mem::transmute::<_, unsafe extern "system" fn(HWND) -> u32>(f)(owner);
        if dpi != 0 { return dpi as i32; }
    }
    let dc = GetDC(null_mut());
    let dpi = GetDeviceCaps(dc, LOGPIXELSX as i32);
    ReleaseDC(null_mut(), dc);
    dpi.max(96)
}

/// A local dialog disables its owner for the modal loop. For a foreign dialog the
/// host stays enabled but hidden while the companion owns the interaction.
pub fn open(owner: HWND, folder: Option<&Path>, spec: &str, external: bool) -> Choice {
    let filters=listing::filters(spec);
    if filters.is_empty() { return Choice::Windows; }
    unsafe {
        let instance=GetModuleHandleW(null());
        let class=w(CLASS);
        let wc=WNDCLASSW { lpfnWndProc:Some(wnd),hInstance:instance,lpszClassName:class.as_ptr(),
            hCursor:LoadCursorW(null_mut(),IDC_ARROW), ..Default::default() };
        if RegisterClassW(&wc)==0 && GetLastError()!=ERROR_CLASS_ALREADY_EXISTS { return Choice::Windows; }
        let mut area=MONITORINFO { cbSize:size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(owner,MONITOR_DEFAULTTONEAREST), &mut area)==0 { return Choice::Windows; }
        let r=area.rcWork;
        let dpi=owner_dpi(owner);
        let width=(860*dpi/96).min(r.right-r.left);
        let height=(570*dpi/96).min(r.bottom-r.top);
        let title=format!("{}  ·  WinRust Explorer",t!("Открыть","Open",ja:"開く",pt:"Abrir",zh:"打开",tw:"開啟"));
        // Cross-process ownership attaches the input queues. Keep the host free
        // to process its hide request and its own validation messages.
        let (parent,host)=if external { (null_mut(),owner) } else { (owner,null_mut()) };
        let h=CreateWindowExW(WS_EX_DLGMODALFRAME|WS_EX_CONTROLPARENT,class.as_ptr(),w(&title).as_ptr(),
            WS_POPUP|WS_CAPTION|WS_SYSMENU|WS_THICKFRAME|WS_CLIPCHILDREN,(r.left+r.right-width)/2,(r.top+r.bottom-height)/2,width,height,parent,null_mut(),instance,null());
        if h.is_null() { return Choice::Windows; }
        let font=|face:&str| CreateFontW(-15*dpi/96,0,0,0,400,0,0,0,DEFAULT_CHARSET as _,0,0,CLEARTYPE_QUALITY as _,0,w(face).as_ptr());
        let view=View { dpi,font:font(ui_face()),glyphs:font(icon_face()),surface:CreateSolidBrush(pal().bg),rows:RefCell::default(),visible:RefCell::default() };
        let dark=(!style().light()) as i32;
        DwmSetWindowAttribute(h,20,&dark as *const _ as _,4);
        SetWindowLongPtrW(h,GWLP_USERDATA,&view as *const _ as _);
        let disable=!external && !owner.is_null() && IsWindowEnabled(owner)!=0;
        if disable { EnableWindow(owner,0); }
        let result=if controls(h,&view,&filters) {
            run(h,&view,folder.map_or_else(home,Path::to_path_buf),&filters,host)
        } else { Choice::Windows };
        if disable { EnableWindow(owner,1); }
        if IsWindow(h)!=0 { DestroyWindow(h); }
        if !parent.is_null() && IsWindow(parent)!=0 { SetActiveWindow(parent); }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_shortcuts_follow_registry_and_protect_text_edits() {
        use winrust_common::shortcuts::{defaults, Action, Shortcut, MOD_CONTROL, MOD_SHIFT};
        let t = defaults();
        assert_eq!(picker_shortcut(&t, 0x08, 0, true), Some(PickerKey::Up));
        assert_eq!(picker_shortcut(&t, 0x08, 0, false), None);
        assert_eq!(picker_shortcut(&t, 0x74, 0, false), Some(PickerKey::Refresh));
        assert_eq!(picker_shortcut(&t, 0x4C, MOD_CONTROL, false), Some(PickerKey::Address));
        assert_eq!(picker_shortcut(&t, 0x46, MOD_CONTROL, false), Some(PickerKey::Search));

        let mut custom = t;
        custom[Action::ExplorerSearch as usize] = Shortcut::new(MOD_CONTROL | MOD_SHIFT, 0x46);
        assert_eq!(picker_shortcut(&custom, 0x46, MOD_CONTROL, false), None);
        assert_eq!(picker_shortcut(&custom, 0x46, MOD_CONTROL | MOD_SHIFT, false), Some(PickerKey::Search));
    }
}
