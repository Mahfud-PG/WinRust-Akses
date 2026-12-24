# Native desktop compatibility mode

`rs-shell --overlay` can keep the Windows Explorer desktop while running the
WinRust taskbar and tools. This is an opt-in alternative for wallpaper engines
and desktop organisers that need Explorer's desktop window hierarchy.

Setting `ReplaceExplorer=0` alone still starts the WinRust desktop over Explorer.
The new `NativeDesktop` setting suppresses both its initial launch and its
watchdog restart, and prevents the overlay from ending Explorer or starting the
replacement shell runtime. Desktop icons and context menus belong to Windows in
this mode. WinRust's file manager and other installed tools remain available.

## Enable

With a build containing this change installed, run as the desktop user:

```powershell
New-Item 'HKCU:\Software\rs-shell' -Force | Out-Null
New-ItemProperty 'HKCU:\Software\rs-shell' -Name NativeDesktop -PropertyType DWord -Value 1 -Force
```

Save your work, sign out, and sign back in. This gives Explorer and Windows input
services a normal session startup; changing this value does not transfer a
running desktop between shells. The overlay still uses its existing logon task.
`NativeDesktop=1` takes precedence over `ReplaceExplorer=1` without changing that
saved preference. The normal desktop is kept alive if Explorer exits; the
WinRust taskbar remains supervised by the overlay as before.

## Disable

```powershell
Remove-ItemProperty 'HKCU:\Software\rs-shell' -Name NativeDesktop -ErrorAction SilentlyContinue
```

Save your work and sign out and back in again. The existing `ReplaceExplorer`
preference applies again. `rs-shell --dry-run` prints the selected desktop policy.

## Validation and limits

Tested locally on Windows 10 22H2 with a primary 2560x1440 monitor and a 1920x1080
monitor to its left, Wallpaper Engine, and Tencent DeskGo. The user confirmed
that animated wallpapers returned and desktop context menus became the Windows
menus. Window inspection found two Wallpaper Engine render windows attached to
Explorer's WorkerW and no WinRust desktop process; DeskGo's desktop rectangle
also matched the negative origin of the virtual screen.

This mode uses Explorer instead of implementing every third-party desktop API
in rust-explorer. It does not repair rust-explorer's live-wallpaper hosting.
An IME candidate-window failure and Settings activation error were reported in
the same session after a live shell hand-off. A clean sign-in and IME regression
testing are still required; wallpaper recovery is not evidence that all shell
experiences work. No IME preferences are changed by this patch.
