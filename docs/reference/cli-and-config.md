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
- Configuration and Plugins: `plugin`, `reload-config`, and `list`.
- Daemon control: `daemon` and `emit`.
- Surface control: `summon`, `hide`, `toggle`, and `action`.
- Inspection and synthetic input: `stats`, `trace`, `frames`, `tree`, `capture`, `click`, `hover`, `scroll`, and `key`.

## Default files and paths

Unless you pass global path flags, Gary uses these paths:

| Path | Owner | Purpose |
| --- | --- | --- |
| `~/.config/gary/keys.toml` | Daemon | Hyper Key configuration and global `[shortcuts]`. |
| `~/.config/gary/insets.json` | Shell | Published Reserved Menu Bar Space per Display. |
| `~/.config/gary/agents.json` | Shell | AI agent quota cache and per-provider enable/disable toggles. |
| `~/Library/Application Support/Gary/system-restore.json` | Shell | Saved System Menu Bar and Dock auto-hide state for crash recovery. |
| `~/Library/Logs/gary.log` | Shell | Runtime log output. |
| `$TMPDIR/gary.sock` | Shell | Exclusive Shell IPC Unix domain socket. |
| `$TMPDIR/garyd.sock` | Daemon | Daemon bus Unix domain socket. |

## Configuration schema

Menu Bar layout (`ShellConfig::builtin()`), weather location (`WeatherSettings::builtin()`), and the dark/light Carbon Glass palettes (`Palette::dark()` / `Palette::light()`) are compiled directly into Rust. Only `~/.config/gary/keys.toml` is read at runtime.

Read `crates/garyd-core/src/keys.rs` for exact validation rules and defaults.

### `keys.toml`

`KeysConfig` parses TOML and rejects unknown fields.

Under `[hyper]`:

| Key | Type | Description |
| --- | --- | --- |
| `key` | string | Trigger key parsed by `HyperKeyTrigger::parse`. |
| `shift` | boolean | Adds `Shift` to the Hyper Key modifier mask. |
| `tap` | string | Optional key emitted on a quick tap, parsed by `HyperKeyTap::parse`. |
| `tap_threshold_ms` | integer | Tap threshold in milliseconds (alias: `tapThresholdMs`). |

Under `[shortcuts]`, each key is parsed by `Hotkey::parse`. Each value is a `ShortcutAction` table containing either `activate = "<bundle id, path, or name>"` or `emit = "<action>"`. Emitting `"gary-theme:toggle"` toggles between the compiled-in dark and light Themes across the Daemon and Shell.

## Compiled-in Plugins

Run `gary plugin list` for the authoritative list of compiled-in Plugins in your build. The current registry in `crates/gary-plugins/src/lib.rs` includes:

| Plugin ID | Presence | Role |
| --- | --- | --- |
| `gary.agents` | `MenuBarItemWithPanel` | Monochrome icon-only Menu Bar Item and AI agent quota Panel (Antigravity Gemini, Codex, Grok, OpenCode Go). |
| `gary.audio` | `MenuBarItemWithPanel` | Volume Menu Bar Item and audio routing Panel. |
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
| `gary.wm` | `MenuBarItem` | Workspace switcher backed by `carapace.sock`. |

## Gary Apps and Daemon

Gary attaches Gary Apps to the Shell and runs a background Daemon:

| Component | Crate | Bus action | Role |
| --- | --- | --- | --- |
| Daemon | `garyd` | None | Headless process owning the Hyper Key, global Hotkeys, Reserved Menu Bar Space, and live Theme bus. |
