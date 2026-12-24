# Architecture

WinRust is one installer (`plugin-launcher.exe`, shipped as `WinRust.exe`) and a set of independent programs ("plugins") that replace
parts of Windows. Each program is its own exe; none of them links to another. They talk through files, named pipes and the registry.

## Pieces

| Piece | Where | Role |
|---|---|---|
| Installer | `src/` | Window (`ui.rs`), command line (`cli.rs`), self update (`update/`), the `PLUGINS` table (`main.rs`). Needs admin. |
| Install code | `src/install/` | Per plugin: what it changes in Windows and how that is undone. See `src/install/AGENTS.md`. |
| Shared crate | `common/` | `winrust-common`: translations, style, registry, services, MFT, change journal format. See `common/AGENTS.md`. |
| Programs | `plugins/*`, `ReShell/` | The exes that run on the user's machine. |
| Glass UI | `vendor/rust-glass` | Renderer for the macOS-style look (used by topbar and oxid-settings). Own project, not in the workspace. |
| Signing tool | `tools/winrust-sign` | Signs the update manifest and checks it. |
| Mods | `mods/` | Scripts for rust-search (`.rhai`, `.txt`) plus the signed list of reviewed ones. |

## The plugins

| Plugin (`PLUGINS` name) | Exe | What it is |
|---|---|---|
| `rust-search` | `rs.exe`, `rs-launcher.exe` | NTFS file search service (reads the MFT, follows the USN journal, answers over a named pipe) and the Alt+Space launcher. Own project: `plugins/rust-search/AGENTS.md`. |
| `rtaskmgr-win32` | `Task manager.exe` | Task manager; installed as an IFEO Debugger for `taskmgr.exe`. Ships `rs-du.exe` next to it. |
| `topbar` | `topbar.exe`, `reshell.exe` | The taskbar replacement and its hotkey helper. `plugins/topbar/AGENTS.md`. |
| `rust-explorer` | `rust-explorer.exe`, `rs-shell.exe` | File manager, desktop and shell replacement. `plugins/rust-explorer/AGENTS.md`. |
| `rust-explorer-app` | `rust-explorer.exe` | The same file manager without replacing Explorer. |
| `wiztree` | `wiztree.exe` | Disk usage treemap from the MFT (`common::mft`). |
| `photoview` | `photoview.exe` | Image viewer (WIC). |
| `rust-settings` | `rust-settings.exe`, `rs-wallpaper.exe` | Settings app. `plugins/rust-settings/AGENTS.md`. `rs-wallpaper.exe` plays video wallpapers behind the desktop icons; the two talk through `%APPDATA%\WinRust\wallpaper.txt` (`common/src/live_wallpaper.rs`). |
| `rust-shortcuts` | `rust-shortcuts.exe` | Keyboard shortcut settings UI backed by `%APPDATA%\WinRust\shortcuts.txt` (`common/src/shortcuts.rs`). See `docs/agents/shortcuts.md`. |
| `wintools` | `wintools.exe` | Notepad, calculator, registry editor, event viewer and other small tools. `plugins/wintools/AGENTS.md`. |
| `debloat`, `purge` | `debloat.exe`, `purge.exe` | Turn off / remove Windows junk. `purge` has no undo. |
| (no entry) | `oxid-settings.exe` | Settings dock for the glass style, installed with topbar. |

## How the pieces connect

1. `payload.txt` lists the exes. `build.rs` embeds them into the installer; `scripts\build-plugins.ps1` copies them to `payload\`.
2. `install_plugin(i)` (in `src/install/mod.rs`) unpacks the needed exes into a temporary admin-only folder, runs the plugin's
   install function, then deletes the folder. A `payload\` folder next to the installer overrides the embedded copies.
3. Every system change goes through the journal (`src/install/journal.rs`, format in `common/src/journal.rs`): the old value is
   written to `%ProgramFiles%\WinRust\journal\<plugin>.txt` first, and uninstall replays it. Failed first installs roll back at once.
4. Updates: a SYSTEM scheduled task runs `WinRust.exe autoupdate`. It reads the signed manifest of the latest GitHub release,
   downloads only changed exes, and swaps each in by renaming the running one to `.old` (`src/update/`). The signing public key
   is `update-key.pub`.
5. Programs find each other by path (`targets()` in `src/update/mod.rs` lists where each exe lives), by `winrust-common` helpers
   (`launch`, `settings`, `style`) and by the settings under `%ProgramData%\WinRust` and `%APPDATA%\WinRust`.
6. Language and style are global: the language file is read by every program and a "style changed" window message makes them repaint.

## Where to start for common tasks

- Change what a plugin does in Windows: its file in `src/install/`.
- Change how a program looks or behaves: its crate under `plugins/`.
- Add text the user sees: `t!`/`tf!` (see `common/AGENTS.md`).
- Add a configurable shortcut: `docs/agents/shortcuts.md`.
- Add a plugin: the checklist in the root `AGENTS.md`.
