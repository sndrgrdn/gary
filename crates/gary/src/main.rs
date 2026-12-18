#![forbid(unsafe_code)]

//! Single-binary entrypoint for `gary` (CLI, `doctor`, `restore-after`, `grant-probe`, `supervise`, `app`).

mod doctor;

use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Duration;

use gary_config::GaryPaths;
use gary_core::{Supervisor, SupervisorAction};
use gary_macos::SystemRestoreFile;
use gary_protocol::{MAX_MESSAGE_BYTES, ProcessExit, Request, Response};
use gary_shell::driver::start_ipc_server;
use gary_shell::{DriverMode, ShellDriver, ShellDriverConfig};
use gary_socket::{SocketError, request_line};
use gary_types::{Instant, Permission, Pid, PluginId, SurfaceAddress, WallTime};

fn default_socket_path() -> PathBuf {
    std::env::temp_dir().join("gary.sock")
}

fn default_config_paths() -> GaryPaths {
    #[expect(
        clippy::disallowed_methods,
        reason = "process startup boundary reads HOME once"
    )]
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    GaryPaths::new(
        home.join(".config").join("gary"),
        home.join("Library")
            .join("Application Support")
            .join("Gary"),
        default_socket_path(),
        home.join("Library").join("Logs").join("gary.log"),
    )
}

fn usage() -> &'static str {
    "gary — programmable macOS desktop shell (Rune + PsychoScript)

Usage:
  gary [--config-dir <dir>] [--socket <path>] <command> [args...]

Commands:
  doctor                        Run read-only environment, SPI, and config checks
  ping                          Check whether a running gary daemon responds
  quit                          Ask the running gary daemon to shut down cleanly
  list                          List enabled plugin slots and phases
  stats                         Show frame timing and slot telemetry
  permissions                   List missing macOS permissions
  summon <plugin[:surface]>     Show a plugin surface
  hide <plugin[:surface]>       Hide a plugin surface
  toggle <plugin[:surface]>     Toggle a plugin surface
  reload [plugin]               Hot-reload one or all plugin VMs
  rescan                        Rescan plugin directories
  call <plugin> <method> [...]  Invoke an exported plugin function
  trace [cursor]                Read event trace entries since cursor
  request-permission <name>     Request a macOS permission
  restore-after                 Restore menu bar / Dock if a prior run crashed
  grant-probe                   Print read-only preflight permission status
  app                           Run the Gary shell daemon
  supervise                     Run Gary under the M11 crash supervisor"
}

fn exit_with(code: ProcessExit) -> ExitCode {
    ExitCode::from((code.code() & 0xff) as u8)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    let mut paths = default_config_paths();
    let mut socket_path = default_socket_path();

    while let Some(arg) = args.peek() {
        match arg.as_str() {
            "--config-dir" => {
                let _ = args.next();
                let Some(dir) = args.next() else {
                    eprintln!("--config-dir requires a path");
                    return exit_with(ProcessExit::Usage);
                };
                paths = GaryPaths::under_root(&PathBuf::from(dir));
            }
            "--socket" => {
                let _ = args.next();
                let Some(sock) = args.next() else {
                    eprintln!("--socket requires a path");
                    return exit_with(ProcessExit::Usage);
                };
                socket_path = PathBuf::from(sock);
            }
            "-h" | "--help" | "help" => {
                println!("{}", usage());
                return exit_with(ProcessExit::Ok);
            }
            "--version" | "-V" => {
                println!("gary {}", env!("CARGO_PKG_VERSION"));
                return exit_with(ProcessExit::Ok);
            }
            _ => break,
        }
    }

    let Some(cmd) = args.next() else {
        println!("{}", usage());
        return exit_with(ProcessExit::Usage);
    };
    let rest: Vec<String> = args.collect();

    match cmd.as_str() {
        "doctor" => {
            let (ok, report) = doctor::run_doctor(&paths, &socket_path);
            println!(
                "{}",
                serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_owned())
            );
            if ok {
                exit_with(ProcessExit::Ok)
            } else {
                exit_with(ProcessExit::Error)
            }
        }
        "restore-after" => run_restore_after(&paths),
        "grant-probe" => run_grant_probe(),
        "supervise" => run_supervisor(&paths, &socket_path),
        "app" => run_app(&paths, &socket_path),
        _ => send_ipc_command(&cmd, &rest, &socket_path),
    }
}

fn run_restore_after(paths: &GaryPaths) -> ExitCode {
    let file = paths.system_restore_file();
    match SystemRestoreFile::read(&file) {
        Ok(None) => {
            println!("nothing to restore");
            exit_with(ProcessExit::Ok)
        }
        Ok(Some(state)) => {
            #[cfg(target_os = "macos")]
            {
                if state.menubar_hidden {
                    let _ok = gary_macos::spi::set_menubar_hidden(false);
                }
                if let Some(prior) = state.dock_autohide_prior {
                    let _ok = gary_macos::spi::set_dock_autohide(prior);
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = state;
            let _ignored = SystemRestoreFile::clear(&file);
            println!("restored desktop state");
            exit_with(ProcessExit::Ok)
        }
        Err(e) => {
            eprintln!("failed to read restore state: {e}");
            exit_with(ProcessExit::Error)
        }
    }
}

fn run_grant_probe() -> ExitCode {
    #[cfg(target_os = "macos")]
    let granted: Vec<&str> = gary_macos::system::preflight_permissions()
        .into_iter()
        .map(Permission::as_str)
        .collect();
    #[cfg(not(target_os = "macos"))]
    let granted: Vec<&str> = Vec::new();
    println!("{}", serde_json::json!({ "granted": granted }));
    exit_with(ProcessExit::Ok)
}

fn run_supervisor(paths: &GaryPaths, socket_path: &std::path::Path) -> ExitCode {
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("could not locate gary executable");
        return exit_with(ProcessExit::Error);
    };
    let mut sup = Supervisor::new();
    let mut action = sup.start();
    let mut virtual_ms = 0u64;

    loop {
        match action {
            SupervisorAction::SpawnChild => {
                let status = Command::new(&exe)
                    .arg("--config-dir")
                    .arg(&paths.config_dir)
                    .arg("--socket")
                    .arg(socket_path)
                    .arg("app")
                    .status();
                virtual_ms = virtual_ms.saturating_add(1_000);
                let code = status.ok().and_then(|s| s.code()).unwrap_or(1);
                action = sup.on_child_exit(code, Instant::from_millis(virtual_ms));
            }
            SupervisorAction::WaitAndSpawn(delay) => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "supervisor process sleeps between child respawns"
                )]
                std::thread::sleep(delay);
                action = sup.on_pause_elapsed().unwrap_or(SupervisorAction::NoOp);
            }
            SupervisorAction::RestoreDesktopAndExit(code) => {
                let _restored = run_restore_after(paths);
                return exit_with(code);
            }
            SupervisorAction::Exit(code) => return exit_with(code),
            SupervisorAction::NoOp => return exit_with(ProcessExit::Ok),
        }
    }
}

fn run_app(paths: &GaryPaths, socket_path: &std::path::Path) -> ExitCode {
    let Some(own_pid) = Pid::new(std::process::id() as i32) else {
        return exit_with(ProcessExit::Error);
    };
    #[cfg(target_os = "macos")]
    let displays = gary_macos::display::snapshot_displays();
    #[cfg(not(target_os = "macos"))]
    let displays = Vec::new();

    let mut driver = match ShellDriver::boot(ShellDriverConfig {
        mode: DriverMode::LiveMacos,
        paths: paths.clone(),
        own_pid,
        displays,
    }) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("gary app boot failed: {e}");
            return exit_with(ProcessExit::Error);
        }
    };

    let (_server, inbox) = match start_ipc_server(socket_path.to_path_buf()) {
        Ok(pair) => pair,
        Err(SocketError::AlreadyRunning(_)) => return exit_with(ProcessExit::AlreadyRunning),
        Err(e) => {
            eprintln!("failed to start IPC server: {e}");
            return exit_with(ProcessExit::Error);
        }
    };

    let mut now_ms = 1_000u64;
    loop {
        now_ms = now_ms.saturating_add(16);
        let _ = driver.wait_and_drain_ipc(
            &inbox,
            Duration::from_millis(16),
            Instant::from_millis(now_ms),
            WallTime::EPOCH,
        );
        if let Some(code) = driver.exited() {
            return exit_with(code);
        }
    }
}

fn send_ipc_command(cmd: &str, args: &[String], socket_path: &std::path::Path) -> ExitCode {
    let req = match parse_ipc_request(cmd, args) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("{msg}");
            return exit_with(ProcessExit::Usage);
        }
    };
    let wire = match req.encode_line() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("failed to encode request: {e}");
            return exit_with(ProcessExit::Error);
        }
    };
    let raw = match request_line(socket_path, &wire, MAX_MESSAGE_BYTES, req.timeout()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return exit_with(ProcessExit::Error);
        }
    };
    match Response::decode_line(&raw) {
        Ok(Response::Ok { value }) => {
            if let Some(s) = value.as_str() {
                println!("{s}");
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                );
            }
            exit_with(ProcessExit::Ok)
        }
        Ok(Response::Error { message }) => {
            eprintln!("error: {message}");
            exit_with(ProcessExit::Error)
        }
        Err(e) => {
            eprintln!("invalid response: {e}");
            exit_with(ProcessExit::Error)
        }
    }
}

fn parse_ipc_request(cmd: &str, args: &[String]) -> Result<Request, String> {
    match cmd {
        "ping" => Ok(Request::Ping),
        "quit" => Ok(Request::Quit),
        "list" => Ok(Request::ListPlugins),
        "stats" => Ok(Request::Stats),
        "permissions" => Ok(Request::Permissions),
        "rescan" => Ok(Request::RescanPlugins),
        "reload-config" => Ok(Request::ReloadConfig),
        "reload" => {
            let plugin = match args.first() {
                Some(raw) => Some(PluginId::parse(raw).map_err(|e| e.to_string())?),
                None => None,
            };
            Ok(Request::ReloadPlugins { plugin })
        }
        "summon" => {
            let raw = args
                .first()
                .ok_or_else(|| "summon requires <plugin[:surface]>".to_owned())?;
            Ok(Request::Summon {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
            })
        }
        "hide" => {
            let raw = args
                .first()
                .ok_or_else(|| "hide requires <plugin[:surface]>".to_owned())?;
            Ok(Request::Hide {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
            })
        }
        "toggle" => {
            let raw = args
                .first()
                .ok_or_else(|| "toggle requires <plugin[:surface]>".to_owned())?;
            Ok(Request::Toggle {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
            })
        }
        "trace" => {
            let cursor = args
                .first()
                .map(|s| s.parse::<u64>())
                .transpose()
                .map_err(|_| "trace cursor must be an integer".to_owned())?
                .unwrap_or(0);
            Ok(Request::Trace { cursor })
        }
        "request-permission" => {
            let raw = args
                .first()
                .ok_or_else(|| "request-permission requires a permission name".to_owned())?;
            Ok(Request::RequestPermission {
                permission: Permission::parse(raw).map_err(|e| e.to_string())?,
            })
        }
        "call" => {
            let plugin = args
                .first()
                .ok_or_else(|| "call requires <plugin> <method> [args...]".to_owned())?;
            let method = args
                .get(1)
                .ok_or_else(|| "call requires <plugin> <method> [args...]".to_owned())?;
            Ok(Request::Call {
                plugin: PluginId::parse(plugin).map_err(|e| e.to_string())?,
                method: method.clone(),
                args: args.iter().skip(2).cloned().collect(),
            })
        }
        other => Err(format!("unknown command \"{other}\" (run `gary --help`)")),
    }
}
