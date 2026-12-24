//! Trial: the bar runs for a while from a temporary folder and is then closed and the taskbar put back. Nothing is
//! installed: no tasks, no Run keys, no services, no files left in Program Files.
use std::{sync::{Arc, atomic::{AtomicBool, Ordering::Relaxed}}, time::{Duration, Instant}};
use crate::*;


fn title() -> &'static str {
    t!("WinRust: пробный режим", "WinRust trial", ja: "WinRust: 試用", pt: "WinRust: teste", zh: "WinRust 试用", es: "Prueba de WinRust", de: "WinRust-Test", fr: "Essai WinRust", tr: "WinRust deneme sürümü", tw: "WinRust 試用")
}

pub(crate) fn trial(minutes: u64) -> Result<String, String> {
    if bar_dir().join("topbar.exe").is_file() || !winrust_common::proc::pids("topbar.exe").is_empty() {
        return Err(t!("topbar уже установлен: пробный режим не нужен", "topbar is already installed: no trial needed", ja: "topbar は既にインストール済みです: 試用は不要です", pt: "o topbar já está instalado: não precisa de teste", zh: "topbar 已安装：无需试用", es: "topbar ya está instalado: no hace falta la prueba", de: "topbar ist bereits installiert: Kein Test nötig", fr: "topbar est déjà installé : aucun essai n’est nécessaire", tr: "topbar zaten yüklü: denemeye gerek yok", tw: "topbar 已安裝：無須試用").into());
    }
    // the folder of with_payload: under Program Files, so a user process cannot swap the exe while it runs
    with_payload(&["topbar.exe"], |d| {
        let bar = d.join("topbar.exe");
        if !winrust_common::launch::program(&bar.to_string_lossy()) {
            return Err(t!("не удалось запустить topbar", "could not start topbar", ja: "topbar を起動できませんでした", pt: "não foi possível iniciar o topbar", zh: "无法启动 topbar", es: "no se pudo iniciar topbar", de: "topbar konnte nicht gestartet werden", fr: "impossible de démarrer topbar", tr: "topbar başlatılamadı", tw: "無法啟動 topbar").into());
        }
        log(&format!("trial: {minutes} min"));
        let text = tf!(
            "WinRust запущен на пробу на {minutes} мин: панель, «Пуск», быстрые настройки.\n\nНажмите ОК, чтобы закончить раньше. Потом панель закроется, а панель задач Windows вернётся.",
            "WinRust is running as a trial for {minutes} min: the bar, Start, quick settings.\n\nPress OK to end it sooner. Then the bar closes and the Windows taskbar comes back.",
            ja: "WinRust を {minutes} 分間試用中です: バー、スタート、クイック設定。\n\n早く終えるには OK を押してください。その後バーが閉じ、Windows のタスクバーが戻ります。",
            pt: "A WinRust está em teste por {minutes} min: a barra, o Iniciar, as configurações rápidas.\n\nPressione OK para terminar antes. Depois a barra fecha e a barra de tarefas do Windows volta.",
            zh: "WinRust 正在试用 {minutes} 分钟：任务栏、开始菜单、快速设置。\n\n按“确定”可提前结束。之后 WinRust 任务栏会关闭，Windows 任务栏会恢复。", es: "WinRust se está ejecutando como prueba durante {minutes} min: la barra, Inicio y la configuración rápida.\n\nPulsa Aceptar para terminarla antes. Entonces la barra se cierra y vuelve la barra de tareas de Windows.", de: "WinRust läuft {minutes} Min. im Testmodus: Leiste, Start, Schnelleinstellungen.\n\nKlicken Sie auf OK, um früher zu beenden. Danach schließt sich die Leiste, und die Windows-Taskleiste kehrt zurück.", fr: "WinRust fonctionne en mode d’essai pendant {minutes} min : barre, menu Démarrer et paramètres rapides.\n\nAppuyez sur OK pour mettre fin à l’essai plus tôt. La barre se fermera et la barre des tâches Windows réapparaîtra.", tr: "WinRust {minutes} dakika deneme modunda çalışıyor: çubuk, Başlat ve hızlı ayarlar.\n\nDaha erken bitirmek için Tamam'a bas. Çubuk kapanınca Windows görev çubuğu geri gelecek.", tw: "WinRust 正在試用 {minutes} 分鐘：工作列、「開始」功能表與快速設定。\n\n按「確定」可提前結束。結束後 WinRust 工作列將會關閉，並恢復原本的 Windows 工作列。"
        );
        wait_for_end(&text, minutes);
        let _ = run("taskkill", &["/f", "/im", "topbar.exe"]);
        run(&bar.to_string_lossy(), &["--restore"])?; // the killed bar cannot put the taskbar back itself
        log("trial: ended");
        Ok(t!("Пробный режим закончен, всё как было", "Trial ended, everything is as it was", ja: "試用を終了しました。すべて元どおりです", pt: "Teste encerrado, tudo está como antes", zh: "试用已结束，一切恢复原样", es: "Prueba terminada, todo está como antes", de: "Testmodus beendet, alles ist wieder wie vorher", fr: "L’essai est terminé, tout est revenu à l’état initial", tr: "Deneme bitti; her şey eski hâlinde", tw: "試用已結束，一切已恢復原狀").into())
    })
}

/// Returns when the person ends the trial or the time is up. A stray Enter, Esc or WM_CLOSE must not end it (#943):
/// OK only asks "end now?", whose default is No and which has no way to be closed.
fn wait_for_end(text: &str, minutes: u64) {
    let question = t!("Закончить пробный режим сейчас?", "End the trial now?", ja: "今すぐ試用を終了しますか?", pt: "Encerrar o teste agora?", zh: "现在结束试用吗？", es: "¿Terminar la prueba ahora?", de: "Testmodus jetzt beenden?", fr: "Mettre fin à l’essai maintenant ?", tr: "Deneme şimdi bitirilsin mi?", tw: "要現在結束試用嗎？", ko: "지금 체험을 종료할까요?");
    let until = Instant::now() + Duration::from_secs(minutes * 60);
    let done = Arc::new(AtomicBool::new(false));
    let over = done.clone();
    // when the time is up, whichever box is open is answered for the user
    std::thread::spawn(move || {
        while !over.load(Relaxed) {
            if Instant::now() >= until {
                unsafe {
                    let h = FindWindowW(null(), wide(title()).as_ptr());
                    if !h.is_null() {
                        PostMessageW(h, WM_CLOSE, 0, 0); // the OK box
                        PostMessageW(h, WM_COMMAND, IDYES as usize, 0); // the question
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    let ask = |body: &str, buttons| {
        let shown = Instant::now();
        let answer = unsafe { MessageBoxW(null_mut(), wide(body).as_ptr(), wide(title()).as_ptr(), buttons | MB_TOPMOST | MB_SETFOREGROUND) };
        // for #943: what closed the box, and was the bar still there
        log(&format!("trial: box closed after {} s, answer {answer}, topbar running: {}", shown.elapsed().as_secs(), !winrust_common::proc::pids("topbar.exe").is_empty()));
        answer
    };
    while Instant::now() < until {
        if ask(text, MB_OK | MB_ICONINFORMATION) == 0 {
            std::thread::sleep(until.saturating_duration_since(Instant::now())); // no box at all: the time still counts
        } else if Instant::now() < until && ask(question, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES {
            break;
        }
    }
    done.store(true, Relaxed);
}

/// "15" from `try 15`: 1..=120 minutes, 15 by default.
pub(crate) fn minutes(arg: Option<&str>) -> Option<u64> {
    match arg {
        None => Some(15),
        Some(a) => a.parse().ok().filter(|m| (1..=120).contains(m)),
    }
}

