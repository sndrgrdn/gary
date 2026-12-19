//! Global CLI path flags and exact path resolution shared with the supervisor child.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gary_config::GaryPaths;

/// Raw path overrides collected from global CLI flags before resolution.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathOverrides {
    pub config_dir: Option<PathBuf>,
    pub support_dir: Option<PathBuf>,
    pub log_path: Option<PathBuf>,
    pub root: Option<PathBuf>,
    pub socket_path: Option<PathBuf>,
    pub daemon_socket: Option<PathBuf>,
}

/// Result of parsing global path flags and locating the subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedCommand {
    Help,
    Version,
    Run {
        paths: GaryPaths,
        daemon_socket: Option<PathBuf>,
        command: Option<String>,
        args: Vec<String>,
    },
}

fn default_socket_path() -> PathBuf {
    std::env::temp_dir().join("gary.sock")
}

/// Resolves default paths from the process environment once at startup.
#[must_use]
pub fn default_config_paths() -> GaryPaths {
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

/// Resolves all four paths order-independently from explicit overrides.
///
/// `--config-dir` derives `support/` and `gary.log` beside it unless `--support-dir` or `--log`
/// is given explicitly; `--root` supplies isolated defaults for all four paths.
#[must_use]
pub fn resolve_paths(overrides: &PathOverrides) -> GaryPaths {
    let defaults = default_config_paths();
    let root_paths = overrides.root.as_deref().map(GaryPaths::under_root);
    let config_overridden = overrides.config_dir.is_some();
    let config_dir = overrides
        .config_dir
        .clone()
        .or_else(|| root_paths.as_ref().map(|paths| paths.config_dir.clone()))
        .unwrap_or(defaults.config_dir);

    let (default_support_dir, default_log_path) = if config_overridden {
        (config_dir.join("support"), config_dir.join("gary.log"))
    } else if let Some(root_paths) = &root_paths {
        (root_paths.support_dir.clone(), root_paths.log_path.clone())
    } else {
        (defaults.support_dir.clone(), defaults.log_path.clone())
    };

    let support_dir = overrides.support_dir.clone().unwrap_or(default_support_dir);
    let log_path = overrides.log_path.clone().unwrap_or(default_log_path);
    let socket_path = overrides
        .socket_path
        .clone()
        .or_else(|| root_paths.as_ref().map(|paths| paths.socket_path.clone()))
        .unwrap_or(defaults.socket_path);

    GaryPaths::new(config_dir, support_dir, socket_path, log_path)
}

/// Parses leading global flags into overrides and an optional subcommand.
///
/// Returns `Err(message)` for a missing flag value; unknown flags stop parsing and become the
/// command so existing IPC error reporting stays unchanged.
pub fn parse_global_args(args: Vec<String>) -> Result<ParsedCommand, String> {
    let mut overrides = PathOverrides::default();
    let mut index = 0usize;
    while let Some(arg) = args.get(index) {
        if arg.starts_with("-psn_") {
            index += 1;
            continue;
        }
        let take_value = |index: &mut usize, flag: &str| -> Result<String, String> {
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| format!("{flag} requires a path"))
        };
        match arg.as_str() {
            "--config-dir" => {
                overrides.config_dir = Some(PathBuf::from(take_value(&mut index, "--config-dir")?));
            }
            "--root" => {
                overrides.root = Some(PathBuf::from(take_value(&mut index, "--root")?));
            }
            "--support-dir" => {
                overrides.support_dir =
                    Some(PathBuf::from(take_value(&mut index, "--support-dir")?));
            }
            "--log" => {
                overrides.log_path = Some(PathBuf::from(take_value(&mut index, "--log")?));
            }
            "--socket" => {
                overrides.socket_path = Some(PathBuf::from(take_value(&mut index, "--socket")?));
            }
            "--daemon-socket" => {
                overrides.daemon_socket =
                    Some(PathBuf::from(take_value(&mut index, "--daemon-socket")?));
            }
            "-h" | "--help" | "help" => return Ok(ParsedCommand::Help),
            "--version" | "-V" => return Ok(ParsedCommand::Version),
            _ => break,
        }
        index += 1;
    }

    let paths = resolve_paths(&overrides);
    let command = args.get(index).cloned();
    let rest = if command.is_some() {
        args.get(index + 1..).unwrap_or(&[]).to_vec()
    } else {
        Vec::new()
    };
    Ok(ParsedCommand::Run {
        paths,
        daemon_socket: overrides.daemon_socket,
        command,
        args: rest,
    })
}

fn base_path_args(paths: &GaryPaths) -> Vec<OsString> {
    vec![
        OsString::from("--config-dir"),
        paths.config_dir.as_os_str().to_os_string(),
        OsString::from("--support-dir"),
        paths.support_dir.as_os_str().to_os_string(),
        OsString::from("--socket"),
        paths.socket_path.as_os_str().to_os_string(),
        OsString::from("--log"),
        paths.log_path.as_os_str().to_os_string(),
    ]
}

/// Builds the exact argument vector that `supervise` forwards to its `gary app` child.
#[must_use]
pub fn supervisor_child_args(paths: &GaryPaths) -> Vec<OsString> {
    let mut args = base_path_args(paths);
    args.push(OsString::from("app"));
    args
}

/// Builds the argument vector that `supervise` forwards to `gary app`, including `--daemon-socket`.
#[must_use]
pub fn supervisor_child_args_with_daemon(paths: &GaryPaths, daemon_socket: &Path) -> Vec<OsString> {
    let mut args = base_path_args(paths);
    args.push(OsString::from("--daemon-socket"));
    args.push(daemon_socket.as_os_str().to_os_string());
    args.push(OsString::from("app"));
    args
}
