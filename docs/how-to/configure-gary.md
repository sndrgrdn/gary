# Configure Gary

Gary compiles its Menu Bar layout, weather location, and dark/light Carbon Glass palettes directly into Rust. Only the Hyper Key and global Hotkeys are configured on disk via `~/.config/gary/keys.toml`.

For every flag and key name, see [CLI and configuration reference](../reference/cli-and-config.md).

## Configure the Hyper Key and Hotkeys

The Daemon (`garyd`) reads `~/.config/gary/keys.toml`. Changes apply to global Hotkeys and the Hyper Key across Shell restarts.

1. Open or create `~/.config/gary/keys.toml`.
2. Add a `[hyper]` section and a `[shortcuts]` table:

	```toml
	[hyper]
	key = "capsLock"
	shift = false
	tap = "escape"
	tap_threshold_ms = 200

	[shortcuts]
	"hyper+return" = { activate = "com.apple.Terminal" }
	"hyper+q" = { emit = "gary-theme:toggle" }
	```

	Each target in `[shortcuts]` must use either `{ emit = "<action>" }` or `{ activate = "<app>" }`.

3. Save the file.

	The Daemon watches `~/.config/gary/` and reloads valid `keys.toml` changes automatically.

4. Confirm that the Daemon is running:

	```sh
	gary daemon status
	```

## Toggle dark and light Theme modes

Emit `gary-theme:toggle` through a Hotkey in `keys.toml` or directly from the CLI:

```sh
gary emit gary-theme:toggle
```

The Daemon switches between the compiled-in dark and light palettes (`Palette::dark()` and `Palette::light()`) and broadcasts the updated Theme to the Shell and connected clients.

## Customize layout, weather, or palette in code

To change compiled-in defaults, edit the Rust definitions and run `just deploy`:

- **Menu Bar layout and enabled Plugins:** `ShellConfig::builtin()` in `crates/gary-config/src/shell.rs`
- **Dark and light palettes:** `Palette::dark()` and `Palette::light()` in `crates/gary-config/src/palette.rs`
- **Typography, spacing, radii, and Menu Bar styling:** `crates/gary-config/src/theme.rs`
- **Weather coordinates:** `WeatherSettings::builtin()` in `crates/gary-shell/src/weather_bridge.rs`

Run `gary plugin list` to inspect the compiled-in Plugin registry.
