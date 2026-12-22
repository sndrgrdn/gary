# Gary documentation

Gary is a native macOS 27.3 Apple Silicon desktop shell written in Rust on Rune. It combines a background Daemon (`garyd`), a Menu Bar with 12 compiled-in Plugins, and two Gary Apps (**Launcher** and **Theme Picker**).

This index groups documentation by purpose. Each page serves one role and links to related pages.

## Tutorials

Start here if you are installing Gary for the first time:

- [Get started with Gary](tutorials/getting-started.md): install Gary, grant Permissions, inspect the Menu Bar, open **Launcher**, and switch a Theme.

## How-to guides

Follow these guides to complete specific tasks:

- [Configure Gary](how-to/configure-gary.md): arrange Menu Bar sections, manage Plugins, edit Hotkeys and the Hyper Key, customize Theme styling, and reload live.
- [Build and verify Gary](how-to/build-and-verify.md): build and deploy `Gary.app`, run static checks and Tear tests, inspect a running Shell, and run Tart VM checks.

## Reference

Look up exact flags, schemas, crates, events, state machines, and trait contracts:

- [CLI and configuration reference](reference/cli-and-config.md): global flags, subcommands, file paths, schemas, compiled-in Plugins, Gary Apps, and Daemon details.
- [Modules and crate architecture](architecture/modules.md): all 17 workspace crates, layer order, dependency boundaries, and Tear model count.
- [Events and effects](architecture/events.md): all 15 `Event` variants and all 16 `Effect` variants of `gary-core::Shell::step`.
- [Simulated host](architecture/sim.md): `SimHost` fields and virtual-time methods in `gary_core::sim`.
- [State machines](architecture/state-machines.md): explicit state machines across `gary-core` and runtime crates.
- [Ports and Permissions](architecture/ports.md): exact `Platform` and `PermissionsPort` methods.
- [Host wiring](architecture/wiring.md): process startup, IPC, `TopicFeedScheduler`, and overlay attachment in `gary` and `gary-shell`.
- [RFC index](rfcs/INDEX.md): generated index of enforced domain rules and decisions.
- [Glossary](../GLOSSARY.md): canonical project vocabulary and avoided terms.

## Explanation

Read these pages to understand the design reasoning behind Gary:

- [Architecture overview](architecture/overview.md): why Gary splits into two processes, compiles Plugins in Rust, isolates macOS APIs, uses native Rune materials, and verifies with Tear.
- [Project overview](../README.md): screenshots, requirements, and installation summary.
- [Contributor guide](../AGENTS.md): repository rules, Rust conventions, and testing policy.
