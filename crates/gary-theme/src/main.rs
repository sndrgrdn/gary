//! Resident `gary-theme` client hosting a zero-animation floating Tinted Glass Rune picker
//! connected to `garyd` over `BusTopic::Theme` and `BusTopic::Actions` (with standalone and
//! `--headless` fallbacks).

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use gary_client::{BusMode, GaryClient, GaryWriter, default_socket_path};
use gary_config::{Palette, Theme};
use gary_theme::{
    ExternalTargetPaths, NamedPalette, PICKER_WIDTH, TOGGLE_ACTION, ThemePickerEffect,
    ThemePickerEvent, ThemePickerState, dispatch_effects, dispatch_effects_with_writer,
    handle_bus_message, handle_overlay_key, load_catalog, render_theme_picker,
};
use gary_types::Hotkey;
use gary_ui::{
    OverlayAnchor, OverlayApp, OverlayDelegate, OverlayKey, OverlayOutcome, OverlaySpec,
    ThemeTokens,
};
use garyd_core::{BusMessage, BusTopic, HotkeyBinding};
use rune::El;

const PICKER_INITIAL_HEIGHT: f32 = 380.0;
const PICKER_MAX_HEIGHT: f32 = 600.0;

struct RuntimeConfig {
    socket_path: PathBuf,
    themes_dir: Option<PathBuf>,
    palette_path: Option<PathBuf>,
    targets: ExternalTargetPaths,
    hotkey: Option<Hotkey>,
    open: bool,
    headless: bool,
}

impl RuntimeConfig {
    fn from_env_and_args() -> Result<Option<Self>, String> {
        #[expect(
            clippy::disallowed_methods,
            reason = "reading optional runtime overrides once at the gary-theme binary boundary"
        )]
        let env_path = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };

        let mut socket_path = env_path("GARYD_SOCKET").unwrap_or_else(default_socket_path);
        let themes_dir = env_path("GARY_THEMES_DIR");
        let palette_path = env_path("GARY_PALETTE_PATH");
        let targets = ExternalTargetPaths {
            ghostty: env_path("GARY_THEME_GHOSTTY_PATH"),
            neovim: env_path("GARY_THEME_NEOVIM_PATH"),
        };
        let mut hotkey_spec: Option<String> = None;
        let mut open = false;
        let mut headless = false;

        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-h" | "--help" => {
                    println!(
                        "Usage: gary-theme [--hotkey <SPEC>] [--socket <PATH>] [--open] [--headless]\n\
                         \n\
                         Options:\n\
                           --hotkey <SPEC>  Optional global toggle hotkey\n\
                           --socket <PATH>  garyd Unix socket path\n\
                           --open           Open the floating theme picker immediately on startup\n\
                           --headless       Run without creating a native Rune overlay window"
                    );
                    return Ok(None);
                }
                "--hotkey" => {
                    hotkey_spec = Some(
                        args.next()
                            .ok_or_else(|| "--hotkey requires a value".to_owned())?,
                    );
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

        let hotkey = hotkey_spec
            .map(|spec| {
                Hotkey::parse(&spec).map_err(|err| format!("invalid --hotkey {spec:?}: {err}"))
            })
            .transpose()?;

        Ok(Some(Self {
            socket_path,
            themes_dir,
            palette_path,
            targets,
            hotkey,
            open,
            headless,
        }))
    }
}

enum BusEvent {
    Message(BusMessage),
    Disconnected,
}

struct ThemeHost {
    state: ThemePickerState,
    catalog: Vec<NamedPalette>,
    tokens: ThemeTokens,
    committed_tokens: ThemeTokens,
    writer: Option<GaryWriter>,
    targets: ExternalTargetPaths,
    quit_on_hide: bool,
}

impl ThemeHost {
    fn is_open(&self) -> bool {
        matches!(self.state, ThemePickerState::Open { .. })
    }

    fn outcome_after_step(&self) -> OverlayOutcome {
        if self.quit_on_hide && !self.is_open() {
            OverlayOutcome::Quit
        } else {
            OverlayOutcome::Continue
        }
    }

    fn apply_effects(&mut self, effects: &[ThemePickerEffect]) {
        if let Err(err) = dispatch_effects_with_writer(effects, self.writer.as_mut(), &self.targets)
        {
            eprintln!("gary-theme: dispatch error: {err}");
        }
        for effect in effects {
            match effect {
                ThemePickerEffect::SendPreview(theme) => {
                    self.tokens = ThemeTokens::from_theme(theme);
                }
                ThemePickerEffect::SendCommit(theme) => {
                    let committed = ThemeTokens::from_theme(theme);
                    self.committed_tokens = committed;
                    self.tokens = committed;
                }
                ThemePickerEffect::SendRevert => {
                    self.tokens = self.committed_tokens;
                }
                ThemePickerEffect::SyncExternalTargets(_) => {}
            }
        }
    }
}

impl OverlayDelegate for ThemeHost {
    type Message = BusEvent;

    fn is_visible(&self) -> bool {
        self.is_open()
    }

    fn on_message(&mut self, msg: Self::Message) -> OverlayOutcome {
        match msg {
            BusEvent::Message(bus_msg) => {
                if let BusMessage::Theme {
                    theme,
                    preview: false,
                } = &bus_msg
                {
                    self.committed_tokens = ThemeTokens::from_theme(theme);
                }
                let effects =
                    handle_bus_message(&mut self.state, &mut self.tokens, bus_msg, &self.catalog);
                self.apply_effects(&effects);
                self.outcome_after_step()
            }
            BusEvent::Disconnected => OverlayOutcome::Quit,
        }
    }

    fn on_key(&mut self, key: OverlayKey) -> OverlayOutcome {
        let effects = handle_overlay_key(&mut self.state, key, &self.catalog);
        self.apply_effects(&effects);
        self.outcome_after_step()
    }

    fn on_blur(&mut self) -> OverlayOutcome {
        let effects = self.state.step(ThemePickerEvent::Cancel, &self.catalog);
        self.apply_effects(&effects);
        self.outcome_after_step()
    }

    fn view(&self) -> El {
        render_theme_picker(&self.state, &self.catalog, &self.tokens)
    }
}

fn configure_client(client: &mut GaryClient, hotkey: Option<Hotkey>) -> Result<(), String> {
    client
        .set_subscriptions(vec![BusTopic::Theme, BusTopic::Actions])
        .map_err(|err| format!("failed to subscribe: {err}"))?;
    if let Some(hk) = hotkey {
        client
            .set_hotkeys(vec![HotkeyBinding::new(TOGGLE_ACTION, hk)])
            .map_err(|err| format!("failed to register hotkey: {err}"))?;
    }
    Ok(())
}

fn initial_tokens(catalog: &[NamedPalette]) -> ThemeTokens {
    catalog.first().map_or_else(
        || ThemeTokens::from_theme(&Theme::from_palette(&Palette::default())),
        |palette| ThemeTokens::from_theme(&palette.to_theme()),
    )
}

fn run_headless(
    config: &RuntimeConfig,
    catalog: &[NamedPalette],
    mut state: ThemePickerState,
) -> ExitCode {
    match GaryClient::connect_or_standalone(
        &config.socket_path,
        "gary-theme",
        config.palette_path.as_deref(),
    ) {
        BusMode::Connected(mut client) => {
            if let Err(err) = configure_client(&mut client, config.hotkey) {
                eprintln!("gary-theme: {err}");
                return ExitCode::FAILURE;
            }
            let mut active_tokens = initial_tokens(catalog);
            if config.open {
                drop(state.step(ThemePickerEvent::Open, catalog));
                let _el = render_theme_picker(&state, catalog, &active_tokens);
            }

            loop {
                match client.read_message() {
                    Ok(Some(msg)) => {
                        let effects =
                            handle_bus_message(&mut state, &mut active_tokens, msg, catalog);
                        if let Err(err) =
                            dispatch_effects(&effects, Some(&mut client), &config.targets)
                        {
                            eprintln!("gary-theme: dispatch error: {err}");
                            return ExitCode::FAILURE;
                        }
                        let _el = render_theme_picker(&state, catalog, &active_tokens);
                    }
                    Ok(None) => break,
                    Err(err) => {
                        eprintln!("gary-theme: bus read error: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            ExitCode::SUCCESS
        }
        BusMode::Standalone { theme } => {
            let tokens = ThemeTokens::from_theme(&theme);
            if config.open {
                drop(state.step(ThemePickerEvent::Open, catalog));
            }
            let _el = render_theme_picker(&state, catalog, &tokens);
            ExitCode::SUCCESS
        }
    }
}

fn main() -> ExitCode {
    let config = match RuntimeConfig::from_env_and_args() {
        Ok(Some(cfg)) => cfg,
        Ok(None) => return ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("gary-theme: {err}");
            return ExitCode::from(2);
        }
    };

    let catalog = load_catalog(config.themes_dir.as_deref());
    let initial_id = catalog
        .first()
        .map_or_else(String::new, |entry| entry.id.clone());
    let mut state = ThemePickerState::new(initial_id);

    if config.headless {
        return run_headless(&config, &catalog, state);
    }

    let overlay_spec = OverlaySpec::new("gary-theme", PICKER_WIDTH, PICKER_INITIAL_HEIGHT)
        .max_height(PICKER_MAX_HEIGHT)
        .anchor(OverlayAnchor::UpperThird);

    match GaryClient::connect_or_standalone(
        &config.socket_path,
        "gary-theme",
        config.palette_path.as_deref(),
    ) {
        BusMode::Connected(mut client) => {
            if let Err(err) = configure_client(&mut client, config.hotkey) {
                eprintln!("gary-theme: {err}");
                return ExitCode::FAILURE;
            }
            let writer = match client.try_clone_writer() {
                Ok(w) => w,
                Err(err) => {
                    eprintln!("gary-theme: failed to clone socket writer: {err}");
                    return ExitCode::FAILURE;
                }
            };
            if config.open {
                drop(state.step(ThemePickerEvent::Open, &catalog));
            }
            let tokens = initial_tokens(&catalog);
            let host = ThemeHost {
                state,
                catalog,
                committed_tokens: tokens,
                tokens,
                writer: Some(writer),
                targets: config.targets,
                quit_on_hide: false,
            };
            OverlayApp::new(overlay_spec, host).run_with(move |wake| {
                let thread_wake = wake.clone();
                let spawn_res = std::thread::Builder::new()
                    .name("gary-theme-bus".to_owned())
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
                                    eprintln!("gary-theme: bus read error: {err}");
                                    thread_wake.send(BusEvent::Disconnected);
                                    break;
                                }
                            }
                        }
                    });
                if let Err(err) = spawn_res {
                    eprintln!("gary-theme: failed to spawn bus thread: {err}");
                    wake.quit();
                }
            });
            ExitCode::SUCCESS
        }
        BusMode::Standalone { theme } => {
            let tokens = ThemeTokens::from_theme(&theme);
            if !config.open {
                let _el = render_theme_picker(&state, &catalog, &tokens);
                eprintln!(
                    "gary-theme: standalone mode ({} themes loaded; garyd not reachable at {}; pass --open to show)",
                    catalog.len(),
                    config.socket_path.display()
                );
                return ExitCode::SUCCESS;
            }
            drop(state.step(ThemePickerEvent::Open, &catalog));
            let host = ThemeHost {
                state,
                catalog,
                committed_tokens: tokens,
                tokens,
                writer: None,
                targets: config.targets,
                quit_on_hide: true,
            };
            OverlayApp::new(overlay_spec, host).run_with(|_wake| {});
            ExitCode::SUCCESS
        }
    }
}
