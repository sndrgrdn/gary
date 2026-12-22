# CLI and configuration reference

This reference lists all `gary` global flags, subcommands, configuration files, log paths, compiled-in Plugins, Gary Apps, and the Daemon.

## Global flags

Pass global flags before the subcommand:

| Flag | Purpose |
| --- | --- |
| `--config-dir <dir>` | Set the configuration directory. Defaults `support/` and `gary.log` beside it unless overridden. |
| `--root <dir>` | Set an isolated root containing `config`, `support`, `gary.sock`, and `gary.log`. |
| `--support-dir <dir>` | Set the support directory storing `system-restore.json`. |
| `--log <path>` | Set the Shell log file path. |
| `--socket <path>` | Set the Shell Unix socket path. |
| `--daemon-socket <path>` | Set the Daemon Unix socket path (`garyd.sock`). |

Run `gary --version` to print the version string. Run `gary --help` to print usage text.

## CLI subcommands

The table below mirrors `gary --help` in `crates/gary/src/main.rs`:

| Command | Description |
| --- | --- |
| `doctor` | Run read-only environment, platform, and configuration checks. |
| `permissions [check\|grant [name\|all]\|open [name]]` | Check, request, or open System Settings for Gary's flat macOS Permissions (`accessibility`, `automation`, `bluetooth`, `location`). |
| `ping` | Check whether a running Shell responds over IPC. |
| `quit` | Ask the running Shell to shut down cleanly. |
| `list` | List enabled Plugin slots and phases. |
| `stats` | Show frame timing and slot telemetry. |
| `summon <plugin[:surface]>` | Show a Plugin Surface. |
| `hide <plugin[:surface]>` | Hide a Plugin Surface. |
| `toggle <plugin[:surface]>` | Toggle a Plugin Surface. |
| `reload [plugin]` | Printed by `gary --help`, but not handled by `parse_ipc_request` in the current binary. |
| `reload-config` | Reload `shell.json`, `theme.json`, and `palette.toml`. |
| `trace [cursor]` | Read event trace entries since `cursor`. |
| `tree <plugin[:surface]>` | Dump structured Surface or Menu Bar tree JSON. |
| `click <target> <key>` | Send a synthetic click to a Surface element. |
| `hover <target> <key>` | Send a synthetic hover to a Surface element. |
| `scroll <target> <dx> <dy>` | Send a synthetic scroll delta to a Surface. |
| `key <target> <key>` | Send a synthetic key press to a Surface. |
| `action <target> <name>` | Invoke a named Surface action. |
| `capture <target> <path>` | Capture a Surface artifact as `.png` or `.json`. |
| `frames [seconds]` | Read live frame, slot, and Topic telemetry. |
| `plugin <list\|enable\|disable> [...]` | List, enable, or disable compiled-in Plugins in `shell.json`. |
| `daemon [start\|status\|emit <action>]` | Start `garyd`, check Daemon status, or emit a bus action. |
| `emit <action>` | Emit a named bus action over `garyd.sock`. |
| `login [on\|off\|status]` | Manage the LaunchAgent login item. |
| `restore-after` | Restore the System Menu Bar or Dock auto-hide state after a crash. |
| `app [--headless]` | Run the live Rune Shell, or run headless IPC without Rune windows. |
| `supervise` | Run the Gary stack under the M11 crash supervisor. |

`parse_ipc_request` also accepts two IPC commands that `gary --help` omits:

- `request-permission <name>`: requests one named macOS Permission through the running Shell.
- `apply-theme <theme.json-path | json>`: applies a Theme file or inline JSON payload live.

## Default files and paths

Unless you pass global path flags, Gary uses these paths:

| Path | Owner | Purpose |
| --- | --- | --- |
| `~/.config/gary/shell.json` | Shell | Menu Bar sections, enabled Plugins, Plugin settings, and `revealMenuBar`. |
| `~/.config/gary/keys.toml` | Daemon | Hyper Key configuration and global `[shortcuts]`. |
| `~/.config/gary/theme.json` | Shell | Color expressions, font, spacing, radii, and Menu Bar styling. |
| `~/.config/gary/palette.toml` | Shell | Base hex color tokens and optional `mode`. |
| `~/.config/gary/insets.json` | Shell | Published Reserved Menu Bar Space per Display. |
| `~/Library/Application Support/Gary/system-restore.json` | Shell | Saved System Menu Bar and Dock auto-hide state for crash recovery. |
| `~/Library/Logs/gary.log` | Shell | Runtime log output. |
| `$TMPDIR/gary.sock` | Shell | Exclusive Shell IPC Unix domain socket. |
| `$TMPDIR/garyd.sock` | Daemon | Daemon bus Unix domain socket. |

## Configuration schemas

### `shell.json`

`ShellConfig` parses camelCase JSON and rejects unknown fields:

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `bar` | object | all five empty | Maps `left`, `centerBegin`, `center`, `centerEnd`, and `right` to arrays of unique Plugin IDs. |
| `enabled` | string array | `[]` | Enables Plugins. Any Plugin placed in `bar` is enabled implicitly. |
| `settings` | object | `{}` | Maps a Plugin ID to arbitrary JSON settings. |
| `revealMenuBar` | boolean | `true` | Allows hovering the top edge to reveal the System Menu Bar. |

### `keys.toml`

`KeysConfig` parses TOML and rejects unknown fields.

Under `[hyper]`:

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `key` | string | `"capsLock"` | Trigger key parsed by `HyperKeyTrigger::parse`. |
| `shift` | boolean | `false` | Adds `Shift` to the Hyper Key modifier mask. |
| `tap` | string | unset | Optional key emitted on a quick tap, parsed by `HyperKeyTap::parse`. |
| `tap_threshold_ms` | integer | `200` | Tap threshold in milliseconds, clamped to `20..=2000`. Alias: `tapThresholdMs`. |

Under `[shortcuts]`, each key is parsed by `Hotkey::parse`. Each value is a `ShortcutAction` table containing either `activate = "<bundle id, path, or name>"` or `emit = "<action>"`.

### `palette.toml`

`Palette` accepts a flat TOML table overlaid on built-in dark defaults:

- `mode`: optional `"dark"` or `"light"`.
- Color tokens: valid token names mapped to `"#rrggbb"` or `"#rrggbbaa"` hex strings.

Built-in default tokens are `background`, `foreground`, `accent`, `good`, `warn`, `bad`, `muted`, and `surface`.

### `theme.json`

`Theme` parses camelCase JSON and rejects unknown fields:

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `colors` | object | `{}` | Maps token names to color expressions resolved over `palette.toml` (max chain depth `64`). |
| `font.family` | string | `"SF Pro"` | Non-empty font family name. |
| `font.size` | number | `13.0` | Body font size in points (`> 0` and `<= 512`). |
| `font.title` | number | `15.0` | Title font size in points (`> 0` and `<= 512`). |
| `spacing.item` | number | `6.0` | Spacing between items (`0..=512`). |
| `spacing.section` | number | `12.0` | Spacing between sections (`0..=512`). |
| `spacing.panel` | number | `12.0` | Panel internal spacing (`0..=512`). |
| `radius.item` | number | `6.0` | Item corner radius (`0..=512`). |
| `radius.panel` | number | `14.0` | Panel corner radius (`0..=512`). |
| `bar.height` | number | `32.0` | Menu Bar height in points (`> 0` and `<= 512`). |
| `bar.paddingX` | number | `10.0` | Horizontal Menu Bar padding (`0..=512`). |
| `bar.background` | string | `"glassy"` | One of `"solid"`, `"glassy"`, or `"none"`. |
| `bar.glassyAlpha` | number | `0.28` | Background alpha, validated in `0.0..=1.0` and clamped to `0.35`. |

## Compiled-in Plugins

`gary_plugins::builtin_plugins()` registers 12 Plugins in deterministic order:

| Plugin ID | Name | Presence | Role |
| --- | --- | --- | --- |
| `gary.audio` | Audio | `MenuBarItemWithPanel` | Volume Menu Bar Item and audio routing Panel. |
| `gary.bluetooth` | Bluetooth | `MenuBarItemWithPanel` | Bluetooth status icon and device control Panel. |
| `gary.clock` | Clock | `MenuBarItemWithPanel` | Date and time Menu Bar Item with monthly calendar Panel. |
| `gary.indicators` | Indicators | `MenuBarItem` | Transient Menu Bar Items for Focus, microphone use, and Stay Awake. |
| `gary.menu` | Gary Menu | `MenuBarItemWithPanel` | Menu Bar Item and Panel for reload and power actions. |
| `gary.monitor` | Monitor | `MenuBarItemWithPanel` | Display brightness Menu Bar Item and per-Display Panel. |
| `gary.network` | Network | `MenuBarItemWithPanel` | Wi-Fi status Menu Bar Item and network management Panel. |
| `gary.now-playing` | Now Playing | `MenuBarItemWithPanel` | Active track indicator and playback control Panel. |
| `gary.osd` | OSD | `Osd` | Volume and brightness OSD driven by hardware Media Keys. |
| `gary.power` | Power | `MenuBarItemWithPanel` | Battery indicator and power or Stay Awake Panel. |
| `gary.weather` | Weather | `MenuBarItemWithPanel` | Temperature pill and three-hour forecast Panel. |
| `gary.wm` | Gary WM | `MenuBarItem` | Workspace switcher backed by `gary-wm.sock`. |

## Gary Apps and Daemon

Alongside the 12 Plugins, Gary runs two attached Gary Apps and one background Daemon:

| Component | Crate | Bus action | Role |
| --- | --- | --- | --- |
| Launcher | `gary-launcher` | `gary-launcher:toggle` | App search, math evaluation, unit and currency conversions, frecency ranking, and system commands. |
| Theme Picker | `gary-theme` | `gary-theme:toggle`, `gary-theme:next-wallpaper` | Cover-flow Theme switcher with cached thumbnails, live preview, and wallpaper cycling. |
| Daemon | `garyd` | None | Headless process owning the Hyper Key, global Hotkeys, Reserved Menu Bar Space, and live Theme bus. |
