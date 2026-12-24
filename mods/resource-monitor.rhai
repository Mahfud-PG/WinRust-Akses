// name: Resource monitor
// author: YoungerHy
// description: Shows CPU and memory usage on the taskbar and flags heavy load
// permissions: system

// Heavy-load threshold in percent. Users can change it from the mod's settings
// without touching the code.
let hot = setting("warning_percent", 85);

widget "Resource monitor" 5.sec {
    let c = cpu();
    let m = ram();
    let text = `CPU ${c}% · 内存 ${m}%`;
    if c >= hot || m >= hot {
        text += " !"
    }
    text
}
