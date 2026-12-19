//! Standalone CLI wrapper for `gary-launcher`, delegating overlay hosting to
//! [`gary_launcher::host`].

#![forbid(unsafe_code)]

use std::path::PathBuf;

use gary_client::default_socket_path;
use gary_launcher::{
    DEFAULT_HOTKEY, EmbeddedLauncherConfig, run_headless_launcher, run_standalone_launcher,
};
use gary_types::Hotkey;

struct CliConfig {
    launcher: EmbeddedLauncherConfig,
    headless: bool,
}

fn parse_args() -> Result<Option<CliConfig>, String> {
    let mut hotkey_spec = DEFAULT_HOTKEY.to_owned();
    let mut socket_path = default_socket_path();
    let mut open = false;
    let mut headless = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "Usage: gary-launcher [--hotkey <SPEC>] [--socket <PATH>] [--open] [--headless]\n\
                     \n\
                     Options:\n\
                       --hotkey <SPEC>  Global toggle hotkey (default: {DEFAULT_HOTKEY})\n\
                       --socket <PATH>  garyd Unix socket path\n\
                       --open           Show the floating launcher panel immediately on startup\n\
                       --headless       Run without creating a native Rune overlay window"
                );
                return Ok(None);
            }
            "--hotkey" => {
                hotkey_spec = args
                    .next()
                    .ok_or_else(|| "--hotkey requires a value".to_owned())?;
            }
            "--socket" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--socket requires a path".to_owned())?;
                socket_path = PathBuf::from(raw);
            }
            "--open" => {
                open = true;
            }
            "--headless" => {
                headless = true;
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }

    let hotkey = Hotkey::parse(&hotkey_spec)
        .map_err(|err| format!("invalid --hotkey {hotkey_spec:?}: {err}"))?;

    let mut launcher = EmbeddedLauncherConfig::new(socket_path);
    launcher.hotkey = Some(hotkey);
    launcher.open = open;

    Ok(Some(CliConfig { launcher, headless }))
}

fn main() {
    let config = match parse_args() {
        Ok(Some(cfg)) => cfg,
        Ok(None) => return,
        Err(err) => {
            eprintln!("gary-launcher: {err}");
            std::process::exit(2);
        }
    };

    if config.headless {
        run_headless_launcher(config.launcher);
    } else {
        run_standalone_launcher(config.launcher);
    }
}
