#![forbid(unsafe_code)]

//! Single-binary entrypoint for `gary` (CLI, `doctor`, `permissions`, `restore-after`, `supervise`, `app`).
//!
//! This is the ONLY crate that instantiates [`gary_macos::MacosPlatform`], injecting it as
//! `Arc<dyn Platform>` into every layer above it.

mod doctor;
mod plugin_cli;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::Duration;

use gary_config::{GaryPaths, SystemRestoreFile};
use gary_core::{Supervisor, SupervisorAction};
use gary_macos::MacosPlatform;
use gary_protocol::{MAX_MESSAGE_BYTES, ProcessExit, Request, Response};
use gary_shell::driver::start_ipc_server;
use gary_shell::{ShellDriver, ShellDriverConfig, ShellDriverError, monotonic_since, now_wall};
use gary_socket::{SocketError, request_line};
use gary_types::{Permission, Pid, Platform, PluginId, SurfaceAddress};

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
    "gary — programmable macOS 27 desktop shell (Rune + PsychoScript)

Usage:
  gary [--config-dir <dir>] [--root <dir>] [--socket <path>] <command> [args...]

Commands:
  doctor                        Run read-only environment, platform, and config checks
  permissions [check|grant [name|all]|open [name]]
                                Manage Gary's flat app-level macOS permissions
  ping                          Check whether a running gary daemon responds
  quit                          Ask the running gary daemon to shut down cleanly
  list                          List enabled plugin slots and phases
  stats                         Show frame timing and slot telemetry
  summon <plugin[:surface]>     Show a plugin surface
  hide <plugin[:surface]>       Hide a plugin surface
  toggle <plugin[:surface]>     Toggle a plugin surface
  reload [plugin]               Hot-reload one or all plugin VMs
  rescan                        Rescan plugin directories
  reload-config                 Reload shell.json, theme.json, and palette.toml
  call <plugin> <method> [...]  Invoke an exported plugin function
  trace [cursor]                Read event trace entries since cursor
  tree <plugin[:surface]>       Dump structured surface or bar tree JSON
  click <target> <key>          Send a synthetic click to a surface element
  hover <target> <key>          Send a synthetic hover to a surface element
  scroll <target> <dx> <dy>     Send a synthetic scroll delta to a surface
  key <target> <key>            Send a synthetic key press to a surface
  action <target> <name>        Invoke a named surface action
  capture <target> <path>       Capture a surface artifact (.png or .json)
  frames [seconds]              Read live frame, VM, and topic feed telemetry
  plugin <list|new|check|api|enable|disable|install|remove|sync> [...]
                                Manage, validate, and inspect Gary v2 plugins and APIs
  restore-after                 Restore menu bar / Dock if a prior run crashed
  app [--headless]              Run the live Rune Gary shell (or headless IPC daemon)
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
        if arg.starts_with("-psn_") {
            let _ = args.next();
            continue;
        }
        match arg.as_str() {
            "--config-dir" => {
                let _ = args.next();
                let Some(dir) = args.next() else {
                    eprintln!("--config-dir requires a path");
                    return exit_with(ProcessExit::Usage);
                };
                let dir_path = PathBuf::from(dir);
                paths = GaryPaths::new(
                    dir_path.clone(),
                    dir_path.join("support"),
                    socket_path.clone(),
                    dir_path.join("gary.log"),
                );
            }
            "--root" => {
                let _ = args.next();
                let Some(dir) = args.next() else {
                    eprintln!("--root requires a path");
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
        let in_app_bundle = std::env::current_exe()
            .ok()
            .is_some_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"));
        if in_app_bundle {
            let platform: Arc<dyn Platform> = Arc::new(MacosPlatform::new());
            return run_supervisor(&paths, &socket_path, platform.as_ref());
        }
        println!("{}", usage());
        return exit_with(ProcessExit::Usage);
    };
    let rest: Vec<String> = args.collect();
    let platform: Arc<dyn Platform> = Arc::new(MacosPlatform::new());

    match cmd.as_str() {
        "doctor" => {
            if let Some(code) = try_live_ipc_request(&Request::Doctor, &socket_path) {
                return code;
            }
            let (ok, report) = doctor::run_doctor(&paths, &socket_path, platform.as_ref());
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
        "permissions" | "grant-probe" => run_permissions(&rest, &socket_path, platform.as_ref()),
        "plugin" => plugin_cli::run_plugin_cli(&rest, &paths),
        "restore-after" => run_restore_after(&paths, platform.as_ref()),
        "supervise" => run_supervisor(&paths, &socket_path, platform.as_ref()),
        "app" => run_app(&rest, &paths, &socket_path, platform),
        _ => send_ipc_command(&cmd, &rest, &socket_path),
    }
}

fn try_live_ipc_request(req: &Request, socket_path: &Path) -> Option<ExitCode> {
    let wire = req.encode_line().ok()?;
    let raw = request_line(socket_path, &wire, MAX_MESSAGE_BYTES, req.timeout()).ok()?;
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
            Some(exit_with(ProcessExit::Ok))
        }
        Ok(Response::Error { message }) => {
            eprintln!("error: {message}");
            Some(exit_with(ProcessExit::Error))
        }
        Err(_) => None,
    }
}

fn run_permissions(args: &[String], socket_path: &Path, platform: &dyn Platform) -> ExitCode {
    let perms = platform.permissions();
    match args.first().map(String::as_str) {
        None | Some("check") => {
            if let Some(code) = try_live_ipc_request(&Request::Permissions, socket_path) {
                return code;
            }
            let report = perms.check_all();
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "allGranted": report.all_granted(),
                    "granted": report.granted(),
                    "missing": report.missing(),
                    "statuses": report.statuses,
                }))
                .unwrap_or_else(|_| "{}".to_owned())
            );
            exit_with(ProcessExit::Ok)
        }
        Some("grant") => match args.get(1).map(String::as_str) {
            None | Some("all") => {
                let report = perms.request_all();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_owned())
                );
                exit_with(ProcessExit::Ok)
            }
            Some(raw) => match Permission::parse(raw) {
                Ok(p) => {
                    let state = perms.request(p);
                    println!("{}", serde_json::json!({ "permission": p, "state": state }));
                    exit_with(ProcessExit::Ok)
                }
                Err(e) => {
                    eprintln!("{e}");
                    exit_with(ProcessExit::Usage)
                }
            },
        },
        Some("open") => {
            let target = match args.get(1) {
                Some(raw) => match Permission::parse(raw) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        eprintln!("{e}");
                        return exit_with(ProcessExit::Usage);
                    }
                },
                None => None,
            };
            if perms.open_settings(target) {
                exit_with(ProcessExit::Ok)
            } else {
                exit_with(ProcessExit::Error)
            }
        }
        Some(other) => {
            eprintln!("unknown permissions subcommand \"{other}\" (use check, grant, or open)");
            exit_with(ProcessExit::Usage)
        }
    }
}

fn run_restore_after(paths: &GaryPaths, platform: &dyn Platform) -> ExitCode {
    let file = paths.system_restore_file();
    match SystemRestoreFile::read(&file) {
        Ok(None) => {
            println!("nothing to restore");
            exit_with(ProcessExit::Ok)
        }
        Ok(Some(state)) => {
            if state.menubar_hidden {
                let _ok = platform.set_menubar_hidden(false);
            }
            if let Some(prior) = state.dock_autohide_prior {
                let _ok = platform.set_dock_autohide(prior);
            }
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

fn run_supervisor(paths: &GaryPaths, socket_path: &Path, platform: &dyn Platform) -> ExitCode {
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("could not locate gary executable");
        return exit_with(ProcessExit::Error);
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "supervisor process samples real monotonic clock for restart budget"
    )]
    let origin = std::time::Instant::now();
    let mut sup = Supervisor::new();
    let mut action = sup.start();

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
                let code = status.ok().and_then(|s| s.code()).unwrap_or(1);
                action = sup.on_child_exit(code, monotonic_since(origin));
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
                let _restored = run_restore_after(paths, platform);
                return exit_with(code);
            }
            SupervisorAction::Exit(code) => return exit_with(code),
            SupervisorAction::NoOp => return exit_with(ProcessExit::Ok),
        }
    }
}

fn run_app(
    args: &[String],
    paths: &GaryPaths,
    socket_path: &Path,
    platform: Arc<dyn Platform>,
) -> ExitCode {
    let Some(own_pid) = Pid::new(std::process::id() as i32) else {
        return exit_with(ProcessExit::Error);
    };
    let headless = args.iter().any(|a| a == "--headless");
    let displays = platform.snapshot_displays();
    let mut cfg_paths = paths.clone();
    cfg_paths.socket_path = socket_path.to_path_buf();

    if !headless {
        return match gary_shell::run_live_shell(ShellDriverConfig {
            platform,
            drives_system: true,
            paths: cfg_paths,
            own_pid,
            displays,
        }) {
            Ok(code) => exit_with(code),
            Err(ShellDriverError::AlreadyRunning(_)) => exit_with(ProcessExit::AlreadyRunning),
            Err(e) => {
                eprintln!("gary live shell failed: {e}");
                exit_with(ProcessExit::Error)
            }
        };
    }

    let (_server, inbox) = match start_ipc_server(socket_path.to_path_buf()) {
        Ok(pair) => pair,
        Err(SocketError::AlreadyRunning(_)) => return exit_with(ProcessExit::AlreadyRunning),
        Err(e) => {
            eprintln!("failed to start IPC server: {e}");
            return exit_with(ProcessExit::Error);
        }
    };

    let mut driver = match ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths: cfg_paths,
        own_pid,
        displays,
    }) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("gary app boot failed: {e}");
            return exit_with(ProcessExit::Error);
        }
    };

    #[expect(
        clippy::disallowed_methods,
        reason = "daemon event loop samples real monotonic clock at the OS boundary"
    )]
    let origin = std::time::Instant::now();
    loop {
        let now = monotonic_since(origin);
        let wall = now_wall();
        let _fired = driver.fire_due_timers(now, wall);
        let _sampled = driver.tick_feeds(now, wall);
        if let Some(code) = driver.exited() {
            return exit_with(code);
        }
        let wait = driver
            .next_wake_deadline()
            .map(|deadline| deadline.saturating_since(now))
            .unwrap_or(Duration::from_secs(60));
        let _handled = driver.wait_and_drain_ipc(&inbox, wait, monotonic_since(origin), now_wall());
        if let Some(code) = driver.exited() {
            return exit_with(code);
        }
    }
}

fn send_ipc_command(cmd: &str, args: &[String], socket_path: &Path) -> ExitCode {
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
        "tree" => {
            let raw = args
                .first()
                .ok_or_else(|| "tree requires <plugin[:surface]>".to_owned())?;
            Ok(Request::Tree {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
            })
        }
        "click" => {
            let raw = args
                .first()
                .ok_or_else(|| "click requires <target> <key>".to_owned())?;
            let key = args
                .get(1)
                .ok_or_else(|| "click requires <target> <key>".to_owned())?;
            Ok(Request::Click {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
                key: key.clone(),
            })
        }
        "hover" => {
            let raw = args
                .first()
                .ok_or_else(|| "hover requires <target> <key>".to_owned())?;
            let key = args
                .get(1)
                .ok_or_else(|| "hover requires <target> <key>".to_owned())?;
            Ok(Request::Hover {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
                key: key.clone(),
            })
        }
        "scroll" => {
            let raw = args
                .first()
                .ok_or_else(|| "scroll requires <target> <dx> <dy>".to_owned())?;
            let dx = args
                .get(1)
                .ok_or_else(|| "scroll requires <target> <dx> <dy>".to_owned())?
                .parse::<f64>()
                .map_err(|_| "scroll dx must be a number".to_owned())?;
            let dy = args
                .get(2)
                .ok_or_else(|| "scroll requires <target> <dx> <dy>".to_owned())?
                .parse::<f64>()
                .map_err(|_| "scroll dy must be a number".to_owned())?;
            Ok(Request::Scroll {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
                dx,
                dy,
            })
        }
        "key" => {
            let raw = args
                .first()
                .ok_or_else(|| "key requires <target> <key>".to_owned())?;
            let key = args
                .get(1)
                .ok_or_else(|| "key requires <target> <key>".to_owned())?;
            Ok(Request::Key {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
                key: key.clone(),
            })
        }
        "action" => {
            let raw = args
                .first()
                .ok_or_else(|| "action requires <target> <name>".to_owned())?;
            let name = args
                .get(1)
                .ok_or_else(|| "action requires <target> <name>".to_owned())?;
            Ok(Request::Action {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
                name: name.clone(),
            })
        }
        "capture" => {
            let raw = args
                .first()
                .ok_or_else(|| "capture requires <target> <output-path>".to_owned())?;
            let output_path = args
                .get(1)
                .ok_or_else(|| "capture requires <target> <output-path>".to_owned())?;
            Ok(Request::Capture {
                target: SurfaceAddress::parse(raw).map_err(|e| e.to_string())?,
                output_path: output_path.clone(),
            })
        }
        "frames" => {
            let seconds = args
                .first()
                .map(|s| s.parse::<u32>())
                .transpose()
                .map_err(|_| "frames seconds must be an integer".to_owned())?
                .unwrap_or(1);
            Ok(Request::Frames { seconds })
        }
        "apply-theme" => {
            let path_or_json = args
                .first()
                .ok_or_else(|| "apply-theme requires <theme.json-path | json>".to_owned())?;
            let theme_json = if path_or_json.trim_start().starts_with('{') {
                path_or_json.clone()
            } else {
                std::fs::read_to_string(path_or_json)
                    .map_err(|e| format!("failed to read theme file {path_or_json}: {e}"))?
            };
            Ok(Request::ApplyTheme { theme_json })
        }
        "replay" => {
            let file = args
                .first()
                .ok_or_else(|| "replay requires <jsonl-path> [plugin]".to_owned())?;
            let jsonl = std::fs::read_to_string(file)
                .map_err(|e| format!("failed to read replay file {file}: {e}"))?;
            let plugin = match args.get(1) {
                Some(raw) => Some(PluginId::parse(raw).map_err(|e| e.to_string())?),
                None => None,
            };
            Ok(Request::Replay {
                jsonl,
                plugin,
                span_ms: 0,
            })
        }
        other => Err(format!("unknown command \"{other}\" (run `gary --help`)")),
    }
}
