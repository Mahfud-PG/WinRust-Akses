// debloat                      show what would change (nothing is modified)
// debloat --apply              apply (admin); the old value of every change is written to the undo file BEFORE the change
// debloat --undo               put every value and service back exactly as it was
// debloat <cmd> <group>        the same for one optional group, each with its own undo file (rtaskmgr's Speed page uses them):
//   updaters   third-party updater services and tasks off, one weekly `winget upgrade --all` task instead (browsers keep theirs)
//   defender   Defender exclusions for build caches and game libraries (opt-in: those folders are no longer scanned)
//   ntfs       NTFS stops updating last-access times and creating 8.3 short names (after a reboot)
//   dns        ad and tracker domains blocked in the hosts file
//   background Store apps kept out of the background, no peer-to-peer update sharing, startup apps without Explorer's delay
//   vbs        virtualization-based security and memory integrity off (opt-in: faster games, weaker protection; after a reboot)
// debloat --status <group>     prints on/off; exit code 0 = applied (its undo file exists)
//
// Only reversible things. Not touched on purpose: Windows Update, Print Spooler, Xbox/Game services, SysMain, installed apps,
// browser updaters (a browser must patch itself quickly), Microsoft domains in hosts (Defender flags that as hijacking).
// Side effect worth knowing: Edge shows "managed by your organization" while its two policies below are set.
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};
use winrust_common::{reg, t, tf, tweaks::{bg_regs, ntfs_regs, vbs_regs}};

// (service, what it is for). A function, not a `const`: `t!` needs the language at run time.
fn services() -> Vec<(&'static str, &'static str)> {
    vec![
        ("DiagTrack", t!("Подключённые пользовательские возможности и телеметрия", "Connected User Experiences and Telemetry", ja: "接続済みユーザー エクスペリエンスとテレメトリ", pt: "Experiências de Usuário Conectadas e Telemetria", zh: "已连接用户体验和遥测", es: "Experiencias del usuario y telemetría asociadas", de: "Verbundene Benutzererfahrungen und Telemetrie", fr: "Expériences des utilisateurs connectés et télémétrie", tr: "Bağlı Kullanıcı Deneyimleri ve Telemetri", tw: "連線的使用者體驗和遙測")),
        ("dmwappushservice", t!("Маршрутизация push-сообщений WAP (помощник телеметрии)", "WAP push message routing (telemetry helper)", ja: "WAP プッシュ メッセージのルーティング (テレメトリの補助)", pt: "Roteamento de mensagens push WAP (auxiliar de telemetria)", zh: "WAP 推送消息路由（遥测辅助服务）", es: "Enrutamiento de mensajes push WAP (ayudante de telemetría)", de: "WAP-Push-Nachrichtenrouting (Telemetrie-Helfer)", fr: "Routage des messages Push WAP (auxiliaire de télémétrie)", tr: "WAP push ileti yönlendirme (telemetri yardımcısı)", tw: "WAP 推播訊息路由（遙測輔助服務）")),
        ("MapsBroker", t!("загруженные карты", "downloaded maps", ja: "ダウンロードした地図", pt: "mapas baixados", zh: "已下载的地图", es: "mapas descargados", de: "heruntergeladene Karten", fr: "Cartes téléchargées", tr: "indirilen haritalar", tw: "已下載的地圖")),
        ("RetailDemo", t!("режим демонстрации в магазине", "retail demo mode", ja: "小売店デモ モード", pt: "modo de demonstração de varejo", zh: "零售演示模式", es: "modo de demostración comercial", de: "Einzelhandels-Demomodus", fr: "Mode Démo du commerce", tr: "perakende demo modu", tw: "零售示範模式")),
        ("WerSvc", t!("Отчёты об ошибках Windows", "Windows Error Reporting", ja: "Windows エラー報告", pt: "Relatório de Erros do Windows", zh: "Windows 错误报告", es: "Informe de errores de Windows", de: "Windows-Fehlerberichterstattung", fr: "Rapport d’erreurs Windows", tr: "Windows Hata Raporlama", tw: "Windows 錯誤報告")),
        ("Fax", t!("Факс", "Fax", ja: "FAX", pt: "Fax", zh: "传真", fr: "Télécopie", tr: "Faks", tw: "傳真")),
        ("DPS", t!("Служба политики диагностики (средства устранения неполадок)", "Diagnostic Policy Service (troubleshooters)", ja: "診断ポリシー サービス (トラブルシューティング)", pt: "Serviço de Política de Diagnóstico (solucionadores de problemas)", zh: "诊断策略服务（疑难解答）", es: "Servicio de directivas de diagnóstico (solucionadores de problemas)", de: "Diagnoserichtliniendienst (Problembehandlungen)", fr: "Service de stratégie de diagnostic (utilitaires de résolution des problèmes)", tr: "Tanılama İlkesi Hizmeti (sorun gidericiler)", tw: "診斷原則服務（疑難排解員）")),
        ("WdiServiceHost", t!("узел службы диагностики (нужна DPS)", "diagnostic service host (needs DPS)", ja: "診断サービス ホスト (DPS が必要)", pt: "host do serviço de diagnóstico (precisa do DPS)", zh: "诊断服务主机（需要 DPS）", es: "host del servicio de diagnóstico (necesita DPS)", de: "Diagnosedienst-Host (benötigt DPS)", fr: "Hôte du service de diagnostic (nécessite DPS)", tr: "tanılama hizmeti ana bilgisayarı (DPS gerekir)", tw: "診斷服務主機（需要 DPS）")),
        ("WdiSystemHost", t!("системный узел диагностики (нужна DPS)", "diagnostic system host (needs DPS)", ja: "診断システム ホスト (DPS が必要)", pt: "host do sistema de diagnóstico (precisa do DPS)", zh: "诊断系统主机（需要 DPS）", es: "host del sistema de diagnóstico (necesita DPS)", de: "Diagnosesystem-Host (benötigt DPS)", fr: "Hôte du système de diagnostic (nécessite DPS)", tr: "tanılama sistemi ana bilgisayarı (DPS gerekir)", tw: "診斷系統主機（需要 DPS）")),
        ("whesvc", t!("Работоспособность и оптимизированные возможности Windows", "Windows Health and Optimized Experiences", ja: "Windows の正常性と最適化されたエクスペリエンス", pt: "Saúde e Experiências Otimizadas do Windows", zh: "Windows 运行状况和优化体验", es: "Experiencias optimizadas y de salud de Windows", de: "Windows-Integrität und optimierte Erfahrungen", fr: "Expériences Windows relatives à l’intégrité et à l’optimisation", tr: "Windows Sağlık ve İyileştirilmiş Deneyimler", tw: "Windows 健全狀況與最佳化體驗")),
        ("TrkWks", t!("распределённое отслеживание ссылок", "distributed link tracking", ja: "分散リンク トラッキング", pt: "rastreamento de links distribuído", zh: "分布式链接跟踪", es: "seguimiento de vínculos distribuidos", de: "Nachverfolgung verteilter Verknüpfungen", fr: "Suivi des liens distribués", tr: "dağıtılmış bağlantı izleme", tw: "分散式連結追蹤")),
        ("WSAIFabricSvc", t!("Windows AI Fabric (возможности Copilot+/Recall)", "Windows AI Fabric (Copilot+/Recall features)", ja: "Windows AI Fabric (Copilot+/Recall の機能)", pt: "Windows AI Fabric (recursos do Copilot+/Recall)", zh: "Windows AI Fabric（Copilot+/Recall 功能）", es: "Windows AI Fabric (funciones de Copilot+/Recall)", de: "Windows AI Fabric (Funktionen von Copilot+/Recall)", fr: "Infrastructure IA Windows (fonctionnalités Copilot+/Recall)", tr: "Windows AI Fabric (Copilot+/Recall özellikleri)", tw: "Windows AI Fabric（Copilot+/Recall 功能）")),
        // InventorySvc: rust-explorer's install already disables them with its own backup; PcaSvc stays on (older games)
    ]
}

// (key, value, DWORD data, what it does). A function, not a `const`: `t!` needs the language at run time.
fn regs() -> Vec<(&'static str, &'static str, u32, &'static str)> {
    vec![
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection", "AllowTelemetry", 0, t!("телеметрия на минимуме", "telemetry to the minimum", ja: "テレメトリを最小限に", pt: "telemetria no mínimo", zh: "遥测降到最低", es: "telemetría al mínimo", de: "Telemetrie auf das Minimum", fr: "Télémétrie réduite au minimum", tr: "telemetri en aza insin", tw: "遙測降至最低")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection", "DoNotShowFeedbackNotifications", 1, t!("без всплывающих запросов отзывов", "no feedback pop-ups", ja: "フィードバックのポップアップなし", pt: "sem pop-ups de comentários", zh: "不弹出反馈请求", es: "sin ventanas de comentarios", de: "keine Feedback-Popups", fr: "Aucune fenêtre contextuelle de commentaires", tr: "geri bildirim pencereleri açılmasın", tw: "不顯示意見反應彈出視窗")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot", "TurnOffWindowsCopilot", 1, t!("Copilot выключен", "Copilot off", ja: "Copilot を無効化", pt: "Copilot desligado", zh: "关闭 Copilot", es: "Copilot apagado", de: "Copilot aus", fr: "Copilot désactivé", tr: "Copilot kapalı", tw: "關閉 Copilot")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsAI", "DisableAIDataAnalysis", 1, t!("Recall: без снимков экрана", "Recall: no snapshots of your screen", ja: "Recall: 画面のスナップショットを保存しない", pt: "Recall: sem capturas da tela", zh: "Recall：不截取屏幕快照", es: "Recall: sin capturas de tu pantalla", de: "Recall: keine Schnappschüsse Ihres Bildschirms", fr: "Recall : aucune capture de votre écran", tr: "Recall ekran görüntüsü almasın", tw: "Recall：不擷取螢幕快照")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent", "DisableWindowsConsumerFeatures", 1, t!("без предложенных и навязанных приложений", "no suggested/promoted apps", ja: "おすすめアプリやプロモーション アプリなし", pt: "sem apps sugeridos/promovidos", zh: "不推荐或预装推广应用", es: "sin aplicaciones sugeridas/promocionadas", de: "keine vorgeschlagenen/beworbenen Apps", fr: "Aucune application suggérée ou mise en avant", tr: "önerilen/tanıtılan uygulama yok", tw: "不顯示建議或推廣應用程式")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent", "DisableCloudOptimizedContent", 1, t!("без контента из облака", "no cloud-driven content", ja: "クラウド配信のコンテンツなし", pt: "sem conteúdo da nuvem", zh: "不加载云端内容", es: "sin contenido desde la nube", de: "keine cloudbasierten Inhalte", fr: "Aucun contenu provenant du cloud", tr: "buluttan gelen içerik yok", tw: "不載入雲端內容")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent", "DisableSoftLanding", 1, t!("без советов и подсказок Windows", "no Windows tips and tricks", ja: "Windows のヒントなし", pt: "sem dicas do Windows", zh: "不显示 Windows 提示和技巧", es: "sin consejos y trucos de Windows", de: "keine Windows-Tipps und -Tricks", fr: "Aucun conseil ni astuce Windows", tr: "Windows ipucu ve numaraları yok", tw: "不顯示 Windows 提示與技巧")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\AdvertisingInfo", "DisabledByGroupPolicy", 1, t!("без рекламного идентификатора", "no advertising ID", ja: "広告 ID なし", pt: "sem ID de publicidade", zh: "不使用广告 ID", es: "sin id. de publicidad", de: "keine Werbe-ID", fr: "Aucun identifiant publicitaire", tr: "reklam kimliği yok", tw: "停用廣告識別碼")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\System", "EnableActivityFeed", 0, t!("без истории действий (временная шкала)", "no activity history (Timeline)", ja: "アクティビティ履歴 (タイムライン) なし", pt: "sem histórico de atividades (Linha do Tempo)", zh: "无活动历史记录（时间线）", es: "sin historial de actividad (Escala de tiempo)", de: "kein Aktivitätsverlauf (Zeitleiste)", fr: "Aucun historique des activités (Chronologie)", tr: "etkinlik geçmişi (Zaman Çizelgesi) yok", tw: "停用活動歷程記錄（時間軸）")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\System", "PublishUserActivities", 0, t!("история действий остаётся локальной", "activity history stays local", ja: "アクティビティ履歴をローカルにのみ保持", pt: "histórico de atividades fica local", zh: "活动历史仅保存在本地", es: "el historial de actividad se queda en el equipo", de: "Der Aktivitätsverlauf bleibt lokal", fr: "L’historique des activités reste sur cet appareil", tr: "etkinlik geçmişi yerel kalır", tw: "活動歷程記錄僅保留於本機")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Windows\GameDVR", "AllowGameDVR", 0, t!("фоновая запись Game Bar выключена", "Game Bar background capture off", ja: "Game Bar のバックグラウンド録画を無効化", pt: "captura em segundo plano do Game Bar desligada", zh: "关闭 Game Bar 后台录制", es: "captura en segundo plano de Game Bar apagada", de: "Hintergrundaufnahme der Game Bar aus", fr: "Capture en arrière-plan de la Game Bar désactivée", tr: "Game Bar arka plan kaydı kapalı", tw: "關閉 Game Bar 背景錄製")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Edge", "StartupBoostEnabled", 0, t!("Edge не подгружается при входе", "Edge does not preload at sign-in", ja: "サインイン時に Edge を先読みしない", pt: "o Edge não é pré-carregado ao entrar", zh: "登录时不预加载 Edge", es: "Edge no se precarga al iniciar sesión", de: "Edge lädt sich bei der Anmeldung nicht vor", fr: "Edge ne se précharge pas à la connexion", tr: "Edge oturum açınca önceden yüklenmez", tw: "登入時不預先載入 Edge")),
        (r"HKLM\SOFTWARE\Policies\Microsoft\Edge", "BackgroundModeEnabled", 0, t!("Edge не работает после закрытия", "Edge does not run after it is closed", ja: "閉じた後に Edge を実行しない", pt: "o Edge não continua após fechar", zh: "关闭 Edge 后不后台运行", es: "Edge no sigue en marcha tras cerrarlo", de: "Edge läuft nach dem Schließen nicht weiter", fr: "Edge ne s’exécute pas après sa fermeture", tr: "Edge kapatılınca çalışmaya devam etmez", tw: "關閉 Edge 後不在背景執行")),
        (r"HKCU\Software\Policies\Microsoft\Windows\Explorer", "DisableSearchBoxSuggestions", 1, t!("без веб-результатов в поиске", "no web results in search", ja: "検索に Web の結果を出さない", pt: "sem resultados da web na pesquisa", zh: "搜索中不显示网络结果", es: "sin resultados web en la búsqueda", de: "keine Webergebnisse in der Suche", fr: "Aucun résultat Web dans la recherche", tr: "aramada web sonuçları yok", tw: "搜尋中不顯示網頁結果")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager", "SilentInstalledAppsEnabled", 0, t!("без приложений, установленных без спроса", "no apps installed behind your back", ja: "無断でインストールされるアプリなし", pt: "sem apps instalados pelas suas costas", zh: "不在后台偷偷安装应用", es: "sin aplicaciones instaladas a tus espaldas", de: "keine heimlich installierten Apps", fr: "Aucune application installée à votre insu", tr: "arkandan uygulama yüklenmez", tw: "不在背景偷偷安裝應用程式")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager", "PreInstalledAppsEnabled", 0, t!("без предустановленных навязанных приложений", "no pre-installed promoted apps", ja: "プリインストールされたプロモーション アプリなし", pt: "sem apps promovidos pré-instalados", zh: "不预装推广应用", es: "sin aplicaciones promocionadas preinstaladas", de: "keine vorinstallierten beworbenen Apps", fr: "Aucune application mise en avant préinstallée", tr: "önceden yüklenmiş tanıtım uygulamaları yok", tw: "不預先安裝推廣應用程式")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager", "OemPreInstalledAppsEnabled", 0, t!("без навязанных приложений от OEM", "no OEM promoted apps", ja: "OEM のプロモーション アプリなし", pt: "sem apps promovidos do OEM", zh: "不预装 OEM 推广应用", es: "sin aplicaciones promocionadas del fabricante", de: "keine vom OEM beworbenen Apps", fr: "Aucune application mise en avant par le fabricant", tr: "üretici tanıtım uygulamaları yok", tw: "不預先安裝 OEM 推廣應用程式")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager", "SystemPaneSuggestionsEnabled", 0, t!("без рекламы в меню «Пуск»", "no ads in Start", ja: "スタート メニューの広告なし", pt: "sem anúncios no menu Iniciar", zh: "开始菜单无广告", es: "sin anuncios en Inicio", de: "keine Werbung im Startmenü", fr: "Aucune publicité dans Démarrer", tr: "Başlat'ta reklam yok", tw: "開始功能表無廣告")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager", "SubscribedContent-338388Value", 0, t!("без предложений в меню «Пуск»", "no suggestions in Start", ja: "スタート メニューのおすすめなし", pt: "sem sugestões no menu Iniciar", zh: "开始菜单无建议", es: "sin sugerencias en Inicio", de: "keine Vorschläge im Startmenü", fr: "Aucune suggestion dans Démarrer", tr: "Başlat'ta öneri yok", tw: "開始功能表無建議")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager", "SubscribedContent-338389Value", 0, t!("без советов и предложений", "no tips and suggestions", ja: "ヒントやおすすめなし", pt: "sem dicas e sugestões", zh: "无提示和建议", es: "sin consejos ni sugerencias", de: "keine Tipps und Vorschläge", fr: "Aucun conseil ni suggestion", tr: "ipucu ve öneri yok", tw: "無提示與建議")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager", "SubscribedContent-353694Value", 0, t!("без предложений в Параметрах", "no suggestions in Settings", ja: "設定のおすすめなし", pt: "sem sugestões nas Configurações", zh: "设置中无建议", es: "sin sugerencias en Configuración", de: "keine Vorschläge in den Einstellungen", fr: "Aucune suggestion dans Paramètres", tr: "Ayarlar'da öneri yok", tw: "設定中無建議")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager", "SubscribedContent-353696Value", 0, t!("без предложений в Параметрах", "no suggestions in Settings", ja: "設定のおすすめなし", pt: "sem sugestões nas Configurações", zh: "设置中无建议", es: "sin sugerencias en Configuración", de: "keine Vorschläge in den Einstellungen", fr: "Aucune suggestion dans Paramètres", tr: "Ayarlar'da öneri yok", tw: "設定中無建議")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager", "RotatingLockScreenOverlayEnabled", 0, t!("без рекламы на экране блокировки", "no ads on the lock screen", ja: "ロック画面の広告なし", pt: "sem anúncios na tela de bloqueio", zh: "锁屏界面无广告", es: "sin anuncios en la pantalla de bloqueo", de: "keine Werbung auf dem Sperrbildschirm", fr: "Aucune publicité sur l’écran de verrouillage", tr: "kilit ekranında reklam yok", tw: "鎖定畫面無廣告")),
    ]
}

// ---------- optional groups ----------

/// Updater services of non-browser apps; winget updates the apps instead.
fn upd_services() -> Vec<(&'static str, &'static str)> {
    vec![
        ("AdobeARMservice", t!("Обновлятор Adobe Acrobat", "Adobe Acrobat updater", ja: "Adobe Acrobat のアップデーター", pt: "Atualizador do Adobe Acrobat", zh: "Adobe Acrobat 更新程序", es: "actualizador de Adobe Acrobat", de: "Adobe-Acrobat-Updater", fr: "Programme de mise à jour d’Adobe Acrobat", tr: "Adobe Acrobat güncelleyici", tw: "Adobe Acrobat 更新程式")),
        ("AdobeUpdateService", t!("Обновлятор Adobe", "Adobe updater", ja: "Adobe のアップデーター", pt: "Atualizador da Adobe", zh: "Adobe 更新程序", es: "actualizador de Adobe", de: "Adobe-Updater", fr: "Programme de mise à jour d’Adobe", tr: "Adobe güncelleyici", tw: "Adobe 更新程式")),
        ("AGSService", t!("Проверка подлинности Adobe", "Adobe Genuine Software check", ja: "Adobe 正規品チェック", pt: "Verificação de software genuíno da Adobe", zh: "Adobe 正版软件检查", es: "comprobación de software original de Adobe", de: "Adobe-Echtheitsprüfung", fr: "Vérification des logiciels Adobe authentiques", tr: "Adobe Genuine Software kontrolü", tw: "Adobe 正版軟體檢查")),
        ("AGMService", t!("Монитор подлинности Adobe", "Adobe Genuine Monitor", ja: "Adobe 正規品モニター", pt: "Monitor de genuinidade da Adobe", zh: "Adobe 正版监视器", de: "Adobe-Echtheitsüberwachung", fr: "Moniteur Adobe Genuine", tw: "Adobe 正版監視器")),
        ("MozillaMaintenance", t!("Обслуживание Mozilla (Firefox обновляется сам, пока запущен)", "Mozilla maintenance (Firefox still updates itself while it runs)", ja: "Mozilla メンテナンス (Firefox は実行中に自身を更新します)", pt: "Manutenção da Mozilla (o Firefox ainda se atualiza enquanto está aberto)", zh: "Mozilla 维护服务（Firefox 运行时仍会自行更新）", es: "mantenimiento de Mozilla (Firefox se sigue actualizando mientras está abierto)", de: "Mozilla-Wartung (Firefox aktualisiert sich selbst, solange er läuft)", fr: "Maintenance Mozilla (Firefox continue de se mettre à jour pendant son exécution)", tr: "Mozilla bakım hizmeti (Firefox çalışırken kendini günceller)", tw: "Mozilla 維護服務（Firefox 執行時仍會自行更新）")),
        ("dbupdate", t!("Обновлятор Dropbox", "Dropbox updater", ja: "Dropbox のアップデーター", pt: "Atualizador do Dropbox", zh: "Dropbox 更新程序", es: "actualizador de Dropbox", de: "Dropbox-Updater", fr: "Programme de mise à jour de Dropbox", tr: "Dropbox güncelleyici", tw: "Dropbox 更新程式")),
        ("dbupdatem", t!("Обновлятор Dropbox", "Dropbox updater", ja: "Dropbox のアップデーター", pt: "Atualizador do Dropbox", zh: "Dropbox 更新程序", es: "actualizador de Dropbox", de: "Dropbox-Updater", fr: "Programme de mise à jour de Dropbox", tr: "Dropbox güncelleyici", tw: "Dropbox 更新程式")),
        ("ccleaner", t!("Обновлятор CCleaner", "CCleaner updater", ja: "CCleaner のアップデーター", pt: "Atualizador do CCleaner", zh: "CCleaner 更新程序", es: "actualizador de CCleaner", de: "CCleaner-Updater", fr: "Programme de mise à jour de CCleaner", tr: "CCleaner güncelleyici", tw: "CCleaner 更新程式")),
        ("ccleanerm", t!("Обновлятор CCleaner", "CCleaner updater", ja: "CCleaner のアップデーター", pt: "Atualizador do CCleaner", zh: "CCleaner 更新程序", es: "actualizador de CCleaner", de: "CCleaner-Updater", fr: "Programme de mise à jour de CCleaner", tr: "CCleaner güncelleyici", tw: "CCleaner 更新程式")),
    ]
}

/// Scheduled tasks whose path starts with one of these (case ignored).
const UPD_TASKS: &[&str] = &[
    r"\Adobe Acrobat Update Task",
    r"\AdobeGCInvoker",
    r"\Mozilla\Firefox Background Update",
    r"\Mozilla\Firefox Default Browser Agent",
    r"\DropboxUpdateTaskMachine",
    r"\CCleaner Update",
    r"\CCleanerSkipUAC",
    r"\Opera scheduled Autoupdate",
    r"\Opera GX scheduled Autoupdate",
    r"\Opera scheduled assistant Autoupdate",
    r"\AppleSoftwareUpdate",
    r"\OneDrive Standalone Update Task",
    r"\OneDrive Reporting Task",
    r"\ZoomUpdateTask",
];

const WINGET_TASK: &str = r"\WinRust\Update apps";

const DEF_PROCS: &[&str] = &["cargo.exe", "rustc.exe"];

const HOSTS_BEGIN: &str = "# >>> WinRust DNS block >>>";
const HOSTS_END: &str = "# <<< WinRust DNS block <<<";

/// Ad and tracker hosts. No Microsoft domains: Defender reports hosts entries for them as SettingsModifier:Win32/HostsFileHijack.
const BLOCK: &[&str] = &[
    "doubleclick.net", "ad.doubleclick.net", "static.doubleclick.net", "stats.g.doubleclick.net", "googleads.g.doubleclick.net",
    "pubads.g.doubleclick.net", "securepubads.g.doubleclick.net", "cm.g.doubleclick.net", "googleadservices.com", "www.googleadservices.com",
    "pagead2.googlesyndication.com", "tpc.googlesyndication.com", "adservice.google.com", "partner.googleadservices.com",
    "google-analytics.com", "www.google-analytics.com", "ssl.google-analytics.com", "analytics.google.com", "googletagservices.com",
    "www.googletagservices.com", "app-measurement.com", "adnxs.com", "ib.adnxs.com", "secure.adnxs.com", "acdn.adnxs.com",
    "ads.yahoo.com", "analytics.yahoo.com", "advertising.com", "ads.pubmatic.com", "image6.pubmatic.com", "simage2.pubmatic.com",
    "ads.rubiconproject.com", "fastlane.rubiconproject.com", "pixel.rubiconproject.com", "openx.net", "us-ads.openx.net",
    "rtb.openx.net", "criteo.com", "static.criteo.net", "bidder.criteo.com", "dis.criteo.com", "taboola.com", "cdn.taboola.com",
    "trc.taboola.com", "outbrain.com", "widgets.outbrain.com", "log.outbrain.com", "amazon-adsystem.com", "aax.amazon-adsystem.com",
    "c.amazon-adsystem.com", "s.amazon-adsystem.com", "adsrvr.org", "match.adsrvr.org", "insight.adsrvr.org", "casalemedia.com",
    "as.casalemedia.com", "smartadserver.com", "www.smartadserver.com", "moatads.com", "z.moatads.com", "px.moatads.com",
    "scorecardresearch.com", "sb.scorecardresearch.com", "b.scorecardresearch.com", "quantserve.com", "pixel.quantserve.com",
    "quantcount.com", "hotjar.com", "static.hotjar.com", "script.hotjar.com", "vars.hotjar.com", "mouseflow.com", "cdn.mouseflow.com",
    "crazyegg.com", "script.crazyegg.com", "mixpanel.com", "api.mixpanel.com", "cdn.mxpnl.com", "segment.io", "api.segment.io",
    "cdn.segment.com", "amplitude.com", "api.amplitude.com", "api2.amplitude.com", "branch.io", "api2.branch.io", "app.adjust.com",
    "adjust.com", "appsflyer.com", "t.appsflyer.com", "inapps.appsflyer.com", "adcolony.com", "ads30.adcolony.com", "unityads.unity3d.com",
    "auction.unityads.unity3d.com", "applovin.com", "ms.applovin.com", "rt.applovin.com", "mopub.com", "ads.mopub.com", "inmobi.com",
    "chartboost.com", "live.chartboost.com", "vungle.com", "api.vungle.com", "yieldmo.com", "sharethrough.com", "btlr.sharethrough.com",
    "33across.com", "ssc.33across.com", "media.net", "contextual.media.net", "zedo.com", "revcontent.com", "trends.revcontent.com",
    "mgid.com", "servicer.mgid.com", "propellerads.com", "popads.net", "popcash.net", "exoclick.com", "syndication.exoclick.com",
    "adform.net", "track.adform.net", "serving-sys.com", "bs.serving-sys.com", "flashtalking.com", "servedby.flashtalking.com",
    "bluekai.com", "tags.bluekai.com", "krxd.net", "cdn.krxd.net", "demdex.net", "dpm.demdex.net", "everesttech.net",
    "omtrdc.net", "2o7.net", "tapad.com", "addthis.com", "s7.addthis.com", "sharethis.com", "w.sharethis.com", "ads.tiktok.com",
    "analytics.tiktok.com", "ads-api.tiktok.com", "an.facebook.com", "pixel.facebook.com", "ads.linkedin.com", "px.ads.linkedin.com",
    "ads.twitter.com", "static.ads-twitter.com", "ads-api.twitter.com", "analytics.twitter.com", "ads.reddit.com", "events.reddit.com",
    "ads.pinterest.com", "ct.pinterest.com", "an.yandex.ru", "mc.yandex.ru", "adfox.yandex.ru", "ads.adfox.ru", "top-fwz1.mail.ru",
    "ad.mail.ru", "rs.mail.ru", "counter.yadro.ru", "ssp.rambler.ru", "kraken.rambler.ru",
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Group {
    Base,
    Updaters,
    Defender,
    Ntfs,
    Dns,
    Background,
    Vbs,
}

impl Group {
    fn parse(s: &str) -> Option<Group> {
        Some(match s {
            "updaters" => Group::Updaters,
            "defender" => Group::Defender,
            "ntfs" => Group::Ntfs,
            "dns" => Group::Dns,
            "background" => Group::Background,
            "vbs" => Group::Vbs,
            _ => return None,
        })
    }
    fn file(self) -> &'static str {
        match self {
            Group::Base => "undo.txt",
            Group::Updaters => "undo-updaters.txt",
            Group::Defender => "undo-defender.txt",
            Group::Ntfs => "undo-ntfs.txt",
            Group::Dns => "undo-dns.txt",
            Group::Background => "undo-background.txt",
            Group::Vbs => "undo-vbs.txt",
        }
    }
}

fn run(prog: &str, args: &[&str]) -> (bool, String) {
    match Command::new(prog).args(args).output() {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()),
        Err(e) => (false, e.to_string()),
    }
}

fn ps(script: &str) -> (bool, String) {
    // -ErrorAction does not cover a missing cmdlet: without this the script goes on and exits 0
    let script = format!("$ErrorActionPreference='Stop'; {script}");
    run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", &script])
}

/// A PowerShell single-quoted string.
fn psq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Current start mode as `sc config` spells it. None = service missing, or boot/system driver (never touched).
fn start_mode(svc: &str) -> Option<&'static str> {
    winrust_common::svc::start_mode(svc)
}

#[derive(Debug, PartialEq)]
enum Val {
    Missing,
    Dword(u32),
    Other, // a value of another type: not ours to overwrite
}

/// The value now, read natively; HKCU = the signed-in user's (see `reg::user_path`).
fn reg_val(key: &str, value: &str) -> Val {
    let key = reg::user_path(key);
    match reg::get_dword(&key, value) {
        Some(d) => Val::Dword(d),
        None if reg::exists(&key, Some(value)) => Val::Other,
        None => Val::Missing,
    }
}

fn reg_set(key: &str, value: &str, data: u32) -> bool {
    reg::set_dword(&reg::user_path(key), value, data)
}

fn undo_path(g: Group) -> PathBuf {
    PathBuf::from(env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into())).join("winrust-debloat").join(g.file())
}

fn hosts_path() -> PathBuf {
    PathBuf::from(env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\drivers\etc\hosts")
}

/// Task paths (`\Folder\Name`) from `schtasks /query /fo csv /nh`: the first column, quoted.
fn parse_task_names(csv: &str) -> Vec<String> {
    let mut v: Vec<String> = csv.lines().filter_map(|l| l.strip_prefix('"')?.split('"').next().map(str::to_string)).filter(|n| n.starts_with('\\')).collect();
    v.dedup();
    v
}

fn updater_tasks() -> Vec<String> {
    let (_, out) = run("schtasks.exe", &["/query", "/fo", "csv", "/nh"]);
    parse_task_names(&out).into_iter().filter(|n| UPD_TASKS.iter().any(|p| n.to_lowercase().starts_with(&p.to_lowercase()))).collect()
}

/// The task's own Enabled flag (inside <Settings>; triggers carry their own flags).
fn task_enabled(name: &str) -> Option<bool> {
    let (ok, xml) = run("schtasks.exe", &["/query", "/tn", name, "/xml"]);
    if !ok {
        return None;
    }
    let settings = xml.split("<Settings>").nth(1)?.split("</Settings>").next()?;
    Some(!settings.contains("<Enabled>false</Enabled>"))
}

fn has_winget() -> bool {
    run("where.exe", &["winget"]).0
}

/// Folders where a build or a game reads thousands of files: caches of cargo, rustup, npm, pip, NuGet, and game libraries.
fn defender_paths() -> Vec<String> {
    let mut v = vec![];
    if let Some(home) = env::var_os("USERPROFILE").map(PathBuf::from) {
        for d in [".cargo", ".rustup", r".nuget\packages", r".gradle\caches", r".m2\repository"] {
            v.push(home.join(d));
        }
    }
    if let Some(la) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        v.push(la.join("npm-cache"));
        v.push(la.join(r"pip\cache"));
        v.push(la.join(r"Yarn\Cache"));
        v.push(la.join(r"pnpm\store"));
    }
    if let Some(pf) = env::var_os("ProgramFiles").map(PathBuf::from) {
        v.push(pf.join("Epic Games"));
    }
    v.extend(steam_libraries());
    // SteamPath is stored with forward slashes and in lower case: one spelling per folder
    let mut seen = std::collections::HashSet::new();
    v.into_iter().filter(|p| p.is_dir()).map(|p| p.display().to_string().replace('/', "\\")).filter(|p| seen.insert(p.to_lowercase())).collect()
}

fn steam_libraries() -> Vec<PathBuf> {
    let Some(root) = reg::get_text(&reg::user_path(r"HKCU\Software\Valve\Steam"), "SteamPath") else { return vec![] };
    let root = root.as_str();
    let vdf = fs::read_to_string(Path::new(root).join(r"steamapps\libraryfolders.vdf")).unwrap_or_default();
    let mut libs = vec![PathBuf::from(root)];
    libs.extend(parse_vdf_paths(&vdf).into_iter().map(PathBuf::from));
    libs.into_iter().map(|l| l.join(r"steamapps\common")).collect()
}

/// `"path"		"D:\\SteamLibrary"` lines of libraryfolders.vdf (backslashes are escaped there).
fn parse_vdf_paths(vdf: &str) -> Vec<String> {
    vdf.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('"').collect();
            (f.len() >= 4 && f[1] == "path").then(|| f[3].replace(r"\\", r"\"))
        })
        .collect()
}

/// Current Defender exclusions (paths and processes), lower case. Err when Defender is not running (another antivirus).
fn defender_exclusions() -> Result<Vec<String>, String> {
    let (ok, out) = ps("$p=Get-MpPreference -ErrorAction Stop; $p.ExclusionPath; $p.ExclusionProcess");
    if !ok {
        return Err(t!("Microsoft Defender здесь не активен (другой антивирус?): исключать нечего", "Microsoft Defender is not active here (another antivirus?): nothing to exclude", ja: "ここでは Microsoft Defender が動作していません (別のウイルス対策ソフト?)。除外するものはありません", pt: "O Microsoft Defender não está ativo aqui (outro antivírus?): nada a excluir", zh: "此处 Microsoft Defender 未启用（装了其他杀毒软件？）：没有可添加的排除项", es: "Microsoft Defender no está activo aquí (¿otro antivirus?): no hay nada que excluir", de: "Microsoft Defender ist hier nicht aktiv (anderes Antivirenprogramm?): nichts auszuschließen", fr: "Microsoft Defender n’est pas actif ici (un autre antivirus ?) : rien à exclure", tr: "Microsoft Defender burada etkin değil (başka antivirüs mü var?): istisna eklenecek bir şey yok", tw: "Microsoft Defender 在此未啟用（是否安裝了其他防毒軟體？）：無項目可排除").into());
    }
    Ok(out.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect())
}

/// hosts may be in any code page: read and written one char per byte, so nothing of the user's is lost.
fn read_hosts(path: &Path) -> io::Result<String> {
    Ok(fs::read(path)?.into_iter().map(char::from).collect())
}

fn write_hosts(path: &Path, text: &str) -> io::Result<()> {
    fs::write(path, text.chars().map(|c| c as u8).collect::<Vec<u8>>())
}

fn hosts_block() -> String {
    let mut s = format!("{HOSTS_BEGIN}\r\n");
    for d in BLOCK {
        s += &format!("0.0.0.0 {d}\r\n");
    }
    s + HOSTS_END + "\r\n"
}

/// The hosts text without our block (and without the empty line we put before it).
fn strip_block(text: &str) -> String {
    let (Some(a), Some(b)) = (text.find(HOSTS_BEGIN), text.find(HOSTS_END)) else { return text.to_string() };
    if b < a {
        return text.to_string();
    }
    let mut end = b + HOSTS_END.len();
    let rest = &text[end..];
    end += if rest.starts_with("\r\n") { 2 } else { rest.starts_with('\n') as usize };
    let head = text[..a].trim_end_matches(['\r', '\n']);
    let tail = &text[end..];
    if head.is_empty() { tail.to_string() } else { format!("{head}\r\n{tail}") }
}

fn plan(g: Group) {
    println!("{}", t!("Пробный запуск: ничего не изменяется. Добавьте --apply (нужны права администратора), чтобы применить, или --undo, чтобы откатить.\n", "Dry run: nothing is changed. Add --apply (admin) to do it, --undo to revert.\n", ja: "ドライ ラン: 何も変更されません。--apply (管理者) で適用、--undo で元に戻します。\n", pt: "Simulação: nada é alterado. Adicione --apply (admin) para aplicar ou --undo para reverter.\n", zh: "试运行：不会更改任何内容。加上 --apply（管理员）即可应用，--undo 则回滚。\n", es: "Simulación: no se cambia nada. Agrega --apply (administrador) para hacerlo, --undo para revertirlo.\n", de: "Testlauf: Es wird nichts geändert. Mit --apply (Administrator) ausführen, mit --undo zurücksetzen.\n", fr: "Simulation : aucune modification. Ajoutez --apply (administrateur) pour appliquer, --undo pour annuler.\n", tr: "Deneme: hiçbir şey değişmez. Uygulamak için --apply (yönetici), geri almak için --undo ekle.\n", tw: "模擬執行：不會變更任何項目。請加上 --apply（系統管理員）以套用，或加上 --undo 以還原。\n"));
    let (svcs, regs): (Vec<(&str, &str)>, Vec<(&str, &str, u32, &str)>) = match g {
        Group::Base => (services(), regs()),
        Group::Updaters => (upd_services(), vec![]),
        Group::Ntfs => (vec![], ntfs_regs()),
        Group::Background => (vec![], bg_regs()),
        Group::Vbs => (vec![], vbs_regs()),
        _ => (vec![], vec![]),
    };
    for (svc, why) in svcs {
        match start_mode(svc) {
            None => println!("{}", tf!("  служба {0:<18} отсутствует", "  service {0:<18} not present", ja: "  サービス {0:<18} が見つかりません", pt: "  serviço {0:<18} não existe", zh: "  服务 {0:<18} 不存在", es: "  servicio {0:<18} no existe", de: "  Dienst     {0:<18} nicht vorhanden", fr: "  service {0 :<18} absent", tr: "  hizmet {0:<18} mevcut değil", tw: "  服務    {0:<18} 不存在", svc)),
            Some("disabled") => println!("{}", tf!("  служба {0:<18} уже отключена", "  service {0:<18} already disabled", ja: "  サービス {0:<18} はすでに無効です", pt: "  serviço {0:<18} já está desativado", zh: "  服务 {0:<18} 已禁用", es: "  servicio {0:<18} ya deshabilitado", de: "  Dienst     {0:<18} bereits deaktiviert", fr: "  service {0 :<18} déjà désactivé", tr: "  hizmet {0:<18} zaten kapalı", tw: "  服務    {0:<18} 已停用", svc)),
            Some(m) => println!("{}", tf!("  служба {0:<18} {1} -> disabled   ({2})", "  service {0:<18} {1} -> disabled   ({2})", ja: "  サービス {0:<18} {1} -> disabled   ({2})", pt: "  serviço {0:<18} {1} -> disabled   ({2})", zh: "  服务 {0:<18} {1} -> disabled   ({2})", es: "  servicio {0:<18} {1} -> deshabilitado   ({2})", de: "  Dienst     {0:<18} {1} -> disabled   ({2})", fr: "  service {0 :<18} {1} -> désactivé   ({2})", tr: "  hizmet {0:<18} {1} -> kapalı   ({2})", tw: "  服務    {0:<18} {1} -> disabled   ({2})", svc, m, why)),
        }
    }
    for (key, value, data, why) in regs {
        let state = match reg_val(key, value) {
            Val::Dword(d) if d == data => t!("уже установлено", "already set", ja: "設定済み", pt: "já definido", zh: "已设置", es: "ya establecido", de: "bereits gesetzt", fr: "déjà configuré", tr: "zaten ayarlı", tw: "已設定").to_string(),
            Val::Dword(d) => tf!("{d} -> {data}", "{d} -> {data}", ja: "{d} -> {data}", pt: "{d} -> {data}", zh: "{d} -> {data}", tw: "{d} -> {data}"),
            Val::Missing => tf!("(нет) -> {data}", "(none) -> {data}", ja: "(なし) -> {data}", pt: "(nenhum) -> {data}", zh: "（无） -> {data}", es: "(nada) -> {data}", de: "(keine) -> {data}", fr: "(aucun) -> {data}", tr: "(yok) -> {data}", tw: "（無） -> {data}"),
            Val::Other => t!("не DWORD, не трогаем", "not a DWORD, left alone", ja: "DWORD ではないため変更しません", pt: "não é DWORD, mantido", zh: "不是 DWORD，保持不变", es: "no es un DWORD, se deja como está", de: "kein DWORD, bleibt unverändert", fr: "n’est pas un DWORD, laissé inchangé", tr: "DWORD değil, dokunulmadı", tw: "非 DWORD 類型，保持不變").into(),
        };
        println!("{}", tf!("  политика  {0:<34} {1}   ({2})", "  policy  {0:<34} {1}   ({2})", ja: "  ポリシー  {0:<34} {1}   ({2})", pt: "  política  {0:<34} {1}   ({2})", zh: "  策略    {0:<34} {1}   ({2})", es: "  directiva {0:<34} {1}   ({2})", de: "  Richtlinie {0:<34} {1}   ({2})", fr: "  stratégie  {0 :<34} {1}   ({2})", tr: "  ilke    {0:<34} {1}   ({2})", tw: "  原則    {0:<34} {1}   ({2})", value, state, why));
    }
    match g {
        Group::Updaters => {
            for t in updater_tasks() {
                println!("{}", tf!("  задача  {0}   -> disabled", "  task    {0}   -> disabled", ja: "  タスク  {0}   -> disabled", pt: "  tarefa  {0}   -> disabled", zh: "  任务    {0}   -> disabled", es: "  tarea   {0}   -> deshabilitada", de: "  Aufgabe    {0}   -> disabled", fr: "  tâche    {0}   -> désactivée", tr: "  görev   {0}   -> kapalı", tw: "  工作    {0}   -> disabled", t));
            }
            let winget = if has_winget() {
                t!("еженедельно winget upgrade --all", "weekly winget upgrade --all", ja: "毎週 winget upgrade --all", pt: "semanalmente winget upgrade --all", zh: "每周 winget upgrade --all", es: "winget upgrade --all semanal", de: "wöchentlich winget upgrade --all", fr: "mise à jour hebdomadaire avec winget upgrade --all", tr: "haftalık winget upgrade --all", tw: "每週執行 winget upgrade --all")
            } else {
                t!("пропущено: winget не установлен", "skipped: winget is not installed", ja: "スキップ: winget がインストールされていません", pt: "ignorado: o winget não está instalado", zh: "跳过：未安装 winget", es: "omitido: winget no está instalado", de: "übersprungen: winget ist nicht installiert", fr: "ignoré : winget n’est pas installé", tr: "atlandı: winget yüklü değil", tw: "已略過：未安裝 winget")
            };
            println!("{}", tf!("  задача  {0}   {1}", "  task    {0}   {1}", ja: "  タスク  {0}   {1}", pt: "  tarefa  {0}   {1}", zh: "  任务    {0}   {1}", es: "  tarea   {0}   {1}", de: "  Aufgabe    {0}   {1}", fr: "  tâche    {0}   {1}", tr: "  görev   {0}   {1}", tw: "  工作    {0}   {1}", WINGET_TASK, winget));
        }
        Group::Defender => {
            for p in defender_paths() {
                println!("{}", tf!("  исключить {0}", "  exclude {0}", ja: "  除外 {0}", pt: "  excluir {0}", zh: "  排除 {0}", es: "  excluir {0}", de: "  Ausschluss {0}", fr: "  exclusion {0}", tr: "  istisna {0}", tw: "  排除 {0}", p));
            }
            for p in DEF_PROCS {
                println!("{}", tf!("  исключить процесс {0}", "  exclude process {0}", ja: "  除外プロセス {0}", pt: "  excluir processo {0}", zh: "  排除进程 {0}", es: "  excluir proceso {0}", de: "  Ausschluss Prozess {0}", fr: "  exclusion du processus {0}", tr: "  işlem istisnası {0}", tw: "  排除處理程序 {0}", p));
            }
        }
        Group::Dns => println!("{}", tf!("  hosts   {0} рекламных и следящих доменов -> 0.0.0.0", "  hosts   {0} ad/tracker domains -> 0.0.0.0", ja: "  hosts   {0} 個の広告・トラッカー ドメイン -> 0.0.0.0", pt: "  hosts   {0} domínios de anúncios e rastreadores -> 0.0.0.0", zh: "  hosts   {0} 个广告和跟踪域名 -> 0.0.0.0", es: "  hosts   {0} dominios de anuncios/rastreo -> 0.0.0.0", de: "  hosts      {0} Werbe-/Tracker-Domains -> 0.0.0.0", fr: "  hosts   {0} domaines publicitaires/de suivi -> 0.0.0.0", tr: "  hosts   {0} reklam/izleyici alan adı -> 0.0.0.0", tw: "  hosts   {0} 個廣告與追蹤網域 -> 0.0.0.0", BLOCK.len())),
        _ => {}
    }
}

struct Log(File);

impl Log {
    fn line(&mut self, s: &str) -> Result<(), String> {
        writeln!(self.0, "{s}").and_then(|_| self.0.flush()).map_err(|e| e.to_string())
    }
}

/// The left-margin marker of an apply line: six columns in every language, so the text after it starts in the same column.
fn done(ok: bool) -> &'static str {
    if ok {
        t!("готово", "done  ", ja: "完了  ", pt: "pronto", zh: "完成  ", es: "listo", de: "fertig  ", fr: "terminé  ", tr: "tamamlandı  ", tw: "完成  ")
    } else {
        t!("ОШИБКА", "FAILED", ja: "失敗  ", pt: "FALHOU", zh: "失败  ", es: "FALLÓ", de: "FEHLER", fr: "ÉCHEC", tr: "BAŞARISIZ", tw: "失敗")
    }
}

fn apply_services(list: &[(&str, &str)], log: &mut Log) -> Result<u32, String> {
    let mut failed = 0;
    for (svc, _) in list {
        match start_mode(svc) {
            None => println!("{}", tf!("пропуск {0}: не найдена", "skip   {0}: not present", ja: "スキップ {0}: 見つかりません", pt: "ignorar {0}: não existe", zh: "跳过   {0}：不存在", es: "omite  {0}: no existe", de: "überspr. {0}: nicht vorhanden", fr: "ignoré   {0} : absent", tr: "atla   {0}: mevcut değil", tw: "略過   {0}：不存在", svc)),
            Some("disabled") => println!("{}", tf!("пропуск {0}: уже отключена", "skip   {0}: already disabled", ja: "スキップ {0}: すでに無効です", pt: "ignorar {0}: já está desativado", zh: "跳过   {0}：已禁用", es: "omite  {0}: ya deshabilitado", de: "überspr. {0}: bereits deaktiviert", fr: "ignoré   {0} : déjà désactivé", tr: "atla   {0}: zaten kapalı", tw: "略過   {0}：已停用", svc)),
            Some(mode) => {
                log.line(&format!("svc|{svc}|{mode}"))?; // log BEFORE changing
                let ok = winrust_common::svc::set_start(svc, "disabled");
                winrust_common::svc::stop(svc);
                failed += !ok as u32;
                println!("{}", tf!("{0}  {1}: {2} -> disabled", "{0}  {1}: {2} -> disabled", ja: "{0}  {1}: {2} -> disabled", pt: "{0}  {1}: {2} -> disabled", zh: "{0}  {1}: {2} -> disabled", es: "{0}  {1}: {2} -> deshabilitado", fr: "{0}  {1} : {2} -> désactivé", tr: "{0}  {1}: {2} -> kapalı", tw: "{0}  {1}：{2} -> disabled", done(ok), svc, mode));
            }
        }
    }
    Ok(failed)
}

fn apply_regs(list: &[(&str, &str, u32, &str)], log: &mut Log) -> Result<u32, String> {
    let mut failed = 0;
    for (key, value, data, _) in list {
        let old = match reg_val(key, value) {
            Val::Dword(d) if d == *data => {
                println!("{}", tf!("пропуск {value}: уже {data}", "skip   {value}: already {data}", ja: "スキップ {value}: すでに {data}", pt: "ignorar {value}: já é {data}", zh: "跳过   {value}：已经是 {data}", es: "omite  {value}: ya es {data}", de: "überspr. {value}: bereits {data}", fr: "ignoré   {value} : déjà {data}", tr: "atla   {value}: zaten {data}", tw: "略過   {value}：已經是 {data}"));
                continue;
            }
            Val::Other => {
                println!("{}", tf!("пропуск {value}: не DWORD, не трогаем", "skip   {value}: not a DWORD, left alone", ja: "スキップ {value}: DWORD ではないため変更しません", pt: "ignorar {value}: não é DWORD, mantido", zh: "跳过   {value}：不是 DWORD，保持不变", es: "omite  {value}: no es un DWORD, se deja como está", de: "überspr. {value}: kein DWORD, bleibt unverändert", fr: "ignoré   {value} : n’est pas un DWORD, laissé inchangé", tr: "atla   {value}: DWORD değil, dokunulmadı", tw: "略過   {value}：非 DWORD 類型，保持不變"));
                continue;
            }
            Val::Dword(d) => d.to_string(),
            Val::Missing => "-".into(),
        };
        log.line(&format!("reg|{key}|{value}|{old}"))?;
        let ok = reg_set(key, value, *data);
        failed += !ok as u32;
        println!("{}", tf!("{0}  {value} = {data}", "{0}  {value} = {data}", ja: "{0}  {value} = {data}", pt: "{0}  {value} = {data}", zh: "{0}  {value} = {data}", tw: "{0}  {value} = {data}", done(ok)));
    }
    Ok(failed)
}

fn apply_updaters(log: &mut Log) -> Result<u32, String> {
    let mut failed = apply_services(&upd_services(), log)?;
    for t in updater_tasks() {
        if task_enabled(&t) != Some(true) {
            println!("{}", tf!("пропуск {t}: уже отключена", "skip   {t}: already disabled", ja: "スキップ {t}: すでに無効です", pt: "ignorar {t}: já está desativada", zh: "跳过   {t}：已禁用", es: "omite  {t}: ya deshabilitada", de: "überspr. {t}: bereits deaktiviert", fr: "ignoré   {t} : déjà désactivée", tr: "atla   {t}: zaten kapalı", tw: "略過   {t}：已停用"));
            continue;
        }
        log.line(&format!("task|{t}"))?;
        let ok = run("schtasks.exe", &["/change", "/tn", &t, "/disable"]).0;
        failed += !ok as u32;
        println!("{}", tf!("{0}  {t}: отключена", "{0}  {t}: disabled", ja: "{0}  {t}: 無効にしました", pt: "{0}  {t}: desativada", zh: "{0}  {t}：已禁用", es: "{0}  {t}: deshabilitada", de: "{0}  {t}: deaktiviert", fr: "{0}  {t} : désactivée", tr: "{0}  {t}: kapatıldı", tw: "{0}  {t}：已停用", done(ok)));
    }
    if !has_winget() {
        println!("{}", tf!("пропуск {WINGET_TASK}: winget не установлен (App Installer из Store)", "skip   {WINGET_TASK}: winget is not installed (App Installer from the Store)", ja: "スキップ {WINGET_TASK}: winget がインストールされていません (Store のアプリ インストーラー)", pt: "ignorar {WINGET_TASK}: o winget não está instalado (Instalador de Aplicativos da Store)", zh: "跳过   {WINGET_TASK}：未安装 winget（商店里的应用安装程序）", es: "omite  {WINGET_TASK}: winget no está instalado (Instalador de aplicación de la Store)", de: "überspr. {WINGET_TASK}: winget ist nicht installiert (App-Installer aus dem Store)", fr: "ignoré   {WINGET_TASK} : winget n’est pas installé (Installeur d’applications du Store)", tr: "atla   {WINGET_TASK}: winget yüklü değil (Store'daki App Installer gerekir)", tw: "略過   {WINGET_TASK}：未安裝 winget（Microsoft Store 的應用程式安裝程式）"));
    } else if task_enabled(WINGET_TASK).is_some() {
        println!("{}", tf!("пропуск {WINGET_TASK}: уже есть", "skip   {WINGET_TASK}: already there", ja: "スキップ {WINGET_TASK}: すでにあります", pt: "ignorar {WINGET_TASK}: já existe", zh: "跳过   {WINGET_TASK}：已存在", es: "omite  {WINGET_TASK}: ya existe", de: "überspr. {WINGET_TASK}: bereits vorhanden", fr: "ignoré   {WINGET_TASK} : déjà présent", tr: "atla   {WINGET_TASK}: zaten var", tw: "略過   {WINGET_TASK}：已存在"));
    } else {
        log.line(&format!("newtask|{WINGET_TASK}"))?;
        // as the signed-in user (winget is a per-user app), elevated so installers do not ask; no window (conhost --headless).
        // Nothing is looked up in folders the user can write (PATH, the WindowsApps alias, their PowerShell modules): a planted
        // winget.cmd there would run as administrator. winget.exe is taken from the installed package itself.
        let user = env::var(winrust_common::reg::SID_ENV).ok().filter(|s| winrust_common::reg::valid_sid(s)).map_or("([Security.Principal.WindowsIdentity]::GetCurrent().Name)".to_string(), |s| psq(&s));
        let system32 = format!(r"{}\System32", env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
        let upgrade = r"$env:PSModulePath=$PSHOME+'\Modules'; $p=Get-AppxPackage Microsoft.DesktopAppInstaller | Where-Object {$_.PackageFamilyName -eq 'Microsoft.DesktopAppInstaller_8wekyb3d8bbwe'} | Select-Object -First 1; & ($p.InstallLocation+'\winget.exe') upgrade --all --silent --accept-source-agreements --accept-package-agreements --disable-interactivity";
        let conhost = psq(&format!(r"{system32}\conhost.exe"));
        let argument = psq(&format!(r#"--headless {system32}\WindowsPowerShell\v1.0\powershell.exe -NoProfile -NonInteractive -Command "{upgrade}""#));
        let dir = psq(&system32);
        let script = format!(
            "$a=New-ScheduledTaskAction -Execute {conhost} -WorkingDirectory {dir} -Argument {argument}; \
             $t=New-ScheduledTaskTrigger -Weekly -DaysOfWeek Sunday -At 12:00; \
             $s=New-ScheduledTaskSettingsSet -StartWhenAvailable -RunOnlyIfNetworkAvailable -AllowStartIfOnBatteries -ExecutionTimeLimit (New-TimeSpan -Hours 2); \
             $p=New-ScheduledTaskPrincipal -UserId {user} -LogonType Interactive -RunLevel Highest; \
             Register-ScheduledTask -TaskPath '\\WinRust\\' -TaskName 'Update apps' -Action $a -Trigger $t -Settings $s -Principal $p -Force -ErrorAction Stop | Out-Null"
        );
        let ok = ps(&script).0;
        failed += !ok as u32;
        println!("{}", tf!("{0}  {WINGET_TASK}: еженедельно winget upgrade --all (в воскресенье в 12:00 или при следующем запуске)", "{0}  {WINGET_TASK}: weekly winget upgrade --all (Sunday 12:00, or at the next start)", ja: "{0}  {WINGET_TASK}: 毎週 winget upgrade --all (日曜 12:00、または次回起動時)", pt: "{0}  {WINGET_TASK}: winget upgrade --all semanalmente (domingo às 12:00 ou na próxima inicialização)", zh: "{0}  {WINGET_TASK}：每周 winget upgrade --all（周日 12:00，或下次启动时）", es: "{0}  {WINGET_TASK}: winget upgrade --all semanal (domingo 12:00, o en el próximo inicio)", de: "{0}  {WINGET_TASK}: wöchentlich winget upgrade --all (sonntags 12:00 Uhr oder beim nächsten Start)", fr: "{0}  {WINGET_TASK} : mise à jour hebdomadaire avec winget upgrade --all (dimanche à 12 :00, ou au prochain démarrage)", tr: "{0}  {WINGET_TASK}: haftalık winget upgrade --all (Pazar 12.00 veya sonraki açılışta)", tw: "{0}  {WINGET_TASK}：每週執行 winget upgrade --all（週日 12:00，或於下次啟動時）", done(ok)));
    }
    Ok(failed)
}

fn apply_defender(log: &mut Log) -> Result<u32, String> {
    let have = defender_exclusions()?;
    let paths: Vec<String> = defender_paths().into_iter().filter(|p| !have.contains(&p.to_lowercase())).collect();
    let procs: Vec<&str> = DEF_PROCS.iter().copied().filter(|p| !have.contains(&p.to_lowercase())).collect();
    if paths.is_empty() && procs.is_empty() {
        println!("{}", t!("пропуск новых исключений нет", "skip   nothing new to exclude", ja: "スキップ 新しく除外するものはありません", pt: "ignorar nada novo para excluir", zh: "跳过   没有新的排除项", es: "omite  nada nuevo que excluir", de: "überspr. keine neuen Ausschlüsse", fr: "ignoré   rien de nouveau à exclure", tr: "atla   yeni istisna yok", tw: "略過   沒有新的排除項目"));
        return Ok(0);
    }
    for p in &paths {
        log.line(&format!("mpx|path|{p}"))?;
    }
    for p in &procs {
        log.line(&format!("mpx|proc|{p}"))?;
    }
    let list = |v: &[&str]| v.iter().map(|s| psq(s)).collect::<Vec<_>>().join(",");
    let mut cmd = "Add-MpPreference -ErrorAction Stop".to_string();
    if !paths.is_empty() {
        cmd += &format!(" -ExclusionPath {}", list(&paths.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    if !procs.is_empty() {
        cmd += &format!(" -ExclusionProcess {}", list(&procs));
    }
    let ok = ps(&cmd).0;
    for p in paths.iter().map(String::as_str).chain(procs.iter().copied()) {
        println!("{}", tf!("{0}  исключить {1}", "{0}  exclude {1}", ja: "{0}  除外 {1}", pt: "{0}  excluir {1}", zh: "{0}  排除 {1}", es: "{0}  excluir {1}", de: "{0}  Ausschluss {1}", fr: "{0}  exclusion {1}", tr: "{0}  istisna {1}", tw: "{0}  排除 {1}", done(ok), p));
    }
    Ok(!ok as u32)
}

fn apply_dns(log: &mut Log) -> Result<u32, String> {
    let path = hosts_path();
    let text = match read_hosts(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())), // unreadable is not empty: writing would wipe it
    };
    if text.contains(HOSTS_BEGIN) {
        println!("{}", t!("пропуск hosts: блок уже на месте", "skip   hosts: the block is already there", ja: "スキップ hosts: ブロックはすでにあります", pt: "ignorar hosts: o bloco já está lá", zh: "跳过   hosts：该区块已存在", es: "omite  hosts: el bloque ya está", de: "überspr. hosts: Der Block ist bereits vorhanden", fr: "ignoré   hosts : le blocage est déjà en place", tr: "atla   hosts: engelleme zaten var", tw: "略過   hosts：封鎖區塊已存在"));
        return Ok(0);
    }
    log.line("hosts|block")?;
    let new = format!("{}\r\n\r\n{}", text.trim_end_matches(['\r', '\n']), hosts_block());
    let ok = write_hosts(&path, new.trim_start_matches(['\r', '\n'])).is_ok();
    let _ = run("ipconfig.exe", &["/flushdns"]);
    println!("{}", tf!("{0}  hosts: заблокировано доменов: {1}", "{0}  hosts: {1} domains blocked", ja: "{0}  hosts: {1} 個のドメインをブロックしました", pt: "{0}  hosts: {1} domínios bloqueados", zh: "{0}  hosts：已拦截 {1} 个域名", es: "{0}  hosts: {1} dominios bloqueados", de: "{0}  hosts: {1} Domains blockiert", fr: "{0}  hosts : {1} domaines bloqués", tr: "{0}  hosts: {1} alan adı engellendi", tw: "{0}  hosts：已封鎖 {1} 個網域", done(ok), BLOCK.len()));
    Ok(!ok as u32)
}

fn apply(g: Group) -> Result<(), String> {
    let path = undo_path(g);
    let dir = path.parent().unwrap();
    // a junction put there by another user must not be followed (and re-permissioned below)
    if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = fs::remove_dir(dir);
    }
    fs::create_dir_all(dir).map_err(|e| tf!("не удалось создать {}: {e} (запустите от администратора)", "cannot create {}: {e} (run as admin)", ja: "{} を作成できません: {e} (管理者として実行してください)", pt: "não foi possível criar {}: {e} (execute como administrador)", zh: "无法创建 {}：{e}（请以管理员身份运行）", es: "no se puede crear {}: {e} (ejecuta como administrador)", de: "{} kann nicht erstellt werden: {e} (als Administrator ausführen)", fr: "impossible de créer {} : {e} (exécutez en tant qu’administrateur)", tr: "{} oluşturulamadı: {e} (yönetici olarak aç)", tw: "無法建立 {}：{e}（請以系統管理員身分執行）", dir.display()))?;
    // only administrators may write here: the undo files are replayed elevated
    let d = dir.display().to_string();
    let _ = run("icacls.exe", &[&d, "/setowner", "*S-1-5-32-544", "/Q"]);
    let _ = run("icacls.exe", &[&d, "/inheritance:r", "/grant:r", "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-545:(OI)(CI)RX", "/Q"]);
    let f = OpenOptions::new().create(true).append(true).open(&path).map_err(|e| tf!("{}: {e}", "{}: {e}", ja: "{}: {e}", pt: "{}: {e}", zh: "{}: {e}", fr: "{} : {e}", tw: "{}：{e}", path.display()))?;
    let mut log = Log(f);
    let result = (|| Ok::<u32, String>(match g {
        Group::Base => apply_services(&services(), &mut log)? + apply_regs(&regs(), &mut log)?,
        Group::Updaters => apply_updaters(&mut log)?,
        Group::Defender => apply_defender(&mut log)?,
        Group::Ntfs => apply_regs(&ntfs_regs(), &mut log)?,
        Group::Dns => apply_dns(&mut log)?,
        Group::Background => apply_regs(&bg_regs(), &mut log)?,
        Group::Vbs => apply_regs(&vbs_regs(), &mut log)?,
    }))();
    drop(log);
    // nothing was changed (all skipped, or an error before the first change): no undo file, so the group does not show as applied
    if fs::metadata(&path).is_ok_and(|m| m.len() == 0) {
        let _ = fs::remove_file(&path);
    }
    let failed = result?;
    println!("{}", tf!("\nИнформация для отмены сохранена в {}. Некоторые изменения вступят в силу после перезагрузки или выхода из учётной записи.", "\nUndo information saved to {}. Some changes need a reboot or sign-out.", ja: "\n元に戻す情報を {} に保存しました。一部の変更は再起動またはサインアウト後に有効になります。", pt: "\nInformações de desfazer salvas em {}. Algumas alterações exigem reiniciar ou sair da conta.", zh: "\n撤销信息已保存到 {}。部分更改需要重启或注销后生效。", es: "\nInformación para deshacer guardada en {}. Algunos cambios necesitan reiniciar o cerrar sesión.", de: "\nRückgängig-Informationen in {} gespeichert. Einige Änderungen erfordern einen Neustart oder eine Abmeldung.", fr: "\nInformations d’annulation enregistrées dans {}. Certaines modifications nécessitent un redémarrage ou une déconnexion.", tr: "\nGeri alma bilgisi {} konumuna kaydedildi. Bazı değişiklikler için yeniden başlatma veya oturumu kapatma gerekir.", tw: "\n還原資訊已儲存至 {}。部分變更需要重新啟動或登出後生效。", path.display()));
    if failed > 0 { Err(tf!("не удалось применить изменения: {failed} (запустите от администратора)", "{failed} change(s) failed (run as administrator)", ja: "{failed} 件の変更に失敗しました (管理者として実行してください)", pt: "falha em {failed} alteração(ões) (execute como administrador)", zh: "{failed} 项更改失败（请以管理员身份运行）", es: "fallaron {failed} cambio(s) (ejecuta como administrador)", de: "{failed} Änderung(en) fehlgeschlagen (als Administrator ausführen)", fr: "{failed} modification(s) échouée(s) (exécutez en tant qu’administrateur)", tr: "{failed} değişiklik başarısız (yönetici olarak aç)", tw: "{failed} 項變更失敗（請以系統管理員身分執行）")) } else { Ok(()) }
}

/// The left-margin marker of an undo line: eight columns in every language.
fn restored(ok: bool) -> &'static str {
    if ok {
        t!("восстановлено", "restored", ja: "復元    ", pt: "restaurado", zh: "已恢复  ", es: "restaurado", de: "wiederhergestellt", fr: "restauré", tr: "geri yüklendi", tw: "已還原")
    } else {
        t!("ОШИБКА  ", "FAILED  ", ja: "失敗    ", pt: "FALHOU   ", zh: "失败    ", es: "FALLÓ", de: "FEHLER  ", fr: "ÉCHEC  ", tr: "BAŞARISIZ  ", tw: "失敗    ")
    }
}

enum UndoEntry<'a> {
    Service { name: &'a str, mode: &'a str },
    Registry { key: &'a str, value: &'a str, previous: &'a str },
    EnableTask(&'a str),
    DeleteTask(&'a str),
    DefenderExclusion { kind: &'static str, value: &'a str },
    HostsBlock,
}

fn parse_undo_line(line: &str) -> Option<UndoEntry<'_>> {
    if line.contains('\0') {
        return None;
    }
    let fields: Vec<_> = line.split('|').collect();
    let present = |field: &str| !field.trim().is_empty();
    Some(match fields.as_slice() {
        ["svc", name, mode @ ("auto" | "delayed-auto" | "demand" | "disabled")] if present(name) => {
            UndoEntry::Service { name, mode }
        }
        ["reg", key, value, previous] if present(key) && present(value)
            && (*previous == "-" || previous.parse::<u32>().is_ok()) =>
        {
            UndoEntry::Registry { key, value, previous }
        }
        ["task", name] if present(name) => UndoEntry::EnableTask(name),
        ["newtask", name] if present(name) => UndoEntry::DeleteTask(name),
        ["mpx", "path", value] if present(value) => UndoEntry::DefenderExclusion { kind: "Path", value },
        ["mpx", "proc", value] if present(value) => UndoEntry::DefenderExclusion { kind: "Process", value },
        ["hosts", "block"] => UndoEntry::HostsBlock,
        _ => return None,
    })
}

fn delete_saved_value(key: &str, value: &str) -> bool {
    let target = reg::user_path(key);
    if target != key {
        // A user's unloaded hive does not prove that the backed-up value is absent.
        let hive = target.splitn(3, '\\').take(2).collect::<Vec<_>>().join("\\");
        if !reg::exists(&hive, None) {
            return false;
        }
    }
    reg::delete_value(&target, value)
}

fn powershell_confirms_absence((ok, output): (bool, String)) -> bool {
    ok && output.trim() == "absent"
}

fn task_is_missing(path: &str, powershell: impl FnOnce(&str) -> (bool, String)) -> bool {
    let Some((folder, task)) = path.rsplit_once('\\') else { return false };
    if task.is_empty() {
        return false;
    }
    let folder = psq(if folder.is_empty() { r"\" } else { folder });
    let task = psq(task);
    // Ask for the exact task. Only file/path-not-found from the lookup proves absence.
    let script = format!(
        "$s=New-Object -ComObject Schedule.Service -ErrorAction Stop; $s.Connect(); \
         try {{ $null=$s.GetFolder({folder}).GetTask({task}) }} catch {{ \
             $e=$_.Exception; while ($null -ne $e) {{ \
                 if ($e.HResult -eq -2147024894 -or $e.HResult -eq -2147024893) {{ 'absent'; return }} \
                 $e=$e.InnerException \
             }}; throw \
         }}"
    );
    powershell_confirms_absence(powershell(&script))
}

fn restore_defender_exclusion(
    kind: &str,
    value: &str,
    mut powershell: impl FnMut(&str) -> (bool, String),
) -> bool {
    let value = psq(value);
    if powershell(&format!("Remove-MpPreference -ErrorAction Stop -Exclusion{kind} {value}")).0 {
        return true;
    }

    // A prior attempt can have removed it. A hidden or unverifiable list cannot prove absence.
    powershell_confirms_absence(powershell(&format!(
        "$p=Get-MpPreference -ErrorAction Stop; \
         if ($null -ne $p) {{ \
             $visibility = $p.PSObject.Properties['HideExclusionsFromLocalAdmins']; \
             if ($null -ne $visibility -and $null -ne $visibility.Value -and $visibility.Value -eq 0 \
                 -and $p.Exclusion{kind} -notcontains {value}) {{ 'absent' }} \
         }}"
    )))
}

/// An undo file sits in ProgramData, where another user could have planted one: only what debloat itself changes is put back.
fn known(entry: &UndoEntry<'_>) -> bool {
    match *entry {
        UndoEntry::Service { name, .. } => services().iter().chain(&upd_services()).any(|s| s.0.eq_ignore_ascii_case(name)),
        UndoEntry::Registry { key, value, .. } => regs().into_iter().chain(ntfs_regs()).chain(bg_regs()).chain(vbs_regs()).any(|r| r.0.eq_ignore_ascii_case(key) && r.1.eq_ignore_ascii_case(value)),
        UndoEntry::EnableTask(name) => UPD_TASKS.iter().any(|p| name.to_lowercase().starts_with(&p.to_lowercase())),
        UndoEntry::DeleteTask(name) => name == WINGET_TASK,
        UndoEntry::DefenderExclusion { .. } | UndoEntry::HostsBlock => true,
    }
}

fn restore_entry(entry: UndoEntry<'_>) -> bool {
    if !known(&entry) {
        return false;
    }
    match entry {
        UndoEntry::Service { name, mode } => winrust_common::svc::set_start(name, mode),
        UndoEntry::Registry { key, value, previous: "-" } => delete_saved_value(key, value),
        UndoEntry::Registry { key, value, previous } => {
            previous.parse().is_ok_and(|data| reg_set(key, value, data))
        }
        UndoEntry::EnableTask(name) => {
            run("schtasks.exe", &["/change", "/tn", name, "/enable"]).0 || task_is_missing(name, ps)
        }
        UndoEntry::DeleteTask(name) => {
            run("schtasks.exe", &["/delete", "/tn", name, "/f"]).0 || task_is_missing(name, ps)
        }
        // Defender was removed from Windows: its cmdlets are gone too, only the registry can still hold the exclusion
        UndoEntry::DefenderExclusion { kind, value } if !winrust_common::svc::exists("WinDefend") => {
            let key = if kind == "Path" { "Paths" } else { "Processes" };
            reg::delete_value(&format!(r"HKLM\SOFTWARE\Microsoft\Windows Defender\Exclusions\{key}"), value)
        }
        UndoEntry::DefenderExclusion { kind, value } => restore_defender_exclusion(kind, value, ps),
        UndoEntry::HostsBlock => {
            let path = hosts_path();
            let ok = read_hosts(&path).is_ok_and(|text| write_hosts(&path, &strip_block(&text)).is_ok());
            let _ = run("ipconfig.exe", &["/flushdns"]);
            ok
        }
    }
}

fn undo_journal(path: &Path, read: io::Result<String>, mut restore: impl FnMut(UndoEntry<'_>) -> bool) -> Result<(), String> {
    let text = match read {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            println!("{}", t!("отменять нечего (нет файла отмены)", "nothing to undo (no undo file)", ja: "元に戻すものはありません (元に戻すファイルがありません)", pt: "nada para desfazer (sem arquivo de desfazer)", zh: "没有可撤销的内容（没有撤销文件）", es: "nada que deshacer (no hay archivo para deshacer)", de: "nichts rückgängig zu machen (keine Rückgängig-Datei)", fr: "rien à annuler (aucun fichier d’annulation)", tr: "geri alınacak bir şey yok (geri alma dosyası yok)", tw: "沒有可還原的項目（找不到還原檔案）"));
            return Ok(());
        }
        Err(error) => return Err(tf!("Не удалось прочитать файл отмены {}: {error}", "Could not read undo file {}: {error}", ja: "元に戻すファイル {} を読み取れませんでした: {error}", pt: "Não foi possível ler o arquivo de desfazer {}: {error}", zh: "无法读取撤销文件 {}：{error}", es: "No se pudo leer el archivo para deshacer {}: {error}", de: "Rückgängig-Datei {} konnte nicht gelesen werden: {error}", fr: "Impossible de lire le fichier d’annulation {} : {error}", tr: "{} geri alma dosyası okunamadı: {error}", tw: "無法讀取還原檔案 {}：{error}", path.display())),
    };
    let invalid = |line| tf!("Неверная строка {line} в файле отмены {}; файл сохранён", "Invalid line {line} in undo file {}; the file was kept", ja: "元に戻すファイル {} の {line} 行目が無効です。ファイルは保持されました", pt: "Linha {line} inválida no arquivo de desfazer {}; o arquivo foi mantido", zh: "撤销文件 {} 的第 {line} 行无效，文件已保留", es: "Línea {line} no válida en el archivo para deshacer {}; el archivo se conservó", de: "Ungültige Zeile {line} in der Rückgängig-Datei {}; die Datei wurde beibehalten", fr: "Ligne {line} invalide dans le fichier d’annulation {} ; le fichier a été conservé", tr: "Geri alma dosyasında geçersiz satır {line}: {}; dosya korundu", tw: "還原檔案 {} 的第 {line} 行無效；檔案已保留", path.display());
    let entries: Vec<_> = text.lines().enumerate().map(|(index, line)| {
        parse_undo_line(line).map(|entry| (line, entry)).ok_or_else(|| invalid(index + 1))
    }).collect::<Result<_, _>>()?;
    // The writer terminates each record before applying its change. A torn final record can still look valid.
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(invalid(entries.len()));
    }

    let mut failed = 0;
    // The first entry for each item holds the original value, so play later entries back first.
    for (line, entry) in entries.into_iter().rev() {
        let ok = restore(entry);
        failed += !ok as u32;
        println!("{}", tf!("{0}  {1}", "{0}  {1}", ja: "{0}  {1}", pt: "{0}  {1}", zh: "{0}  {1}", tw: "{0}  {1}", restored(ok), line));
    }
    if failed > 0 {
        return Err(tf!("{failed} элемент(ов) не восстановлено; файл отмены сохранён в {}", "{failed} item(s) not restored; the undo file is kept at {}", ja: "{failed} 件を元に戻せませんでした。元に戻すファイルは {} に残っています", pt: "{failed} item(ns) não restaurado(s); o arquivo de desfazer foi mantido em {}", zh: "{failed} 项未能恢复；撤销文件保留在 {}", es: "{failed} elemento(s) sin restaurar; el archivo para deshacer se conserva en {}", de: "{failed} Element(e) nicht wiederhergestellt; die Rückgängig-Datei bleibt unter {} erhalten", fr: "{failed} élément(s) non restauré(s) ; le fichier d’annulation est conservé dans {}", tr: "{failed} öğe geri yüklenemedi; geri alma dosyası burada: {}", tw: "{failed} 個項目未能還原；還原檔案已保留於 {}", path.display()));
    }
    fs::remove_file(path).map_err(|e| e.to_string())?;
    println!("{}", t!("\nВсё восстановлено (службы снова запустятся после перезагрузки или вручную).", "\nRestored (services start again after a reboot or by hand).", ja: "\n復元しました (サービスは再起動後、または手動で再び開始されます)。", pt: "\nRestaurado (os serviços voltam a iniciar após reiniciar ou manualmente).", zh: "\n已恢复（服务会在重启后或手动启动时重新运行）。", es: "\nRestaurado (los servicios vuelven a iniciarse tras reiniciar o a mano).", de: "\nWiederhergestellt (Dienste starten nach einem Neustart oder von Hand wieder).", fr: "\nRestauré (les services redémarreront après un redémarrage ou manuellement).", tr: "\nGeri yüklendi (hizmetler yeniden başlatınca veya elle çalışır).", tw: "\n已全部還原（服務將在重新啟動或手動啟動後再次執行）。"));
    Ok(())
}

fn undo(g: Group) -> Result<(), String> {
    let path = undo_path(g);
    undo_journal(&path, fs::read_to_string(&path), restore_entry)
}

fn main() {
    winrust_common::utf8_console();
    let args: Vec<String> = env::args().skip(1).collect();
    let group = match args.iter().find(|a| !a.starts_with("--")) {
        None => Group::Base,
        Some(g) => match Group::parse(g) {
            Some(g) => g,
            None => {
                eprintln!("{}", tf!("неизвестная группа '{g}' (updaters, defender, ntfs, dns, background, vbs)", "unknown group '{g}' (updaters, defender, ntfs, dns, background, vbs)", ja: "不明なグループ '{g}' (updaters、defender、ntfs、dns、background、vbs)", pt: "grupo desconhecido '{g}' (updaters, defender, ntfs, dns, background, vbs)", zh: "未知的组 '{g}'（updaters、defender、ntfs、dns、background、vbs）", es: "grupo desconocido '{g}' (updaters, defender, ntfs, dns, background, vbs)", de: "unbekannte Gruppe '{g}' (updaters, defender, ntfs, dns, background, vbs)", fr: "groupe inconnu '{g}' (updaters, defender, ntfs, dns, background, vbs)", tr: "'{g}' grubu bilinmiyor (updaters, defender, ntfs, dns, background, vbs)", tw: "未知的群組 '{g}'（updaters、defender、ntfs、dns、background、vbs）"));
                std::process::exit(2);
            }
        },
    };
    let has = |f: &str| args.iter().any(|a| a == f);
    let r = if has("--status") {
        let on = undo_path(group).is_file();
        println!("{}", if on { t!("включено", "on", ja: "オン", pt: "ligado", zh: "开", es: "activado", de: "an", fr: "activé", tr: "açık", tw: "開啟") } else { t!("выключено", "off", ja: "オフ", pt: "desligado", zh: "关", es: "desactivado", de: "aus", fr: "désactivé", tr: "kapalı", tw: "關閉") });
        std::process::exit(!on as i32);
    } else if has("--apply") {
        apply(group)
    } else if has("--undo") {
        undo(group)
    } else {
        plan(group);
        Ok(())
    };
    if let Err(e) = r {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_treats_only_a_missing_journal_as_success() {
        let path = Path::new("undo.txt");
        let absent = Err(io::ErrorKind::NotFound.into());
        assert!(undo_journal(path, absent, |_| panic!("unexpected restore")).is_ok());
        for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidData] {
            let error = Err(kind.into());
            assert!(undo_journal(path, error, |_| panic!("unexpected restore")).is_err());
        }
    }

    #[test]
    fn undo_leaves_journal_intact_until_a_retry_succeeds() {
        let dir = env::temp_dir().join(format!(
            "winrust-debloat-undo-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("undo.txt");
        for invalid in [
            "svc|DiagTrack|auto\nunknown|record\nhosts|block\n",
            "svc|DiagTrack|auto\nreg|HKLM\\Example|Value|invalid\n",
            "svc|DiagTrack|auto\nreg|HKLM\\Example|Value|1",
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(undo_journal(&path, fs::read_to_string(&path), |_| panic!("unexpected restore")).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }

        let journal = "svc|DiagTrack|auto\r\nsvc|DiagTrack|demand\r\n";
        fs::write(&path, journal).unwrap();
        assert!(undo_journal(&path, fs::read_to_string(&path), |_| false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), journal);

        let mut modes = Vec::new();
        undo_journal(&path, fs::read_to_string(&path), |entry| {
            let UndoEntry::Service { mode, .. } = entry else { panic!("unexpected entry") };
            modes.push(mode.to_owned());
            true
        }).unwrap();
        assert_eq!(modes, ["demand", "auto"]);
        assert!(!path.exists());
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn defender_undo_can_retry_after_only_one_exclusion_was_removed() {
        let mut present = [true, true];
        let mut restore = |index: usize, interrupted: bool| {
            let (kind, value) = [("Path", r"C:\Build"), ("Process", "build.exe")][index];
            restore_defender_exclusion(kind, value, |script| {
                if script.starts_with("Remove-MpPreference") {
                    let removed = present[index] && !interrupted;
                    if removed {
                        present[index] = false;
                    }
                    (removed, String::new())
                } else {
                    assert!(script.starts_with("$p=Get-MpPreference -ErrorAction Stop;"));
                    assert!(script.contains("HideExclusionsFromLocalAdmins") && script.contains("$visibility.Value -eq 0"));
                    assert!(script.contains(&format!(".Exclusion{kind} -notcontains {}", psq(value))));
                    (true, if present[index] { "" } else { "absent\r\n" }.into())
                }
            })
        };

        assert!(restore(0, false));
        assert!(!restore(1, true));
        assert!(restore(0, false));
        assert!(restore(1, false));
        assert_eq!(present, [false, false]);
    }

    #[test]
    fn powershell_stops_at_a_missing_cmdlet() {
        assert!(!ps("$p=Get-NoSuchCmdletWinrust -ErrorAction Stop; $p.ExclusionPath").0);
        assert!(ps("$p=1; $p").0);
    }

    #[test]
    fn defender_undo_does_not_accept_absence_from_a_failed_query() {
        assert!(!restore_defender_exclusion("Path", r"C:\Build", |script| {
            let output = if script.starts_with("Remove-MpPreference") { "" } else { "absent\r\n" };
            (false, output.into())
        }));
    }

    #[test]
    fn undo_task_only_accepts_explicitly_confirmed_absence() {
        let task = r"\Vendor\Update";
        assert!(task_is_missing(task, |script| {
            assert!(script.contains(r"GetFolder('\Vendor').GetTask('Update')"));
            (true, "absent\r\n".into())
        }));
        assert!(!task_is_missing(task, |_| (true, String::new())));
        assert!(!task_is_missing(task, |_| (false, "absent".into())));
    }

    #[test]
    fn reads_values_and_start_modes_natively() {
        let nt = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        assert!(matches!(reg_val(nt, "CurrentMajorVersionNumber"), Val::Dword(d) if d >= 10));
        assert_eq!(reg_val(nt, "ProductName"), Val::Other, "REG_SZ is not ours to overwrite");
        assert_eq!(reg_val(nt, "no-such-value-winrust"), Val::Missing);
        // the native start mode agrees with what sc.exe (the old way) reports, for every service debloat touches.
        // sc.exe translates the field name (START_TYPE is TIPO_INICIO on a Spanish Windows) but not the value
        // ("2   AUTO_START"), so the line is found by its value: a number, then the mode.
        for (svc, _) in services().into_iter().chain(upd_services()) {
            let (ok, out) = run("sc.exe", &["qc", svc]);
            let line = out
                .lines()
                .find(|l| {
                    ok && l.split_once(':').is_some_and(|(_, v)| {
                        v.trim_start().starts_with(|c: char| c.is_ascii_digit()) && (v.contains("_START") || v.contains("DISABLED"))
                    })
                })
                .unwrap_or("");
            let sc = if line.contains("DISABLED") { Some("disabled") } else if line.contains("DEMAND_START") { Some("demand") } else if line.contains("AUTO_START") { Some(if line.contains("DELAYED") { "delayed-auto" } else { "auto" }) } else { None };
            assert_eq!(start_mode(svc), sc, "{svc}");
        }
    }

    #[test]
    fn every_registry_item_is_hkcu_or_hklm_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for (k, v, _, _) in regs().into_iter().chain(ntfs_regs()).chain(bg_regs()).chain(vbs_regs()) {
            assert!(k.starts_with("HKLM\\") || k.starts_with("HKCU\\"), "{k}");
            assert!(seen.insert((k, v)), "duplicate {k} {v}");
        }
    }

    #[test]
    fn task_names_from_schtasks_csv() {
        let csv = "\r\n\"\\Adobe Acrobat Update Task\",\"21.11.2026 10:00:00\",\"Готово\"\r\n\"\\Mozilla\\Firefox Background Update 308046B0AF4A39CB\",\"N/A\",\"Ready\"\r\n\"\\Mozilla\\Firefox Background Update 308046B0AF4A39CB\",\"N/A\",\"Ready\"\r\nINFO: x\r\n";
        assert_eq!(parse_task_names(csv), vec![r"\Adobe Acrobat Update Task", r"\Mozilla\Firefox Background Update 308046B0AF4A39CB"]);
    }

    #[test]
    fn steam_library_paths() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}";
        assert_eq!(parse_vdf_paths(vdf), vec![r"C:\Program Files (x86)\Steam", r"D:\SteamLibrary"]);
    }

    #[test]
    fn undo_refuses_what_debloat_never_changes() {
        for ours in ["svc|DiagTrack|auto", r"reg|HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection|AllowTelemetry|-", r"task|\Adobe Acrobat Update Task", r"newtask|\WinRust\Update apps"] {
            assert!(known(&parse_undo_line(ours).unwrap()), "{ours}");
        }
        for planted in ["svc|WinDefend|disabled", r"reg|HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System|EnableLUA|0", r"task|\Microsoft\x", r"newtask|\Microsoft\x"] {
            assert!(!known(&parse_undo_line(planted).unwrap()), "{planted}");
        }
    }

    #[test]
    fn hosts_keeps_bytes_that_are_not_utf8() {
        let path = env::temp_dir().join(format!("winrust-hosts-{}", std::process::id()));
        fs::write(&path, b"# \xcf\xf0\r\n").unwrap();
        write_hosts(&path, &read_hosts(&path).unwrap()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"# \xcf\xf0\r\n");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn hosts_block_round_trips() {
        let orig = "# Copyright\r\n127.0.0.1 localhost\r\n";
        let with = format!("{}\r\n\r\n{}", orig.trim_end(), hosts_block());
        assert_eq!(strip_block(&with), "# Copyright\r\n127.0.0.1 localhost\r\n");
        let with_tail = format!("{with}10.0.0.1 nas\r\n");
        assert_eq!(strip_block(&with_tail), "# Copyright\r\n127.0.0.1 localhost\r\n10.0.0.1 nas\r\n");
        assert_eq!(strip_block(&hosts_block()), "");
        assert_eq!(strip_block(orig), orig);
    }

    #[test]
    fn block_list_is_clean() {
        let mut seen = std::collections::HashSet::new();
        for d in BLOCK {
            assert!(seen.insert(*d), "duplicate {d}");
            assert!(!d.contains(' ') && d.contains('.'), "{d}");
            for ms in ["microsoft", "windows", "msn.com", "live.com", "bing.com", "office", "skype", "xbox"] {
                assert!(!d.contains(ms), "Microsoft domain {d}: Defender flags it");
            }
        }
    }

    #[test]
    fn groups_parse_and_have_own_files() {
        let gs = ["updaters", "defender", "ntfs", "dns", "background", "vbs"].map(|g| Group::parse(g).unwrap());
        let files: std::collections::HashSet<_> = gs.iter().map(|g| g.file()).chain([Group::Base.file()]).collect();
        assert_eq!(files.len(), 7);
        assert_eq!(Group::parse("x"), None);
    }
}
