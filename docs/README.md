# Gary documentation

Gary is a native macOS 27.3 Apple Silicon desktop shell written in Rust on Rune. It combines a background Daemon (`garyd`), a Menu Bar with compiled-in Plugins, and Gary Apps (**Launcher**, **Theme Picker**, **Equalizer**, and **Camera**).

This index groups documentation by purpose. Each page serves one role and links to related pages.

## Tutorials

Start here if you are installing Gary for the first time:

- [Get started with Gary](tutorials/getting-started.md): install Gary, grant Permissions, inspect the Menu Bar, open **Launcher**, and switch a Theme.

## How-to guides

Follow these guides to complete specific tasks:

- [Configure Gary](how-to/configure-gary.md): arrange Menu Bar sections, manage Plugins, edit Hotkeys and the Hyper Key, customize Theme styling, and reload live.
- [Build and verify Gary](how-to/build-and-verify.md): build and deploy `Gary.app`, run static checks and Tear tests, inspect a running Shell, and run Tart VM checks.

## Reference

Look up flags, schemas, crates, events, state machines, and trait contracts:

- [CLI and configuration reference](reference/cli-and-config.md): global flags, command groups, file paths, schemas, compiled-in Plugins, Gary Apps, and Daemon details.
- [Modules and crate architecture](architecture/modules.md): workspace crates, layer order, and dependency boundaries.
- [Events and effects](architecture/events.md): determinism contract and categories for `gary-core::Shell::step`.
- [Simulated host](architecture/sim.md): `SimHost` contract and virtual-time execution in `gary_core::sim`.
- [State machines](architecture/state-machines.md): explicit state machines across `gary-core` and runtime crates.
- [Ports and Permissions](architecture/ports.md): `Platform` and `PermissionsPort` boundary contracts.
- [Host wiring](architecture/wiring.md): process startup, IPC, `TopicFeedScheduler`, and Surface attachment in `gary` and `gary-shell`.
- [RFC index](rfcs/INDEX.md): generated index of enforced domain rules and decisions.
- [Glossary](../GLOSSARY.md): canonical project vocabulary and avoided terms.
- [Design system](../DESIGN.md): Tinted Glass tokens, typography, layout metrics, materials, motion, and component rules.

## Explanation

Read these pages to understand the design reasoning behind Gary:

- [Architecture overview](architecture/overview.md): why Gary splits into a Daemon and a Shell, compiles Plugins in Rust, isolates macOS APIs, uses native Rune materials, and verifies with Tear.
- [Project overview](../README.md): screenshots, requirements, and installation summary.
- [Contributor guide](../AGENTS.md): repository rules, Rust conventions, and testing policy.
