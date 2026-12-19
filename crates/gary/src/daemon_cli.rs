//! Unified `gary` CLI commands talking to `garyd.sock` (`daemon`, `launcher`, `theme`, `emit`).

use std::error::Error;
use std::fmt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use gary_client::{ClientError, GaryClient};
use gary_protocol::ProcessExit;
use garyd_core::{BusMessage, ClientId};

/// Action emitted by `gary launcher` over `garyd.sock`.
pub const LAUNCHER_TOGGLE_ACTION: &str = "gary-launcher:toggle";

/// Action emitted by `gary theme` over `garyd.sock`.
pub const THEME_TOGGLE_ACTION: &str = "gary-theme:toggle";

const RPC_TIMEOUT: Duration = Duration::from_secs(2);

/// Parsed `gary daemon` subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonSubcommand {
    /// Start the `garyd` daemon process.
    Start,
    /// Query whether `garyd` responds on its Unix socket.
    Status,
    /// Emit a named bus action over `garyd.sock`.
    Emit { action: String },
}

/// Error communicating with `garyd.sock` from the CLI.
#[derive(Debug)]
pub enum DaemonCliError {
    NotRunning {
        socket: PathBuf,
        source: ClientError,
    },
    Protocol(ClientError),
    DaemonError(String),
}

impl fmt::Display for DaemonCliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning { socket, source } => write!(
                f,
                "garyd is not running at {}: {source} (start it with `gary daemon`)",
                socket.display()
            ),
            Self::Protocol(err) => write!(f, "garyd bus error: {err}"),
            Self::DaemonError(msg) => write!(f, "garyd error: {msg}"),
        }
    }
}

impl Error for DaemonCliError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::NotRunning { source, .. } | Self::Protocol(source) => Some(source),
            Self::DaemonError(_) => None,
        }
    }
}

/// Parses arguments to `gary daemon [start|status|emit <action>]`.
pub fn parse_daemon_subcommand(args: &[String]) -> Result<DaemonSubcommand, String> {
    match args.first().map(String::as_str) {
        None => Ok(DaemonSubcommand::Start),
        Some("start") if args.len() == 1 => Ok(DaemonSubcommand::Start),
        Some("status") if args.len() == 1 => Ok(DaemonSubcommand::Status),
        Some("emit") => {
            let action = parse_emit_action(args.get(1..).unwrap_or(&[]))?;
            Ok(DaemonSubcommand::Emit {
                action: action.to_owned(),
            })
        }
        Some(other) => Err(format!(
            "unknown daemon subcommand \"{other}\" (use `gary daemon [start|status|emit <action>]`)"
        )),
    }
}

/// Parses arguments to `gary emit <action>`.
pub fn parse_emit_action(args: &[String]) -> Result<&str, String> {
    match args {
        [action] if !action.trim().is_empty() => Ok(action.as_str()),
        [] => Err("emit requires <action>".to_owned()),
        [_] => Err("emit action must not be empty".to_owned()),
        _ => Err("emit accepts a single <action> argument".to_owned()),
    }
}

fn connect_cli(socket_path: &Path) -> Result<GaryClient, DaemonCliError> {
    GaryClient::connect(socket_path, "gary-cli").map_err(|source| DaemonCliError::NotRunning {
        socket: socket_path.to_path_buf(),
        source,
    })
}

fn await_pong(client: &mut GaryClient) -> Result<(), DaemonCliError> {
    client.ping().map_err(DaemonCliError::Protocol)?;
    client
        .set_read_timeout(Some(RPC_TIMEOUT))
        .map_err(DaemonCliError::Protocol)?;
    loop {
        match client.read_message().map_err(DaemonCliError::Protocol)? {
            Some(BusMessage::Pong) => return Ok(()),
            Some(BusMessage::Error { message }) => {
                return Err(DaemonCliError::DaemonError(message));
            }
            Some(_) => {}
            None => return Err(DaemonCliError::Protocol(ClientError::Closed)),
        }
    }
}

/// Pings `garyd` at `socket_path` and returns the assigned [`ClientId`] on `Pong`.
pub fn ping_daemon(socket_path: &Path) -> Result<ClientId, DaemonCliError> {
    let mut client = connect_cli(socket_path)?;
    let id = client.client_id();
    await_pong(&mut client)?;
    Ok(id)
}

/// Emits `BusRequest::EmitAction { action }` over `socket_path` and waits for a `Ping`/`Pong`
/// barrier so `garyd` has processed and fanned out the action before the connection closes.
pub fn emit_action(socket_path: &Path, action: &str) -> Result<(), DaemonCliError> {
    let mut client = connect_cli(socket_path)?;
    client
        .emit_action(action)
        .map_err(DaemonCliError::Protocol)?;
    await_pong(&mut client)
}

fn locate_garyd_binary() -> PathBuf {
    #[expect(
        clippy::disallowed_methods,
        reason = "binary lookup reads PATH once at CLI exec boundary"
    )]
    let path_var = std::env::var_os("PATH");
    if let Ok(exe) = std::env::current_exe()
        && let Some(resolved) = crate::supervise::resolve_binary("garyd", &exe, path_var.as_deref())
    {
        return resolved;
    }
    PathBuf::from("garyd")
}

fn run_emit_action(socket_path: &Path, action: &str) -> ProcessExit {
    match emit_action(socket_path, action) {
        Ok(()) => {
            println!("{action}");
            ProcessExit::Ok
        }
        Err(err) => {
            eprintln!("{err}");
            ProcessExit::Error
        }
    }
}

fn run_toggle_action(name: &str, action: &str, args: &[String], socket_path: &Path) -> ProcessExit {
    if !args.is_empty() {
        eprintln!("{name} takes no arguments");
        return ProcessExit::Usage;
    }
    run_emit_action(socket_path, action)
}

/// Executes `gary daemon [start|status|emit <action>]`.
#[must_use]
pub fn run_daemon(args: &[String], socket_path: &Path, config_dir: Option<&Path>) -> ProcessExit {
    let subcmd = match parse_daemon_subcommand(args) {
        Ok(s) => s,
        Err(msg) => {
            eprintln!("{msg}");
            return ProcessExit::Usage;
        }
    };

    match subcmd {
        DaemonSubcommand::Status => match ping_daemon(socket_path) {
            Ok(client_id) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "running": true,
                        "socket": socket_path.display().to_string(),
                        "clientId": client_id.0,
                    }))
                    .unwrap_or_else(|_| "{}".to_owned())
                );
                ProcessExit::Ok
            }
            Err(err) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "running": false,
                        "socket": socket_path.display().to_string(),
                        "error": err.to_string(),
                    }))
                    .unwrap_or_else(|_| "{}".to_owned())
                );
                ProcessExit::Error
            }
        },
        DaemonSubcommand::Emit { action } => run_emit_action(socket_path, &action),
        DaemonSubcommand::Start => {
            let bin = locate_garyd_binary();
            let mut cmd = Command::new(&bin);
            cmd.arg("--socket").arg(socket_path);
            if let Some(dir) = config_dir {
                cmd.arg("--config-dir").arg(dir);
            }
            let err = cmd.exec();
            eprintln!("failed to start garyd ({}): {err}", bin.display());
            ProcessExit::Error
        }
    }
}

/// Executes `gary launcher` (emits `gary-launcher:toggle` over `garyd.sock`).
#[must_use]
pub fn run_launcher(args: &[String], socket_path: &Path) -> ProcessExit {
    run_toggle_action("launcher", LAUNCHER_TOGGLE_ACTION, args, socket_path)
}

/// Executes `gary theme` (emits `gary-theme:toggle` over `garyd.sock`).
#[must_use]
pub fn run_theme(args: &[String], socket_path: &Path) -> ProcessExit {
    run_toggle_action("theme", THEME_TOGGLE_ACTION, args, socket_path)
}

/// Executes `gary emit <action>` (emits an arbitrary bus action over `garyd.sock`).
#[must_use]
pub fn run_emit(args: &[String], socket_path: &Path) -> ProcessExit {
    let action = match parse_emit_action(args) {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("{msg}");
            return ProcessExit::Usage;
        }
    };
    run_emit_action(socket_path, action)
}
