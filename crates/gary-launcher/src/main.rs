//! Resident `gary-launcher` client binary hosting a zero-animation floating Rune overlay panel
//! connected to `garyd` (with standalone and `--headless` fallbacks).

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use gary_client::{BusMode, GaryClient, default_socket_path};
use gary_config::{Palette, Theme};
use gary_launcher::{
    LAUNCHER_WIDTH, LauncherEffect, LauncherEvent, LauncherState, TOGGLE_ACTION,
    handle_bus_message, handle_overlay_key, render_launcher, scan_app_dirs,
};
use gary_types::Hotkey;
use gary_ui::{
    OverlayAnchor, OverlayApp, OverlayDelegate, OverlayKey, OverlayOutcome, OverlaySpec,
    ThemeTokens,
};
use garyd_core::{BusMessage, BusTopic, HotkeyBinding};
use rune::El;

const DEFAULT_HOTKEY: &str = "cmd+space";
const LAUNCHER_INITIAL_HEIGHT: f32 = 420.0;
const LAUNCHER_MAX_HEIGHT: f32 = 620.0;

struct CliConfig {
    hotkey: Hotkey,
    socket_path: PathBuf,
    open: bool,
    headless: bool,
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

    Ok(Some(CliConfig {
        hotkey,
        socket_path,
        open,
        headless,
    }))
}

fn reap_child(mut child: std::process::Child, label: &'static str) {
    if let Err(err) = std::thread::Builder::new()
        .name(format!("gary-launcher-reap-{label}"))
        .spawn(move || {
            drop(child.wait());
        })
    {
        eprintln!("gary-launcher: failed to spawn reaper thread for {label}: {err}");
    }
}

fn execute_side_effects(effects: &[LauncherEffect]) {
    for effect in effects {
        match effect {
            LauncherEffect::ShowWindow | LauncherEffect::HideWindow => {}
            LauncherEffect::LaunchApp { target } => {
                match Command::new("open").arg(target).spawn() {
                    Ok(child) => reap_child(child, "open"),
                    Err(err) => {
                        eprintln!("gary-launcher: failed to open {}: {err}", target.display());
                    }
                }
            }
            LauncherEffect::CopyText { text } => {
                match Command::new("pbcopy").stdin(Stdio::piped()).spawn() {
                    Ok(mut child) => {
                        if let Some(mut stdin) = child.stdin.take()
                            && let Err(err) = stdin.write_all(text.as_bytes())
                        {
                            eprintln!("gary-launcher: failed to write to pbcopy: {err}");
                        }
                        if let Err(err) = child.wait() {
                            eprintln!("gary-launcher: failed to wait for pbcopy: {err}");
                        }
                    }
                    Err(err) => {
                        eprintln!("gary-launcher: failed to spawn pbcopy: {err}");
                    }
                }
            }
        }
    }
}

enum BusEvent {
    Message(BusMessage),
    Disconnected,
}

struct LauncherHost {
    state: LauncherState,
    tokens: ThemeTokens,
    quit_on_hide: bool,
}

impl LauncherHost {
    fn outcome_after_step(&self) -> OverlayOutcome {
        if self.quit_on_hide && !self.state.is_open() {
            OverlayOutcome::Quit
        } else {
            OverlayOutcome::Continue
        }
    }
}

impl OverlayDelegate for LauncherHost {
    type Message = BusEvent;

    fn is_visible(&self) -> bool {
        self.state.is_open()
    }

    fn on_message(&mut self, msg: Self::Message) -> OverlayOutcome {
        match msg {
            BusEvent::Message(bus_msg) => {
                let effects =
                    handle_bus_message(&mut self.state, &mut self.tokens, bus_msg, now_secs());
                execute_side_effects(&effects);
                self.outcome_after_step()
            }
            BusEvent::Disconnected => OverlayOutcome::Quit,
        }
    }

    fn on_key(&mut self, key: OverlayKey) -> OverlayOutcome {
        let effects = handle_overlay_key(&mut self.state, key, now_secs());
        execute_side_effects(&effects);
        self.outcome_after_step()
    }

    fn on_blur(&mut self) -> OverlayOutcome {
        let effects = self.state.step(LauncherEvent::Dismiss, now_secs());
        execute_side_effects(&effects);
        self.outcome_after_step()
    }

    fn view(&self) -> El {
        render_launcher(&self.state, &self.tokens)
    }
}

fn connect_client(client: &mut GaryClient, hotkey: Hotkey) {
    if let Err(err) = client.set_subscriptions(vec![BusTopic::Theme, BusTopic::Actions]) {
        eprintln!("gary-launcher: failed to subscribe: {err}");
        std::process::exit(1);
    }
    if let Err(err) = client.set_hotkeys(vec![HotkeyBinding::new(TOGGLE_ACTION, hotkey)]) {
        eprintln!("gary-launcher: failed to register hotkey: {err}");
        std::process::exit(1);
    }
}

fn run_headless(config: &CliConfig, mut state: LauncherState, palette_path: &Path) {
    match GaryClient::connect_or_standalone(
        &config.socket_path,
        "gary-launcher",
        Some(palette_path),
    ) {
        BusMode::Connected(mut client) => {
            connect_client(&mut client, config.hotkey);
            let mut tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
            if config.open {
                drop(state.step(LauncherEvent::Open, now_secs()));
                let _tree = render_launcher(&state, &tokens);
            }
            loop {
                match client.read_message() {
                    Ok(Some(msg)) => {
                        let effects = handle_bus_message(&mut state, &mut tokens, msg, now_secs());
                        execute_side_effects(&effects);
                        if effects.iter().any(|e| {
                            matches!(e, LauncherEffect::ShowWindow | LauncherEffect::HideWindow)
                        }) {
                            let _tree = render_launcher(&state, &tokens);
                        }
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
            if config.open {
                drop(state.step(LauncherEvent::Open, now_secs()));
            }
            let _tree = render_launcher(&state, &tokens);
            eprintln!(
                "gary-launcher: standalone mode ({} apps indexed; garyd not reachable at {})",
                state.catalog().len(),
                config.socket_path.display()
            );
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

    if config.headless {
        run_headless(&config, state, &palette_path);
        return;
    }

    let overlay_spec = OverlaySpec::new("gary-launcher", LAUNCHER_WIDTH, LAUNCHER_INITIAL_HEIGHT)
        .max_height(LAUNCHER_MAX_HEIGHT)
        .anchor(OverlayAnchor::UpperThird);

    match GaryClient::connect_or_standalone(
        &config.socket_path,
        "gary-launcher",
        Some(&palette_path),
    ) {
        BusMode::Connected(mut client) => {
            connect_client(&mut client, config.hotkey);
            let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
            if config.open {
                drop(state.step(LauncherEvent::Open, now_secs()));
            }
            let host = LauncherHost {
                state,
                tokens,
                quit_on_hide: false,
            };
            OverlayApp::new(overlay_spec, host).run_with(move |wake| {
                let thread_wake = wake.clone();
                let spawn_res = std::thread::Builder::new()
                    .name("gary-launcher-bus".to_owned())
                    .spawn(move || {
                        loop {
                            match client.read_message() {
                                Ok(Some(msg)) => {
                                    if !thread_wake.send(BusEvent::Message(msg)) {
                                        break;
                                    }
                                }
                                Ok(None) => {
                                    thread_wake.send(BusEvent::Disconnected);
                                    break;
                                }
                                Err(err) => {
                                    eprintln!("gary-launcher: bus read error: {err}");
                                    thread_wake.send(BusEvent::Disconnected);
                                    break;
                                }
                            }
                        }
                    });
                if let Err(err) = spawn_res {
                    eprintln!("gary-launcher: failed to spawn bus thread: {err}");
                    wake.quit();
                }
            });
        }
        BusMode::Standalone { theme } => {
            let tokens = ThemeTokens::from_theme(&theme);
            if !config.open {
                let _tree = render_launcher(&state, &tokens);
                eprintln!(
                    "gary-launcher: standalone mode ({} apps indexed; garyd not reachable at {}; pass --open to show)",
                    state.catalog().len(),
                    config.socket_path.display()
                );
                return;
            }
            drop(state.step(LauncherEvent::Open, now_secs()));
            let host = LauncherHost {
                state,
                tokens,
                quit_on_hide: true,
            };
            OverlayApp::new(overlay_spec, host).run_with(|_wake| {});
        }
    }
}
