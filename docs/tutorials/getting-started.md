# Get started with Gary

In this tutorial, you install Gary on macOS, grant its required Permissions, verify the running Menu Bar, open **Launcher**, and switch a Theme with **Theme Picker**.

For configuration details, see [Configure Gary](../how-to/configure-gary.md). For command flags and file keys, see [CLI and configuration reference](../reference/cli-and-config.md).

## Prerequisites

Make sure your Mac meets these requirements:

- Your Mac runs macOS 27.3 or later on Apple Silicon (`arm64`).
- You can approve privacy prompts in **System Settings**.

## Install Gary

1. Run the installer script in Terminal:

	```sh
	curl -fsSL https://raw.githubusercontent.com/sndrgrdn/gary/main/scripts/install.sh | sh
	```

	The script installs `Gary.app` and links the `gary` CLI into `~/.local/bin/gary`.

2. Confirm that the `gary` binary is on your `PATH`:

	```sh
	gary --version
	```

	Terminal prints `gary` followed by the installed version number.

If you prefer Homebrew, run `brew install --cask sndrgrdn/tap/gary`, then run `gary login on` and `open -a Gary`.

## Grant Permissions and start Gary

1. Grant macOS Permissions before you rely on Hotkeys or network details:

	```sh
	gary permissions grant all
	```

	macOS prompts you for Accessibility, Audio Capture, Automation, Bluetooth, Calendars, Camera, and Location. Terminal prints a JSON report showing each Permission state.

2. Check the live health report:

	```sh
	gary doctor
	```

	Terminal prints a JSON report describing platform checks, configuration paths, and Permission states.

3. Confirm that the Shell responds to IPC:

	```sh
	gary ping
	```

	Terminal prints `pong`. Your Menu Bar appears along the top edge of each connected Display with compiled-in Menu Bar Items.

## Open Launcher

1. Press `Cmd+Space` (if bound in `~/.config/gary/keys.toml`), or emit the **Launcher** action directly:

	```sh
	gary emit gary-launcher:toggle
	```

	**Launcher** opens as a centered floating **Gary App**.

2. Type part of an application name or a math expression such as `12 * 8`.

	**Launcher** filters matching applications and prints calculated results as you type.

3. Press `Escape`.

	**Launcher** closes and returns keyboard focus to the previous application.

## Preview and apply a Theme

1. Emit the **Theme Picker** action to open the switcher:

	```sh
	gary emit gary-theme:toggle
	```

	**Theme Picker** opens with your active Theme centered and neighboring Themes on each side.

2. Press the `Left` or `Right` arrow key to highlight another Theme.

	The Shell previews the highlighted Theme live across the Menu Bar and open Surfaces.

3. Press `Return` to commit the Theme, or press `Escape` to revert to the previous Theme.

	**Theme Picker** fades out and closes. If you pressed `Return`, the new Theme stays active.

## Next steps

- Customize Menu Bar sections, Hotkeys, and Themes in [Configure Gary](../how-to/configure-gary.md).
- Read about all commands and files in [CLI and configuration reference](../reference/cli-and-config.md).
- Learn why Gary splits into a Daemon and a Shell in [Architecture overview](../architecture/overview.md).
