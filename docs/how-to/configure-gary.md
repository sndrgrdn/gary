# Configure Gary

This guide shows you how to arrange Menu Bar Items, enable or disable Plugins, configure Hotkeys and the Hyper Key, edit Theme styling, and reload changes live.

For every flag and key name, see [CLI and configuration reference](../reference/cli-and-config.md).

## Arrange Menu Bar sections

Gary reads Menu Bar layout from `~/.config/gary/shell.json`. The sections are `left`, `centerBegin`, `center`, `centerEnd`, and `right`. The notch sits between `centerBegin` and `center`.

1. Open `~/.config/gary/shell.json` in your editor.
2. Place each compiled-in Plugin ID in at most one section:

	```json
	{
		"bar": {
			"left": ["gary.menu", "gary.wm"],
			"centerBegin": ["gary.now-playing"],
			"center": ["gary.clock", "gary.weather"],
			"centerEnd": ["gary.indicators"],
			"right": ["gary.bluetooth", "gary.network", "gary.audio", "gary.monitor", "gary.power"]
		},
		"enabled": ["gary.osd"],
		"revealMenuBar": true
	}
	```

	Every Plugin listed in `bar` is enabled automatically. Add non-bar Plugins such as `gary.osd` to `enabled`.

3. Reload the running Shell:

	```sh
	gary reload-config
	```

	The Shell updates the Menu Bar sections without restarting.

## Enable or disable a Plugin from the CLI

Use `gary plugin` to change `shell.json` without editing JSON by hand.

1. List compiled-in Plugins and their current state:

	```sh
	gary plugin list
	```

2. Enable a Plugin:

	```sh
	gary plugin enable gary.osd
	```

3. Disable a Plugin:

	```sh
	gary plugin disable gary.weather
	```

4. Reload the running Shell if it does not update automatically:

	```sh
	gary reload-config
	```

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
	"cmd+space" = { emit = "gary-launcher:toggle" }
	"hyper+t" = { emit = "gary-theme:toggle" }
	"hyper+shift+t" = { emit = "gary-theme:next-wallpaper" }
	"hyper+e" = { emit = "gary-equalizer:toggle" }
	"hyper+c" = { emit = "gary-camera:toggle" }
	"hyper+ctrl+space" = { emit = "gary-launcher:emoji" }
	"hyper+m" = { emit = "gary-launcher:schedule" }
	"hyper+return" = { activate = "com.apple.Terminal" }
	```

	Each target in `[shortcuts]` must use either `{ emit = "<action>" }` or `{ activate = "<app>" }`.

3. Save the file.

	The Daemon watches `~/.config/gary/` and reloads valid `keys.toml` changes automatically.

4. Confirm that the Daemon is running:

	```sh
	gary daemon status
	```

## Customize colors and Theme styling

Gary reads color tokens from `~/.config/gary/palette.toml` and layout styling from `~/.config/gary/theme.json`.

1. Override named hex color tokens in `~/.config/gary/palette.toml`:

	```toml
	mode = "dark"
	background = "#16161e"
	foreground = "#e5e9f0"
	accent = "#7aa2f7"
	good = "#9ece6a"
	warn = "#e0af68"
	bad = "#f7768e"
	muted = "#565f89"
	surface = "#1f2335"
	```

	The optional `mode` key accepts `"dark"` or `"light"`. Color values use hex strings such as `"#rrggbb"` or `"#rrggbbaa"`.

2. Adjust fonts, spacing, corner radii, or Menu Bar styling in `~/.config/gary/theme.json`:

	```json
	{
		"font": {
			"family": "SF Pro",
			"size": 13.0,
			"title": 15.0
		},
		"spacing": {
			"item": 2.0,
			"section": 12.0,
			"panel": 12.0
		},
		"radius": {
			"item": 6.0,
			"panel": 14.0
		},
		"bar": {
			"height": 32.0,
			"paddingX": 10.0,
			"background": "glassy",
			"glassyAlpha": 0.28
		}
	}
	```

	Valid values for `bar.background` are `"solid"`, `"glassy"`, and `"none"`. In `"glassy"` mode, Gary clamps `bar.glassyAlpha` to `0.0` through `0.35` over the native backdrop layer and adjusts Menu Bar text contrast automatically for dark and light Themes.

3. Reload the running Shell:

	```sh
	gary reload-config
	```

	You can test an alternate Theme file without saving it to `~/.config/gary/theme.json` by running `gary apply-theme /path/to/theme.json`.
