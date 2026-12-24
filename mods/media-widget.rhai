// name: Media controller
// author: Resolutefemi
// description: Media playback hotkeys and quick commands for play/pause, next, previous, and mute
// permissions: system

command "Media: Play / Pause" { play_pause() }
command "Media: Next Track" { next_track() }
command "Media: Previous Track" { previous_track() }
command "Media: Mute" { mute() }

hotkey "Ctrl+Alt+Space" { play_pause() }
hotkey "Ctrl+Alt+Right" { next_track() }
hotkey "Ctrl+Alt+Left" { previous_track() }
