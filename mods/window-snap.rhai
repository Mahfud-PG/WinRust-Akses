// name: Window snapper
// author: Resolutefemi
// description: Global hotkeys to snap the active window left, right, or full screen
// permissions: windows

hotkey "Win+Alt+Left" {
    active().snap("left");
}

hotkey "Win+Alt+Right" {
    active().snap("right");
}

hotkey "Win+Alt+Up" {
    active().snap("full");
}
