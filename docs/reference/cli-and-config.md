# CLI and configuration reference

This reference summarizes `gary` global flags, command groups, configuration files, log paths, compiled-in Plugins, Gary Apps, and the Daemon. Run `gary --help` for the live command list.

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

Run `gary --version` to print the installed version.

## Command groups

Run `gary --help` for exact arguments and descriptions. Commands fall into these groups:

- Runtime and supervision: `app`, `supervise`, `login`, `restore-after`, `quit`, and `ping`.
- Health and Permissions: `doctor` and `permissions`.
- Configuration and Plugins: `plugin`, `reload-config`, `list`, and `apply-theme`.
- Daemon control: `daemon` and `emit`.
- Surface control: `summon`, `hide`, `toggle`, and `action`.
- Inspection and synthetic input: `stats`, `trace`, `frames`, `tree`, `capture`, `click`, `hover`, `scroll`, and `key`.

## Default files and paths

Unless you pass global path flags, Gary uses these paths:

| Path | Owner | Purpose |
| --- | --- | --- |
| `~/.config/gary/shell.json` | Shell | Menu Bar sections, enabled Plugins, Plugin settings, and `revealMenuBar`. |
| `~/.config/gary/keys.toml` | Daemon | Hyper Key configuration and global `[shortcuts]`. |
| `~/.config/gary/theme.json` | Shell | Color expressions, font, spacing, radii, and Menu Bar styling. |
| `~/.config/gary/palette.toml` | Shell | Base hex color tokens and optional `mode`. |
| `~/.config/gary/insets.json` | Shell | Published Reserved Menu Bar Space per Display. |
| `~/.config/gary/equalizer.json` | Shell | Per-output Equalizer profiles, active mode, and imported custom presets. |
| `~/.config/gary/launcher.json` | Shell | Launcher favorites, custom aliases, hidden items, and learned query terms. |
| `~/.config/gary/emoji.json` | Shell | Pinned and recently used emoji plus active skin tone. |
| `~/.config/gary/calc-history.json` | Shell | 90-day Launcher calculator and conversion history. |
| `~/.config/gary/camera.json` | Shell | Camera device selection, capture resolution, framing guide, and geometry adjustments. |
| `~/.config/gary/agents.json` | Shell | AI agent quota cache and per-provider enable/disable toggles. |
| `~/Library/Application Support/Gary/system-restore.json` | Shell | Saved System Menu Bar and Dock auto-hide state for crash recovery. |
| `~/Library/Logs/gary.log` | Shell | Runtime log output. |
| `$TMPDIR/gary.sock` | Shell | Exclusive Shell IPC Unix domain socket. |
| `$TMPDIR/garyd.sock` | Daemon | Daemon bus Unix domain socket. |

## Configuration schemas

Read `crates/gary-config/src/` and `crates/garyd-core/src/keys.rs` for exact validation rules and defaults.

### `shell.json`

`ShellConfig` parses camelCase JSON and rejects unknown fields:

| Key | Type | Description |
| --- | --- | --- |
| `bar` | object | Maps `left`, `centerBegin`, `center`, `centerEnd`, and `right` to arrays of unique Plugin IDs. |
| `enabled` | string array | Enables Plugins. Any Plugin placed in `bar` is enabled implicitly. |
| `settings` | object | Maps a Plugin ID to arbitrary JSON settings. |
| `revealMenuBar` | boolean | Allows hovering the top edge to reveal the System Menu Bar. |

### `keys.toml`

`KeysConfig` parses TOML and rejects unknown fields.

Under `[hyper]`:

| Key | Type | Description |
| --- | --- | --- |
| `key` | string | Trigger key parsed by `HyperKeyTrigger::parse`. |
| `shift` | boolean | Adds `Shift` to the Hyper Key modifier mask. |
| `tap` | string | Optional key emitted on a quick tap, parsed by `HyperKeyTap::parse`. |
| `tap_threshold_ms` | integer | Tap threshold in milliseconds (alias: `tapThresholdMs`). |

Under `[shortcuts]`, each key is parsed by `Hotkey::parse`. Each value is a `ShortcutAction` table containing either `activate = "<bundle id, path, or name>"` or `emit = "<action>"`.

### `palette.toml`

`Palette` accepts a flat TOML table overlaid on built-in defaults:

- `mode`: optional `"dark"` or `"light"`.
- Color tokens: valid token names mapped to `"#rrggbb"` or `"#rrggbbaa"` hex strings.

Built-in default tokens are `background`, `foreground`, `accent`, `good`, `warn`, `bad`, `muted`, and `surface`.

### `theme.json`

`Theme` parses camelCase JSON and rejects unknown fields:

| Key | Type | Description |
| --- | --- | --- |
| `colors` | object | Maps token names to color expressions resolved over `palette.toml`. |
| `font` | object | `family`, `size`, and `title`. |
| `spacing` | object | `item`, `section`, and `panel`. |
| `radius` | object | `item` and `panel`. |
| `bar` | object | `height`, `paddingX`, `background` (`"solid"`, `"glassy"`, or `"none"`), and `glassyAlpha` (clamped to `0.0` through `0.35` in glassy mode). |

## Compiled-in Plugins

Run `gary plugin list` for the authoritative list of compiled-in Plugins in your build. The current registry in `crates/gary-plugins/src/lib.rs` includes:

| Plugin ID | Presence | Role |
| --- | --- | --- |
| `gary.agents` | `MenuBarItemWithPanel` | Monochrome icon-only Menu Bar Item and AI agent quota Panel (Antigravity Gemini, Codex, Grok, OpenCode Go). |
| `gary.audio` | `MenuBarItemWithPanel` | Volume Menu Bar Item and audio routing Panel with output-aware quick EQ controls. |
| `gary.bluetooth` | `MenuBarItemWithPanel` | Bluetooth status icon and device control Panel. |
| `gary.clock` | `MenuBarItemWithPanel` | Date and time Menu Bar Item with monthly calendar and today's Calendar events Panel. |
| `gary.indicators` | `MenuBarItem` | Transient Menu Bar Items for Focus, microphone use, and Stay Awake. |
| `gary.menu` | `MenuBarItemWithPanel` | Menu Bar Item and Panel for reload and power actions. |
| `gary.monitor` | `MenuBarItemWithPanel` | Display brightness Menu Bar Item and per-Display Panel. |
| `gary.network` | `MenuBarItemWithPanel` | Wi-Fi status Menu Bar Item and network management Panel. |
| `gary.now-playing` | `MenuBarItemWithPanel` | Active track indicator and playback control Panel. |
| `gary.osd` | `Osd` | Volume and brightness OSD driven by hardware Media Keys. |
| `gary.power` | `MenuBarItemWithPanel` | Battery indicator and power or Stay Awake Panel. |
| `gary.weather` | `MenuBarItemWithPanel` | Temperature indicator and forecast Panel. |
| `gary.wm` | `MenuBarItem` | Workspace switcher backed by `gary-wm.sock`. |

## Gary Apps and Daemon

Gary attaches Gary Apps to the Shell and runs a background Daemon:

| Component | Crate | Bus action | Role |
| --- | --- | --- | --- |
| Launcher | `gary-launcher` | `gary-launcher:toggle`, `gary-launcher:emoji`, `gary-launcher:schedule` | Fuzzy app search with learning and favorites, scientific calculator and conversions, Emoji & Symbols, My Schedule and Next Meeting, and system commands. |
| Theme Picker | `gary-theme` | `gary-theme:toggle`, `gary-theme:next-wallpaper` | Cover-flow Theme switcher with cached thumbnails, live preview, and wallpaper cycling. |
| Equalizer | `gary-equalizer` | `gary-equalizer:toggle`, `gary-equalizer:open`, `gary-equalizer:bypass`, `gary-equalizer:preset:<id>`, `gary-equalizer:bass:<db>` | System-wide audio equalizer with measurement-derived presets, 10-band graphic and parametric modes, per-output profiles, and AutoEQ import. |
| Camera | `gary-camera` | `gary-camera:toggle`, `gary-camera:open` | Live AVFoundation webcam previewer with Video Effects, Center Stage, resolution presets, framing guides, digital zoom/rotation/flip, and Copy/Save Photo. |
| Daemon | `garyd` | None | Headless process owning the Hyper Key, global Hotkeys, Reserved Menu Bar Space, and live Theme bus. |
