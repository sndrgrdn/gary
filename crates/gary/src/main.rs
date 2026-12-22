#![forbid(unsafe_code)]

//! Single-binary entrypoint for `gary` (CLI, `doctor`, `permissions`, `restore-after`, `supervise`, `app`).
//!
//! This is the ONLY crate that instantiates [`gary_macos::MacosPlatform`], injecting it as
//! `Arc<dyn Platform>` into every layer above it.

mod doctor;
mod plugin_cli;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use gary::daemon_cli;
use gary::login;
use gary::paths::{ParsedCommand, parse_global_args};
use gary::supervise;
use gary_config::{GaryPaths, SystemRestoreFile};
use gary_macos::MacosPlatform;
use gary_protocol::{MAX_MESSAGE_BYTES, ProcessExit, Request, Response};
use gary_shell::driver::start_ipc_server;
use gary_shell::{ShellDriver, ShellDriverConfig, ShellDriverError, monotonic_since, now_wall};
use gary_socket::{SocketError, request_line};
use gary_types::{Permission, Pid, Platform, SurfaceAddress};

fn usage() -> &'static str {
    "gary — programmable macOS 27 desktop shell (Rune)

Usage:
  gary [--config-dir <dir>] [--root <dir>] [--support-dir <dir>] [--log <path>] [--socket <path>] [--daemon-socket <path>] <command> [args...]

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
  reload-config                 Reload shell.json, theme.json, and palette.toml
  trace [cursor]                Read event trace entries since cursor
  tree <plugin[:surface]>       Dump structured surface or bar tree JSON
  click <target> <key>          Send a synthetic click to a surface element
  hover <target> <key>          Send a synthetic hover to a surface element
  scroll <target> <dx> <dy>     Send a synthetic scroll delta to a surface
  key <target> <key>            Send a synthetic key press to a surface
  action <target> <name>        Invoke a named surface action
  capture <target> <path>       Capture a surface artifact (.png or .json)
  frames [seconds]              Read live frame, VM, and topic feed telemetry
  plugin <list|enable|disable> [...]
                                List, enable, or disable compiled-in Gary widgets
  daemon [start|status|emit <action>]
                                Start garyd, check status, or emit a bus action
  emit <action>                 Emit a named bus action over garyd.sock
  login [on|off|status]         Manage the LaunchAgent login item
  restore-after                 Restore menu bar / Dock if a prior run crashed
  app [--headless]              Run the live Rune Gary shell (or headless IPC daemon)
  supervise                     Run the full Gary stack under the M11 crash supervisor"
}

fn exit_with(code: ProcessExit) -> ExitCode {
    ExitCode::from((code.code() & 0xff) as u8)
}

fn main() -> ExitCode {
    let (paths, daemon_socket, command, rest) =
        match parse_global_args(std::env::args().skip(1).collect()) {
            Ok(ParsedCommand::Help) => {
                println!("{}", usage());
                return exit_with(ProcessExit::Ok);
            }
            Ok(ParsedCommand::Version) => {
                println!("gary {}", env!("CARGO_PKG_VERSION"));
                return exit_with(ProcessExit::Ok);
            }
            Ok(ParsedCommand::Run {
                paths,
                daemon_socket,
                command,
                args,
            }) => (paths, daemon_socket, command, args),
            Err(message) => {
                eprintln!("{message}");
                return exit_with(ProcessExit::Usage);
            }
        };
    let daemon_socket_path = daemon_socket.unwrap_or_else(gary_client::default_socket_path);
    let platform: Arc<dyn Platform> = Arc::new(MacosPlatform::new());

    let Some(cmd) = command else {
        let in_app_bundle = std::env::current_exe()
            .ok()
            .is_some_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"));
        if in_app_bundle {
            return run_supervisor(&paths, &daemon_socket_path, platform.as_ref());
        }
        println!("{}", usage());
        return exit_with(ProcessExit::Usage);
    };

    match cmd.as_str() {
        "doctor" => {
            if let Some(code) = try_live_ipc_request(&Request::Doctor, &paths.socket_path) {
                return code;
            }
            let (ok, report) = doctor::run_doctor(&paths, &paths.socket_path, platform.as_ref());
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
        "permissions" => run_permissions(&rest, &paths.socket_path, platform.as_ref()),
        "plugin" => plugin_cli::run_plugin_cli(&rest, &paths),
        "daemon" => exit_with(daemon_cli::run_daemon(
            &rest,
            &daemon_socket_path,
            Some(paths.config_dir.as_path()),
        )),
        "emit" => exit_with(daemon_cli::run_emit(&rest, &daemon_socket_path)),
        "login" => exit_with(login::run_login(&rest, &paths.log_path)),
        "restore-after" => run_restore_after(&paths, platform.as_ref()),
        "supervise" => run_supervisor(&paths, &daemon_socket_path, platform.as_ref()),
        "app" => run_app(&rest, &paths, daemon_socket_path, platform),
        _ => send_ipc_command(&cmd, &rest, &paths.socket_path),
    }
}

fn print_response_value(value: &serde_json::Value) {
    if let Some(s) = value.as_str() {
        println!("{s}");
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(value).unwrap_or_default()
        );
    }
}

fn request_response(req: &Request, socket_path: &Path) -> Result<Response, String> {
    let wire = req
        .encode_line()
        .map_err(|e| format!("failed to encode request: {e}"))?;
    let raw = request_line(socket_path, &wire, MAX_MESSAGE_BYTES, req.timeout())
        .map_err(|e| e.to_string())?;
    Response::decode_line(&raw).map_err(|e| format!("invalid response: {e}"))
}

fn try_live_ipc_request(req: &Request, socket_path: &Path) -> Option<ExitCode> {
    match request_response(req, socket_path).ok()? {
        Response::Ok { value } => {
            print_response_value(&value);
            Some(exit_with(ProcessExit::Ok))
        }
        Response::Error { message } => {
            eprintln!("error: {message}");
            Some(exit_with(ProcessExit::Error))
        }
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
            let mut failures = Vec::new();
            if state.menubar_hidden && !platform.set_menubar_hidden(false) {
                failures.push("failed to restore menu bar visibility");
            }
            if let Some(prior) = state.dock_autohide_prior
                && !platform.set_dock_autohide(prior)
            {
                failures.push("failed to restore Dock auto-hide state");
            }
            if !failures.is_empty() {
                eprintln!("restore incomplete: {}", failures.join("; "));
                return exit_with(ProcessExit::Error);
            }
            if let Err(e) = SystemRestoreFile::clear(&file) {
                eprintln!("failed to clear restore state: {e}");
                return exit_with(ProcessExit::Error);
            }
            println!("restored desktop state");
            exit_with(ProcessExit::Ok)
        }
        Err(e) => {
            eprintln!("failed to read restore state: {e}");
            exit_with(ProcessExit::Error)
        }
    }
}

fn run_supervisor(paths: &GaryPaths, daemon_socket: &Path, platform: &dyn Platform) -> ExitCode {
    let _ = gary_macos::spi::set_process_display_name("Gary Supervisor");
    exit_with(supervise::run_supervisor(paths, daemon_socket, || {
        let _restored = run_restore_after(paths, platform);
    }))
}

fn run_app(
    args: &[String],
    paths: &GaryPaths,
    daemon_socket: PathBuf,
    platform: Arc<dyn Platform>,
) -> ExitCode {
    let Some(own_pid) = Pid::new(std::process::id() as i32) else {
        return exit_with(ProcessExit::Error);
    };
    let headless = args.iter().any(|a| a == "--headless");
    let displays = platform.snapshot_displays();

    if !headless {
        return match gary_shell::live::run_live_shell_with_bridge(
            ShellDriverConfig {
                platform,
                drives_system: true,
                paths: paths.clone(),
                own_pid,
                displays,
                extra_builtins: Vec::new(),
            },
            Some(daemon_socket),
            |app, bridge| {
                vec![
                    Box::new(gary_launcher::attach_launcher_overlay(app, bridge.clone())),
                    Box::new(gary_theme::attach_theme_overlay(app, bridge.clone())),
                    Box::new(gary_equalizer::attach_equalizer_overlay(
                        app,
                        bridge.clone(),
                    )),
                    Box::new(gary_camera::attach_camera_overlay(app, bridge)),
                ]
            },
        ) {
            Ok(code) => exit_with(code),
            Err(ShellDriverError::AlreadyRunning(_)) => exit_with(ProcessExit::AlreadyRunning),
            Err(e) => {
                eprintln!("gary live shell failed: {e}");
                exit_with(ProcessExit::Error)
            }
        };
    }

    let (_server, inbox) = match start_ipc_server(paths.socket_path.clone()) {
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
        paths: paths.clone(),
        own_pid,
        displays,
        extra_builtins: Vec::new(),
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
    match request_response(&req, socket_path) {
        Ok(Response::Ok { value }) => {
            print_response_value(&value);
            exit_with(ProcessExit::Ok)
        }
        Ok(Response::Error { message }) => {
            eprintln!("error: {message}");
            exit_with(ProcessExit::Error)
        }
        Err(e) => {
            eprintln!("{e}");
            exit_with(ProcessExit::Error)
        }
    }
}

fn required_arg<'a>(args: &'a [String], index: usize, usage: &str) -> Result<&'a str, String> {
    args.get(index)
        .map(String::as_str)
        .ok_or_else(|| usage.to_owned())
}

fn parse_target(raw: &str) -> Result<SurfaceAddress, String> {
    SurfaceAddress::parse(raw).map_err(|e| e.to_string())
}

fn target_request(
    args: &[String],
    usage: &str,
    make: impl FnOnce(SurfaceAddress) -> Request,
) -> Result<Request, String> {
    let raw = required_arg(args, 0, usage)?;
    Ok(make(parse_target(raw)?))
}

fn target_and_text(args: &[String], usage: &str) -> Result<(SurfaceAddress, String), String> {
    let raw = required_arg(args, 0, usage)?;
    let text = required_arg(args, 1, usage)?;
    Ok((parse_target(raw)?, text.to_owned()))
}

fn parse_ipc_request(cmd: &str, args: &[String]) -> Result<Request, String> {
    match cmd {
        "ping" => Ok(Request::Ping),
        "quit" => Ok(Request::Quit),
        "list" => Ok(Request::ListPlugins),
        "stats" => Ok(Request::Stats),
        "reload-config" => Ok(Request::ReloadConfig),
        "summon" => target_request(args, "summon requires <plugin[:surface]>", |target| {
            Request::Summon { target }
        }),
        "hide" => target_request(args, "hide requires <plugin[:surface]>", |target| {
            Request::Hide { target }
        }),
        "toggle" => target_request(args, "toggle requires <plugin[:surface]>", |target| {
            Request::Toggle { target }
        }),
        "tree" => target_request(args, "tree requires <plugin[:surface]>", |target| {
            Request::Tree { target }
        }),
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
            let raw = required_arg(args, 0, "request-permission requires a permission name")?;
            Ok(Request::RequestPermission {
                permission: Permission::parse(raw).map_err(|e| e.to_string())?,
            })
        }
        "click" => {
            let (target, key) = target_and_text(args, "click requires <target> <key>")?;
            Ok(Request::Click { target, key })
        }
        "hover" => {
            let (target, key) = target_and_text(args, "hover requires <target> <key>")?;
            Ok(Request::Hover { target, key })
        }
        "scroll" => {
            let usage = "scroll requires <target> <dx> <dy>";
            let raw = required_arg(args, 0, usage)?;
            let dx = required_arg(args, 1, usage)?
                .parse::<f64>()
                .map_err(|_| "scroll dx must be a number".to_owned())?;
            let dy = required_arg(args, 2, usage)?
                .parse::<f64>()
                .map_err(|_| "scroll dy must be a number".to_owned())?;
            Ok(Request::Scroll {
                target: parse_target(raw)?,
                dx,
                dy,
            })
        }
        "key" => {
            let (target, key) = target_and_text(args, "key requires <target> <key>")?;
            Ok(Request::Key { target, key })
        }
        "action" => {
            let (target, name) = target_and_text(args, "action requires <target> <name>")?;
            Ok(Request::Action { target, name })
        }
        "capture" => {
            let (target, output_path) =
                target_and_text(args, "capture requires <target> <output-path>")?;
            Ok(Request::Capture {
                target,
                output_path,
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
            let path_or_json =
                required_arg(args, 0, "apply-theme requires <theme.json-path | json>")?;
            let theme_json = if path_or_json.trim_start().starts_with('{') {
                path_or_json.to_owned()
            } else {
                std::fs::read_to_string(path_or_json)
                    .map_err(|e| format!("failed to read theme file {path_or_json}: {e}"))?
            };
            Ok(Request::ApplyTheme { theme_json })
        }
        other => Err(format!("unknown command \"{other}\" (run `gary --help`)")),
    }
}
