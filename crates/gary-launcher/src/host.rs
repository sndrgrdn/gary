//! Embeddable and standalone Rune overlay host for `gary-launcher`.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::UNIX_EPOCH;

use gary_client::{
    ClientSender, ClientSupervisor, SupervisorConfig, SupervisorEvent, load_standalone_theme,
};
use gary_config::GaryPaths;
use gary_types::{Hotkey, Platform, RasterImage};
use gary_ui::{
    OverlayAnchor, OverlayApp, OverlayDelegate, OverlayKey, OverlayOutcome, OverlaySpec,
    OverlayWake, ThemeTokens,
};
use garyd_core::{BusMessage, BusTopic, HotkeyBinding};
use rune::{App, El};

use crate::catalog::{AppEntry, CatalogCache, scan_app_dirs_cached};
use crate::icons::{AppIconCache, IconLoader, collect_missing_icons};
use crate::ranker::{FrecencyIoError, FrecencyStore};
use crate::state::{LauncherEffect, LauncherEvent, LauncherPhase, LauncherState, ResultItem};
use crate::view::{ActivateRowFn, LAUNCHER_WIDTH, render_launcher, render_launcher_with_icons};
use crate::{
    LaunchDispatch, TOGGLE_ACTION, handle_bus_message, handle_overlay_key, plan_or_send_app_launch,
};

/// Default global toggle hotkey for the launcher (`cmd+space`).
pub const DEFAULT_HOTKEY: &str = "cmd+space";

const LAUNCHER_INITIAL_HEIGHT: f32 = 420.0;
const LAUNCHER_MAX_HEIGHT: f32 = 620.0;
const FRECENCY_FILENAME: &str = "launcher-frecency.json";
const MAX_PASTE_CHARS: usize = 512;

/// Configuration for hosting the launcher overlay inside an existing `rune::App` or standalone.
#[derive(Clone)]
pub struct EmbeddedLauncherConfig {
    /// `garyd` Unix socket path.
    pub socket_path: PathBuf,
    /// Optional global toggle hotkey override (defaults to `cmd+space`).
    pub hotkey: Option<Hotkey>,
    /// Optional override for the startup palette TOML path.
    pub palette_path: Option<PathBuf>,
    /// Optional override for the persisted frecency store path.
    pub frecency_path: Option<PathBuf>,
    /// Optional override for application directories to scan.
    pub app_dirs: Option<Vec<PathBuf>>,
    /// Optional platform implementation used to rasterize real `.app` bundle icons.
    pub platform: Option<Arc<dyn Platform>>,
    /// Whether to show the floating launcher panel immediately on startup.
    pub open: bool,
}

impl std::fmt::Debug for EmbeddedLauncherConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddedLauncherConfig")
            .field("socket_path", &self.socket_path)
            .field("hotkey", &self.hotkey)
            .field("palette_path", &self.palette_path)
            .field("frecency_path", &self.frecency_path)
            .field("app_dirs", &self.app_dirs)
            .field("has_platform", &self.platform.is_some())
            .field("open", &self.open)
            .finish()
    }
}

impl EmbeddedLauncherConfig {
    /// Creates a launcher configuration pointing at `socket_path` with default paths and hotkey.
    #[must_use]
    pub fn new(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            hotkey: None,
            palette_path: None,
            frecency_path: None,
            app_dirs: None,
            platform: None,
            open: false,
        }
    }
}

type FrecencyTx = Arc<Mutex<Option<mpsc::Sender<FrecencyStore>>>>;
type IconLoaderSlot = Arc<Mutex<Option<IconLoader>>>;

/// Guard keeping the embedded launcher's `ClientSupervisor` and background threads alive.
///
/// Dropping the guard stops the supervisor, closes the frecency writer channel, and joins the
/// writer thread so shutdown is clean and deadlock-free regardless of drop order.
#[must_use = "dropping EmbeddedOverlayGuard immediately stops the embedded launcher supervisor"]
pub struct EmbeddedOverlayGuard {
    supervisor: Option<ClientSupervisor>,
    frecency_tx: FrecencyTx,
    frecency_thread: Option<JoinHandle<()>>,
    icon_loader: IconLoaderSlot,
}

impl Drop for EmbeddedOverlayGuard {
    fn drop(&mut self) {
        if let Some(mut supervisor) = self.supervisor.take() {
            supervisor.stop();
        }
        let loader = self.icon_loader.lock().ok().and_then(|mut g| g.take());
        drop(loader);
        let tx = self.frecency_tx.lock().ok().and_then(|mut g| g.take());
        drop(tx);
        if let Some(thread) = self.frecency_thread.take() {
            drop(thread.join());
        }
    }
}

struct ResolvedLauncherPaths {
    palette_path: PathBuf,
    frecency_path: PathBuf,
    app_dirs: Vec<PathBuf>,
    hotkey: Option<Hotkey>,
}

#[expect(
    clippy::disallowed_methods,
    reason = "host resolves HOME defaults once at the OS process boundary"
)]
fn resolve_paths(config: &EmbeddedLauncherConfig) -> ResolvedLauncherPaths {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let paths = GaryPaths::new(
        home.join(".config").join("gary"),
        home.join("Library")
            .join("Application Support")
            .join("Gary"),
        config.socket_path.clone(),
        home.join("Library").join("Logs").join("gary.log"),
    );
    let palette_path = config
        .palette_path
        .clone()
        .unwrap_or_else(|| paths.palette_config());
    let frecency_path = config
        .frecency_path
        .clone()
        .unwrap_or_else(|| paths.support_dir.join(FRECENCY_FILENAME));
    let app_dirs = config.app_dirs.clone().unwrap_or_else(|| {
        vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
            PathBuf::from("/System/Library/CoreServices/Applications"),
            PathBuf::from("/System/Library/CoreServices/Finder.app"),
            home.join("Applications"),
        ]
    });
    let hotkey = config.hotkey.or_else(|| Hotkey::parse(DEFAULT_HOTKEY).ok());
    ResolvedLauncherPaths {
        palette_path,
        frecency_path,
        app_dirs,
        hotkey,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "host reads wall clock once per incoming OS/bus event"
)]
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn load_frecency(path: &Path) -> FrecencyStore {
    match FrecencyStore::load(path) {
        Ok(store) => store,
        Err(FrecencyIoError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            FrecencyStore::default()
        }
        Err(err) => {
            eprintln!(
                "gary-launcher: failed to load frecency from {}: {err}",
                path.display()
            );
            FrecencyStore::default()
        }
    }
}

fn spawn_frecency_writer(path: PathBuf) -> (FrecencyTx, Option<JoinHandle<()>>) {
    let (tx, rx) = mpsc::channel::<FrecencyStore>();
    match std::thread::Builder::new()
        .name("gary-launcher-frecency".to_owned())
        .spawn(move || {
            while let Ok(store) = rx.recv() {
                if let Err(err) = store.save_atomic(&path) {
                    eprintln!(
                        "gary-launcher: failed to save frecency to {}: {err}",
                        path.display()
                    );
                }
            }
        }) {
        Ok(handle) => (Arc::new(Mutex::new(Some(tx))), Some(handle)),
        Err(err) => {
            eprintln!("gary-launcher: failed to spawn frecency writer thread: {err}");
            (Arc::new(Mutex::new(None)), None)
        }
    }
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

fn spawn_pbcopy(text: String) {
    if let Err(err) = std::thread::Builder::new()
        .name("gary-launcher-pbcopy".to_owned())
        .spawn(move || {
            match Command::new("/usr/bin/pbcopy")
                .stdin(Stdio::piped())
                .spawn()
            {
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
        })
    {
        eprintln!("gary-launcher: failed to spawn pbcopy thread: {err}");
    }
}

fn sanitize_pasted_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_PASTE_CHARS));
    let mut chars_written = 0;
    let mut prev_space = false;
    for ch in raw.chars() {
        if chars_written >= MAX_PASTE_CHARS {
            break;
        }
        if matches!(ch, '\n' | '\r' | '\t') {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                chars_written += 1;
                prev_space = true;
            }
        } else if !ch.is_control() {
            out.push(ch);
            chars_written += 1;
            prev_space = ch == ' ';
        }
    }
    out.trim_end().to_owned()
}

fn spawn_pbpaste(wake: OverlayWake<BusEvent>) {
    if let Err(err) = std::thread::Builder::new()
        .name("gary-launcher-pbpaste".to_owned())
        .spawn(move || {
            let output = match Command::new("/usr/bin/pbpaste").output() {
                Ok(out) => out,
                Err(err) => {
                    eprintln!("gary-launcher: failed to run pbpaste: {err}");
                    return;
                }
            };
            if !output.status.success() {
                eprintln!("gary-launcher: pbpaste exited with {}", output.status);
                return;
            }
            let text = String::from_utf8_lossy(&output.stdout);
            let cleaned = sanitize_pasted_text(&text);
            if !cleaned.is_empty() {
                wake.send(BusEvent::ClipboardText(cleaned));
            }
        })
    {
        eprintln!("gary-launcher: failed to spawn pbpaste thread: {err}");
    }
}

struct ResetFlagOnDrop(Arc<AtomicBool>);

impl Drop for ResetFlagOnDrop {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn spawn_catalog_rescan(
    app_dirs: Vec<PathBuf>,
    cache: Arc<Mutex<CatalogCache>>,
    in_flight: Arc<AtomicBool>,
    wake: OverlayWake<BusEvent>,
) {
    if in_flight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let guard = ResetFlagOnDrop(Arc::clone(&in_flight));
    if let Err(err) = std::thread::Builder::new()
        .name("gary-launcher-rescan".to_owned())
        .spawn(move || {
            let _guard = guard;
            let apps = match cache.lock() {
                Ok(mut guard) => scan_app_dirs_cached(&app_dirs, &mut guard),
                Err(poisoned) => scan_app_dirs_cached(&app_dirs, &mut poisoned.into_inner()),
            };
            wake.send(BusEvent::CatalogUpdated(apps));
        })
    {
        eprintln!("gary-launcher: failed to spawn catalog rescan thread: {err}");
    }
}

struct EffectContext<'a> {
    sender: Option<&'a ClientSender>,
    frecency: &'a FrecencyStore,
    frecency_tx: &'a FrecencyTx,
    rescan_dirs: &'a [PathBuf],
    catalog_cache: &'a Arc<Mutex<CatalogCache>>,
    rescan_in_flight: &'a Arc<AtomicBool>,
    wake: Option<&'a OverlayWake<BusEvent>>,
}

fn execute_side_effects(effects: &[LauncherEffect], cx: &EffectContext<'_>) {
    for effect in effects {
        match effect {
            LauncherEffect::RescanCatalog => {
                if let Some(wake) = cx.wake {
                    spawn_catalog_rescan(
                        cx.rescan_dirs.to_vec(),
                        Arc::clone(cx.catalog_cache),
                        Arc::clone(cx.rescan_in_flight),
                        wake.clone(),
                    );
                }
            }
            LauncherEffect::LaunchApp { target, bundle_id } => {
                if let Ok(guard) = cx.frecency_tx.lock()
                    && let Some(tx) = guard.as_ref()
                {
                    drop(tx.send(cx.frecency.clone()));
                }
                let dispatch = plan_or_send_app_launch(target, bundle_id.as_deref(), |req| {
                    cx.sender.is_some_and(|s| s.send(req).is_ok())
                });
                if let LaunchDispatch::OpenFallback { target } = dispatch {
                    match Command::new("/usr/bin/open").arg(&target).spawn() {
                        Ok(child) => reap_child(child, "open"),
                        Err(err) => {
                            eprintln!("gary-launcher: failed to open {}: {err}", target.display());
                        }
                    }
                }
            }
            LauncherEffect::CopyText { text } => {
                spawn_pbcopy(text.clone());
            }
        }
    }
}

enum BusEvent {
    Supervisor(SupervisorEvent),
    CatalogUpdated(Vec<AppEntry>),
    IconsLoaded(Vec<(PathBuf, Option<RasterImage>)>),
    ClipboardText(String),
    ActivateRow(usize),
}

struct LauncherHost {
    state: LauncherState,
    tokens: ThemeTokens,
    sender_slot: Arc<OnceLock<ClientSender>>,
    wake_slot: Arc<OnceLock<OverlayWake<BusEvent>>>,
    frecency_tx: FrecencyTx,
    rescan_dirs: Vec<PathBuf>,
    catalog_cache: Arc<Mutex<CatalogCache>>,
    rescan_in_flight: Arc<AtomicBool>,
    icon_cache: AppIconCache,
    icons_in_flight: BTreeSet<PathBuf>,
    icon_loader: IconLoaderSlot,
    on_activate: ActivateRowFn,
}

impl LauncherHost {
    fn run_effects(&self, effects: &[LauncherEffect]) {
        let cx = EffectContext {
            sender: self.sender_slot.get(),
            frecency: self.state.frecency(),
            frecency_tx: &self.frecency_tx,
            rescan_dirs: &self.rescan_dirs,
            catalog_cache: &self.catalog_cache,
            rescan_in_flight: &self.rescan_in_flight,
            wake: self.wake_slot.get(),
        };
        execute_side_effects(effects, &cx);
    }

    fn enqueue_missing_icons(&mut self) {
        let visible = match self.state.phase() {
            LauncherPhase::Open { results, .. } => results.as_slice(),
            LauncherPhase::Hidden => &[],
        };
        let ordered = collect_missing_icons(
            &self.icon_cache,
            &mut self.icons_in_flight,
            visible.iter().filter_map(|item| match item {
                ResultItem::App(app) => Some(app.path.as_path()),
                ResultItem::Calc(_) => None,
            }),
            self.state.catalog().iter().map(|app| app.path.as_path()),
        );
        if !ordered.is_empty()
            && let Ok(guard) = self.icon_loader.lock()
            && let Some(loader) = guard.as_ref()
        {
            loader.enqueue(ordered);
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
            BusEvent::Supervisor(SupervisorEvent::Connected { .. }) => {}
            BusEvent::Supervisor(SupervisorEvent::Message(bus_msg)) => {
                if let BusMessage::Error { ref message } = bus_msg {
                    eprintln!("gary-launcher: garyd error: {message}");
                }
                let effects =
                    handle_bus_message(&mut self.state, &mut self.tokens, bus_msg, now_secs());
                self.run_effects(&effects);
                if self.state.is_open() {
                    self.enqueue_missing_icons();
                }
            }
            BusEvent::Supervisor(SupervisorEvent::Disconnected) => {
                let effects = self.state.step(LauncherEvent::Dismiss, now_secs());
                self.run_effects(&effects);
            }
            BusEvent::CatalogUpdated(apps) => {
                let effects = self
                    .state
                    .step(LauncherEvent::CatalogUpdated(apps), now_secs());
                self.run_effects(&effects);
                self.enqueue_missing_icons();
            }
            BusEvent::IconsLoaded(batch) => {
                for (path, raster) in batch {
                    self.icons_in_flight.remove(&path);
                    self.icon_cache.insert_raster(path, raster);
                }
            }
            BusEvent::ClipboardText(text) => {
                let effects =
                    handle_overlay_key(&mut self.state, OverlayKey::Text(text), now_secs());
                self.run_effects(&effects);
                if self.state.is_open() {
                    self.enqueue_missing_icons();
                }
            }
            BusEvent::ActivateRow(idx) => {
                let effects = self
                    .state
                    .step(LauncherEvent::ActivateIndex(idx), now_secs());
                self.run_effects(&effects);
            }
        }
        OverlayOutcome::Continue
    }

    fn on_key(&mut self, key: OverlayKey) -> OverlayOutcome {
        if matches!(key, OverlayKey::Paste) {
            if self.state.is_open()
                && let Some(wake) = self.wake_slot.get()
            {
                spawn_pbpaste(wake.clone());
            }
            return OverlayOutcome::Continue;
        }
        let effects = handle_overlay_key(&mut self.state, key, now_secs());
        self.run_effects(&effects);
        if self.state.is_open() {
            self.enqueue_missing_icons();
        }
        OverlayOutcome::Continue
    }

    fn on_blur(&mut self) -> OverlayOutcome {
        let effects = self.state.step(LauncherEvent::Dismiss, now_secs());
        self.run_effects(&effects);
        OverlayOutcome::Continue
    }

    fn view(&self) -> El {
        render_launcher_with_icons(
            &self.state,
            &self.tokens,
            Some(&self.icon_cache),
            Some(&self.on_activate),
        )
    }

    fn scroll_into_view_key(&self) -> Option<String> {
        self.state.selected_row_key()
    }
}

fn supervisor_config(socket_path: PathBuf, hotkey: Option<Hotkey>) -> SupervisorConfig {
    let mut sup = SupervisorConfig::new(socket_path, "gary-launcher")
        .with_subscriptions(vec![BusTopic::Theme, BusTopic::Actions]);
    if let Some(hk) = hotkey {
        sup = sup.with_hotkeys(vec![HotkeyBinding::new(TOGGLE_ACTION, hk)]);
    }
    sup
}

struct PreparedLauncher {
    overlay_app: OverlayApp<LauncherHost>,
    sup_config: SupervisorConfig,
    sender_slot: Arc<OnceLock<ClientSender>>,
    wake_slot: Arc<OnceLock<OverlayWake<BusEvent>>>,
    rescan_dirs: Vec<PathBuf>,
    catalog_cache: Arc<Mutex<CatalogCache>>,
    rescan_in_flight: Arc<AtomicBool>,
    frecency_tx: FrecencyTx,
    frecency_thread: Option<JoinHandle<()>>,
    platform: Option<Arc<dyn Platform>>,
    icon_loader: IconLoaderSlot,
}

fn prepare_launcher(config: EmbeddedLauncherConfig) -> PreparedLauncher {
    let resolved = resolve_paths(&config);
    let frecency = load_frecency(&resolved.frecency_path);
    let (frecency_tx, frecency_thread) = spawn_frecency_writer(resolved.frecency_path);
    let tokens = ThemeTokens::from_theme(&load_standalone_theme(Some(&resolved.palette_path)));
    let catalog_cache = Arc::new(Mutex::new(CatalogCache::new()));

    let mut state = LauncherState::with_frecency(Vec::new(), frecency);
    if config.open {
        drop(state.step(LauncherEvent::Open, now_secs()));
    }

    let sender_slot = Arc::new(OnceLock::new());
    let wake_slot: Arc<OnceLock<OverlayWake<BusEvent>>> = Arc::new(OnceLock::new());
    let rescan_in_flight = Arc::new(AtomicBool::new(false));
    let icon_loader: IconLoaderSlot = Arc::new(Mutex::new(None));

    let wake_for_activate = Arc::clone(&wake_slot);
    let on_activate: ActivateRowFn = Arc::new(move |idx| {
        if let Some(wake) = wake_for_activate.get() {
            wake.send(BusEvent::ActivateRow(idx));
        }
    });

    let host = LauncherHost {
        state,
        tokens,
        sender_slot: Arc::clone(&sender_slot),
        wake_slot: Arc::clone(&wake_slot),
        frecency_tx: Arc::clone(&frecency_tx),
        rescan_dirs: resolved.app_dirs.clone(),
        catalog_cache: Arc::clone(&catalog_cache),
        rescan_in_flight: Arc::clone(&rescan_in_flight),
        icon_cache: AppIconCache::new(),
        icons_in_flight: BTreeSet::new(),
        icon_loader: Arc::clone(&icon_loader),
        on_activate,
    };

    let overlay_spec = OverlaySpec::new("gary-launcher", LAUNCHER_WIDTH, LAUNCHER_INITIAL_HEIGHT)
        .max_height(LAUNCHER_MAX_HEIGHT)
        .anchor(OverlayAnchor::UpperThird);

    PreparedLauncher {
        overlay_app: OverlayApp::new(overlay_spec, host),
        sup_config: supervisor_config(config.socket_path, resolved.hotkey),
        sender_slot,
        wake_slot,
        rescan_dirs: resolved.app_dirs,
        catalog_cache,
        rescan_in_flight,
        frecency_tx,
        frecency_thread,
        platform: config.platform,
        icon_loader,
    }
}

impl PreparedLauncher {
    fn into_parts(self) -> (OverlayApp<LauncherHost>, LauncherBg, EmbeddedOverlayGuard) {
        let guard = EmbeddedOverlayGuard {
            supervisor: None,
            frecency_tx: Arc::clone(&self.frecency_tx),
            frecency_thread: self.frecency_thread,
            icon_loader: Arc::clone(&self.icon_loader),
        };
        let bg = LauncherBg {
            sup_config: self.sup_config,
            sender_slot: self.sender_slot,
            wake_slot: self.wake_slot,
            rescan_dirs: self.rescan_dirs,
            catalog_cache: self.catalog_cache,
            rescan_in_flight: self.rescan_in_flight,
            platform: self.platform,
            icon_loader: self.icon_loader,
        };
        (self.overlay_app, bg, guard)
    }
}

struct LauncherBg {
    sup_config: SupervisorConfig,
    sender_slot: Arc<OnceLock<ClientSender>>,
    wake_slot: Arc<OnceLock<OverlayWake<BusEvent>>>,
    rescan_dirs: Vec<PathBuf>,
    catalog_cache: Arc<Mutex<CatalogCache>>,
    rescan_in_flight: Arc<AtomicBool>,
    platform: Option<Arc<dyn Platform>>,
    icon_loader: IconLoaderSlot,
}

impl LauncherBg {
    fn start(self, wake: OverlayWake<BusEvent>) -> ClientSupervisor {
        drop(self.wake_slot.set(wake.clone()));
        if let Some(platform) = self.platform {
            let wake_icons = wake.clone();
            match IconLoader::spawn(platform, move |batch| {
                let _ = wake_icons.send(BusEvent::IconsLoaded(batch));
            }) {
                Ok(loader) => {
                    if let Ok(mut guard) = self.icon_loader.lock() {
                        *guard = Some(loader);
                    }
                }
                Err(err) => {
                    eprintln!("gary-launcher: failed to spawn icon loader thread: {err}");
                }
            }
        }
        spawn_catalog_rescan(
            self.rescan_dirs,
            self.catalog_cache,
            self.rescan_in_flight,
            wake.clone(),
        );
        let supervisor = ClientSupervisor::connect_or_start(self.sup_config, move |ev| {
            let _ = wake.send(BusEvent::Supervisor(ev));
        });
        drop(self.sender_slot.set(supervisor.sender()));
        supervisor
    }
}

/// Attaches the floating `gary-launcher` overlay onto an existing [`rune::App`].
///
/// Passes a no-op quit callback so launcher hide/disconnect never quits the host application.
pub fn attach_embedded_launcher<Root: 'static>(
    app: &mut App<Root>,
    config: EmbeddedLauncherConfig,
) -> EmbeddedOverlayGuard {
    let (overlay_app, bg, mut guard) = prepare_launcher(config).into_parts();
    let mut supervisor = None;
    overlay_app.attach_to_app(app, Arc::new(|| {}), |wake| {
        supervisor = Some(bg.start(wake));
    });
    guard.supervisor = supervisor;
    guard
}

/// Runs `gary-launcher` as a standalone resident Rune overlay process.
pub fn run_standalone_launcher(config: EmbeddedLauncherConfig) {
    let (overlay_app, bg, mut guard) = prepare_launcher(config).into_parts();
    let mut supervisor = None;
    overlay_app.run_with(|wake| {
        supervisor = Some(bg.start(wake));
    });
    guard.supervisor = supervisor;
    drop(guard);
}

/// Runs `gary-launcher` without creating a native Rune overlay window.
pub fn run_headless_launcher(config: EmbeddedLauncherConfig) {
    let resolved = resolve_paths(&config);
    let frecency = load_frecency(&resolved.frecency_path);
    let (frecency_tx, frecency_thread) = spawn_frecency_writer(resolved.frecency_path);
    let mut tokens = ThemeTokens::from_theme(&load_standalone_theme(Some(&resolved.palette_path)));
    let catalog_cache = Arc::new(Mutex::new(CatalogCache::new()));
    let catalog = match catalog_cache.lock() {
        Ok(mut guard) => scan_app_dirs_cached(&resolved.app_dirs, &mut guard),
        Err(poisoned) => scan_app_dirs_cached(&resolved.app_dirs, &mut poisoned.into_inner()),
    };
    let mut state = LauncherState::with_frecency(catalog, frecency);

    let (tx, rx) = mpsc::channel::<SupervisorEvent>();
    let mut supervisor = ClientSupervisor::connect_or_start(
        supervisor_config(config.socket_path.clone(), resolved.hotkey),
        move |ev| {
            drop(tx.send(ev));
        },
    );
    let sender = supervisor.sender();
    let rescan_in_flight = Arc::new(AtomicBool::new(false));

    if config.open {
        drop(state.step(LauncherEvent::Open, now_secs()));
        let _tree = render_launcher(&state, &tokens);
    }

    if !supervisor.is_connected() {
        eprintln!(
            "gary-launcher: headless waiting for garyd at {} ({} apps indexed)",
            config.socket_path.display(),
            state.catalog().len()
        );
    }

    while let Ok(ev) = rx.recv() {
        match ev {
            SupervisorEvent::Connected { .. } => {}
            SupervisorEvent::Message(msg) => {
                if let BusMessage::Error { ref message } = msg {
                    eprintln!("gary-launcher: garyd error: {message}");
                }
                let was_open = state.is_open();
                let effects = handle_bus_message(&mut state, &mut tokens, msg, now_secs());
                let cx = EffectContext {
                    sender: Some(&sender),
                    frecency: state.frecency(),
                    frecency_tx: &frecency_tx,
                    rescan_dirs: &resolved.app_dirs,
                    catalog_cache: &catalog_cache,
                    rescan_in_flight: &rescan_in_flight,
                    wake: None,
                };
                execute_side_effects(&effects, &cx);
                if was_open != state.is_open() {
                    let _tree = render_launcher(&state, &tokens);
                }
            }
            SupervisorEvent::Disconnected => {
                drop(state.step(LauncherEvent::Dismiss, now_secs()));
            }
        }
    }

    supervisor.stop();
    let tx = frecency_tx.lock().ok().and_then(|mut g| g.take());
    drop(tx);
    if let Some(thread) = frecency_thread {
        drop(thread.join());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_pasted_text_collapses_whitespace_strips_controls_and_caps_utf8_chars() {
        assert_eq!(
            sanitize_pasted_text("\n\r\thello\r\n\tworld\x00\x07\x1b  \n"),
            "hello world"
        );
        assert_eq!(sanitize_pasted_text("\x00\x07\n\r\t"), "");

        let input: String = std::iter::repeat_n('é', 600).collect();
        let cleaned = sanitize_pasted_text(&input);
        assert_eq!(cleaned.chars().count(), MAX_PASTE_CHARS);
        assert!(cleaned.chars().all(|c| c == 'é'));
        assert_eq!(cleaned.len(), MAX_PASTE_CHARS * 'é'.len_utf8());
    }
}
