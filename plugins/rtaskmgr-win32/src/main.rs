#![windows_subsystem = "windows"]
#[macro_use]
extern crate winrust_common;
mod a11y;
mod app;
mod boost;
mod data;
mod draw;
mod gpu;
mod hw;
mod model;
mod net;
mod perf;
mod res;
mod single;
mod startup;
mod store;
mod suspect;
mod sys;
mod typeahead;
mod ui;

use app::*;
use data::*;
use model::*;
use native_windows_gui as nwg;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};
use ui::*;
use winapi::um::winuser::*;

/// Самопроверка ETW: сессия + трафик через localhost + чтение счётчиков своего процесса. Результат — в файл.
fn net_selftest(out: &str) {
    use std::io::{Read, Write};
    let report = (|| -> Result<String, String> {
        let ses = net::start().ok_or(t!("не удалось запустить ETW-сессию (нужны права администратора)", "could not start the ETW session (administrator rights needed)", ja: "ETW セッションを開始できませんでした (管理者権限が必要です)", pt: "não foi possível iniciar a sessão ETW (são necessários direitos de administrador)", zh: "无法启动 ETW 会话（需要管理员权限）", es: "no se pudo iniciar la sesión ETW (se necesitan permisos de administrador)", de: "ETW-Sitzung konnte nicht gestartet werden (Administratorrechte erforderlich)", fr: "impossible de démarrer la session ETW (droits d’administrateur requis)", tr: "ETW oturumu başlatılamadı (yönetici izni gerekiyor)", tw: "無法啟動 ETW 工作階段（需要系統管理員權限）"))?;
        std::thread::sleep(Duration::from_millis(500));
        let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let addr = l.local_addr().map_err(|e| e.to_string())?;
        let srv = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut buf = vec![0u8; 100_000];
            let mut got = 0;
            while got < 200_000 {
                match c.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got += n,
                }
            }
        });
        let mut c = std::net::TcpStream::connect(addr).map_err(|e| e.to_string())?;
        c.write_all(&vec![7u8; 200_000]).map_err(|e| e.to_string())?;
        drop(c);
        let _ = srv.join();
        std::thread::sleep(Duration::from_secs(2));
        let me = std::process::id();
        let all = net::drain();
        net::stop(ses);
        let (rx, tx) = all.get(&me).copied().unwrap_or((0, 0));
        Ok(tf!("pid={me} принято={rx} отправлено={tx} процессов_в_данных={}", "pid={me} received={rx} sent={tx} processes_in_data={}", ja: "pid={me} 受信={rx} 送信={tx} データ内のプロセス={}", pt: "pid={me} recebido={rx} enviado={tx} processos_nos_dados={}", zh: "pid={me} received={rx} sent={tx} processes_in_data={}", es: "pid={me} recibido={rx} enviado={tx} procesos_en_datos={}", de: "pid={me} empfangen={rx} gesendet={tx} Prozesse_in_Daten={}", tr: "pid={me} alınan={rx} gönderilen={tx} veri_işlemleri={}", tw: "pid={me} 已接收={rx} 已傳送={tx} 資料中的處理程序數={}", all.len()))
    })();
    let _ = std::fs::write(out, report.unwrap_or_else(|e| tf!("ОШИБКА: {e}", "ERROR: {e}", ja: "エラー: {e}", pt: "ERRO: {e}", zh: "错误：{e}", de: "FEHLER: {e}", fr: "ERREUR : {e}", tr: "HATA: {e}", tw: "錯誤：{e}")));
}

/// (Re)registers the global "show the task manager" hotkey from the shortcut settings (none = off).
fn sync_hotkey(hwnd: winapi::shared::windef::HWND) {
    use winrust_common::shortcuts::{get, Action};
    unsafe { UnregisterHotKey(hwnd, 1) };
    let s = get(Action::TaskmgrToggle);
    if !s.is_none() {
        unsafe { RegisterHotKey(hwnd, 1, s.mods | 0x4000 /* MOD_NOREPEAT */, s.vk) };
    }
}

fn xy(l: isize) -> (i32, i32) {
    ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32)
}

/// Если диспетчер уже запущен (именованный мьютекс жив), показывает его окно (даже спрятанное в трей) и возвращает true.
/// Мьютекс держится до конца процесса: его хэндл намеренно не закрываем.
fn bring_running_forward(hidden: bool) -> bool {
    use winapi::um::{errhandlingapi::GetLastError, synchapi::CreateMutexW};
    let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    unsafe {
        CreateMutexW(std::ptr::null_mut(), 0, w("Local\\RTaskMgrWindow").as_ptr());
        if GetLastError() != winapi::shared::winerror::ERROR_ALREADY_EXISTS {
            return false;
        }
        if hidden {
            return true; // автозагрузка, а диспетчер уже открыт: второй значок в трее не нужен
        }
        let title = w(t!("Диспетчер задач", "Task Manager", ja: "タスク マネージャー", pt: "Gerenciador de Tarefas", zh: "任务管理器", es: "Administrador de tareas", de: "Task-Manager", fr: "Gestionnaire des tâches", tr: "Görev Yöneticisi", tw: "工作管理員"));
        let h = FindWindowW(w("NativeWindowsGuiWindow").as_ptr(), title.as_ptr());
        if h.is_null() {
            return false; // окна не нашли (у первой копии другой язык): лучше второе окно, чем никакого
        }
        ShowWindow(h, if IsIconic(h) != 0 { SW_RESTORE } else { SW_SHOW });
        winrust_common::fg::force(h as _); // a plain SetForegroundWindow is refused over another app's window (#272)
        true
    }
}

fn main() {
    if let Some(i) = std::env::args().position(|a| a == "--net-selftest") {
        if let Some(out) = std::env::args().nth(i + 1) {
            return net_selftest(&out);
        }
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // установщик при удалении: вернуть всё, что включили на странице «Ускорение» (код выхода 1 = что-то не вернулось)
    if args.first().is_some_and(|a| a == "--undo-speed") {
        let errs = boost::undo_all();
        for e in &errs {
            eprintln!("{e}");
        }
        std::process::exit(!errs.is_empty() as i32);
    }
    // повторный вызов с правами администратора из start_real_taskmgr: только открыть системный диспетчер
    if args.first().is_some_and(|a| a == "--real-taskmgr") {
        sys::start_real_taskmgr(&args[1..].join(" "), false);
        return;
    }
    // Без прав администратора диспетчер не закроет защищённые процессы (Malwarebytes и т.п.): перезапускаемся через
    // задачу планировщика — с правами и без UAC. "--tray" передаём файлом: у задачи нет аргументов.
    let tray_flag = store::dir().join("tray.flag");
    if !sys::is_admin() {
        if args.iter().any(|a| a == "--tray") {
            let _ = std::fs::create_dir_all(store::dir());
            let _ = std::fs::write(&tray_flag, "");
        }
        if sys::run_elevated_task() {
            return;
        }
        let _ = std::fs::remove_file(&tray_flag);
    }
    // Только один экземпляр: второй запуск (Ctrl+Shift+Esc, ярлык, «Параметры» → автозагрузка) поднимает уже
    // открытое окно. Из автозагрузки — молча выходим, чтобы вход в систему не открывал окно сам.
    // Мьютекс берём после перезапуска с правами администратора: иначе его держал бы промежуточный процесс.
    let title = t!("Диспетчер задач", "Task Manager", ja: "タスク マネージャー", pt: "Gerenciador de Tarefas", zh: "任务管理器", es: "Administrador de tareas", de: "Task-Manager", fr: "Gestionnaire des tâches", tr: "Görev Yöneticisi", tw: "工作管理員");
    if !single::claim() {
        if !args.iter().any(|a| a == "--tray") && !tray_flag.exists() {
            single::activate_existing(title);
        }
        return;
    }
    let ifeo = sys::taskmgr_args(&args); // Some = нас запустили вместо taskmgr.exe
    // Мы подменяем системный диспетчер: если упадём, Ctrl+Shift+Esc не должен остаться без ответа.
    // (panic = "abort" всё равно сначала вызывает этот хук.)
    let fallback_args = ifeo.clone().unwrap_or_default();
    std::panic::set_hook(Box::new(move |info| {
        let dir = store::dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("crash.log"), format!("{info}\n{}", std::backtrace::Backtrace::force_capture()));
        sys::start_real_taskmgr(&fallback_args, true);
    }));
    let hidden = args.iter().any(|a| a == "--tray") || (sys::is_admin() && std::fs::remove_file(&tray_flag).is_ok()); // запуск из автозагрузки: сразу в трей
    if bring_running_forward(hidden) {
        return; // одно окно, как у системного диспетчера: каждый Ctrl+Shift+Esc не плодит копии (#172)
    }
    nwg::enable_visual_styles();
    nwg::init().expect("не удалось инициализировать Win32");
    let scale = nwg::scale_factor();
    let mut font = nwg::Font::default();
    nwg::Font::builder().family("Segoe UI").size(17).build(&mut font).unwrap();
    nwg::Font::set_global_default(Some(font));

    store::trim_history(10_080);
    let cfg = store::load();
    // `taskmgr /0 /startup` (так «Параметры» открывают автозагрузку) — сразу на эту страницу
    let startup_asked = ifeo.as_deref().is_some_and(|a| a.to_lowercase().contains("/startup"));
    let page = if startup_asked { Page::Startup } else { NAV.get(cfg.view).map_or(Page::Processes, |n| n.0) };

    // иконки из ресурса exe (id 1); если ресурса нет — системная
    let embed = nwg::EmbedResource::load(None).ok();
    let load_icon = |out: &mut nwg::Icon, size: (u32, u32)| {
        let ok = embed.as_ref().is_some_and(|e| nwg::Icon::builder().source_embed(Some(e)).source_embed_id(1).size(Some(size)).build(out).is_ok());
        if !ok {
            nwg::Icon::builder().source_system(Some(nwg::OemIcon::Information)).build(out).unwrap();
        }
    };
    let (mut icon_big, mut tray_icon) = (nwg::Icon::default(), nwg::Icon::default());
    load_icon(&mut icon_big, (32, 32));
    load_icon(&mut tray_icon, (16, 16));

    let mut win = nwg::Window::default();
    // created hidden so the UIA adapter exists before the window can be queried; shown after a11y::init below
    nwg::Window::builder()
        .flags(nwg::WindowFlags::MAIN_WINDOW)
        .icon(Some(&icon_big))
        .size((cfg.size.0 as i32, cfg.size.1 as i32))
        .position(cfg.pos)
        .title(title)
        .build(&mut win)
        .unwrap();
    // метка окна: по ней второй запуск находит это окно, не открывая доступ к процессу (UAC-граница)
    if let Some(h) = win.handle.hwnd() {
        single::mark_window(h);
        single::ensure_on_screen(h);
    }
    let mut search = nwg::TextInput::default();
    nwg::TextInput::builder()
        .parent(&win)
        .placeholder_text(Some(t!("Введите имя, издателя или PID для поиска", "Type a name, publisher or PID to search", ja: "名前、発行元、または PID を入力して検索", pt: "Digite um nome, editor ou PID para pesquisar", zh: "输入名称、发布者或 PID 进行搜索", es: "Escribe un nombre, editor o PID para buscar", de: "Namen, Herausgeber oder PID zum Suchen eingeben", fr: "Saisissez un nom, un éditeur ou un PID pour rechercher", tr: "Aramak için ad, yayıncı veya PID yaz", tw: "輸入名稱、發行者或 PID 以搜尋")))
        .flags(nwg::TextInputFlags::VISIBLE | nwg::TextInputFlags::TAB_STOP)
        .position((0, 0))
        .size((300, 20))
        .build(&mut search)
        .unwrap();
    // поле ввода окна «Запустить новую задачу»: контрол создаётся сразу, показывается по требованию
    let mut run_input = nwg::TextInput::default();
    nwg::TextInput::builder()
        .parent(&win)
        .placeholder_text(Some(t!("например, notepad.exe", "e.g. notepad.exe", ja: "例: notepad.exe", pt: "por exemplo, notepad.exe", zh: "例如 notepad.exe", tw: "例如 notepad.exe")))
        .flags(nwg::TextInputFlags::TAB_STOP)
        .position((0, 0))
        .size((200, 22))
        .build(&mut run_input)
        .unwrap();
    #[allow(deprecated)] // the plain WM_TIMER is all a 1-second refresh needs; AnimationTimer runs its own thread
    let mut timer = nwg::Timer::default();
    #[allow(deprecated)]
    nwg::Timer::builder().parent(&win).interval(1000).stopped(false).build(&mut timer).unwrap();
    let mut tray = nwg::TrayNotification::default();
    nwg::TrayNotification::builder().parent(&win).icon(Some(&tray_icon)).tip(Some(t!("Диспетчер задач (Rust)", "Task Manager (Rust)", ja: "タスク マネージャー (Rust)", pt: "Gerenciador de Tarefas (Rust)", zh: "任务管理器（Rust）", es: "Administrador de tareas (Rust)", de: "Task-Manager (Rust)", fr: "Gestionnaire des tâches (Rust)", tr: "Görev Yöneticisi (Rust)", tw: "工作管理員（Rust）"))).build(&mut tray).unwrap();

    let ui = Ui {
        page,
        nav_open: false,
        th: theme(true),
        rows: vec![],
        sel: None,
        hold: None,
        hover_list: false,
        expanded: HashSet::new(),
        sorts: HashMap::from([(Page::Processes, (cfg.sort.min(7), cfg.desc))]),
        search: String::new(),
        hit: Hit::None,
        mouse: (0, 0),
        scroll: 0.0,
        drag: None,
        perf_sel: draw::PerfKind::Cpu,
        toast: None,
        tip: None,
        lay: None,
        last_click: None,
        col_drag: None,
        run: false,
        insight_rects: Vec::new(),
    };
    let app = Rc::new(App {
        win,
        search,
        run_input,
        timer,
        tray,
        tray_icon,
        icon_big,
        data: RefCell::new(Data::new(cfg.clone())),
        ui: RefCell::new(ui),
        fonts: Fonts::new(scale),
        scale,
        edit_brush: Cell::new(0),
        search_rect: Cell::new(R::new(0, 0, 0, 0)),
        run_rect: Cell::new(R::new(0, 0, 0, 0)),
        last_tick: Cell::new(Instant::now()),
    });
    app.apply_theme();
    {
        let mut d = app.data.borrow_mut();
        match page {
            Page::Startup => d.load_startup(),
            Page::History => d.load_history(),
            _ => {}
        }
    }
    app.tick();
    app.apply_speed(); // сохранённая частота обновления (в том числе «Приостановлено»)

    // global hotkey (default Ctrl+Alt+T), changeable in rust-shortcuts
    let hwnd = app.win.handle.hwnd().unwrap();
    a11y::init(hwnd, app.clone());
    if !hidden {
        app.win.set_visible(true);
    }
    sync_hotkey(hwnd);
    winrust_common::shortcuts::allow_broadcast(hwnd as _); // this window may be elevated

    // второй запуск присылает это сообщение: показать окно вместо второго диспетчера задач
    let activate_msg = single::activate_message();

    let a = app.clone();
    let _raw = nwg::bind_raw_event_handler(&app.win.handle, 0x10000, move |hwnd, msg, w, l| -> Option<isize> {
        match msg {
            WM_PAINT => {
                a.paint(hwnd);
                a11y::update(&a);
                Some(0)
            }
            WM_GETOBJECT => a11y::get_object(w, l),
            a11y::WM_A11Y => {
                a11y::on_a11y(&a, hwnd, w as u32, l as usize);
                Some(0)
            }
            WM_SETFOCUS => {
                a11y::window_focus(true);
                None
            }
            WM_KILLFOCUS => {
                // moving between this window and its inputs (or another app) must keep the tree active; AccessKit
                // would otherwise drop every update made while the search box holds the keyboard focus
                None
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED => {
                a.refresh_system_theme();
                None
            }
            WM_ERASEBKGND => Some(1),
            WM_GETMINMAXINFO => unsafe {
                let mmi = &mut *(l as *mut MINMAXINFO);
                mmi.ptMinTrackSize = winapi::shared::windef::POINT { x: (860.0 * a.scale) as i32, y: (560.0 * a.scale) as i32 };
                Some(0)
            },
            WM_DISPLAYCHANGE => {
                single::ensure_on_screen(hwnd);
                None
            }
            WM_SIZE => {
                if w == SIZE_RESTORED {
                    single::ensure_on_screen(hwnd);
                }
                a.invalidate();
                None
            }
            WM_MOUSEMOVE => {
                let (x, y) = xy(l);
                a.on_mouse_move(hwnd, x, y);
                None
            }
            WM_MOUSELEAVE => {
                a.on_mouse_leave();
                None
            }
            WM_LBUTTONDOWN => {
                let (x, y) = xy(l);
                a.on_lbutton_down(hwnd, x, y);
                Some(0)
            }
            WM_LBUTTONUP => {
                a.on_lbutton_up();
                None
            }
            WM_RBUTTONUP => {
                let (x, y) = xy(l);
                a.on_rbutton_up(hwnd, x, y);
                Some(0)
            }
            WM_MOUSEWHEEL => {
                a.on_wheel(((w >> 16) & 0xFFFF) as i16);
                Some(0)
            }
            winrust_common::touch::WM_GESTURENOTIFY => unsafe {
                winrust_common::touch::allow_vertical_pan(hwnd as _);
                None
            },
            winrust_common::touch::WM_GESTURE => unsafe {
                if let Some(steps) = winrust_common::touch::vertical_pan_steps(hwnd as _, l, 24) {
                    if steps != 0 {
                        a.on_wheel((-steps).saturating_mul(120).clamp(i16::MIN as i32, i16::MAX as i32) as i16);
                    }
                    Some(0)
                } else {
                    None
                }
            },
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                a.on_key(hwnd, w as u32);
                None
            }
            WM_TIMER if w == 77 => {
                a.on_tip_timer(hwnd);
                Some(0)
            }
            WM_CTLCOLOREDIT => unsafe {
                // поле поиска: цвета как у плашки в шапке
                let th = a.ui.borrow().th;
                winapi::um::wingdi::SetTextColor(w as _, th.text.c());
                winapi::um::wingdi::SetBkColor(w as _, th.panel.c());
                Some(a.edit_brush.get())
            },
            m if m == winrust_common::shortcuts::msg() => {
                winrust_common::shortcuts::reload();
                sync_hotkey(hwnd);
                a.invalidate();
                Some(0)
            }
            WM_HOTKEY if w == 1 => {
                a.show_window();
                Some(0)
            }
            m if activate_msg != 0 && m == activate_msg => {
                a.show_window();
                Some(0)
            }
            WM_SETCURSOR => {
                // над границей колонки — курсор «тянуть влево-вправо», иначе обычная стрелка от nwg
                let over = matches!(a.ui.try_borrow().map(|u| u.hit), Ok(Hit::ColResize(_)));
                if over {
                    unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_SIZEWE)) };
                    Some(1)
                } else {
                    None
                }
            }
            _ => None,
        }
    })
    .unwrap();

    let a = app.clone();
    let _h = nwg::full_bind_event_handler(&app.win.handle, move |evt, data, handle| {
        use nwg::Event as E;
        match evt {
            E::OnWindowClose => {
                if let nwg::EventData::OnWindowClose(d) = data {
                    let (asked, to_tray) = { let c = &a.data.borrow().cfg; (c.tray_asked, c.to_tray) };
                    let to_tray = if asked { Some(to_tray) } else { a.ask_tray() };
                    if to_tray.is_none() {
                        d.close(false); // "Cancel": the window stays
                    } else if to_tray == Some(true) {
                        d.close(false);
                        a.save_settings();
                        a.win.set_visible(false);
                    } else {
                        a.quit();
                    }
                }
            }
            E::OnTimerTick => a.on_timer(),
            E::OnTextInput if handle == a.search.handle => a.on_search_changed(),
            E::OnMousePress(nwg::MousePressEvent::MousePressLeftUp) if handle == a.tray.handle => a.show_window(),
            E::OnContextMenu if handle == a.tray.handle => {
                let (x, y) = nwg::GlobalCursor::position();
                let items = a.tray_menu();
                if let Some(h) = a.win.handle.hwnd() {
                    if let Some(act) = a.show_menu(h, &items, x, y) {
                        a.do_act(act);
                    }
                }
            }
            _ => {}
        }
    });
    // started by a hotkey or another process: Windows may keep it behind the app in front (#272)
    if app.win.visible() {
        if let Some(h) = app.win.handle.hwnd() {
            winrust_common::fg::force(h as _);
        }
    }

    // the search box: report its focus to the a11y tree and let Tab leave it for the next part
    let a = app.clone();
    let _search_keys = nwg::bind_raw_event_handler(&app.search.handle, 0x10002, move |_hwnd, msg, w, _l| -> Option<isize> {
        match msg {
            WM_SETFOCUS => {
                a11y::window_focus(true);
                a11y::search_focus(true, &a);
                a.invalidate();
                None
            }
            WM_KILLFOCUS => {
                a11y::search_focus(false, &a);
                a.invalidate();
                None
            }
            WM_KEYDOWN if w as u32 == 0x09 /* VK_TAB */ => {
                a.leave_search();
                Some(0)
            }
            WM_KEYDOWN if w as u32 == 0x1B /* VK_ESCAPE */ => {
                a.leave_search();
                Some(0)
            }
            _ => None,
        }
    })
    .unwrap();

    // Enter — запустить, Esc — закрыть: клавиши приходят в поле ввода, до окна они не доходят
    let a = app.clone();
    let _run_keys = nwg::bind_raw_event_handler(&app.run_input.handle, 0x10001, move |_hwnd, msg, w, _l| -> Option<isize> {
        if msg != WM_KEYDOWN {
            return None;
        }
        match w as u32 {
            13 => {
                a.run_command();
                Some(0)
            }
            27 => {
                a.close_run_dialog();
                Some(0)
            }
            _ => None,
        }
    })
    .unwrap();
    // Plain dispatch loop instead of nwg::dispatch_thread_events(): nwg runs IsDialogMessageW first, which moves
    // Tab/arrows between the native inputs before the window or the a11y focus model sees them. Our own Tab cycle
    // (sidebar → toolbar → rows → search) and the existing arrow keys need every key message delivered as-is.
    unsafe {
        use winapi::um::winuser::{DispatchMessageW, GetMessageW, MSG, TranslateMessage};
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
