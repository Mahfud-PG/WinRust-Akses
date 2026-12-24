# QA checklist

## Every PR that changes the interface

- [ ] `scripts\check.ps1` passes.
- [ ] `powershell -ExecutionPolicy Bypass -File scripts\shot-all.ps1`, then look through `target\shots` (light and dark).
- [ ] Screenshots of the changed places are in the PR. `topbar`, `rs`, `wiztree` and the installer are not in `shot-all.ps1`: take them by hand. So is any window it reports as NOT captured (`rust-settings` came out black when this was written, cause unknown).
- [ ] Someone other than the author has looked at them.

## Before a release

In a Windows 11 virtual machine. Make a checkpoint first and return to it afterwards.

For each plugin in the release:

- [ ] Install it. No `ERROR` in `%ProgramData%\plugin-launcher\install.log`.
- [ ] Its main job works.
- [ ] Switch the theme light → dark → light **while its windows are open**: icons, buttons and text stay correct.
- [ ] Display scale 100%, 150%, 200%: nothing is cut off or overlaps.
- [ ] Restart Windows: it starts again.
- [ ] Uninstall it: Windows is as before (taskbar, search, Explorer, shortcuts).

Also:

- [ ] Update from the previous release to this build.

On real hardware (a VM cannot show these): touchpad gestures, two monitors, sleep and wake.

## Bug report

Windows version, WinRust version, display scale, theme, steps, expected, actual, screenshot.
