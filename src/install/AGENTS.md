# src/install

What each plugin changes in Windows and how that is undone. Used by the window and the command line, so both do the same thing.
**Changing this code changes real systems**: read `docs/agents/gotchas.md` first and do not run `install`, `uninstall`, `update` or
`rollback` unless a person asked. To see what a plugin touches: `scripts\install-touches.ps1 <plugin>` or
`plugin-launcher install <plugin> --dry-run --json`.

| File | What |
|---|---|
| `mod.rs` | helpers (`out`, `run`, `soft`, `log`, `reg_dword`, `reg_str`), the embedded payload (`with_payload`), `install_plugin`, `uninstall_plugin`, `rollback` |
| `journal.rs` | `Journal`: writes the old value down before every change (`set_reg`, services, files); uninstall replays it |
| `session.rs` | whose HKCU to write when UAC was answered by another administrator |
| `put.rs` | copies an unpacked exe into place (test target) |
| `search.rs` | rust-search: service task, Alt+Space launcher, disables Windows Search |
| `taskmgr.rs` | rtaskmgr-win32: IFEO Debugger for `taskmgr.exe`, rs-du next to it |
| `topbar.rs` | topbar, reshell hotkeys, PowerShell profile block (`profile.ps1`) |
| `explorer.rs`, `explorer/` | rust-explorer as folder handler and (with rs-shell) shell; backups of folder bindings, service state, DWORD snapshots |
| `tools.rs` | wiztree, photoview, rust-settings, debloat, purge, wintools: one exe each in its own Program Files folder |
| `trial.rs` | topbar trial: runs for a while, then the taskbar is put back |

## Rules

- Save the old value in the journal **before** you write a new one (`Journal::set_reg` and friends). A change with no journal entry cannot be undone.
- An install that fails on a first install is rolled back by `install_plugin`; on an update it must leave the working copy alone.
- Non-fatal problems go to `soft(what, result)`: they become a warning count and a line in `install.log`.
- The installer is elevated. Anything a user could write (temp folders, a user-owned journal) must not decide what runs as SYSTEM:
  the payload is unpacked under Program Files and the journal lives there too.
- Reverse install order matters in `rollback`: rust-explorer (which switched Explorer off) goes before topbar.
- Pure logic that can be tested goes in its own file with a `[[test]]` entry in the root `Cargo.toml` (only `std` and `t!`/`tf!` inside).
- A new plugin: file here, `mod`/`pub(crate) use` lines in `mod.rs`, entry in `PLUGINS` (`src/main.rs`), `targets()` in `src/update/mod.rs`.
