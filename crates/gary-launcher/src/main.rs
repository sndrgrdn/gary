//! Resident `gary-launcher` client binary hosting a zero-animation floating Rune overlay panel
//! connected to `garyd` via [`ClientSupervisor`].

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::UNIX_EPOCH;

use gary_client::{
    ClientSender, ClientSupervisor, SupervisorConfig, SupervisorEvent, default_socket_path,
    load_standalone_theme,
};
use gary_config::GaryPaths;
use gary_launcher::{
    ActivateRowFn, AppEntry, CatalogCache, FrecencyStore, LAUNCHER_WIDTH, LaunchDispatch,
    LauncherEffect, LauncherEvent, LauncherState, TOGGLE_ACTION, handle_bus_message,
    handle_overlay_key, plan_or_send_app_launch, render_launcher, render_launcher_interactive,
    scan_app_dirs_cached,
};
use gary_types::Hotkey;
use gary_ui::{
    OverlayAnchor, OverlayApp, OverlayDelegate, OverlayKey, OverlayOutcome, OverlaySpec,
    OverlayWake, ThemeTokens,
};
use garyd_core::{BusMessage, BusTopic, HotkeyBinding};
use rune::El;

const DEFAULT_HOTKEY: &str = "cmd+space";
const LAUNCHER_INITIAL_HEIGHT: f32 = 420.0;
const LAUNCHER_MAX_HEIGHT: f32 = 620.0;
const FRECENCY_FILENAME: &str = "launcher-frecency.json";
const MAX_PASTE_CHARS: usize = 512;

struct CliConfig {
    hotkey: Hotkey,
    socket_path: PathBuf,
    open: bool,
    headless: bool,
}

struct UserPaths {
    palette_path: PathBuf,
    frecency_path: PathBuf,
    app_dirs: Vec<PathBuf>,
}

#[expect(
    clippy::disallowed_methods,
    reason = "binary entrypoint resolves HOME at the OS process boundary"
)]
fn resolve_user_paths(socket_path: PathBuf) -> UserPaths {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let paths = GaryPaths::new(
        home.join(".config").join("gary"),
        home.join("Library")
            .join("Application Support")
            .join("Gary"),
        socket_path,
        home.join("Library").join("Logs").join("gary.log"),
    );
    let palette_path = paths.palette_config();
    let frecency_path = paths.support_dir.join(FRECENCY_FILENAME);
    let app_dirs = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Library/CoreServices/Applications"),
        PathBuf::from("/System/Library/CoreServices/Finder.app"),
        home.join("Applications"),
    ];
    UserPaths {
        palette_path,
        frecency_path,
        app_dirs,
    }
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

fn load_frecency(path: &Path) -> FrecencyStore {
    match FrecencyStore::load(path) {
        Ok(store) => store,
        Err(gary_launcher::FrecencyIoError::Io(err))
            if err.kind() == std::io::ErrorKind::NotFound =>
        {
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

fn spawn_frecency_writer(path: PathBuf) -> Option<mpsc::Sender<FrecencyStore>> {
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
        Ok(_handle) => Some(tx),
        Err(err) => {
            eprintln!("gary-launcher: failed to spawn frecency writer thread: {err}");
            None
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
        in_flight.store(false, Ordering::Release);
        eprintln!("gary-launcher: failed to spawn catalog rescan thread: {err}");
    }
}

struct EffectContext<'a> {
    sender: Option<&'a ClientSender>,
    frecency: &'a FrecencyStore,
    frecency_tx: Option<&'a mpsc::Sender<FrecencyStore>>,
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
                if let Some(tx) = cx.frecency_tx {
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
    ClipboardText(String),
    ActivateRow(usize),
}

struct LauncherHost {
    state: LauncherState,
    tokens: ThemeTokens,
    sender_slot: Arc<OnceLock<ClientSender>>,
    supervisor_slot: Arc<Mutex<Option<ClientSupervisor>>>,
    wake_slot: Arc<OnceLock<OverlayWake<BusEvent>>>,
    frecency_tx: Option<mpsc::Sender<FrecencyStore>>,
    rescan_dirs: Vec<PathBuf>,
    catalog_cache: Arc<Mutex<CatalogCache>>,
    rescan_in_flight: Arc<AtomicBool>,
    on_activate: ActivateRowFn,
}

impl LauncherHost {
    fn run_effects(&self, effects: &[LauncherEffect]) {
        let cx = EffectContext {
            sender: self.sender_slot.get(),
            frecency: self.state.frecency(),
            frecency_tx: self.frecency_tx.as_ref(),
            rescan_dirs: &self.rescan_dirs,
            catalog_cache: &self.catalog_cache,
            rescan_in_flight: &self.rescan_in_flight,
            wake: self.wake_slot.get(),
        };
        execute_side_effects(effects, &cx);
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
            }
            BusEvent::ClipboardText(text) => {
                let effects =
                    handle_overlay_key(&mut self.state, OverlayKey::Text(text), now_secs());
                self.run_effects(&effects);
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
        OverlayOutcome::Continue
    }

    fn on_blur(&mut self) -> OverlayOutcome {
        let effects = self.state.step(LauncherEvent::Dismiss, now_secs());
        self.run_effects(&effects);
        OverlayOutcome::Continue
    }

    fn view(&self) -> El {
        render_launcher_interactive(&self.state, &self.tokens, Some(&self.on_activate))
    }

    fn scroll_into_view_key(&self) -> Option<String> {
        self.state.selected_row_key()
    }
}

impl Drop for LauncherHost {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.supervisor_slot.lock()
            && let Some(mut supervisor) = guard.take()
        {
            supervisor.stop();
        }
    }
}

fn supervisor_config(config: &CliConfig) -> SupervisorConfig {
    SupervisorConfig::new(config.socket_path.clone(), "gary-launcher")
        .with_subscriptions(vec![BusTopic::Theme, BusTopic::Actions])
        .with_hotkeys(vec![HotkeyBinding::new(TOGGLE_ACTION, config.hotkey)])
}

fn run_headless(
    config: &CliConfig,
    mut state: LauncherState,
    mut tokens: ThemeTokens,
    user_paths: &UserPaths,
    frecency_tx: Option<mpsc::Sender<FrecencyStore>>,
) {
    let (tx, rx) = mpsc::channel::<SupervisorEvent>();
    let supervisor = ClientSupervisor::connect_or_start(supervisor_config(config), move |ev| {
        drop(tx.send(ev));
    });
    let sender = supervisor.sender();
    let catalog_cache = Arc::new(Mutex::new(CatalogCache::new()));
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
                    frecency_tx: frecency_tx.as_ref(),
                    rescan_dirs: &user_paths.app_dirs,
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

    let user_paths = resolve_user_paths(config.socket_path.clone());
    let frecency = load_frecency(&user_paths.frecency_path);
    let frecency_tx = spawn_frecency_writer(user_paths.frecency_path.clone());
    let tokens = ThemeTokens::from_theme(&load_standalone_theme(Some(&user_paths.palette_path)));
    let catalog_cache = Arc::new(Mutex::new(CatalogCache::new()));

    if config.headless {
        let catalog = match catalog_cache.lock() {
            Ok(mut guard) => scan_app_dirs_cached(&user_paths.app_dirs, &mut guard),
            Err(poisoned) => scan_app_dirs_cached(&user_paths.app_dirs, &mut poisoned.into_inner()),
        };
        let state = LauncherState::with_frecency(catalog, frecency);
        run_headless(&config, state, tokens, &user_paths, frecency_tx);
        return;
    }

    let mut state = LauncherState::with_frecency(Vec::new(), frecency);
    if config.open {
        drop(state.step(LauncherEvent::Open, now_secs()));
    }

    let sender_slot = Arc::new(OnceLock::new());
    let supervisor_slot = Arc::new(Mutex::new(None));
    let wake_slot: Arc<OnceLock<OverlayWake<BusEvent>>> = Arc::new(OnceLock::new());
    let rescan_in_flight = Arc::new(AtomicBool::new(false));

    let wake_for_activate = Arc::clone(&wake_slot);
    let on_activate: ActivateRowFn = Arc::new(move |idx| {
        if let Some(wake) = wake_for_activate.get() {
            wake.send(BusEvent::ActivateRow(idx));
        }
    });

    let sender_for_setup = Arc::clone(&sender_slot);
    let supervisor_for_setup = Arc::clone(&supervisor_slot);
    let wake_for_setup = Arc::clone(&wake_slot);
    let dirs_for_setup = user_paths.app_dirs.clone();
    let cache_for_setup = Arc::clone(&catalog_cache);
    let in_flight_for_setup = Arc::clone(&rescan_in_flight);

    let host = LauncherHost {
        state,
        tokens,
        sender_slot,
        supervisor_slot,
        wake_slot,
        frecency_tx,
        rescan_dirs: user_paths.app_dirs,
        catalog_cache,
        rescan_in_flight,
        on_activate,
    };

    let overlay_spec = OverlaySpec::new("gary-launcher", LAUNCHER_WIDTH, LAUNCHER_INITIAL_HEIGHT)
        .max_height(LAUNCHER_MAX_HEIGHT)
        .anchor(OverlayAnchor::UpperThird);
    let sup_config = supervisor_config(&config);

    OverlayApp::new(overlay_spec, host).run_with(move |wake| {
        drop(wake_for_setup.set(wake.clone()));
        spawn_catalog_rescan(
            dirs_for_setup,
            cache_for_setup,
            in_flight_for_setup,
            wake.clone(),
        );
        let event_wake = wake.clone();
        let supervisor = ClientSupervisor::connect_or_start(sup_config, move |ev| {
            let _ = event_wake.send(BusEvent::Supervisor(ev));
        });
        drop(sender_for_setup.set(supervisor.sender()));
        if let Ok(mut guard) = supervisor_for_setup.lock() {
            *guard = Some(supervisor);
        }
    });
}
