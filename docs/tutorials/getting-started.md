# Get started with Gary

In this tutorial, you install Gary on macOS, grant its required Permissions, and verify the running Menu Bar.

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

	macOS prompts you for Accessibility, Automation, Bluetooth, Calendars, and Location. Terminal prints a JSON report showing each Permission state.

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

## Next steps

- Customize Menu Bar sections, Hotkeys, and Themes in [Configure Gary](../how-to/configure-gary.md).
- Read about all commands and files in [CLI and configuration reference](../reference/cli-and-config.md).
- Learn why Gary splits into a Daemon and a Shell in [Architecture overview](../architecture/overview.md).
