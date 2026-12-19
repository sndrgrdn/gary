//! Resident `gary-launcher` client binary connecting to `garyd` with standalone fallback.

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use gary_client::{BusMode, GaryClient, default_socket_path};
use gary_config::{Palette, Theme};
use gary_launcher::{
    LauncherEffect, LauncherState, TOGGLE_ACTION, handle_bus_message, render_launcher,
    scan_app_dirs,
};
use gary_types::Hotkey;
use gary_ui::ThemeTokens;
use garyd_core::{BusTopic, HotkeyBinding};

const DEFAULT_HOTKEY: &str = "cmd+space";

struct CliConfig {
    hotkey: Hotkey,
    socket_path: PathBuf,
}

#[expect(
    clippy::disallowed_methods,
    reason = "binary entrypoint resolves HOME at the OS process boundary"
)]
fn resolve_user_paths() -> (PathBuf, Vec<PathBuf>) {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let palette_path = home.join(".config").join("gary").join("palette.toml");
    let app_dirs = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        home.join("Applications"),
    ];
    (palette_path, app_dirs)
}

#[expect(
    clippy::disallowed_methods,
    reason = "binary entrypoint reads wall clock once per incoming OS/bus event"
)]
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn parse_args() -> Result<Option<CliConfig>, String> {
    let mut hotkey_spec = DEFAULT_HOTKEY.to_owned();
    let mut socket_path = default_socket_path();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "Usage: gary-launcher [--hotkey <SPEC>] [--socket <PATH>]\n\
                     \n\
                     Options:\n\
                       --hotkey <SPEC>  Global toggle hotkey (default: {DEFAULT_HOTKEY})\n\
                       --socket <PATH>  garyd Unix socket path"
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
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }

    let hotkey = Hotkey::parse(&hotkey_spec)
        .map_err(|err| format!("invalid --hotkey {hotkey_spec:?}: {err}"))?;

    Ok(Some(CliConfig {
        hotkey,
        socket_path,
    }))
}

fn execute_effects(effects: Vec<LauncherEffect>, state: &LauncherState, tokens: &ThemeTokens) {
    for effect in effects {
        match effect {
            LauncherEffect::ShowWindow | LauncherEffect::HideWindow => {
                let _tree = render_launcher(state, tokens);
            }
            LauncherEffect::LaunchApp { target } => {
                if let Err(err) = Command::new("open").arg(&target).spawn() {
                    eprintln!("gary-launcher: failed to open {}: {err}", target.display());
                }
            }
            LauncherEffect::CopyText { text } => {
                if let Ok(mut child) = Command::new("pbcopy").stdin(Stdio::piped()).spawn()
                    && let Some(mut stdin) = child.stdin.take()
                    && let Err(err) = stdin.write_all(text.as_bytes())
                {
                    eprintln!("gary-launcher: failed to write to pbcopy: {err}");
                }
            }
        }
    }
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

    let (palette_path, app_dirs) = resolve_user_paths();
    let catalog = scan_app_dirs(&app_dirs);
    let mut state = LauncherState::new(catalog);

    match GaryClient::connect_or_standalone(
        &config.socket_path,
        "gary-launcher",
        Some(&palette_path),
    ) {
        BusMode::Connected(mut client) => {
            if let Err(err) = client.set_subscriptions(vec![BusTopic::Theme, BusTopic::Actions]) {
                eprintln!("gary-launcher: failed to subscribe: {err}");
                std::process::exit(1);
            }
            if let Err(err) =
                client.set_hotkeys(vec![HotkeyBinding::new(TOGGLE_ACTION, config.hotkey)])
            {
                eprintln!("gary-launcher: failed to register hotkey: {err}");
                std::process::exit(1);
            }

            let mut tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
            loop {
                match client.read_message() {
                    Ok(Some(msg)) => {
                        let effects = handle_bus_message(&mut state, &mut tokens, msg, now_secs());
                        execute_effects(effects, &state, &tokens);
                    }
                    Ok(None) => break,
                    Err(err) => {
                        eprintln!("gary-launcher: bus read error: {err}");
                        std::process::exit(1);
                    }
                }
            }
        }
        BusMode::Standalone { theme } => {
            let tokens = ThemeTokens::from_theme(&theme);
            let _tree = render_launcher(&state, &tokens);
            eprintln!(
                "gary-launcher: standalone mode ({} apps indexed; garyd not reachable at {})",
                state.catalog().len(),
                config.socket_path.display()
            );
        }
    }
}
