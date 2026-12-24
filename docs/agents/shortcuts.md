# Keyboard shortcuts

Configurable keyboard shortcuts live in one registry (`common/src/shortcuts.rs`) backed by `%APPDATA%\WinRust\shortcuts.txt`
(`id = Ctrl+Alt+T`; only overrides are written, `none` disables a shortcut). `rust-shortcuts` reads `sc::ALL` and `sc::TOOLS`
directly, so newly registered actions appear in the settings UI automatically.

## What goes in `shortcuts.txt` (and what stays out)

Put a shortcut in `common/src/shortcuts.rs` when it triggers a configurable WinRust action (global hotkey or window-local command).
Keep these outside `shortcuts.txt` (see the doc comment at the top of `common/src/shortcuts.rs` for the canonical list):

- Standard Windows clipboard, selection, and dialog keys (`Ctrl+C`/`X`/`V`/`A`, `Ctrl+Insert`/`Shift+Insert`, `Esc`, `Enter`,
  `Tab`, arrows, `PgUp`/`PgDn`, `Home`/`End`, `Apps`, `Shift+F10`, `Shift+Delete`, `Ctrl+Enter`/`Ctrl+Shift+Enter`, date-group folding).
- OS shell and multi-key preset families (lone `Win` Start, `Alt+Tab` switcher, `Win+Space`/`Win+Shift+Space` layout,
  `Win+1..9` bar apps, `CapsLock`/volume OSD, `Alt+PrtSc`/`Win+PrtSc` companions when `BarScreenshot` is default `PrtSc`,
  Explorer `Ctrl+Shift+1..4`/`6` view-size and desktop-scale presets).
- Guarded secondary fallbacks (`Win+Q` for `SearchWinS`, `Win+;` for `BarEmoji`, Explorer `Ctrl+N`/`Ctrl+D`/`F3`/`F4`/`Alt+D`/
  `Alt+Up`, PhotoView `Space`/`PgDn`/`Backspace`/`PgUp`/`0`).
- Excluded tools: `wintools`, `rust-settings`, `rust-shortcuts`, `rust-search` user mod hotkeys/hotstrings,
  and non-interactive utilities (`ReShell`, `debloat`, `purge`, `rs-du`, `rs-wallpaper`, `oxid-settings`).

## 1. Register the action in `common/src/shortcuts.rs`

Add a row to `actions! { ... }`:

```rust
Variant, "tool.id", Tool, global, (mods, vk), (
    "RU label", "EN label", "JA label", "PT label", "ZH label"
);
```

- `global: true` means a system-wide hotkey; `Shortcut::valid_global()` requires a modifier (`W`, `C`, `A`, `S`) or `PrtSc` (`0x2C`) /
  `F1..F24` (`0x70..=0x87`) so a bare letter cannot be stolen from other apps.
- `id` strings must be unique and default combinations must not conflict within the same scope (global vs same tool). Unit tests in
  `common/src/shortcuts.rs` enforce parsing, formatting, uniqueness, and conflict freedom.
- If adding a brand-new `Tool`, also update `Tool`, `TOOLS`, `id`, `name`, `glyph`, `color`, and `is_installed`.
- `rust-shortcuts` needs no code changes for a new `Action` on an existing `Tool`.

## 2. Read and handle the shortcut in the plugin

WinRust uses three patterns depending on how the program receives keys:

### A. Window-local keys (`WM_KEYDOWN | WM_SYSKEYDOWN`)

Used by `rust-explorer`, `rtaskmgr-win32`, `photoview`, and `wiztree`.

- Read `let mods = winrust_common::shortcuts::current_mods();` and match with `shortcuts::get(Action::...).matches(mods, vk)`
  (or grab `shortcuts::snapshot()` once when checking several actions).
- Handle **both** `WM_KEYDOWN` and `WM_SYSKEYDOWN` so user-remapped `Alt+...` bindings fire.
- Guard text inputs (address bar, search box, rename editor): allow function keys (`0x70..=0x87`) and modifier chords when
  appropriate, and block bare letters while typing.
- Check `lParam & (1 << 30) == 0` when auto-repeat should not re-fire the action (toggle, close tab, undo/redo, fullscreen).

### B. Global `RegisterHotKey`

Used by `rs-launcher`, `rtaskmgr-win32`, and `rs-shell`.

- On window creation, call `winrust_common::shortcuts::allow_broadcast(hwnd as _)` so UIPI does not drop the broadcast when the
  window runs elevated.
- Register non-disabled shortcuts with `s.mods | MOD_NOREPEAT`.
- Handle `m if m == winrust_common::shortcuts::msg()` (plus an optional periodic timer as a safety net): call
  `winrust_common::shortcuts::reload()`, unregister old IDs, and re-register changed ones. Track `s.pack()` to skip redundant
  re-registration churn.

### C. Low-level keyboard hook (`WH_KEYBOARD_LL`)

Used by `plugins/topbar/src/run.rs`.

- **Never touch the filesystem inside `kb_hook`.** Read only `shortcuts::cached(action)` / `shortcuts::cached_table()`.
- On the UI thread, call `shortcuts::allow_broadcast(hwnd as _)` at startup and `shortcuts::reload()` on startup, on
  `shortcuts::msg()`, and on a periodic fallback timer.
- For Explorer-owned defaults (`BarClip`, `BarEmoji`, `BarSnap*`, `BarMinimize*`), defer to Explorer while Explorer is running and
  the binding is still the default; take over when Explorer is down or when the user remaps the shortcut:

  ```rust
  if (!explorer_up || configured != act.default()) && configured.matches(cur, vk) {
      // handled
  }
  ```

- Call `eat_win()` so releasing `Win` does not open Start, and guard with `WIN_HELD` so holding a key does not re-fire.

## 3. Guarded fallbacks and UI hints

- If an action keeps a legacy secondary fallback (for example `Win+Q` for `SearchWinS`, `Win+;` for `BarEmoji`, or `Ctrl+D` for
  `ExplorerDelete`), guard it so it yields whenever the primary action is disabled or remapped, or when another action in the same
  scope already binds that key.
- Show dynamic shortcut hints using `shortcuts::get(Action::...).display()` and refresh or repaint when `shortcuts::msg()` arrives.

## 4. Tests and verification

- Extract matching and guard logic into pure functions that accept `&shortcuts::Table` (no Win32 calls) and test:
  - default bindings (including Explorer up vs down for topbar hooks),
  - custom remaps (and that the old default stops matching),
  - `NONE` disabling the shortcut (including secondary fallbacks),
  - context guards (such as text input focus or `Ctrl+Win+Left`/`Right` staying reserved for virtual desktops).
- Run clippy and tests on all affected packages:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -p winrust-common
powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -p <plugin>
powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -p rust-shortcuts
```
