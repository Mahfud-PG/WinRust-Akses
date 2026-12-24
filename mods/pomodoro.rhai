// name: Pomodoro timer
// author: Resolutefemi
// description: Focus and break timer widget on the top bar with start/pause/reset commands
// permissions:

let focus_mins = setting("focus_minutes", 25);

command "Pomodoro: Start" {
    if load("running", false) { return }
    let rem = load("remaining", focus_mins * 60);
    if rem <= 0 { rem = focus_mins * 60 }
    save("remaining", rem);
    save("running", true);
}

command "Pomodoro: Pause" {
    save("running", false);
}

command "Pomodoro: Reset" {
    save("running", false);
    save("remaining", focus_mins * 60);
}

every 1.sec {
    if !load("running", false) { return }
    let rem = load("remaining", focus_mins * 60) - 1;
    if rem <= 0 {
        save("running", false);
        save("remaining", 0);
        say("Pomodoro", "Focus session complete! Take a break.");
    } else {
        save("remaining", rem);
    }
}

widget "Pomodoro" 1.sec {
    let rem = load("remaining", focus_mins * 60);
    let m = rem / 60;
    let s = rem % 60;
    let mm = if m < 10 { `0${m}` } else { `${m}` };
    let ss = if s < 10 { `0${s}` } else { `${s}` };
    let icon = if load("running", false) { "🍅" } else { "⏸" };
    `${icon} ${mm}:${ss}`
}
