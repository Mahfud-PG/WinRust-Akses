# rust-search (`rs`)

An own Cargo project (not in the workspace): it needs `panic = "unwind"` so that service threads cannot take the process down.
It has its own `target\` and `Cargo.lock`. Test with `cargo test` in this folder or `scripts\check.ps1`.

Installing it **disables Windows Search** and blocks SearchHost. Do not run `rs --serve`, `rs --install` or `rs-launcher` unless a person asked.

## Two programs

- `rs.exe` (`src/main.rs`): `rs <term>` searches file names. `rs --serve` keeps the index in memory, follows the USN journal and
  answers queries over one named pipe per NTFS drive. `rs --install` makes the server a SYSTEM scheduled task. Index slot = MFT record number.
- `rs-launcher.exe` (`src/bin/rs-launcher.rs`): the Alt+Space search card, Run mode, the mod runtime and the mod store window.

The client side of the pipe is in `common/src/search.rs`; topbar uses it too.

| File under `src/` | What |
|---|---|
| `common.rs` | NTFS drive list and helpers shared by both programs |
| `quick.rs` | instant rows above file results: calculator, Windows tools and settings by name |
| `recent.rs` | search history |
| `run.rs` | Run mode (Win+R through topbar) and its history |
| `regsweep.rs` | registry traces of a deleted file: scan, back up to a `.reg`, then delete |
| `mods_rt.rs` | the runtime: `every` / `at` timers, `on` events, text expansion |
| `script.rs`, `script_host.rs` | the Rhai mod language and its sandbox; the Win32 side of what a mod may do |
| `signed.rs` | checks `mods/verified.txt` against `mods/verified.sig` ("checked by a moderator") |
| `store_win.rs` | the mod store window, drawn by hand |

## Mods

`.rhai` mods run in a sandbox (`script.rs` decides what they may do); `.txt` mods (`common/src/mods.rs`) can run any command.
`mods/index.txt` must list every mod. Files in `mods/` are signed by the owner only after review: do not edit `verified.*` or run `scripts\sign-mods.ps1`.
