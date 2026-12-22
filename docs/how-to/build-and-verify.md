# Build and verify Gary

This guide shows you how to build and deploy `Gary.app`, run static checks and Tear tests, inspect a running Shell, and verify changes inside an isolated Tart VM.

For repository rules and Rust conventions, see [AGENTS.md](../../AGENTS.md).

## Build and deploy `Gary.app`

Make sure `just` and a Rust toolchain matching `Cargo.toml` are installed before you run these commands.

1. Build `build/Gary.app` with the default `soak` profile:

	```sh
	just bundle
	```

2. Build, verify the code signature, install atomically to `~/Applications/Gary.app`, and restart the login item:

	```sh
	just deploy
	```

	`just deploy` links `~/Applications/Gary.app/Contents/MacOS/gary` to `~/.local/bin/gary` and waits until `gary ping` succeeds.

## Run static checks and Tear tests

Run these commands from the repository root:

1. Format all workspace crates:

	```sh
	just fmt
	```

2. Check one crate while you iterate:

	```sh
	just check -p gary-shell
	```

3. Run one Tear model with 200 runs while you iterate:

	```sh
	just tear-model gary-launcher
	```

4. Run the full gate before you commit:

	```sh
	just check
	```

	`scripts/check` verifies formatting, RFC validation via `bin/rfcs`, file-size limits, `git diff --check`, the absence of plain `#[test]` attributes, Clippy warnings, and Tear property tests through `cargo nextest`.

5. Run nightly Tear property tests and the 500-run Tear model suite:

	```sh
	just tear
	```

## Inspect a running Shell

Use these commands to inspect live state without restarting Gary:

- Check IPC liveness with `gary ping`.
- Read frame timing and slot telemetry with `gary stats` or `gary frames 2`.
- Inspect a rendered Surface tree with `gary tree builtin.bar`.
- Capture a Surface to PNG or JSON with `gary capture builtin.bar /tmp/bar.png`.
- Read recent Shell logs from `~/Library/Logs/gary.log`.

## Run isolated Tart VM verification

Use the Tart VM commands when you need to test live macOS 27 behavior without touching your desktop session:

1. Create the VM, install SSH access, grant TCC Permissions, and save a clean snapshot:

	```sh
	just vm-setup
	```

2. Build `Gary.app` and install it into the VM:

	```sh
	just vm-install
	```

3. Run the live verification checklist and pull logs, JSON reports, and screenshots to `tmp/vm/reports/`:

	```sh
	just vm-check
	```

	Pass step numbers such as `just vm-check 1,3-6` to run a subset. Set `GARY_VM_RESET=1` before the command to reset from the clean snapshot first.

4. Stop or reset the VM when you finish:

	```sh
	just vm-stop
	```
