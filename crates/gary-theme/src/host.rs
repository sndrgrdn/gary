//! Embeddable and standalone Rune overlay host for `gary-theme`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, mpsc};

use gary_client::{
    ClientError, ClientSender, ClientSupervisor, SupervisorConfig, SupervisorEvent,
    load_standalone_theme,
};
use gary_config::{Palette, Theme};
use gary_types::{Hotkey, Platform};
use gary_ui::{
    OverlayAnchor, OverlayApp, OverlayDelegate, OverlayKey, OverlayOutcome, OverlaySpec,
    OverlayWake, ThemeTokens,
};
use garyd_core::{BusMessage, BusTopic, HotkeyBinding};
use rune::{App, El};

use crate::catalog::{NamedPalette, load_catalog_from_dirs, match_palette_id};
use crate::state::{ThemePickerEffect, ThemePickerEvent, ThemePickerState, filter_catalog};
use crate::targets::{ExternalTargetPaths, TargetSyncWorker, WallpaperHook};
use crate::view::{PICKER_WIDTH, render_theme_picker, render_theme_picker_interactive, row_key};
use crate::{TOGGLE_ACTION, handle_bus_message, handle_overlay_key, send_theme_effect};

const PICKER_INITIAL_HEIGHT: f32 = 380.0;
const PICKER_MAX_HEIGHT: f32 = 600.0;

/// Configuration for hosting the theme picker overlay inside an existing `rune::App` or
/// standalone.
#[derive(Clone)]
pub struct EmbeddedThemeConfig {
    /// `garyd` Unix socket path.
    pub socket_path: PathBuf,
    /// Optional override for theme search directories.
    pub theme_dirs: Option<Vec<PathBuf>>,
    /// Optional override for the startup palette TOML path.
    pub palette_path: Option<PathBuf>,
    /// Optional override for the Gary support directory used for default target discovery.
    pub support_dir: Option<PathBuf>,
    /// Optional override for external target sync destinations.
    pub targets: Option<ExternalTargetPaths>,
    /// Optional global toggle hotkey.
    pub hotkey: Option<Hotkey>,
    /// Optional platform implementation used to set wallpapers on the main thread.
    pub platform: Option<Arc<dyn Platform>>,
    /// Whether to open the floating theme picker immediately on startup.
    pub open: bool,
    /// Whether to run external reload hooks (Ghostty SIGUSR2, Rex, wallpaper, Helium, appearance).
    pub run_system_hooks: bool,
}

impl std::fmt::Debug for EmbeddedThemeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddedThemeConfig")
            .field("socket_path", &self.socket_path)
            .field("theme_dirs", &self.theme_dirs)
            .field("palette_path", &self.palette_path)
            .field("support_dir", &self.support_dir)
            .field("targets", &self.targets)
            .field("hotkey", &self.hotkey)
            .field("has_platform", &self.platform.is_some())
            .field("open", &self.open)
            .field("run_system_hooks", &self.run_system_hooks)
            .finish()
    }
}

impl EmbeddedThemeConfig {
    /// Creates a theme picker configuration pointing at `socket_path` with default paths and
    /// system hooks enabled.
    #[must_use]
    pub fn new(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            theme_dirs: None,
            palette_path: None,
            support_dir: None,
            targets: None,
            hotkey: None,
            platform: None,
            open: false,
            run_system_hooks: true,
        }
    }
}

/// Guard keeping the embedded theme picker's `ClientSupervisor` and `TargetSyncWorker` alive.
///
/// Dropping the guard stops the supervisor and joins the target sync worker thread cleanly.
#[must_use = "dropping EmbeddedOverlayGuard immediately stops the embedded theme picker supervisor"]
pub struct EmbeddedOverlayGuard {
    supervisor: Option<ClientSupervisor>,
    target_worker: Arc<Mutex<Option<TargetSyncWorker>>>,
}

impl Drop for EmbeddedOverlayGuard {
    fn drop(&mut self) {
        if let Some(mut supervisor) = self.supervisor.take() {
            supervisor.stop();
        }
        let worker = self.target_worker.lock().ok().and_then(|mut g| g.take());
        drop(worker);
    }
}

struct ResolvedThemePaths {
    theme_dirs: Vec<PathBuf>,
    palette_path: PathBuf,
    targets: ExternalTargetPaths,
}

#[expect(
    clippy::disallowed_methods,
    reason = "host resolves HOME defaults once at the OS process boundary"
)]
fn resolve_paths(config: &EmbeddedThemeConfig) -> ResolvedThemePaths {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let config_dir = home.join(".config").join("gary");
    let default_support_dir = home
        .join("Library")
        .join("Application Support")
        .join("Gary");
    let support_dir = config
        .support_dir
        .clone()
        .unwrap_or_else(|| default_support_dir.clone());

    let theme_dirs = config.theme_dirs.clone().unwrap_or_else(|| {
        vec![
            support_dir.join("theme").join("pristine"),
            config_dir.join("themes"),
        ]
    });
    let palette_path = config
        .palette_path
        .clone()
        .unwrap_or_else(|| config_dir.join("palette.toml"));
    let mut targets = config.targets.clone().unwrap_or_else(|| {
        let target_home = if support_dir == default_support_dir {
            home.as_path()
        } else {
            support_dir.as_path()
        };
        ExternalTargetPaths::discover_defaults(target_home, &support_dir)
    });
    if config.run_system_hooks && config.targets.is_none() {
        targets = targets.with_system_targets();
    }

    ResolvedThemePaths {
        theme_dirs,
        palette_path,
        targets,
    }
}

enum HostEvent {
    Supervisor(SupervisorEvent),
    RowClicked(usize),
    ApplyWallpaper(PathBuf),
}

struct RuntimeState {
    state: ThemePickerState,
    tokens: ThemeTokens,
    committed_tokens: ThemeTokens,
    target_worker: Arc<Mutex<Option<TargetSyncWorker>>>,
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
                    let sent = self
                        .target_worker
                        .lock()
                        .ok()
                        .and_then(|guard| guard.as_ref().map(|w| w.submit(palette.clone())))
                        .unwrap_or(false);
                    if !sent {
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
    platform: Option<Arc<dyn Platform>>,
    sender: Arc<OnceLock<ClientSender>>,
    wake: Arc<OnceLock<OverlayWake<HostEvent>>>,
}

impl OverlayDelegate for ThemeHost {
    type Message = HostEvent;

    fn is_visible(&self) -> bool {
        self.runtime.state.is_open()
    }

    fn scroll_into_view_key(&self) -> Option<String> {
        let idx = self.runtime.state.selected_index()?;
        let filtered = filter_catalog(&self.catalog, self.runtime.state.query());
        filtered.get(idx).map(|(_, entry)| row_key(&entry.id))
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
            HostEvent::ApplyWallpaper(path) => {
                if let Some(platform) = &self.platform
                    && let Err(err) = platform.set_wallpaper(&path.to_string_lossy(), None)
                {
                    eprintln!(
                        "gary-theme: failed to set wallpaper {}: {err}",
                        path.display()
                    );
                }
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

fn supervisor_config(socket_path: PathBuf, hotkey: Option<Hotkey>) -> SupervisorConfig {
    let mut sup = SupervisorConfig::new(socket_path, "gary-theme")
        .with_subscriptions(vec![BusTopic::Theme, BusTopic::Actions]);
    if let Some(hk) = hotkey {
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

struct PreparedTheme {
    overlay_app: OverlayApp<ThemeHost>,
    sup_config: SupervisorConfig,
    sender_slot: Arc<OnceLock<ClientSender>>,
    wake_slot: Arc<OnceLock<OverlayWake<HostEvent>>>,
    target_worker: Arc<Mutex<Option<TargetSyncWorker>>>,
}

fn prepare_theme(config: EmbeddedThemeConfig) -> (PreparedTheme, Option<std::io::Error>) {
    let resolved = resolve_paths(&config);
    let dir_refs: Vec<&Path> = resolved.theme_dirs.iter().map(PathBuf::as_path).collect();
    let catalog = load_catalog_from_dirs(&dir_refs);
    let startup_theme = initial_theme(&resolved.palette_path, &catalog);
    let initial_id = match_palette_id(&startup_theme, &catalog)
        .map(str::to_owned)
        .unwrap_or_default();
    let startup_tokens = ThemeTokens::from_theme(&startup_theme);

    let sender_slot: Arc<OnceLock<ClientSender>> = Arc::new(OnceLock::new());
    let wake_slot: Arc<OnceLock<OverlayWake<HostEvent>>> = Arc::new(OnceLock::new());
    let wallpaper_hook: Option<WallpaperHook> = config.platform.as_ref().map(|_| {
        let wake_for_wp = Arc::clone(&wake_slot);
        Arc::new(move |path: PathBuf| {
            if let Some(wake) = wake_for_wp.get() {
                wake.send(HostEvent::ApplyWallpaper(path));
            }
        }) as WallpaperHook
    });

    let (worker_opt, spawn_err) = match TargetSyncWorker::spawn_with_wallpaper_hook(
        resolved.targets,
        config.run_system_hooks,
        wallpaper_hook,
    ) {
        Ok(worker) => (Some(worker), None),
        Err(err) => (None, Some(err)),
    };
    let target_worker = Arc::new(Mutex::new(worker_opt));

    let mut runtime = RuntimeState {
        state: ThemePickerState::new(initial_id),
        tokens: startup_tokens,
        committed_tokens: startup_tokens,
        target_worker: Arc::clone(&target_worker),
    };

    if config.open {
        drop(runtime.state.step(ThemePickerEvent::Open, &catalog));
    }

    let overlay_spec = OverlaySpec::new("gary-theme", PICKER_WIDTH, PICKER_INITIAL_HEIGHT)
        .max_height(PICKER_MAX_HEIGHT)
        .anchor(OverlayAnchor::UpperThird);

    let host = ThemeHost {
        runtime,
        catalog,
        platform: config.platform,
        sender: Arc::clone(&sender_slot),
        wake: Arc::clone(&wake_slot),
    };

    let prepared = PreparedTheme {
        overlay_app: OverlayApp::new(overlay_spec, host),
        sup_config: supervisor_config(config.socket_path, config.hotkey),
        sender_slot,
        wake_slot,
        target_worker,
    };
    (prepared, spawn_err)
}

struct ThemeBg {
    sup_config: SupervisorConfig,
    sender_slot: Arc<OnceLock<ClientSender>>,
    wake_slot: Arc<OnceLock<OverlayWake<HostEvent>>>,
}

impl ThemeBg {
    fn start(self, wake: OverlayWake<HostEvent>) -> ClientSupervisor {
        drop(self.wake_slot.set(wake.clone()));
        let supervisor = ClientSupervisor::connect_or_start(self.sup_config, move |ev| {
            wake.send(HostEvent::Supervisor(ev));
        });
        drop(self.sender_slot.set(supervisor.sender()));
        supervisor
    }
}

impl PreparedTheme {
    fn into_parts(self) -> (OverlayApp<ThemeHost>, ThemeBg, EmbeddedOverlayGuard) {
        let guard = EmbeddedOverlayGuard {
            supervisor: None,
            target_worker: Arc::clone(&self.target_worker),
        };
        let bg = ThemeBg {
            sup_config: self.sup_config,
            sender_slot: self.sender_slot,
            wake_slot: self.wake_slot,
        };
        (self.overlay_app, bg, guard)
    }
}

/// Attaches the floating `gary-theme` overlay onto an existing [`rune::App`].
///
/// Passes a no-op quit callback so picker hide/disconnect never quits the host application.
pub fn attach_embedded_theme<Root: 'static>(
    app: &mut App<Root>,
    config: EmbeddedThemeConfig,
) -> EmbeddedOverlayGuard {
    let (prepared, spawn_err) = prepare_theme(config);
    if let Some(err) = spawn_err {
        eprintln!("gary-theme: failed to spawn target sync worker: {err}");
    }
    let (overlay_app, bg, mut guard) = prepared.into_parts();
    let mut supervisor = None;
    overlay_app.attach_to_app(app, Arc::new(|| {}), |wake| {
        supervisor = Some(bg.start(wake));
    });
    guard.supervisor = supervisor;
    guard
}

/// Runs `gary-theme` as a standalone resident Rune overlay process.
pub fn run_standalone_theme(config: EmbeddedThemeConfig) -> Result<(), std::io::Error> {
    let (prepared, spawn_err) = prepare_theme(config);
    if let Some(err) = spawn_err {
        return Err(err);
    }
    let (overlay_app, bg, mut guard) = prepared.into_parts();
    let mut supervisor = None;
    overlay_app.run_with(|wake| {
        supervisor = Some(bg.start(wake));
    });
    guard.supervisor = supervisor;
    drop(guard);
    Ok(())
}

/// Runs `gary-theme` without creating a native Rune overlay window.
pub fn run_headless_theme(config: EmbeddedThemeConfig) -> Result<(), std::io::Error> {
    let resolved = resolve_paths(&config);
    let dir_refs: Vec<&Path> = resolved.theme_dirs.iter().map(PathBuf::as_path).collect();
    let catalog = load_catalog_from_dirs(&dir_refs);
    let startup_theme = initial_theme(&resolved.palette_path, &catalog);
    let initial_id = match_palette_id(&startup_theme, &catalog)
        .map(str::to_owned)
        .unwrap_or_default();
    let startup_tokens = ThemeTokens::from_theme(&startup_theme);
    let target_worker = Arc::new(Mutex::new(Some(TargetSyncWorker::spawn(
        resolved.targets,
        config.run_system_hooks,
    )?)));

    let mut runtime = RuntimeState {
        state: ThemePickerState::new(initial_id),
        tokens: startup_tokens,
        committed_tokens: startup_tokens,
        target_worker: Arc::clone(&target_worker),
    };

    let (tx, rx) = mpsc::channel::<SupervisorEvent>();
    let mut supervisor = ClientSupervisor::connect_or_start(
        supervisor_config(config.socket_path, config.hotkey),
        move |ev| {
            drop(tx.send(ev));
        },
    );
    let sender = supervisor.sender();

    if config.open {
        drop(runtime.state.step(ThemePickerEvent::Open, &catalog));
        let _el = render_theme_picker(&runtime.state, &catalog, &runtime.tokens);
    }

    while let Ok(event) = rx.recv() {
        runtime.handle_supervisor_event(event, &catalog, Some(&sender));
        let _el = render_theme_picker(&runtime.state, &catalog, &runtime.tokens);
    }

    supervisor.stop();
    let worker = target_worker.lock().ok().and_then(|mut g| g.take());
    drop(worker);
    Ok(())
}
