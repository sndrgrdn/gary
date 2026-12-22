<img src="Resources/Gary.svg" alt="Gary" width="128">

# Gary

> meow.

Gary is a native macOS 27.3 Apple Silicon desktop shell written in Rust on [Rune](https://github.com/anomalyco/rune). It combines compiled-in Plugins, the **Launcher**, **Theme Picker**, **Equalizer**, and **Camera** Gary Apps, and the `garyd` Daemon.

```sh
curl -fsSL https://raw.githubusercontent.com/sndrgrdn/gary/main/scripts/install.sh | sh
```

![A Gary Menu Bar with workspaces on the left, the playing track, date, time, and weather in the middle, and audio, Bluetooth, Wi-Fi, Display, and battery icons on the right](docs/images/bar.png)

![A cover-flow Theme Picker over a wallpaper, with the selected Theme preview in the center, neighboring Themes on each side, and its name below](docs/images/theme-picker.jpg)

## What is included

Gary ships compiled-in Menu Bar Items and OSDs in the Shell. Run `gary plugin list` or read [CLI and configuration reference](docs/reference/cli-and-config.md) for the current list.

Gary also attaches Gary Apps and runs a background Daemon:

- **Launcher** (`gary-launcher`): fuzzy application search with learning and favorites, scientific calculator and conversions, **Emoji & Symbols**, **My Schedule** and **Next Meeting**, and system commands.
- **Theme Picker** (`gary-theme`): cover-flow Theme switcher with cached thumbnails, live preview, and wallpaper cycling.
- **Equalizer** (`gary-equalizer`): system-wide audio equalizer with measurement-derived presets, 10-band graphic and parametric modes, per-output auto-switching, and AutoEQ import.
- **Camera** (`gary-camera`): live AVFoundation webcam previewer with Video Effects, Center Stage, resolution presets, framing guides, digital zoom/rotation/flip, and Copy/Save Photo.
- **Daemon** (`garyd`): headless process managing the Hyper Key, global Hotkeys, Reserved Menu Bar Space, and live Theme bus.

## Screenshots

<p>
	<img alt="The Gary Launcher showing matching applications for the typed query" src="docs/images/launcher.png" height="200">
</p>

<p>
	<img alt="Audio Panel with output and input volume sliders and devices" src="docs/images/audio.png" height="260">
	<img alt="Power Panel with charge status, Stay Awake selector, and power actions" src="docs/images/power.png" height="260">
	<img alt="Clock Panel showing a month calendar" src="docs/images/clock.png" height="260">
</p>

<p>
	<img alt="Gary Menu Panel with Theme, wallpaper, reload, lock, and sleep actions" src="docs/images/menu.png" height="150">
	<img alt="Now Playing Panel with album artwork and playback controls" src="docs/images/now-playing.png" height="150">
	<img alt="Weather Panel with temperature and forecast" src="docs/images/weather.png" height="150">
</p>

## Requirements

Gary requires macOS 27.3 or later on Apple Silicon (`arm64`).

## Install

Install Gary with the installer script:

```sh
curl -fsSL https://raw.githubusercontent.com/sndrgrdn/gary/main/scripts/install.sh | sh
```

You can install Gary with Homebrew instead:

```sh
brew install --cask sndrgrdn/tap/gary
gary login on
open -a Gary
```

To build and deploy from source, run `just deploy`. That command builds `build/Gary.app`, verifies its signature, installs it to `~/Applications/Gary.app`, and restarts the login item.

After installation, grant Permissions and verify health:

```sh
gary permissions grant all
gary doctor
gary ping
```

## Documentation

Read the full documentation set from the [Documentation index](docs/README.md):

- [Get started with Gary](docs/tutorials/getting-started.md)
- [Configure Gary](docs/how-to/configure-gary.md)
- [Build and verify Gary](docs/how-to/build-and-verify.md)
- [CLI and configuration reference](docs/reference/cli-and-config.md)
- [Architecture overview](docs/architecture/overview.md)
- [RFC index](docs/rfcs/INDEX.md)
- [Glossary](GLOSSARY.md)
- [Contributor guide](AGENTS.md)

## License

Gary is released under the MIT license. It includes [mediaremote-adapter](https://github.com/ungive/mediaremote-adapter) under the [BSD 3-Clause License](Vendor/mediaremote-adapter/LICENSE).
