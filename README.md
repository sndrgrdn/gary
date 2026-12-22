<img src="Resources/Gary.svg" alt="Gary" width="128">

# Gary

> meow.

A native macOS 27.3+ Apple Silicon desktop shell written in Rust on [Rune](https://github.com/anomalyco/rune), with compiled-in widgets, a Spotlight-style launcher, a cover-flow theme switcher, and a background hotkey and theme daemon.

```sh
curl -fsSL https://raw.githubusercontent.com/sndrgrdn/gary/main/scripts/install.sh | sh
```

![A Gary bar with workspaces on the left, the playing track, the date, time, and weather in the middle, and Bluetooth, Wi-Fi, audio, display, and battery icons on the right](docs/images/bar.png)

![A cover-flow theme switcher over a wallpaper, with the selected theme preview in the center, neighboring themes on both sides, and its name below](docs/images/theme-picker.jpg)

## What is included

Gary ships 12 compiled-in menu bar and OSD widgets:

- `gary.menu`: application and shell menu
- `gary.wm`: workspace indicator for the window manager
- `gary.now-playing`: active media track, artwork, and playback controls
- `gary.indicators`: system status indicators (Focus, Stay Awake)
- `gary.clock`: date, time, and calendar popover
- `gary.weather`: current temperature and forecast popover
- `gary.audio`: volume sliders, input/output devices, and mute controls
- `gary.bluetooth`: Bluetooth toggle, paired devices, and battery levels
- `gary.network`: Wi-Fi toggle, connected network, and scan list
- `gary.monitor`: display brightness controls
- `gary.power`: battery health, charge status, and power actions
- `gary.osd`: on-screen display for volume and brightness changes

Alongside the bar, Gary attaches two native overlays and runs one helper daemon:

- `gary-launcher` (`Cmd+Space`): app search, math evaluator, unit/color/time/currency conversions, frecency ranking, and system commands
- `gary-theme` (`Hyper+T` / `Hyper+Shift+T`): cover-flow theme switcher with instant open, cached thumbnails, and live palette syncing
- `garyd`: headless daemon managing the Hyper key, global hotkeys, and live theme bus (`keys.toml`)

## Screenshots

<p>
  <img alt="The Gary launcher showing matching apps for the typed query" src="docs/images/launcher.png" height="200">
</p>

<p>
  <img alt="Audio panel with output and input volume sliders and devices" src="docs/images/audio.png" height="260">
  <img alt="Power panel with battery level, health, and system metrics" src="docs/images/power.png" height="260">
  <img alt="Clock panel showing a month calendar" src="docs/images/clock.png" height="260">
</p>

<p>
  <img alt="Capture and action menu" src="docs/images/menu.png" height="150">
  <img alt="Now playing panel with album artwork and playback controls" src="docs/images/now-playing.png" height="150">
  <img alt="Weather panel with temperature and forecast" src="docs/images/weather.png" height="150">
</p>

## Install

Requirements: macOS 27.3 or later on Apple Silicon (`arm64`).

### Install script

```sh
curl -fsSL https://raw.githubusercontent.com/sndrgrdn/gary/main/scripts/install.sh | sh
```

### Homebrew

```sh
brew install --cask sndrgrdn/tap/gary
gary login on
open -a Gary
```

### From source

```sh
just deploy
```

`just deploy` builds `build/Gary.app` (`soak` profile), verifies its signature, installs it atomically to `~/Applications/Gary.app`, and restarts the login item.

After installing, grant required permissions and verify health:

```sh
gary permissions grant all
gary doctor
gary ping
```

## Configuration

Gary stores user configuration under `~/.config/gary/`:

- `shell.json`: bar layout, widget sections, and enabled builtins
- `palette.toml`: active color palette tokens
- `theme.json`: typography, spacing, radii, and surface styling
- `keys.toml`: Hyper key and global hotkey bindings read by `garyd`

Logs are written to `~/Library/Logs/gary.log`.

## Inspect and develop

```sh
gary ping
gary plugin list
gary tree builtin.bar
just fmt
just check
just tear
```

## Documentation

- [Documentation index](docs/README.md)
- [Architecture](docs/architecture/)
- [RFC index](docs/rfcs/INDEX.md)
- [Glossary](GLOSSARY.md)
- [Contributor guide](AGENTS.md)

## License

MIT. Gary includes [mediaremote-adapter](https://github.com/ungive/mediaremote-adapter) under the [BSD 3-Clause License](Vendor/mediaremote-adapter/LICENSE).
