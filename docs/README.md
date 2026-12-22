# Gary documentation

Gary is a native macOS 27.3+ Apple Silicon desktop shell written in Rust on Rune, with compiled-in widgets, a launcher overlay, a theme switcher overlay, and the `garyd` hotkey and theme daemon.

## Read the docs

- [README](../README.md): overview, included widgets, installation, configuration, and common commands.
- [AGENTS.md](../AGENTS.md): repository workflows, build and check commands, Tear testing policy, and Rust conventions.
- [GLOSSARY.md](../GLOSSARY.md): canonical project terminology.
- [Architecture](architecture/): crate layering, state machines, and design rationale.
- [RFC index](rfcs/INDEX.md): domain rules and historical decisions.

## CLI reference

Run `gary help` for the full command list, or inspect a running instance with:

- `gary ping`
- `gary doctor`
- `gary plugin list`
- `gary tree builtin.bar`
