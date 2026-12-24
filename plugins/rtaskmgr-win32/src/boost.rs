//! Страница «Ускорение»: профили «Игра»/«Работа», кэш памяти, лишние процессы оболочки и группы debloat
//! (апдейтеры, исключения Defender, NTFS, блокировка рекламы в hosts, фоновая работа, VBS). Всё обратимо; долгие действия идут в фоновом потоке,
//! результат забирает такт окна (`take_done`).
use crate::sys;
use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
    sync::Mutex,
};
use winapi::shared::minwindef::HKEY;
use winapi::um::{winnt::{KEY_READ, REG_SZ}, winreg::*};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    Game,
    Work,
    MemNow,
    MemAuto,
    Shell,
    Updaters,
    Defender,
    Ntfs,
    Dns,
    Background,
    Vbs,
}

pub const ALL: [Id; 11] = [Id::Game, Id::Work, Id::MemNow, Id::MemAuto, Id::Shell, Id::Updaters, Id::Defender, Id::Ntfs, Id::Dns, Id::Background, Id::Vbs];

impl Id {
    pub fn key(self) -> &'static str {
        match self {
            Id::Game => "game",
            Id::Work => "work",
            Id::MemNow => "memnow",
            Id::MemAuto => "memauto",
            Id::Shell => "shell",
            Id::Updaters => "updaters",
            Id::Defender => "defender",
            Id::Ntfs => "ntfs",
            Id::Dns => "dns",
            Id::Background => "background",
            Id::Vbs => "vbs",
        }
    }
    pub fn from_key(k: &str) -> Option<Id> {
        ALL.iter().copied().find(|i| i.key() == k)
    }
    pub fn title(self) -> &'static str {
        match self {
            Id::Game => t!("Профиль «Игра»", "'Game' profile", ja: "「ゲーム」プロファイル", pt: "Perfil 'Jogo'", zh: "「游戏」配置", es: "Perfil «Juego»", de: "Profil „Spiel“", fr: "Profil « Jeu »", tr: "'Oyun' profili", tw: "「遊戲」設定檔"),
            Id::Work => t!("Профиль «Работа»", "'Work' profile", ja: "「作業」プロファイル", pt: "Perfil 'Trabalho'", zh: "「工作」配置", es: "Perfil «Trabajo»", de: "Profil „Arbeit“", fr: "Profil « Travail »", tr: "'İş' profili", tw: "「工作」設定檔"),
            Id::MemNow => t!("Очистить кэш памяти сейчас", "Clear memory cache now", ja: "メモリ キャッシュを今すぐクリア", pt: "Limpar o cache de memória agora", zh: "立即清理内存缓存", es: "Vaciar la caché de memoria ahora", de: "Arbeitsspeicher-Cache jetzt leeren", fr: "Vider le cache mémoire maintenant", tr: "Bellek önbelleğini şimdi temizle", tw: "立即清除記憶體快取"),
            Id::MemAuto => t!("Очищать кэш памяти при нехватке", "Clear memory cache when it runs short", ja: "メモリ不足時にメモリ キャッシュをクリア", pt: "Limpar o cache de memória quando ele ficar escasso", zh: "内存不足时清理内存缓存", es: "Vaciar la caché de memoria cuando falte", de: "Arbeitsspeicher-Cache leeren, wenn der Speicher knapp wird", fr: "Vider le cache mémoire lorsque la mémoire disponible devient insuffisante", tr: "Bellek azalınca önbelleği temizle", tw: "記憶體不足時自動清除快取"),
            Id::Shell => t!("Не запускать лишние процессы оболочки", "Block unneeded shell processes", ja: "不要なシェル プロセスをブロック", pt: "Bloquear processos de shell desnecessários", zh: "阻止不需要的外壳进程", es: "Bloquear procesos del shell innecesarios", de: "Unnötige Shell-Prozesse blockieren", fr: "Bloquer les processus shell inutiles", tr: "Gereksiz kabuk işlemlerini engelle", tw: "封鎖不需要的殼層處理程序"),
            Id::Updaters => t!("Один обновлятор через winget", "One updater through winget", ja: "winget による一括アップデーター", pt: "Um único atualizador via winget", zh: "通过 winget 统一更新", es: "Un solo actualizador mediante winget", de: "Ein Updater über winget", fr: "Un seul programme de mise à jour via winget", tr: "winget ile tek güncelleyici", tw: "透過 winget 統一更新"),
            Id::Defender => t!("Исключения Defender для сборок и игр", "Defender exclusions for builds and games", ja: "ビルドとゲーム用の Defender 除外", pt: "Exclusões do Defender para compilações e jogos", zh: "为编译和游戏添加 Defender 排除项", es: "Exclusiones de Defender para compilaciones y juegos", de: "Defender-Ausnahmen für Builds und Spiele", fr: "Exclusions Defender pour les compilations et les jeux", tr: "Derleme ve oyunlar için Defender istisnaları", tw: "為建置與遊戲新增 Defender 排除項目"),
            Id::Ntfs => t!("Быстрее NTFS", "Faster NTFS", ja: "高速 NTFS", pt: "NTFS mais rápido", zh: "加速 NTFS", es: "NTFS más rápido", de: "Schnelleres NTFS", fr: "NTFS plus rapide", tr: "Daha hızlı NTFS", tw: "加速 NTFS"),
            Id::Dns => t!("Блокировать рекламу (hosts)", "Block ads (hosts)", ja: "広告をブロック (hosts)", pt: "Bloquear anúncios (hosts)", zh: "拦截广告（hosts）", es: "Bloquear anuncios (hosts)", de: "Werbung blockieren (hosts)", fr: "Bloquer les publicités (fichier hosts)", tr: "Reklamları engelle (hosts)", tw: "封鎖廣告（hosts）"),
            Id::Background => t!("Меньше фоновой работы", "Less background work", ja: "バックグラウンド処理を減らす", pt: "Menos trabalho em segundo plano", zh: "减少后台活动", es: "Menos trabajo en segundo plano", de: "Weniger Hintergrundarbeit", fr: "Réduire les tâches en arrière-plan", tr: "Arka planda daha az işlem", tw: "減少背景作業"),
            Id::Vbs => t!("Выключить VBS и целостность памяти", "Turn off VBS and memory integrity", ja: "VBS とメモリ整合性をオフ", pt: "Desligar VBS e integridade de memória", zh: "关闭 VBS 和内存完整性", es: "Desactivar VBS e integridad de memoria", de: "VBS und Speicherintegrität ausschalten", fr: "Désactiver VBS et l’intégrité de la mémoire", tr: "VBS ve bellek bütünlüğünü kapat", tw: "關閉 VBS 與記憶體完整性"),
        }
    }
    pub fn desc(self) -> &'static str {
        match self {
            Id::Game => t!("Останавливает Windows Update, BITS, оптимизацию доставки, печать, телеметрию; закрывает OneDrive, Teams, Dropbox, Google Drive, Phone Link, виджеты; пока профиль включён, фоновые программы, занявшие больше половины ядра, переходят в режим эффективности (нужна панель topbar). «Выключить» всё запускает обратно.", "Stops Windows Update, BITS, Delivery Optimization, printing, telemetry; closes OneDrive, Teams, Dropbox, Google Drive, Phone Link, widgets; while it is on, background programs that use over half a core get efficiency mode (needs the topbar). 'Disable' starts everything again.", ja: "Windows Update、BITS、配信の最適化、印刷、テレメトリを停止し、OneDrive、Teams、Dropbox、Google Drive、スマートフォン連携、ウィジェットを終了します。有効な間、コアの半分以上を使うバックグラウンドのプログラムは効率モードになります (topbar が必要)。「無効にする」とすべて再開します。", pt: "Para o Windows Update, o BITS, a Otimização de Entrega, a impressão e a telemetria; fecha OneDrive, Teams, Dropbox, Google Drive, Phone Link e widgets; enquanto ativo, programas em segundo plano que usam mais de meio núcleo entram no modo de eficiência (requer a topbar). 'Desativar' inicia tudo de novo.", zh: "停止 Windows Update、BITS、传递优化、打印、遥测；关闭 OneDrive、Teams、Dropbox、Google Drive、手机连接、小组件；开启期间，占用超过半个核心的后台程序会进入效率模式（需要 topbar）。「禁用」会重新启动所有项目。", es: "Detiene Windows Update, BITS, Optimización de distribución, la impresión y la telemetría; cierra OneDrive, Teams, Dropbox, Google Drive, Vínculo móvil y los widgets; mientras está activo, los programas en segundo plano que usan más de medio núcleo pasan al modo de eficiencia (necesita topbar). «Deshabilitar» lo vuelve a iniciar todo.", de: "Beendet Windows Update, BITS, Übermittlungsoptimierung, Drucken und Telemetrie; schließt OneDrive, Teams, Dropbox, Google Drive, Phone Link und Widgets; solange das Profil aktiv ist, erhalten Hintergrundprogramme, die mehr als einen halben Kern nutzen, den Effizienzmodus (erfordert topbar). „Deaktivieren“ startet alles wieder.", fr: "Arrête Windows Update, BITS, Delivery Optimization, l’impression et la télémétrie ; ferme OneDrive, Teams, Dropbox, Google Drive, Phone Link et les widgets. Tant que cette option est activée, les programmes en arrière-plan qui utilisent plus d’un demi-cœur passent en mode efficacité (nécessite la topbar). « Désactiver » redémarre tous les services et programmes.", tr: "Windows Update, BITS, Teslim İyileştirme, yazdırma ve telemetriyi durdurur; OneDrive, Teams, Dropbox, Google Drive, Telefon Bağlantısı ve widget'ları kapatır. Açıkken yarım çekirdekten fazla kullanan arka plan programları verimlilik moduna alınır (topbar gerekir). 'Devre dışı bırak' her şeyi yeniden başlatır.", tw: "停止 Windows Update、BITS、傳遞最佳化、列印與遙測；關閉 OneDrive、Teams、Dropbox、Google Drive、手機連結與小工具；開啟期間，使用超過半個核心的背景程式會套用效率模式（需搭配 topbar）。點選「停用」會重新啟動所有項目。"),
            Id::Work => t!("Закрывает Steam, Epic, Battle.net, EA, Ubisoft, GOG, Overwolf, Xbox и Game Bar, останавливает их службы. «Выключить» запускает лаунчеры обратно.", "Closes Steam, Epic, Battle.net, EA, Ubisoft, GOG, Overwolf, Xbox and Game Bar, stops their services. 'Disable' starts the launchers again.", ja: "Steam、Epic、Battle.net、EA、Ubisoft、GOG、Overwolf、Xbox、Game Bar を終了し、それらのサービスを停止します。「無効にする」とランチャーを再び起動します。", pt: "Fecha Steam, Epic, Battle.net, EA, Ubisoft, GOG, Overwolf, Xbox e Game Bar e para os serviços deles. 'Desativar' inicia os lançadores de novo.", zh: "关闭 Steam、Epic、Battle.net、EA、Ubisoft、GOG、Overwolf、Xbox 和 Game Bar，并停止其服务。「禁用」会重新启动这些启动器。", es: "Cierra Steam, Epic, Battle.net, EA, Ubisoft, GOG, Overwolf, Xbox y Game Bar, y detiene sus servicios. «Deshabilitar» vuelve a abrir los lanzadores.", de: "Schließt Steam, Epic, Battle.net, EA, Ubisoft, GOG, Overwolf, Xbox und Game Bar und beendet deren Dienste. „Deaktivieren“ startet die Launcher wieder.", fr: "Ferme Steam, Epic, Battle.net, EA, Ubisoft, GOG, Overwolf, Xbox et Game Bar, et arrête leurs services. « Désactiver » relance les lanceurs.", tr: "Steam, Epic, Battle.net, EA, Ubisoft, GOG, Overwolf, Xbox ve Game Bar'ı kapatıp hizmetlerini durdurur. 'Devre dışı bırak' başlatıcıları geri açar.", tw: "關閉 Steam、Epic、Battle.net、EA、Ubisoft、GOG、Overwolf、Xbox 與 Game Bar，並停止其相關服務。點選「停用」會重新啟動這些啟動器。"),
            Id::MemNow => t!("Сбрасывает список standby (кэш файлов, который никто не держит), как ISLC. Помогает от рывков в играх, когда свободной памяти нет.", "Drops the standby list (cached file data nobody holds), like ISLC. Helps against stutter in games when no memory is free.", ja: "ISLC のように、スタンバイ リスト (誰も使っていないキャッシュ済みのファイル データ) を破棄します。空きメモリがないときのゲームのカクつきに効果があります。", pt: "Descarta a lista de espera (dados de arquivos em cache que ninguém usa), como o ISLC. Ajuda contra engasgos em jogos quando não há memória livre.", zh: "清空备用列表（无人持有的缓存文件数据），类似 ISLC。在没有可用内存时有助于缓解游戏卡顿。", es: "Vacía la lista en espera (datos de archivos en caché que nadie usa), como ISLC. Ayuda contra los tirones en juegos cuando no queda memoria libre.", de: "Leert die Standby-Liste (zwischengespeicherte Dateidaten, die niemand hält), wie ISLC. Hilft gegen Ruckeln in Spielen, wenn kein Speicher frei ist.", fr: "Vide la liste d’attente (données de fichiers en cache non utilisées), comme ISLC. Réduit les saccades dans les jeux lorsque la mémoire libre est épuisée.", tr: "ISLC gibi standby listesini (kimsenin kullanmadığı önbellek verisi) temizler. Boş bellek azaldığında oyun takılmalarını azaltabilir.", tw: "清空待命清單（無人持有的快取檔案資料），類似 ISLC。當可用記憶體不足時，有助於減少遊戲卡頓。"),
            Id::MemAuto => t!("Панель topbar каждые 10 с проверяет память и сбрасывает кэш, если свободно меньше 5% (не меньше 512 МБ), а кэш больше 1 ГБ; не чаще раза в минуту.", "The topbar checks memory every 10 s and drops the cache when less than 5% (at least 512 MB) is free and the cache holds over 1 GB; at most once a minute.", ja: "topbar は 10 秒ごとにメモリを確認し、空きが 5% (最低 512 MB) 未満でキャッシュが 1 GB を超えているときにキャッシュを破棄します。最大で 1 分に 1 回です。", pt: "A topbar verifica a memória a cada 10 s e descarta o cache quando há menos de 5% livre (no mínimo 512 MB) e o cache passa de 1 GB; no máximo uma vez por minuto.", zh: "topbar 每 10 秒检查一次内存，当可用内存低于 5%（至少 512 MB）且缓存超过 1 GB 时清理缓存；每分钟最多一次。", es: "La topbar revisa la memoria cada 10 s y vacía la caché cuando queda libre menos del 5% (al menos 512 MB) y la caché ocupa más de 1 GB; como mucho una vez por minuto.", de: "topbar prüft alle 10 s den Speicher und leert den Cache, wenn weniger als 5 % (mindestens 512 MB) frei sind und der Cache über 1 GB groß ist; höchstens einmal pro Minute.", fr: "La topbar vérifie la mémoire toutes les 10 s et vide le cache lorsqu’il reste moins de 5 % de mémoire libre (au moins 512 Mo) et que le cache dépasse 1 Go ; au maximum une fois par minute.", tr: "topbar belleği 10 saniyede bir kontrol eder; boş alan %5'in (en az 512 MB) altındaysa ve önbellek 1 GB'ı aşıyorsa en fazla dakikada bir temizler.", tw: "topbar 每 10 秒檢查一次記憶體，當可用記憶體低於 5%（至少 512 MB）且快取超過 1 GB 時自動清除快取；每分鐘最多執行一次。"),
            Id::Shell => t!("Меню «Пуск» Windows, виджеты и Связь с телефоном не запускаются (их заменяет topbar). Уведомления и ввод текста не трогаются.", "The Windows Start menu, widgets and Phone Link do not start (topbar replaces them). Notifications and text input are not touched.", ja: "Windows のスタート メニュー、ウィジェット、スマートフォン連携は起動しません (topbar が代わりを務めます)。通知とテキスト入力には影響しません。", pt: "O menu Iniciar do Windows, os widgets e o Phone Link não iniciam (a topbar os substitui). Notificações e entrada de texto não são afetadas.", zh: "Windows 开始菜单、小组件和手机连接不会启动（由 topbar 取代）。通知和文本输入不受影响。", es: "No se inician el menú Inicio de Windows, los widgets ni Vínculo móvil (la topbar los reemplaza). No se tocan las notificaciones ni la entrada de texto.", de: "Das Windows-Startmenü, Widgets und Phone Link starten nicht (topbar ersetzt sie). Benachrichtigungen und Texteingabe bleiben unberührt.", fr: "Le menu Démarrer de Windows, les widgets et Phone Link ne démarrent pas (la topbar les remplace). Les notifications et la saisie de texte ne sont pas affectées.", tr: "Windows Başlat menüsü, widget'lar ve Telefon Bağlantısı açılmaz (yerlerini topbar alır). Bildirimlere ve metin girişine dokunulmaz.", tw: "Windows 開始功能表、小工具與手機連結將不會啟動（由 topbar 取代）。通知與文字輸入不受影響。"),
            Id::Updaters => t!("Отключает службы и задачи обновления Adobe, Mozilla, Dropbox, CCleaner, Opera, Apple, Zoom, OneDrive; раз в неделю winget обновляет все программы. Браузеры обновляются сами, как раньше.", "Disables updater services and tasks of Adobe, Mozilla, Dropbox, CCleaner, Opera, Apple, Zoom, OneDrive; winget updates every app once a week. Browsers keep updating themselves.", ja: "Adobe、Mozilla、Dropbox、CCleaner、Opera、Apple、Zoom、OneDrive のアップデーター サービスとタスクを無効にし、winget がすべてのアプリを週に 1 回更新します。ブラウザーは引き続き自動更新されます。", pt: "Desativa os serviços e tarefas de atualização de Adobe, Mozilla, Dropbox, CCleaner, Opera, Apple, Zoom e OneDrive; o winget atualiza todos os apps uma vez por semana. Os navegadores continuam se atualizando sozinhos.", zh: "禁用 Adobe、Mozilla、Dropbox、CCleaner、Opera、Apple、Zoom、OneDrive 的更新服务和任务；winget 每周更新一次所有应用。浏览器会自行更新。", es: "Desactiva los servicios y tareas de actualización de Adobe, Mozilla, Dropbox, CCleaner, Opera, Apple, Zoom y OneDrive; winget actualiza todas las apps una vez por semana. Los navegadores siguen actualizándose solos.", de: "Deaktiviert Updater-Dienste und -Aufgaben von Adobe, Mozilla, Dropbox, CCleaner, Opera, Apple, Zoom und OneDrive; winget aktualisiert alle Apps einmal pro Woche. Browser aktualisieren sich weiterhin selbst.", fr: "Désactive les services et tâches de mise à jour d’Adobe, Mozilla, Dropbox, CCleaner, Opera, Apple, Zoom et OneDrive ; winget met à jour chaque application une fois par semaine. Les navigateurs continuent à se mettre à jour eux-mêmes.", tr: "Adobe, Mozilla, Dropbox, CCleaner, Opera, Apple, Zoom ve OneDrive güncelleme hizmetleri/görevleri kapatılır; winget haftada bir tüm uygulamaları günceller. Tarayıcılar kendini güncellemeye devam eder.", tw: "停用 Adobe、Mozilla、Dropbox、CCleaner、Opera、Apple、Zoom、OneDrive 的更新服務與排程工作；改由 winget 每週統一更新所有應用程式。瀏覽器仍會自行更新。"),
            Id::Defender => t!("Defender перестаёт проверять кэши cargo, rustup, npm, pip, NuGet, Gradle и библиотеки Steam/Epic, а также cargo.exe и rustc.exe. Сборка и загрузка игр быстрее, но эти папки не сканируются.", "Defender stops scanning the caches of cargo, rustup, npm, pip, NuGet, Gradle and the Steam/Epic libraries, and cargo.exe and rustc.exe. Builds and game loading get faster, but those folders are not scanned.", ja: "Defender は cargo、rustup、npm、pip、NuGet、Gradle、Steam/Epic ライブラリのキャッシュと、cargo.exe および rustc.exe のスキャンを停止します。ビルドとゲームの読み込みが速くなりますが、これらのフォルダーはスキャンされません。", pt: "O Defender deixa de verificar os caches de cargo, rustup, npm, pip, NuGet, Gradle e as bibliotecas do Steam/Epic, além de cargo.exe e rustc.exe. Compilações e carregamento de jogos ficam mais rápidos, mas essas pastas não são verificadas.", zh: "Defender 将不再扫描 cargo、rustup、npm、pip、NuGet、Gradle 的缓存以及 Steam/Epic 库，还有 cargo.exe 和 rustc.exe。编译和游戏加载会更快，但这些文件夹不会被扫描。", es: "Defender deja de analizar las cachés de cargo, rustup, npm, pip, NuGet y Gradle, las bibliotecas de Steam/Epic, y cargo.exe y rustc.exe. Las compilaciones y la carga de juegos se aceleran, pero esas carpetas no se analizan.", de: "Defender prüft die Caches von cargo, rustup, npm, pip, NuGet und Gradle sowie die Steam-/Epic-Bibliotheken und cargo.exe und rustc.exe nicht mehr. Builds und das Laden von Spielen werden schneller, aber diese Ordner werden nicht gescannt.", fr: "Defender cesse d’analyser les caches de cargo, rustup, npm, pip, NuGet et Gradle, les bibliothèques Steam/Epic, ainsi que cargo.exe et rustc.exe. Les compilations et le chargement des jeux sont plus rapides, mais ces dossiers ne sont plus analysés.", tr: "Defender; cargo, rustup, npm, pip, NuGet, Gradle önbelleklerini, Steam/Epic kitaplıklarını ve cargo.exe/rustc.exe dosyalarını taramaz. Derleme ve oyun açılışı hızlanabilir ama bu konumlar taranmaz.", tw: "Defender 將停止掃描 cargo、rustup、npm、pip、NuGet、Gradle 的快取、Steam/Epic 遊戲庫，以及 cargo.exe 與 rustc.exe。編譯與遊戲載入速度會更快，但這些資料夾將不會被掃描。"),
            Id::Ntfs => t!("NTFS не пишет время последнего доступа при каждом чтении и не создаёт короткие имена 8.3. Действует после перезагрузки.", "NTFS stops writing the last-access time on every read and creating 8.3 short names. Takes effect after a reboot.", ja: "NTFS は読み取りのたびに最終アクセス日時を書き込むことと、8.3 形式の短い名前の作成をやめます。再起動後に有効になります。", pt: "O NTFS para de gravar o horário do último acesso a cada leitura e de criar nomes curtos 8.3. Vale após reiniciar.", zh: "NTFS 不再在每次读取时写入最后访问时间，也不再创建 8.3 短名称。重启后生效。", es: "NTFS deja de escribir la hora del último acceso en cada lectura y de crear nombres cortos 8.3. Surte efecto tras reiniciar.", de: "NTFS schreibt bei jedem Lesen nicht mehr den Zeitstempel des letzten Zugriffs und erstellt keine 8.3-Kurznamen. Wirksam nach einem Neustart.", fr: "NTFS cesse d’écrire la date de dernier accès à chaque lecture et de créer des noms courts 8.3. La modification prend effet après redémarrage.", tr: "NTFS her okumada son erişim tarihini yazmayı ve 8.3 kısa adlarını oluşturmayı bırakır. Yeniden başlatınca uygulanır.", tw: "NTFS 將停止在每次讀取時寫入最後存取時間，也不再建立 8.3 短檔名。重新啟動後生效。"),
            Id::Dns => t!("Около 170 рекламных и следящих доменов ведут в никуда через файл hosts (домены Microsoft не трогаются).", "About 170 ad and tracker domains lead nowhere through the hosts file (Microsoft domains are left alone).", ja: "約 170 の広告・トラッカーのドメインを hosts ファイルで無効化します (Microsoft のドメインは対象外)。", pt: "Cerca de 170 domínios de anúncios e rastreadores não levam a lugar nenhum pelo arquivo hosts (domínios da Microsoft são preservados).", zh: "hosts 文件让约 170 个广告和跟踪域名无法访问（Microsoft 域名保持原样）。", es: "Unos 170 dominios de anuncios y rastreadores dejan de llevar a ninguna parte mediante el archivo hosts (los dominios de Microsoft no se tocan).", de: "Etwa 170 Werbe- und Tracker-Domains führen über die hosts-Datei ins Leere (Microsoft-Domains bleiben unberührt).", fr: "Environ 170 domaines publicitaires et de suivi sont redirigés vers nulle part via le fichier hosts (les domaines Microsoft ne sont pas concernés).", tr: "Yaklaşık 170 reklam/izleme alan adı hosts dosyasıyla engellenir (Microsoft alan adlarına dokunulmaz).", tw: "透過 hosts 檔案阻斷約 170 個廣告與追蹤網域（Microsoft 網域保留不動）。"),
            Id::Background => t!("Приложения Store не работают в фоне (закрытые не присылают уведомлений), Windows не раздаёт обновления другим компьютерам через ваш интернет, программы автозагрузки стартуют без задержки ~10 с.", "Store apps stay out of the background (closed ones send no notifications), Windows does not share updates with other PCs over your connection, startup apps start without the ~10 s delay.", ja: "ストア アプリをバックグラウンドで実行せず (閉じたアプリは通知を送りません)、Windows は回線経由で他の PC と更新を共有せず、スタートアップ アプリは約 10 秒の遅延なしで起動します。", pt: "Apps da Store ficam fora do segundo plano (os fechados não enviam notificações), o Windows não compartilha atualizações com outros PCs pela sua conexão e os apps de inicialização abrem sem o atraso de ~10 s.", zh: "商店应用不在后台运行（已关闭的应用不发送通知），Windows 不通过你的网络向其他电脑分享更新，启动应用不再延迟约 10 秒。", es: "Las apps de la Store no quedan en segundo plano (las cerradas no envían notificaciones), Windows no comparte actualizaciones con otros PC a través de tu conexión y las apps de inicio arrancan sin la espera de ~10 s.", de: "Store-Apps bleiben aus dem Hintergrund heraus (geschlossene senden keine Benachrichtigungen), Windows gibt Updates nicht über Ihre Verbindung an andere PCs weiter, Autostart-Apps starten ohne die Verzögerung von ca. 10 s.", fr: "Les applications du Store restent hors arrière-plan (les applications fermées n’envoient plus de notifications), Windows ne partage pas les mises à jour avec d’autres PC via votre connexion et les applications de démarrage se lancent sans délai d’environ 10 s.", tr: "Store uygulamaları arka planda çalışmaz (kapalıyken bildirim göndermez), Windows bağlantını başka bilgisayarlara güncelleme dağıtmak için kullanmaz, başlangıç uygulamaları yaklaşık 10 saniye beklemeden açılır.", tw: "Microsoft Store 應用程式不在背景執行（關閉後不傳送通知）、Windows 不透過您的網路向其他電腦分享更新，且開機啟動應用程式不再延遲約 10 秒。"),
            Id::Vbs => t!("Игры обычно на 5–10% быстрее, но защита ядра от вредоносных драйверов слабее (и Credential Guard, если он был). После перезагрузки. Не действует, если VBS закреплён в UEFI.", "Games are usually 5-10% faster, but the kernel is less protected from malicious drivers (and Credential Guard is off, if it was on). After a reboot. Has no effect when VBS is locked in UEFI.", ja: "ゲームは通常 5～10% 速くなりますが、悪意のあるドライバーからのカーネル保護は弱くなります (Credential Guard も無効)。再起動後に有効。UEFI で VBS がロックされている場合は効果がありません。", pt: "Jogos costumam ficar 5-10% mais rápidos, mas o kernel fica menos protegido contra drivers maliciosos (e o Credential Guard é desligado, se estava ativo). Após reiniciar. Sem efeito se o VBS estiver travado na UEFI.", zh: "游戏通常快 5-10%，但内核对恶意驱动的防护变弱（若启用了 Credential Guard 也会关闭）。重启后生效。若 VBS 在 UEFI 中锁定则无效。", es: "Los juegos suelen ir un 5-10 % más rápido, pero el kernel queda menos protegido frente a controladores maliciosos (y Credential Guard se desactiva, si estaba activo). Tras reiniciar. No tiene efecto si VBS está bloqueado en la UEFI.", de: "Spiele sind meist 5–10 % schneller, aber der Kernel ist weniger gegen schädliche Treiber geschützt (und Credential Guard ist aus, falls es an war). Nach einem Neustart. Ohne Wirkung, wenn VBS in UEFI gesperrt ist.", fr: "Les jeux sont généralement 5 à 10 % plus rapides, mais le noyau est moins protégé contre les pilotes malveillants (et Credential Guard est désactivé s’il était actif). Prend effet après redémarrage. Sans effet si VBS est verrouillé dans l’UEFI.", tr: "Oyunlar genelde %5-10 hızlanır; fakat çekirdek kötü amaçlı sürücülere karşı daha az korunur (açıksa Credential Guard da kapanır). Yeniden başlatınca uygulanır. VBS UEFI'de kilitliyse etkisi yoktur.", tw: "遊戲效能通常可提升 5–10%，但核心對惡意驅動程式的防護會降低（若原本有開啟 Credential Guard 也會一併關閉）。重新啟動後生效。若 UEFI 中已鎖定 VBS 則無效。"),
        }
    }
    fn debloat_group(self) -> Option<&'static str> {
        matches!(self, Id::Updaters | Id::Defender | Id::Ntfs | Id::Dns | Id::Background | Id::Vbs).then(|| self.key())
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum State {
    On,
    AlreadySet, // всё уже так настроено, но не нами: файла отмены нет, выключать нечего
    Off,
    Busy,
    Info(String),        // разовое действие: что сейчас
    Unavailable(String), // почему нельзя
}

static BUSY: Mutex<Vec<Id>> = Mutex::new(vec![]);
static DONE: Mutex<Vec<String>> = Mutex::new(vec![]);

pub fn take_done() -> Vec<String> {
    std::mem::take(&mut *DONE.lock().unwrap())
}

fn program_files() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()))
}

fn program_data() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into()))
}

fn topbar_installed() -> bool {
    program_files().join(r"topbar\topbar.exe").is_file()
}

/// debloat.exe: установленный плагин или копия рядом с диспетчером (её кладёт установщик).
fn debloat_exe() -> Option<PathBuf> {
    let near = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("debloat.exe")));
    [Some(program_files().join(r"debloat\debloat.exe")), near].into_iter().flatten().find(|p| p.is_file())
}

fn debloat_applied(group: &str) -> bool {
    program_data().join("winrust-debloat").join(format!("undo-{group}.txt")).is_file()
}

pub fn state(id: Id, is_admin: bool) -> State {
    if BUSY.lock().unwrap().contains(&id) {
        return State::Busy;
    }
    if !is_admin {
        return State::Unavailable(t!("нужен администратор", "administrator needed", ja: "管理者権限が必要です", pt: "requer administrador", zh: "需要管理员权限", es: "se necesita administrador", de: "Administrator erforderlich", fr: "droits d’administrateur requis", tr: "yönetici izni gerekiyor", tw: "需要系統管理員權限").into());
    }
    let on = |b: bool| if b { State::On } else { State::Off };
    match id {
        Id::Game | Id::Work => on(active_profile() == Some(id)),
        Id::MemNow => match winrust_common::mem::lists() {
            Some(l) => State::Info(tf!("свободно {}, кэш {}", "free {}, cache {}", ja: "空き {}、キャッシュ {}", pt: "livre {}, cache {}", zh: "可用 {}，缓存 {}", es: "libre {}, caché {}", de: "frei {}, Cache {}", fr: "libre {}, cache {}", tr: "boş {}, önbellek {}", tw: "可用 {}，快取 {}", crate::ui::fmt_mem(l.free), crate::ui::fmt_mem(l.standby))),
            None => State::Unavailable(t!("нет права SeProfileSingleProcess", "no SeProfileSingleProcess right", ja: "SeProfileSingleProcess 権限がありません", pt: "sem o direito SeProfileSingleProcess", zh: "缺少 SeProfileSingleProcess 权限", es: "falta el privilegio SeProfileSingleProcess", de: "Recht SeProfileSingleProcess fehlt", fr: "droit SeProfileSingleProcess manquant", tr: "SeProfileSingleProcess yetkisi yok", tw: "缺少 SeProfileSingleProcess 權限").into()),
        },
        Id::MemAuto if !topbar_installed() => State::Unavailable(t!("нужна панель topbar", "needs the topbar", ja: "topbar が必要です", pt: "requer a topbar", zh: "需要 topbar", es: "necesita la topbar", de: "erfordert topbar", fr: "nécessite la topbar", tr: "topbar gerekiyor", tw: "需要 topbar").into()),
        Id::MemAuto => on(winrust_common::mem::auto_on()),
        Id::Shell if !topbar_installed() => State::Unavailable(t!("нужна панель topbar (без неё не будет меню «Пуск»)", "needs the topbar (no Start menu without it)", ja: "topbar が必要です (なければスタート メニューがありません)", pt: "requer a topbar (sem ela não há menu Iniciar)", zh: "需要 topbar（没有它就没有开始菜单）", es: "necesita la topbar (sin ella no hay menú Inicio)", de: "erfordert topbar (ohne sie gibt es kein Startmenü)", fr: "nécessite la topbar (sans elle, le menu Démarrer est indisponible)", tr: "topbar gerekiyor (onsuz Başlat menüsü yok)", tw: "需要 topbar（否則將沒有開始功能表）").into()),
        Id::Shell => on(shell_blocked()),
        // still "on" while an undo file exists, so that it can be turned off
        Id::Defender if !debloat_applied("defender") && !winrust_common::svc::exists("WinDefend") => State::Unavailable(t!("Microsoft Defender не установлен", "Microsoft Defender is not installed", ja: "Microsoft Defender がインストールされていません", pt: "o Microsoft Defender não está instalado", zh: "未安装 Microsoft Defender", es: "Microsoft Defender no está instalado", de: "Microsoft Defender ist nicht installiert", fr: "Microsoft Defender n’est pas installé", tr: "Microsoft Defender yüklü değil", tw: "未安裝 Microsoft Defender").into()),
        _ => match (id.debloat_group(), debloat_exe()) {
            (Some(g), Some(_)) if !debloat_applied(g) && winrust_common::tweaks::already_set(g) => State::AlreadySet,
            (Some(g), Some(_)) => on(debloat_applied(g)),
            _ => State::Unavailable(t!("нет debloat.exe (переустановите диспетчер задач)", "no debloat.exe (reinstall the task manager)", ja: "debloat.exe がありません (タスク マネージャーを再インストールしてください)", pt: "sem debloat.exe (reinstale o gerenciador de tarefas)", zh: "找不到 debloat.exe（请重新安装任务管理器）", es: "falta debloat.exe (reinstala el administrador de tareas)", de: "debloat.exe fehlt (Task-Manager neu installieren)", fr: "debloat.exe introuvable (réinstallez le Gestionnaire des tâches)", tr: "debloat.exe yok (Görev Yöneticisi'ni yeniden yükle)", tw: "找不到 debloat.exe（請重新安裝工作管理員）").into()),
        },
    }
}

/// Запускает включение/выключение в фоне. Err — сразу понятно, что нельзя (текст для подсказки).
pub fn start(id: Id, on: bool, donors: Vec<u32>) -> Result<(), String> {
    match state(id, true) {
        State::Busy => return Err(t!("уже выполняется", "already running", ja: "すでに実行中", pt: "já em execução", zh: "已在运行", es: "ya está en marcha", de: "läuft bereits", fr: "déjà en cours d’exécution", tr: "zaten çalışıyor", tw: "已在執行中").into()),
        State::Unavailable(why) => return Err(why),
        State::AlreadySet => return Err(t!("уже настроено не здесь: менять и отменять нечего", "already set, but not from here: nothing to change or undo", ja: "ここ以外ですでに設定済みです: 変更や取り消しは不要です", pt: "já definido, mas não por aqui: nada a alterar ou desfazer", zh: "已在别处设置：没有可更改或撤销的内容", es: "ya establecido, pero no desde aquí: nada que cambiar ni deshacer", de: "bereits gesetzt, aber nicht von hier: nichts zu ändern oder rückgängig zu machen", fr: "déjà configuré, mais pas depuis ici : rien à modifier ni à annuler", tr: "zaten ayarlı, ancak buradan değil: değiştirilecek veya geri alınacak bir şey yok", tw: "已在別處設定：沒有可變更或還原的內容").into()),
        _ => {}
    }
    if id == Id::MemNow && !on {
        return Err(t!("это разовое действие: выключать нечего", "a one-time action: nothing to disable", ja: "一度きりの操作です: 無効にするものはありません", pt: "uma ação única: nada a desativar", zh: "一次性操作：没有可禁用的项目", es: "es una acción única: no hay nada que deshabilitar", de: "eine einmalige Aktion: nichts zu deaktivieren", fr: "action ponctuelle : rien à désactiver", tr: "tek seferlik işlem: devre dışı bırakılacak bir şey yok", tw: "一次性動作：無可停用的項目").into());
    }
    BUSY.lock().unwrap().push(id);
    std::thread::spawn(move || {
        let r = run(id, on, &donors);
        BUSY.lock().unwrap().retain(|&x| x != id);
        let head = id.title();
        DONE.lock().unwrap().push(match r {
            Ok(msg) => format!("{head}: {msg}"),
            Err(e) => tf!("{head}: ошибка — {e}", "{head}: error - {e}", ja: "{head}: エラー - {e}", pt: "{head}: erro - {e}", zh: "{head}：错误——{e}", es: "{head}: error: {e}", de: "{head}: Fehler - {e}", fr: "{head} : erreur — {e}", tr: "{head}: hata - {e}", tw: "{head}：錯誤——{e}"),
        });
    });
    Ok(())
}

fn run(id: Id, on: bool, donors: &[u32]) -> Result<String, String> {
    match id {
        Id::Game | Id::Work if on => profile_on(id, donors),
        Id::Game | Id::Work => profile_off(donors),
        Id::MemNow => {
            let before = winrust_common::mem::lists();
            winrust_common::mem::purge_standby().map_err(|st| tf!("NTSTATUS 0x{:08X}", "NTSTATUS 0x{:08X}", ja: "NTSTATUS 0x{:08X}", pt: "NTSTATUS 0x{:08X}", zh: "NTSTATUS 0x{:08X}", fr: "NTSTATUS 0x{ :08X}", tw: "NTSTATUS 0x{:08X}", st as u32))?;
            let freed = match (before, winrust_common::mem::lists()) {
                (Some(a), Some(b)) => b.free.saturating_sub(a.free),
                _ => 0,
            };
            Ok(tf!("освобождено {}", "{} freed", ja: "{} 解放", pt: "{} liberados", zh: "已释放 {}", es: "{} liberados", de: "{} freigegeben", fr: "{} libérés", tr: "{} boşaltıldı", tw: "已釋放 {}", crate::ui::fmt_mem(freed)))
        }
        Id::MemAuto => {
            let f = winrust_common::mem::auto_file().ok_or("ProgramData?")?;
            if on {
                fs::create_dir_all(f.parent().unwrap()).and_then(|_| fs::write(&f, "1")).map_err(|e| e.to_string())?;
                Ok(t!("включено (работает, пока запущена панель)", "on (works while the bar runs)", ja: "オン (バーの実行中に動作)", pt: "ligado (funciona enquanto a barra estiver em execução)", zh: "开（仅在 topbar 运行时有效）", es: "activado (funciona mientras la barra esté en marcha)", de: "an (wirkt, solange die Leiste läuft)", fr: "activé (fonctionne tant que la barre est active)", tr: "açık (çubuk çalışırken etkili)", tw: "開啟（於 topbar 執行期間生效）").into())
            } else {
                let _ = fs::remove_file(&f);
                Ok(t!("выключено", "off", ja: "オフ", pt: "desligado", zh: "关", es: "desactivado", de: "aus", fr: "désactivé", tr: "kapalı", tw: "關閉").into())
            }
        }
        Id::Shell => shell_set(on),
        _ => {
            let exe = debloat_exe().ok_or("debloat.exe")?;
            let g = id.debloat_group().unwrap();
            let o = Command::new(&exe).args([if on { "--apply" } else { "--undo" }, g]).creation_flags(0x0800_0000).output().map_err(|e| e.to_string())?;
            if o.status.success() {
                Ok(if on { t!("включено", "on", ja: "オン", pt: "ligado", zh: "开", es: "activado", de: "an", fr: "activé", tr: "açık", tw: "開啟") } else { t!("возвращено как было", "restored", ja: "復元しました", pt: "restaurado", zh: "已恢复", es: "restaurado", de: "wiederhergestellt", fr: "restauré", tr: "geri yüklendi", tw: "已還原") }.into())
            } else {
                let err = String::from_utf8_lossy(&o.stderr);
                Err(err.lines().last().unwrap_or("debloat").to_string())
            }
        }
    }
}

/// Возвращает всё включённое здесь (удаление диспетчера). Синхронно; список ошибок.
pub fn undo_all() -> Vec<String> {
    let mut errs = vec![];
    for id in ALL {
        let applied = match id {
            Id::Game => active_profile().is_some(),
            Id::Work | Id::MemNow => false, // один файл профиля на оба; очистка — разовое действие
            Id::MemAuto => winrust_common::mem::auto_on(),
            Id::Shell => SHELL_EXES.iter().any(|e| debugger(e).is_some_and(|d| ours(&d))),
            _ => id.debloat_group().is_some_and(debloat_applied),
        };
        if applied {
            if let Err(e) = run(id, false, &[]) {
                errs.push(format!("{}: {e}", id.title()));
            }
        }
    }
    errs
}

// ---------- профили ----------

/// (имя процесса, аргументы для запуска обратно; None — не запускать: помощник или пакетное приложение, оно встанет само)
type ProcSpec = (&'static str, Option<&'static str>);

const GAME_SVCS: &[&str] = &["wuauserv", "BITS", "DoSvc", "UsoSvc", "Spooler", "WSearch", "DiagTrack", "MapsBroker", "WerSvc"];
const GAME_PROCS: &[ProcSpec] = &[
    ("onedrive.exe", Some("/background")),
    ("teams.exe", None),
    ("ms-teams.exe", None),
    ("dropbox.exe", Some("/systemstartup")),
    ("googledrivefs.exe", Some("")),
    ("phoneexperiencehost.exe", None),
    ("widgets.exe", None),
    ("adobecollabsync.exe", None),
    ("creative cloud.exe", None),
];
const WORK_SVCS: &[&str] = &["Steam Client Service", "XblAuthManager", "XblGameSave", "XboxNetApiSvc", "EABackgroundService", "EpicOnlineServices"];
const WORK_PROCS: &[ProcSpec] = &[
    ("steam.exe", Some("-silent")),
    ("steamwebhelper.exe", None),
    ("epicgameslauncher.exe", Some("-silent")),
    ("epicwebhelper.exe", None),
    ("battle.net.exe", Some("")),
    ("eadesktop.exe", Some("")),
    ("upc.exe", Some("")),
    ("galaxyclient.exe", Some("")),
    ("overwolf.exe", None),
    ("xboxpcapp.exe", None),
    ("gamebar.exe", None),
    ("gamebarftserver.exe", None),
];

fn profile_file() -> PathBuf {
    program_data().join(r"WinRust\profile.txt")
}

/// Файл профиля: первая строка game/work, дальше `svc|<имя>` (остановлено нами) и `run|<команда>` (закрыто нами).
pub fn parse_profile(text: &str) -> Option<(Id, Vec<String>, Vec<String>)> {
    let mut lines = text.lines();
    let id = match lines.next()?.trim() {
        "game" => Id::Game,
        "work" => Id::Work,
        _ => return None,
    };
    let (mut svcs, mut runs) = (vec![], vec![]);
    for l in lines {
        if let Some(s) = l.strip_prefix("svc|") {
            svcs.push(s.to_string());
        } else if let Some(r) = l.strip_prefix("run|") {
            runs.push(r.to_string());
        }
    }
    Some((id, svcs, runs))
}

fn profile_text(id: Id, svcs: &[&str], runs: &[String]) -> String {
    let mut text = format!("{}\n", id.key());
    for s in svcs {
        text += &format!("svc|{s}\n");
    }
    for r in runs {
        text += &format!("run|{r}\n");
    }
    text
}

/// profile.txt лежит в ProgramData, где файл может создать любой, а мы по нему запускаем службы и программы от админа:
/// верим только файлу, которым владеет администратор или SYSTEM (так создаёт его повышенный диспетчер).
fn admin_owned(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT}, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, WinBuiltinAdministratorsSid, WinLocalSystemSid},
    };
    let p: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let (mut owner, mut sd): (PSID, PSECURITY_DESCRIPTOR) = (null_mut(), null_mut());
    if unsafe { GetNamedSecurityInfoW(p.as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner, null_mut(), null_mut(), null_mut(), &mut sd) } != 0 {
        return false;
    }
    let ok = unsafe { IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0 || IsWellKnownSid(owner, WinLocalSystemSid) != 0 };
    unsafe { LocalFree(sd) };
    ok
}

fn read_profile() -> Option<(Id, Vec<String>, Vec<String>)> {
    let f = profile_file();
    if !admin_owned(&f) {
        return None;
    }
    fs::read_to_string(f).ok().and_then(|t| parse_profile(&t))
}

fn write_profile(text: &str) -> Result<(), String> {
    let f = profile_file();
    // чужой файл перезаписывать нельзя: владелец остался бы прежним
    if f.exists() && !admin_owned(&f) {
        fs::remove_file(&f).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(f.parent().unwrap()).and_then(|_| fs::write(&f, text)).map_err(|e| e.to_string())
}

fn active_profile() -> Option<Id> {
    read_profile().map(|p| p.0)
}

/// Все процессы: (PID, имя в нижнем регистре, путь к exe).
fn processes() -> Vec<(u32, String, Option<String>)> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(mut s) = System::new() else { return vec![] };
    s.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_exe(UpdateKind::Always));
    s.processes().iter().map(|(pid, p)| (pid.as_u32(), p.name().to_string_lossy().to_lowercase(), p.exe().map(|e| e.display().to_string()))).collect()
}

fn profile_on(id: Id, donors: &[u32]) -> Result<String, String> {
    if active_profile().is_some() {
        profile_off(donors)?;
    }
    let (svcs, procs) = if id == Id::Game { (GAME_SVCS, GAME_PROCS) } else { (WORK_SVCS, WORK_PROCS) };
    let running: Vec<String> = sys::services().into_iter().filter(|s| s.running).map(|s| s.name).collect();
    let svcs: Vec<&str> = svcs.iter().copied().filter(|s| running.iter().any(|r| r.eq_ignore_ascii_case(s))).collect();
    // (pid, команда для запуска обратно)
    let targets: Vec<(u32, Option<String>)> = processes()
        .into_iter()
        .filter_map(|(pid, name, exe)| {
            let (_, again) = procs.iter().find(|p| p.0 == name)?;
            let cmd = again.zip(exe).map(|(args, exe)| if args.is_empty() { format!("\"{exe}\"") } else { format!("\"{exe}\" {args}") });
            Some((pid, cmd))
        })
        .collect();
    let add = |runs: &mut Vec<String>, cmd: &String| {
        if !runs.contains(cmd) {
            runs.push(cmd.clone());
        }
    };
    // файл отмены — до изменений: не записался (или нас прервали), значит, ничего не тронуто без следа
    let mut runs: Vec<String> = vec![];
    targets.iter().filter_map(|t| t.1.as_ref()).for_each(|c| add(&mut runs, c));
    write_profile(&profile_text(id, &svcs, &runs))?;
    let stopped: Vec<&str> = svcs.into_iter().filter(|s| sys::service_ctl(s, false).is_ok()).collect();
    let mut closed = 0;
    runs.clear();
    for (pid, cmd) in &targets {
        if sys::kill(*pid) {
            closed += 1;
            if let Some(c) = cmd {
                add(&mut runs, c);
            }
        }
    }
    write_profile(&profile_text(id, &stopped, &runs))?;
    let stopped = stopped.len();
    Ok(tf!("остановлено служб: {stopped}, закрыто процессов: {closed}", "{stopped} services stopped, {closed} processes closed", ja: "{stopped} 個のサービスを停止、{closed} 個のプロセスを終了しました", pt: "{stopped} serviços parados, {closed} processos fechados", zh: "已停止 {stopped} 个服务，关闭 {closed} 个进程", es: "{stopped} servicios detenidos, {closed} procesos cerrados", de: "{stopped} Dienste beendet, {closed} Prozesse geschlossen", fr: "{stopped} services arrêtés, {closed} processus fermés", tr: "{stopped} hizmet durduruldu, {closed} işlem kapatıldı", tw: "已停止 {stopped} 項服務，關閉 {closed} 個處理程序"))
}

fn profile_off(donors: &[u32]) -> Result<String, String> {
    let f = profile_file();
    let Some((_, svcs, runs)) = read_profile() else {
        return Ok(t!("профиль не был включён", "no profile was on", ja: "オンのプロファイルはありませんでした", pt: "nenhum perfil estava ligado", zh: "当时没有启用任何配置", es: "no había ningún perfil activo", de: "kein Profil war aktiv", fr: "aucun profil n’était activé", tr: "açık profil yoktu", tw: "目前未啟用任何設定檔").into());
    };
    let started = svcs.iter().filter(|s| sys::service_ctl(s, true).is_ok()).count();
    let mut launched = 0;
    for r in &runs {
        if sys::run_unelevated(donors, r) {
            launched += 1;
        } else if let Some(exe) = r.strip_prefix('"').and_then(|x| x.split('"').next()) {
            // без донора: программа запускается с обычными правами, но без аргументов
            launched += winrust_common::launch::program(exe) as usize;
        }
    }
    fs::remove_file(&f).map_err(|e| e.to_string())?;
    Ok(tf!("запущено служб: {started}, программ: {launched}", "{started} services and {launched} programs started again", ja: "{started} 個のサービスと {launched} 個のプログラムを再び起動しました", pt: "{started} serviços e {launched} programas iniciados de novo", zh: "已重新启动 {started} 个服务和 {launched} 个程序", es: "{started} servicios y {launched} programas iniciados de nuevo", de: "{started} Dienste und {launched} Programme wieder gestartet", fr: "{started} services et {launched} programmes redémarrés", tr: "{started} hizmet ve {launched} program yeniden başlatıldı", tw: "已重新啟動 {started} 項服務與 {launched} 個程式"))
}

// ---------- процессы оболочки ----------

const SHELL_EXES: [&str; 4] = ["StartMenuExperienceHost.exe", "Widgets.exe", "WidgetService.exe", "PhoneExperienceHost.exe"];
const IFEO: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";

/// Вместо процесса Windows запускает systray.exe: он ничего не показывает и сразу завершается.
fn noop_debugger() -> String {
    format!(r"{}\System32\systray.exe", std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()))
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn debugger(exe: &str) -> Option<String> {
    let mut k: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, w(&format!(r"{IFEO}\{exe}")).as_ptr(), 0, KEY_READ, &mut k) } != 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let mut ty = 0u32;
    let rc = unsafe { RegQueryValueExW(k, w("Debugger").as_ptr(), null_mut(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut len) };
    unsafe { RegCloseKey(k) };
    (rc == 0 && ty == REG_SZ).then(|| String::from_utf16_lossy(&buf[..len as usize / 2]).trim_end_matches('\0').to_string())
}

fn ours(v: &str) -> bool {
    v.to_lowercase().ends_with(r"\system32\systray.exe")
}

fn shell_blocked() -> bool {
    SHELL_EXES.iter().all(|e| debugger(e).is_some_and(|d| ours(&d)))
}

fn shell_set(on: bool) -> Result<String, String> {
    let mut n = 0;
    for exe in SHELL_EXES {
        let key = w(&format!(r"{IFEO}\{exe}"));
        let cur = debugger(exe);
        let rc = if on {
            if cur.as_deref().is_some_and(|d| !ours(d)) {
                continue; // чужой Debugger (отладчик, другая программа): не наш
            }
            let v = w(&noop_debugger());
            let rc = unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), w("Debugger").as_ptr(), REG_SZ, v.as_ptr() as *const _, (v.len() * 2) as u32) };
            processes().iter().filter(|p| p.1.eq_ignore_ascii_case(exe)).for_each(|p| { sys::kill(p.0); });
            rc
        } else if cur.as_deref().is_some_and(ours) {
            unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), w("Debugger").as_ptr()) }
        } else {
            continue;
        };
        if rc != 0 {
            return Err(tf!("{exe}: ошибка реестра {rc}", "{exe}: registry error {rc}", ja: "{exe}: レジストリ エラー {rc}", pt: "{exe}: erro de registro {rc}", zh: "{exe}：注册表错误 {rc}", es: "{exe}: error del registro {rc}", de: "{exe}: Registrierungsfehler {rc}", fr: "{exe} : erreur de registre {rc}", tr: "{exe}: kayıt defteri hatası {rc}", tw: "{exe}：登錄檔錯誤 {rc}"));
        }
        n += 1;
    }
    Ok(if on { tf!("заблокировано процессов: {n}", "{n} processes blocked", ja: "{n} 個のプロセスをブロックしました", pt: "{n} processos bloqueados", zh: "已阻止 {n} 个进程", es: "{n} procesos bloqueados", de: "{n} Prozesse blockiert", fr: "{n} processus bloqués", tr: "{n} işlem engellendi", tw: "已封鎖 {n} 個處理程序") } else { tf!("разблокировано процессов: {n}", "{n} processes unblocked", ja: "{n} 個のプロセスのブロックを解除しました", pt: "{n} processos desbloqueados", zh: "已解除阻止 {n} 个进程", es: "{n} procesos desbloqueados", de: "{n} Prozesse freigegeben", fr: "{n} processus débloqués", tr: "{n} işlemin engeli kaldırıldı", tw: "已解除封鎖 {n} 個處理程序") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_file_round_trip() {
        let t = "game\nsvc|wuauserv\nrun|\"C:\\Users\\a\\OneDrive.exe\" /background\nsvc|BITS\n";
        let (id, svcs, runs) = parse_profile(t).unwrap();
        assert_eq!(id, Id::Game);
        assert_eq!(svcs, ["wuauserv", "BITS"]);
        assert_eq!(runs, ["\"C:\\Users\\a\\OneDrive.exe\" /background"]);
        assert_eq!(parse_profile("junk\n"), None);
        assert_eq!(parse_profile(""), None);
        let written = profile_text(Id::Work, &["BITS"], &["\"a.exe\"".into()]);
        assert_eq!(parse_profile(&written), Some((Id::Work, vec!["BITS".into()], vec!["\"a.exe\"".into()])));
        assert!(!admin_owned(Path::new(r"C:\no such file")));
    }

    #[test]
    fn keys_round_trip_and_lists_are_lower_case() {
        for id in ALL {
            assert_eq!(Id::from_key(id.key()), Some(id));
            assert!(!id.title().is_empty() && !id.desc().is_empty());
        }
        for (p, _) in GAME_PROCS.iter().chain(WORK_PROCS) {
            assert_eq!(*p, p.to_lowercase(), "имена процессов сравниваются в нижнем регистре");
        }
        assert!(ours(r"C:\WINDOWS\System32\systray.exe") && !ours("cmd.exe /c exit"));
    }

    #[test]
    fn needs_admin_without_it() {
        assert!(matches!(state(Id::Game, false), State::Unavailable(_)));
    }
}
