# Host Wiring (`gary-shell` and `gary`)

`gary-shell::ShellDriver` connects the pure deterministic core (`gary-core::Shell`) to live
`rune-psychoscript` VMs (`gary-script`), the 32 capability modules (`gary-caps`), macOS FFI/SPI
(`gary-macos`), and the Unix domain socket server (`gary-socket`):

```text
CLI (gary) --NDJSON--> gary-socket::Server --> ShellDriver::handle_ipc_line
                                                     |
                                                     v
                                           gary-core::Shell::step
                                                     |
                    +----------------+---------------+----------------+
                    |                |                                |
                    v                v                                v
             gary-script       gary-caps                       gary-macos
         (PluginVm / TSX)  (@gary/* modules)         (SF Symbols, SkyLight SPI,
                    |                |                DisplayServices, Restore)
                    +-------+--------+
                            v
                   Rune UI (5-section bar,
                   overlays, SystemMaterial)
```

- `DriverMode::Hermetic` executes the full pipeline (real `rune-psychoscript` VMs, real headless
  `rune::Runtime` rendering, real temp Unix socket IPC) with zero macOS desktop mutations.
- `DriverMode::LiveMacos` enables live macOS SPI and display queries for `gary app`.