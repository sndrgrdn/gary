//! Resident `gary-theme` client hosting a zero-animation floating Tinted Glass Rune picker
//! supervised against `garyd` over `BusTopic::Theme` and `BusTopic::Actions`.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, OnceLock, mpsc};

use gary_client::{
    ClientError, ClientSender, ClientSupervisor, SupervisorConfig, SupervisorEvent,
    default_socket_path, load_standalone_theme,
};
use gary_config::{Palette, Theme};
use gary_theme::{
    ExternalTargetPaths, NamedPalette, PICKER_WIDTH, TOGGLE_ACTION, TargetSyncWorker,
    ThemePickerEffect, ThemePickerEvent, ThemePickerState, handle_bus_message, handle_overlay_key,
    load_catalog_from_dirs, match_palette_id, render_theme_picker, render_theme_picker_interactive,
    row_key, send_theme_effect,
};
use gary_types::Hotkey;
use gary_ui::{
    OverlayAnchor, OverlayApp, OverlayDelegate, OverlayKey, OverlayOutcome, OverlaySpec,
    OverlayWake, ThemeTokens,
};
use garyd_core::{BusMessage, BusTopic, HotkeyBinding};
use rune::El;

const PICKER_INITIAL_HEIGHT: f32 = 380.0;
const PICKER_MAX_HEIGHT: f32 = 600.0;

struct RuntimeConfig {
    socket_path: PathBuf,
    theme_dirs: Vec<PathBuf>,
    palette_path: PathBuf,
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

        let home = env_path("HOME").unwrap_or_else(|| PathBuf::from("/tmp"));
        let config_dir = home.join(".config").join("gary");
        let support_dir = home
            .join("Library")
            .join("Application Support")
            .join("Gary");

        let mut socket_path = env_path("GARYD_SOCKET").unwrap_or_else(default_socket_path);
        let theme_dirs = match env_path("GARY_THEMES_DIR") {
            Some(override_dir) => vec![override_dir],
            None => vec![
                support_dir.join("theme").join("pristine"),
                config_dir.join("themes"),
            ],
        };
        let palette_path =
            env_path("GARY_PALETTE_PATH").unwrap_or_else(|| config_dir.join("palette.toml"));

        let mut targets = ExternalTargetPaths::discover_defaults(&home, &support_dir);
        if let Some(ghostty_override) = env_path("GARY_THEME_GHOSTTY_PATH") {
            targets.ghostty = Some(ghostty_override);
        }
        if let Some(neovim_override) = env_path("GARY_THEME_NEOVIM_PATH") {
            targets.neovim = Some(neovim_override);
        }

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
            theme_dirs,
            palette_path,
            targets,
            hotkey,
            open,
            headless,
        }))
    }
}

enum HostEvent {
    Supervisor(SupervisorEvent),
    RowClicked(usize),
}

struct RuntimeState {
    state: ThemePickerState,
    tokens: ThemeTokens,
    committed_tokens: ThemeTokens,
    target_worker: TargetSyncWorker,
}

impl RuntimeState {
    fn apply_effects(&mut self, effects: &[ThemePickerEffect], sender: Option<&ClientSender>) {
        for effect in effects {
            match effect {
                ThemePickerEffect::SendPreview(theme) => {
                    self.tokens = ThemeTokens::from_theme(theme);
                    if let Some(tx) = sender {
                        log_send_error(send_theme_effect(effect, tx));
                    }
                }
                ThemePickerEffect::SendCommit(theme) => {
                    let committed = ThemeTokens::from_theme(theme);
                    self.committed_tokens = committed;
                    self.tokens = committed;
                    if let Some(tx) = sender {
                        log_send_error(send_theme_effect(effect, tx));
                    }
                }
                ThemePickerEffect::SendRevert => {
                    self.tokens = self.committed_tokens;
                    if let Some(tx) = sender {
                        log_send_error(send_theme_effect(effect, tx));
                    }
                }
                ThemePickerEffect::SyncExternalTargets(palette) => {
                    if !self.target_worker.submit(palette.clone()) {
                        eprintln!("gary-theme: external target worker stopped");
                    }
                }
            }
        }
    }

    fn handle_supervisor_event(
        &mut self,
        event: SupervisorEvent,
        catalog: &[NamedPalette],
        sender: Option<&ClientSender>,
    ) {
        match event {
            SupervisorEvent::Connected { client_id } => {
                eprintln!("gary-theme: connected to garyd (client {})", client_id.0);
            }
            SupervisorEvent::Disconnected => {
                eprintln!("gary-theme: disconnected from garyd; hiding picker and reconnecting");
                drop(self.state.step(ThemePickerEvent::Disconnect, catalog));
                self.tokens = self.committed_tokens;
            }
            SupervisorEvent::Message(bus_msg) => {
                if let BusMessage::Theme {
                    theme,
                    preview: false,
                } = &bus_msg
                {
                    self.committed_tokens = ThemeTokens::from_theme(theme);
                }
                let effects =
                    handle_bus_message(&mut self.state, &mut self.tokens, bus_msg, catalog);
                self.apply_effects(&effects, sender);
            }
        }
    }
}

struct ThemeHost {
    runtime: RuntimeState,
    catalog: Vec<NamedPalette>,
    sender: Arc<OnceLock<ClientSender>>,
    wake: Arc<OnceLock<OverlayWake<HostEvent>>>,
}

impl OverlayDelegate for ThemeHost {
    type Message = HostEvent;

    fn is_visible(&self) -> bool {
        self.runtime.state.is_open()
    }

    fn scroll_into_view_key(&self) -> Option<String> {
        self.runtime
            .state
            .selected_index()
            .and_then(|idx| self.catalog.get(idx).map(|entry| row_key(&entry.id)))
    }

    fn on_message(&mut self, msg: Self::Message) -> OverlayOutcome {
        let sender = self.sender.get();
        match msg {
            HostEvent::Supervisor(ev) => {
                self.runtime
                    .handle_supervisor_event(ev, &self.catalog, sender);
            }
            HostEvent::RowClicked(idx) => {
                let effects = self
                    .runtime
                    .state
                    .step(ThemePickerEvent::Click(idx), &self.catalog);
                self.runtime.apply_effects(&effects, sender);
            }
        }
        OverlayOutcome::Continue
    }

    fn on_key(&mut self, key: OverlayKey) -> OverlayOutcome {
        let effects = handle_overlay_key(&mut self.runtime.state, key, &self.catalog);
        self.runtime.apply_effects(&effects, self.sender.get());
        OverlayOutcome::Continue
    }

    fn on_blur(&mut self) -> OverlayOutcome {
        let effects = self
            .runtime
            .state
            .step(ThemePickerEvent::Cancel, &self.catalog);
        self.runtime.apply_effects(&effects, self.sender.get());
        OverlayOutcome::Continue
    }

    fn view(&self) -> El {
        let wake = Arc::clone(&self.wake);
        render_theme_picker_interactive(
            &self.runtime.state,
            &self.catalog,
            &self.runtime.tokens,
            move |idx| {
                if let Some(w) = wake.get() {
                    w.send(HostEvent::RowClicked(idx));
                }
            },
        )
    }
}

fn log_send_error(result: Result<(), ClientError>) {
    if let Err(err) = result {
        eprintln!("gary-theme: bus send error: {err}");
    }
}

fn supervisor_config(config: &RuntimeConfig) -> SupervisorConfig {
    let mut sup = SupervisorConfig::new(config.socket_path.clone(), "gary-theme")
        .with_subscriptions(vec![BusTopic::Theme, BusTopic::Actions]);
    if let Some(hk) = config.hotkey {
        sup = sup.with_hotkeys(vec![HotkeyBinding::new(TOGGLE_ACTION, hk)]);
    }
    sup
}

fn initial_theme(palette_path: &Path, catalog: &[NamedPalette]) -> Theme {
    if palette_path.is_file() {
        return load_standalone_theme(Some(palette_path));
    }
    catalog.first().map_or_else(
        || Theme::from_palette(&Palette::default()),
        NamedPalette::to_theme,
    )
}

fn run_headless(
    config: &RuntimeConfig,
    catalog: &[NamedPalette],
    mut runtime: RuntimeState,
) -> ExitCode {
    let (tx, rx) = mpsc::channel::<SupervisorEvent>();
    let mut supervisor = ClientSupervisor::connect_or_start(supervisor_config(config), move |ev| {
        drop(tx.send(ev));
    });
    let sender = supervisor.sender();

    if config.open {
        drop(runtime.state.step(ThemePickerEvent::Open, catalog));
        let _el = render_theme_picker(&runtime.state, catalog, &runtime.tokens);
    }

    while let Ok(event) = rx.recv() {
        runtime.handle_supervisor_event(event, catalog, Some(&sender));
        let _el = render_theme_picker(&runtime.state, catalog, &runtime.tokens);
    }

    supervisor.stop();
    ExitCode::SUCCESS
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

    let dir_refs: Vec<&Path> = config.theme_dirs.iter().map(PathBuf::as_path).collect();
    let catalog = load_catalog_from_dirs(&dir_refs);
    let startup_theme = initial_theme(&config.palette_path, &catalog);
    let initial_id = match_palette_id(&startup_theme, &catalog)
        .map(str::to_owned)
        .or_else(|| catalog.first().map(|entry| entry.id.clone()))
        .unwrap_or_default();
    let startup_tokens = ThemeTokens::from_theme(&startup_theme);
    let target_worker = match TargetSyncWorker::spawn(config.targets.clone(), true) {
        Ok(worker) => worker,
        Err(err) => {
            eprintln!("gary-theme: failed to spawn target sync worker: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut runtime = RuntimeState {
        state: ThemePickerState::new(initial_id),
        tokens: startup_tokens,
        committed_tokens: startup_tokens,
        target_worker,
    };

    if config.headless {
        return run_headless(&config, &catalog, runtime);
    }

    if config.open {
        drop(runtime.state.step(ThemePickerEvent::Open, &catalog));
    }

    let overlay_spec = OverlaySpec::new("gary-theme", PICKER_WIDTH, PICKER_INITIAL_HEIGHT)
        .max_height(PICKER_MAX_HEIGHT)
        .anchor(OverlayAnchor::UpperThird);

    let sender_slot: Arc<OnceLock<ClientSender>> = Arc::new(OnceLock::new());
    let wake_slot: Arc<OnceLock<OverlayWake<HostEvent>>> = Arc::new(OnceLock::new());
    let sup_config = supervisor_config(&config);
    let host = ThemeHost {
        runtime,
        catalog,
        sender: Arc::clone(&sender_slot),
        wake: Arc::clone(&wake_slot),
    };

    let mut supervisor_holder: Option<ClientSupervisor> = None;
    OverlayApp::new(overlay_spec, host).run_with(|wake| {
        drop(wake_slot.set(wake.clone()));
        let supervisor = ClientSupervisor::connect_or_start(sup_config, move |ev| {
            wake.send(HostEvent::Supervisor(ev));
        });
        drop(sender_slot.set(supervisor.sender()));
        supervisor_holder = Some(supervisor);
    });

    if let Some(mut supervisor) = supervisor_holder {
        supervisor.stop();
    }
    ExitCode::SUCCESS
}
