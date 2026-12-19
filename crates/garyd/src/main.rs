#![forbid(unsafe_code)]

//! `garyd` binary entrypoint: headless Hyper key, global hotkey, and live theme bus daemon.

use std::path::PathBuf;
use std::sync::Arc;

use gary_config::{Palette, Theme};
use gary_macos::MacosPlatform;
use gary_macos::signals::install_shutdown_signals;
use gary_types::Platform;
use garyd::{PlatformEffectsSink, start_daemon_with_keys_path};
use garyd_core::KeysConfig;

const USAGE: &str = "\
garyd - headless Gary base daemon

Usage:
  garyd [--socket <path>] [--config-dir <path>]

Options:
  --socket <path>      Unix socket path (default: $TMPDIR/garyd.sock)
  --config-dir <path>  Config directory for palette.toml and keys.toml (default: ~/.config/gary)
  -h, --help           Show this help message";

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedArgs {
    Help,
    Run {
        config_dir: PathBuf,
        socket_path: PathBuf,
    },
}

#[expect(
    clippy::disallowed_methods,
    reason = "daemon entrypoint resolves HOME/TMPDIR at the OS process boundary"
)]
fn default_paths() -> (PathBuf, PathBuf) {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let config_dir = home.join(".config").join("gary");
    let tmp = std::env::var_os("TMPDIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    (config_dir, tmp.join("garyd.sock"))
}

fn parse_args_with_defaults(
    args: &[String],
    default_config_dir: PathBuf,
    default_socket_path: PathBuf,
) -> Result<ParsedArgs, String> {
    let mut config_dir = default_config_dir;
    let mut socket_path = default_socket_path;
    let mut index = 0usize;

    while let Some(arg) = args.get(index) {
        match arg.as_str() {
            "-h" | "--help" => return Ok(ParsedArgs::Help),
            "--socket" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--socket requires a path".to_owned())?;
                socket_path = PathBuf::from(value);
            }
            "--config-dir" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| "--config-dir requires a path".to_owned())?;
                config_dir = PathBuf::from(value);
            }
            other => {
                return Err(format!(
                    "unknown argument \"{other}\" (run `garyd --help` for usage)"
                ));
            }
        }
        index += 1;
    }

    Ok(ParsedArgs::Run {
        config_dir,
        socket_path,
    })
}

fn main() {
    let (default_config_dir, default_socket_path) = default_paths();
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let (config_dir, sock) =
        match parse_args_with_defaults(&raw_args, default_config_dir, default_socket_path) {
            Ok(ParsedArgs::Help) => {
                println!("{USAGE}");
                return;
            }
            Ok(ParsedArgs::Run {
                config_dir,
                socket_path,
            }) => (config_dir, socket_path),
            Err(err) => {
                eprintln!("garyd: {err}");
                std::process::exit(64);
            }
        };

    let shutdown_signal = match install_shutdown_signals() {
        Ok(sig) => sig,
        Err(err) => {
            eprintln!("garyd: {err}");
            std::process::exit(1);
        }
    };

    let palette_path = config_dir.join("palette.toml");
    let palette = std::fs::read_to_string(&palette_path)
        .ok()
        .and_then(|raw| Palette::parse_toml(&raw).ok())
        .unwrap_or_default();
    let theme = Theme::from_palette(&palette);

    let keys_path = config_dir.join("keys.toml");
    let keys = std::fs::read_to_string(&keys_path)
        .ok()
        .and_then(|raw| match KeysConfig::parse_toml(&raw) {
            Ok(cfg) => Some(cfg),
            Err(err) => {
                eprintln!("garyd: {err}");
                None
            }
        })
        .unwrap_or_default();

    let platform: Arc<dyn Platform> = Arc::new(MacosPlatform::new());
    let sink = Arc::new(
        PlatformEffectsSink::new(platform, Some(palette_path))
            .with_refresh_hook(Arc::new(gary_macos::hyperkey::refresh_after_wake)),
    );
    let handle = match start_daemon_with_keys_path(sock.clone(), theme, keys, Some(keys_path), sink)
    {
        Ok(h) => Arc::new(h),
        Err(err) => {
            eprintln!("garyd: {err}");
            std::process::exit(1);
        }
    };
    drop(handle.update_displays(gary_macos::display::snapshot_displays()));

    let display_trigger = gary_macos::wake::MainLoopTrigger::new();
    let reconfig_trigger = display_trigger.clone();
    let display_observer = match gary_macos::display::DisplayReconfigObserver::new(move || {
        reconfig_trigger.signal();
    }) {
        Ok(obs) => Some(obs),
        Err(err) => {
            eprintln!("garyd: display reconfiguration observer disabled: {err}");
            None
        }
    };

    let wake_trigger = display_trigger.clone();
    let wake_handle = Arc::clone(&handle);
    let wake_observer = match gary_macos::wake::SystemWakeObserver::new(move |event| {
        drop(wake_handle.refresh_input());
        if event == gary_macos::wake::SystemWakeEvent::PoweredOn {
            wake_trigger.signal();
        }
    }) {
        Ok(obs) => Some(obs),
        Err(err) => {
            eprintln!("garyd: system wake observer disabled: {err}");
            None
        }
    };

    eprintln!("garyd listening on {}", sock.display());
    let refresh_handle = Arc::clone(&handle);
    let run_result = gary_macos::wake::run_main_runloop_until(
        display_trigger,
        move || {
            drop(refresh_handle.update_displays(gary_macos::display::snapshot_displays()));
        },
        move || {
            if let Err(err) = shutdown_signal.wait() {
                eprintln!("garyd: signal wait failed: {err}");
            }
        },
    );
    drop(wake_observer);
    drop(display_observer);
    if let Ok(h) = Arc::try_unwrap(handle) {
        h.shutdown();
    }
    if let Err(err) = run_result {
        eprintln!("garyd: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_uses_defaults_when_empty() {
        let parsed = parse_args_with_defaults(
            &[],
            PathBuf::from("/default/config"),
            PathBuf::from("/default/garyd.sock"),
        );
        assert_eq!(
            parsed,
            Ok(ParsedArgs::Run {
                config_dir: PathBuf::from("/default/config"),
                socket_path: PathBuf::from("/default/garyd.sock"),
            })
        );
    }

    #[test]
    fn parse_args_overrides_socket_and_config_dir() {
        let args = vec![
            "--socket".to_owned(),
            "/tmp/custom.sock".to_owned(),
            "--config-dir".to_owned(),
            "/tmp/cfg".to_owned(),
        ];
        let parsed = parse_args_with_defaults(
            &args,
            PathBuf::from("/default/config"),
            PathBuf::from("/default/garyd.sock"),
        );
        assert_eq!(
            parsed,
            Ok(ParsedArgs::Run {
                config_dir: PathBuf::from("/tmp/cfg"),
                socket_path: PathBuf::from("/tmp/custom.sock"),
            })
        );
    }

    #[test]
    fn parse_args_handles_help_and_errors() {
        assert_eq!(
            parse_args_with_defaults(
                &["--help".to_owned()],
                PathBuf::from("/c"),
                PathBuf::from("/s"),
            ),
            Ok(ParsedArgs::Help)
        );
        assert!(
            parse_args_with_defaults(
                &["--socket".to_owned()],
                PathBuf::from("/c"),
                PathBuf::from("/s"),
            )
            .is_err()
        );
        assert!(
            parse_args_with_defaults(
                &["--config-dir".to_owned()],
                PathBuf::from("/c"),
                PathBuf::from("/s"),
            )
            .is_err()
        );
        assert!(
            parse_args_with_defaults(
                &["--bogus".to_owned()],
                PathBuf::from("/c"),
                PathBuf::from("/s"),
            )
            .is_err()
        );
    }
}
