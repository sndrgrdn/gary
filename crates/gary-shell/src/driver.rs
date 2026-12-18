//! `ShellDriver`: single-threaded UI-thread host driver wiring `gary-core::Shell`, `PluginVm`s,
//! `CapabilityRegistry`, `gary_types::Platform`, active timers, and channel-bridged `gary-socket` IPC.

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender};

use gary_caps::{CapCommand, CapabilityRegistry};
use gary_config::{GaryPaths, Palette, PluginManifest, ShellConfig, SystemRestoreFile, Theme};
use gary_core::{Effect, Event, Input, Shell, TimerCommand, TimerId, Tokens, VmId};
use gary_pkg::discover_plugins;
use gary_protocol::{ProcessExit, Request, Response};
use gary_script::{
    CapabilityBinder, HostBinder, PluginVm, PluginVmConfig, SharedHostBridge, SymbolProvider,
    precompile_sources,
};
use gary_types::{
    BarBackground, BarSection, DisplayId, DisplayInfo, Instant, Pid, Platform, PluginId,
    PluginKind, PluginOrigin, Rect, RestoreState, SlotKey, SurfaceLayer, SurfaceName, WallTime,
};
use rune::Tx;
use rune_psychoscript::{Data, Sources};

use crate::builtins::{BuiltinPlugin, builtin_plugins};
use crate::feeds::TopicFeedScheduler;
use crate::inspect;
use crate::symbols::PlatformSymbolProvider;

const MAX_TOASTS: usize = 32;

/// Configuration for booting [`ShellDriver`].
pub struct ShellDriverConfig {
    pub platform: Arc<dyn Platform>,
    pub drives_system: bool,
    pub paths: GaryPaths,
    pub own_pid: Pid,
    pub displays: Vec<DisplayInfo>,
}

/// Error booting or driving [`ShellDriver`].
#[derive(Debug)]
pub enum ShellDriverError {
    Io(std::io::Error),
    Config(String),
}

impl fmt::Display for ShellDriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "shell driver I/O error: {e}"),
            Self::Config(msg) => write!(f, "shell driver config error: {msg}"),
        }
    }
}

impl Error for ShellDriverError {}

/// Pending IPC line received on the background `gary-socket` thread awaiting UI-thread dispatch.
pub struct IpcEnvelope {
    line: String,
    reply_tx: SyncSender<String>,
}

/// Receiving end of the `gary-socket` -> UI-thread IPC bridge.
pub struct IpcInbox {
    rx: Receiver<IpcEnvelope>,
}

/// Overlay lifecycle command queued by [`ShellDriver`] for [`crate::live`] (or headless tests).
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayCommand {
    SyncBuiltinBar {
        enabled: bool,
        displays: Vec<DisplayId>,
        background: BarBackground,
    },
    SetBarOverlayReveal {
        display: DisplayId,
        aside: bool,
    },
    MountSurface {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
        layer: SurfaceLayer,
        focusable: bool,
        rect: Rect,
    },
    ParkSurface {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
    },
    UnmountSurface {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
    },
}

/// Starts an exclusive `gary-socket` server forwarding NDJSON lines over an `mpsc` channel to the UI thread.
pub fn start_ipc_server(
    socket_path: PathBuf,
) -> Result<(gary_socket::Server, IpcInbox), gary_socket::SocketError> {
    start_ipc_server_with_wake(socket_path, || {})
}

/// Starts an exclusive `gary-socket` server that invokes `on_wake` whenever a request arrives.
pub fn start_ipc_server_with_wake(
    socket_path: PathBuf,
    on_wake: impl Fn() + Send + Sync + 'static,
) -> Result<(gary_socket::Server, IpcInbox), gary_socket::SocketError> {
    let (tx, rx) = mpsc::channel::<IpcEnvelope>();
    let server = gary_socket::Server::start_exclusive(
        gary_socket::ServerConfig::new(socket_path),
        move |line: &str| {
            let (reply_tx, reply_rx) = mpsc::sync_channel::<String>(1);
            if tx
                .send(IpcEnvelope {
                    line: line.to_owned(),
                    reply_tx,
                })
                .is_err()
            {
                return Response::err("shell shutting down")
                    .encode_line()
                    .unwrap_or_default();
            }
            on_wake();
            reply_rx.recv().unwrap_or_else(|_| {
                Response::err("shell closed before replying")
                    .encode_line()
                    .unwrap_or_default()
            })
        },
    )?;
    Ok((server, IpcInbox { rx }))
}

struct LoadedVm {
    vm_id: VmId,
    vm: PluginVm,
}

/// Single-threaded UI-thread host driver coordinating `gary-core::Shell`, live `PluginVm`s,
/// capabilities, timers, and Rune views strictly through `gary_types::Platform`.
pub struct ShellDriver {
    platform: Arc<dyn Platform>,
    paths: GaryPaths,
    own_pid: Pid,
    shell: Shell,
    plugin_roots: BTreeMap<PluginId, PathBuf>,
    builtin_sources: BTreeMap<PluginId, BuiltinPlugin>,
    bridge: SharedHostBridge,
    capabilities: Arc<CapabilityRegistry>,
    symbols: Arc<dyn SymbolProvider>,
    vms: BTreeMap<SlotKey, LoadedVm>,
    armed_timers: BTreeMap<TimerId, Instant>,
    feeds: TopicFeedScheduler,
    overlay_commands: VecDeque<OverlayCommand>,
    req_tokens: Tokens,
    last_ipc_reply: Option<Response>,
    cmd_scratch: Vec<CapCommand>,
    dock_autohide_prior: Option<bool>,
    toasts: VecDeque<(String, Option<String>)>,
    exited: Option<ProcessExit>,
}

impl ShellDriver {
    /// Boots a [`ShellDriver`] from `cfg`, loading config, palette, theme, and built-in/user plugins.
    pub fn boot(cfg: ShellDriverConfig) -> Result<Self, ShellDriverError> {
        let (config, theme, builtin_sources, plugin_roots, catalog_vec) =
            load_disk_state(&cfg.paths)?;

        let bridge = HostBinder::new_bridge(&theme, BTreeMap::new());
        let capabilities = Arc::new(CapabilityRegistry::new(
            Arc::clone(&cfg.platform),
            &cfg.paths.config_dir,
        ));
        let symbols: Arc<dyn SymbolProvider> =
            Arc::new(PlatformSymbolProvider::new(Arc::clone(&cfg.platform), 2));
        let shell = Shell::new(cfg.own_pid, cfg.drives_system);

        let mut driver = Self {
            platform: cfg.platform,
            paths: cfg.paths,
            own_pid: cfg.own_pid,
            shell,
            plugin_roots,
            builtin_sources,
            bridge,
            capabilities,
            symbols,
            vms: BTreeMap::new(),
            armed_timers: BTreeMap::new(),
            feeds: TopicFeedScheduler::new(),
            overlay_commands: VecDeque::new(),
            req_tokens: Tokens::new(),
            last_ipc_reply: None,
            cmd_scratch: Vec::new(),
            dock_autohide_prior: None,
            toasts: VecDeque::new(),
            exited: None,
        };

        driver.dispatch(
            Instant::from_millis(1),
            WallTime::EPOCH,
            Event::Started {
                own_pid: cfg.own_pid,
                drives_system: cfg.drives_system,
                displays: cfg.displays,
                config,
                theme,
                catalog: catalog_vec,
            },
        );
        Ok(driver)
    }

    /// Steps `Shell` with `event`, executes every emitted [`Effect`], and drains queued capability commands.
    pub fn dispatch(&mut self, now: Instant, wall: WallTime, event: Event) {
        let mut queue = VecDeque::new();
        queue.push_back(event);

        while let Some(ev) = queue.pop_front() {
            let mut preconverted_topic: Option<(gary_types::Topic, Arc<Data>)> = None;
            if let Event::TopicPublished {
                ref topic,
                ref value,
            } = ev
            {
                let data = Arc::new(Data::from_json(value));
                self.bridge
                    .set_latest_topic(topic.clone(), Arc::clone(&data));
                preconverted_topic = Some((topic.clone(), data));
            }

            let effects = self.shell.step(Input {
                now,
                wall,
                event: ev,
            });
            for effect in effects {
                self.execute_effect(now, effect, preconverted_topic.as_ref(), &mut queue);
            }

            let mut cmds = std::mem::take(&mut self.cmd_scratch);
            self.capabilities.drain_commands_into(&mut cmds);
            for cmd in cmds.drain(..) {
                self.handle_capability_command(cmd, &mut queue);
            }
            self.cmd_scratch = cmds;
        }
    }

    /// Returns the earliest deadline among all armed `gary-core` timers.
    #[must_use]
    pub fn next_timer_deadline(&self) -> Option<Instant> {
        self.armed_timers.values().copied().min()
    }

    /// Returns the earliest deadline across both armed `gary-core` timers and active topic feeds.
    #[must_use]
    pub fn next_wake_deadline(&self) -> Option<Instant> {
        match (self.next_timer_deadline(), self.feeds.next_deadline()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Samples every due active topic feed from `Platform` and dispatches changed values into `Shell`.
    pub fn tick_feeds(&mut self, now: Instant, wall: WallTime) -> usize {
        let updates = self.feeds.sample_due(self.platform.as_ref(), now, wall);
        let count = updates.len();
        for (topic, value) in updates {
            self.dispatch(now, wall, Event::TopicPublished { topic, value });
        }
        count
    }

    /// Reloads config, theme, palette, and discovered plugins from disk into `Shell`.
    pub fn reload_from_disk(
        &mut self,
        now: Instant,
        wall: WallTime,
    ) -> Result<(), ShellDriverError> {
        let (config, theme, builtins, roots, catalog) = load_disk_state(&self.paths)?;
        self.builtin_sources = builtins;
        self.plugin_roots = roots;
        self.bridge.set_theme(&theme);
        self.dispatch(
            now,
            wall,
            Event::ConfigReloaded {
                config,
                theme,
                catalog,
            },
        );
        Ok(())
    }

    /// Drains all queued native overlay lifecycle commands for `crate::live` (or tests).
    #[must_use]
    pub fn drain_overlay_commands(&mut self) -> Vec<OverlayCommand> {
        self.overlay_commands.drain(..).collect()
    }

    /// Number of currently running ref-counted topic feeds.
    #[must_use]
    pub fn active_feed_count(&self) -> usize {
        self.feeds.active_count()
    }

    /// Returns whether any running VM exists for `plugin`.
    #[must_use]
    pub fn has_plugin_vm(&self, plugin: &PluginId) -> bool {
        self.vms.keys().any(|k| &k.plugin == plugin)
    }

    /// Fires every armed timer whose deadline is `<= now`.
    pub fn fire_due_timers(&mut self, now: Instant, wall: WallTime) -> usize {
        let due: Vec<TimerId> = self
            .armed_timers
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(id, _)| id.clone())
            .collect();
        let count = due.len();
        for id in due {
            self.armed_timers.remove(&id);
            self.dispatch(now, wall, Event::Timer(id));
        }
        count
    }

    /// Handles one synchronous NDJSON IPC request line and returns the NDJSON response line.
    pub fn handle_ipc_line(&mut self, now: Instant, wall: WallTime, line: &str) -> String {
        let request = match Request::decode_line(line) {
            Ok(req) => req,
            Err(e) => return encode_response(&Response::err(e.to_string())),
        };

        if let Some(resp) = inspect::try_handle(self, &request) {
            return encode_response(&resp);
        }

        // Host-driver handled requests (dedicated permissions layer, platform diagnostics, config reload, VM call).
        let reply = match request {
            Request::Permissions => {
                let report = self.platform.permissions().check_all();
                Response::ok_json(serde_json::to_value(report).unwrap_or(serde_json::Value::Null))
            }
            Request::RequestPermission { permission } => {
                let state = self.platform.permissions().request(permission);
                Response::ok_json(serde_json::json!({
                    "permission": permission,
                    "state": state,
                }))
            }
            Request::Doctor => {
                let diag = self.platform.diagnostics();
                Response::ok_json(serde_json::to_value(diag).unwrap_or(serde_json::Value::Null))
            }
            Request::ReloadConfig | Request::RescanPlugins => match load_disk_state(&self.paths) {
                Ok((config, theme, builtins, roots, catalog)) => {
                    self.builtin_sources = builtins;
                    self.plugin_roots = roots;
                    self.bridge.set_theme(&theme);
                    self.dispatch(
                        now,
                        wall,
                        Event::ConfigReloaded {
                            config,
                            theme,
                            catalog,
                        },
                    );
                    Response::ok_text("reloaded")
                }
                Err(e) => Response::err(e.to_string()),
            },
            Request::Call {
                plugin,
                method,
                args,
            } => {
                let json_args: Vec<serde_json::Value> =
                    args.into_iter().map(serde_json::Value::String).collect();
                let found = self
                    .vms
                    .iter()
                    .find(|(k, _)| k.plugin == plugin)
                    .map(|(_, loaded)| loaded.vm.call_json(&method, &json_args));
                match found {
                    Some(Ok(val)) => Response::ok_json(val),
                    Some(Err(e)) => Response::err(e.message),
                    None => Response::err(format!("no running VM for plugin {plugin}")),
                }
            }
            other => {
                let is_theme = matches!(other, Request::ApplyTheme { .. });
                let req_id = self.req_tokens.issue_request();
                self.last_ipc_reply = None;
                self.dispatch(
                    now,
                    wall,
                    Event::IpcRequest {
                        id: req_id,
                        request: other,
                    },
                );
                if is_theme {
                    self.bridge.set_theme(self.shell.theme());
                }
                self.last_ipc_reply
                    .take()
                    .unwrap_or_else(|| Response::err("no response produced"))
            }
        };
        encode_response(&reply)
    }

    /// Non-blocking drain of all IPC requests queued from `gary-socket`.
    pub fn drain_ipc(&mut self, inbox: &IpcInbox, now: Instant, wall: WallTime) -> usize {
        let mut handled = 0usize;
        while let Ok(env) = inbox.rx.try_recv() {
            let reply = self.handle_ipc_line(now, wall, &env.line);
            let _ignored = env.reply_tx.send(reply);
            handled += 1;
        }
        handled
    }

    /// Waits up to `timeout` for the next IPC request, then drains any queued follow-ups.
    pub fn wait_and_drain_ipc(
        &mut self,
        inbox: &IpcInbox,
        timeout: std::time::Duration,
        now: Instant,
        wall: WallTime,
    ) -> usize {
        let mut handled = 0usize;
        if let Ok(env) = inbox.rx.recv_timeout(timeout) {
            let reply = self.handle_ipc_line(now, wall, &env.line);
            let _ignored = env.reply_tx.send(reply);
            handled += 1;
            handled += self.drain_ipc(inbox, now, wall);
        }
        handled
    }

    /// Polls all loaded plugin VMs under `PollBudget` (cooperative 120 Hz pacing).
    pub fn poll_vms(&self, now_secs: f64, tx: &mut Tx) -> bool {
        let mut dirty = false;
        for loaded in self.vms.values() {
            dirty |= loaded.vm.poll(now_secs, tx);
        }
        dirty
    }

    /// Renders the built-in 5-section bar for `display_index` into a Rune `El`, reading directly
    /// from `self.shell` as the single source of truth.
    pub fn render_bar<S: 'static>(&self, display_index: usize, cx: &rune::Cx<S>) -> rune::El {
        let Some(display) = self.shell.surfaces().displays().get(display_index) else {
            return rune::el();
        };
        let theme = self.shell.theme();
        let config = self.shell.config();
        let height = theme.bar.height as f32;
        let pad_x = theme.bar.padding_x as f32;
        let gap = theme.spacing.section as f32;
        let mut bar = rune::row().w_full().h(height).px(pad_x).gap(gap);
        if matches!(theme.bar.background, BarBackground::Glassy) {
            bar = bar.system_material(rune::SystemMaterial::Glass);
        }
        for section in BarSection::ALL {
            let mut group = rune::row().gap(theme.spacing.item as f32);
            if let Some(plugins) = config.bar.get(&section) {
                for plugin_id in plugins {
                    let key = SlotKey::new(plugin_id.clone(), PluginKind::BarWidget);
                    if let Some(loaded) = self.vms.get(&key) {
                        group = group.child(loaded.vm.view(cx));
                    }
                }
            }
            bar = bar.child(group);
            if section == BarSection::CenterBegin
                && let Some(notch) = display.notch
            {
                bar = bar.child(rune::el().w(notch.width() as f32).h(height));
            }
        }
        bar
    }

    /// Renders a named plugin surface into a Rune `El`.
    pub fn render_surface<S: 'static>(
        &self,
        slot: &SlotKey,
        surface: &str,
        cx: &rune::Cx<S>,
    ) -> rune::El {
        self.vms
            .get(slot)
            .map_or_else(rune::el, |loaded| loaded.vm.surface(cx, surface))
    }

    /// Renders currently queued toasts into a Rune `El`.
    pub fn render_toasts<S: 'static>(&self, _cx: &rune::Cx<S>) -> rune::El {
        let mut stack = rune::col().gap(6.0);
        for (title, body) in &self.toasts {
            let mut card = rune::col().gap(2.0).child(rune::text(title));
            if let Some(detail) = body {
                card = card.child(rune::text(detail));
            }
            stack = stack.child(card);
        }
        stack
    }

    #[must_use]
    pub const fn shell(&self) -> &Shell {
        &self.shell
    }

    #[must_use]
    pub fn platform(&self) -> &dyn Platform {
        self.platform.as_ref()
    }

    #[must_use]
    pub fn loaded_vm_count(&self) -> usize {
        self.vms.len()
    }

    #[must_use]
    pub fn call_slot_json(
        &self,
        slot: &SlotKey,
        method: &str,
        args: &[serde_json::Value],
    ) -> Option<serde_json::Value> {
        self.vms
            .get(slot)
            .and_then(|loaded| loaded.vm.call_json(method, args).ok())
    }

    #[must_use]
    pub fn toasts(&self) -> &VecDeque<(String, Option<String>)> {
        &self.toasts
    }

    #[must_use]
    pub const fn exited(&self) -> Option<ProcessExit> {
        self.exited
    }

    fn execute_effect(
        &mut self,
        now: Instant,
        effect: Effect,
        preconverted_topic: Option<&(gary_types::Topic, Arc<Data>)>,
        next: &mut VecDeque<Event>,
    ) {
        match effect {
            Effect::Timer(TimerCommand::Arm { id, after }) => {
                self.armed_timers.insert(id, now.saturating_add(after));
            }
            Effect::Timer(TimerCommand::Cancel(id)) => {
                self.armed_timers.remove(&id);
            }
            Effect::StartVm {
                slot,
                vm,
                entry_point,
            } => self.start_vm(slot, vm, &entry_point, next),
            Effect::StopVm { slot, vm } => {
                if self.vms.get(&slot).is_some_and(|l| l.vm_id == vm) {
                    self.vms.remove(&slot);
                }
            }
            Effect::DeliverTopic { slot, topic, value } => {
                let data = match preconverted_topic {
                    Some((t, d)) if t == &topic => Arc::clone(d),
                    _ => {
                        let d = Arc::new(Data::from_json(&value));
                        self.bridge.set_latest_topic(topic.clone(), Arc::clone(&d));
                        d
                    }
                };
                if let Some(loaded) = self.vms.get(&slot) {
                    let _delivered = loaded.vm.deliver_topic_data(&topic, &data);
                }
            }
            Effect::ApplyMenuBarHidden(hidden) => {
                let _ok = self.platform.set_menubar_hidden(hidden);
            }
            Effect::ApplyDockReserve(reserve) => {
                if reserve.is_some() && self.dock_autohide_prior.is_none() {
                    self.dock_autohide_prior = self.platform.get_dock_autohide();
                }
                let _ok = self.platform.set_dock_reserve(reserve);
            }
            Effect::PersistSystemRestore(active) => {
                let path = self.paths.system_restore_file();
                if active {
                    if self.dock_autohide_prior.is_none() {
                        self.dock_autohide_prior = self.platform.get_dock_autohide();
                    }
                    let state = RestoreState {
                        pid: self.own_pid.get(),
                        menubar_hidden: self.shell.claims().menubar_hidden(),
                        dock_autohide_prior: self.dock_autohide_prior,
                    };
                    let _ignored = SystemRestoreFile::write(&path, &state);
                } else {
                    self.dock_autohide_prior = None;
                    let _ignored = SystemRestoreFile::clear(&path);
                }
            }
            Effect::IpcReply { response, .. } => {
                self.last_ipc_reply = Some(response);
            }
            Effect::Exit(code) => {
                self.exited = Some(code);
            }
            Effect::StartTopicFeed(topic) => {
                self.feeds.start(topic, now);
            }
            Effect::StopTopicFeed(topic) => {
                self.feeds.stop(&topic);
            }
            Effect::SampleWallpaperBand { display } => {
                if let Some(average) = self.platform.sample_wallpaper_band(&display) {
                    next.push_back(Event::WallpaperBandSampled { display, average });
                }
            }
            Effect::RestoreAppFocus(pid) => {
                let _ok = self.platform.restore_app_focus(pid);
            }
            Effect::SyncBuiltinBar {
                enabled,
                displays,
                background,
            } => {
                self.overlay_commands
                    .push_back(OverlayCommand::SyncBuiltinBar {
                        enabled,
                        displays,
                        background,
                    });
            }
            Effect::SetBarOverlayReveal { display, aside } => {
                self.overlay_commands
                    .push_back(OverlayCommand::SetBarOverlayReveal { display, aside });
            }
            Effect::MountSurface {
                slot,
                surface,
                display,
                layer,
                focusable,
                rect,
            } => {
                self.overlay_commands
                    .push_back(OverlayCommand::MountSurface {
                        slot,
                        surface,
                        display,
                        layer,
                        focusable,
                        rect,
                    });
            }
            Effect::ParkSurface {
                slot,
                surface,
                display,
            } => {
                self.overlay_commands
                    .push_back(OverlayCommand::ParkSurface {
                        slot,
                        surface,
                        display,
                    });
            }
            Effect::UnmountSurface {
                slot,
                surface,
                display,
            } => {
                self.overlay_commands
                    .push_back(OverlayCommand::UnmountSurface {
                        slot,
                        surface,
                        display,
                    });
            }
            Effect::SetClickOutsideMonitor(_)
            | Effect::SetBarContrastForeground { .. }
            | Effect::DispatchHotkey { .. }
            | Effect::DispatchMediaKey { .. }
            | Effect::Log { .. }
            | Effect::NotifyPluginDisabled { .. } => {}
        }
    }

    fn start_vm(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        entry_point: &str,
        next: &mut VecDeque<Event>,
    ) {
        let Some(manifest) = self.shell.catalog().get(&slot.plugin).cloned() else {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: "manifest missing".to_owned(),
            });
            return;
        };

        let sources = if let Some(bp) = self.builtin_sources.get(&slot.plugin) {
            match precompile_sources(bp.entry_file, &[(bp.entry_file, bp.source)]) {
                Ok(s) => s,
                Err(e) => {
                    next.push_back(Event::VmFailed {
                        slot,
                        vm: vm_id,
                        reason: e.message,
                    });
                    return;
                }
            }
        } else if let Some(root) = self.plugin_roots.get(&slot.plugin) {
            match Sources::from_dir(root) {
                Ok(s) => s.entry(entry_point),
                Err(e) => {
                    next.push_back(Event::VmFailed {
                        slot,
                        vm: vm_id,
                        reason: e.to_string(),
                    });
                    return;
                }
            }
        } else {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: "plugin source directory not found".to_owned(),
            });
            return;
        };

        let allowed_uses = manifest.uses.get(&slot.kind).cloned().unwrap_or_default();
        let subscribed_topics = manifest
            .subscribes
            .get(&slot.kind)
            .cloned()
            .unwrap_or_default();
        let caps_dyn: Arc<dyn CapabilityBinder> =
            Arc::clone(&self.capabilities) as Arc<dyn CapabilityBinder>;
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses,
            subscribed_topics,
            bridge: Arc::clone(&self.bridge),
            capabilities: Some(caps_dyn),
        };

        let vm = PluginVm::start(
            slot.clone(),
            sources,
            binder,
            Some(Arc::clone(&self.symbols)),
            PluginVmConfig::default(),
        );
        if let Some(err) = vm.error() {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: err.message,
            });
            return;
        }
        vm.prewarm();
        self.vms.insert(slot.clone(), LoadedVm { vm_id, vm });
        next.push_back(Event::VmLoaded { slot, vm: vm_id });
    }

    fn handle_capability_command(&mut self, cmd: CapCommand, next: &mut VecDeque<Event>) {
        match cmd {
            CapCommand::ClaimMenuBarHide { owner } => {
                next.push_back(Event::ClaimMenuBarHide { owner });
            }
            CapCommand::ReleaseMenuBarHide { owner } => {
                next.push_back(Event::ReleaseMenuBarHide { owner });
            }
            CapCommand::ClaimDockReserve { owner, edge, size } => {
                next.push_back(Event::ClaimDockReserve { owner, edge, size });
            }
            CapCommand::ReleaseDockReserve { owner } => {
                next.push_back(Event::ReleaseDockReserve { owner });
            }
            CapCommand::ShowToast { title, body, .. } => {
                if self.toasts.len() == MAX_TOASTS {
                    self.toasts.pop_front();
                }
                self.toasts.push_back((title, body));
            }
            CapCommand::SummonSurface { address, .. } => {
                next.push_back(Event::ShowSurface {
                    address,
                    origin: None,
                    layer: SurfaceLayer::Overlay,
                    focusable: true,
                });
            }
            CapCommand::HideSurface { address, .. } => {
                next.push_back(Event::HideSurface { address });
            }
        }
    }
}

type DiskState = (
    ShellConfig,
    Theme,
    BTreeMap<PluginId, BuiltinPlugin>,
    BTreeMap<PluginId, PathBuf>,
    Vec<PluginManifest>,
);

fn load_disk_state(paths: &GaryPaths) -> Result<DiskState, ShellDriverError> {
    let palette = match fs::read_to_string(paths.palette_config()) {
        Ok(raw) => {
            Palette::parse_toml(&raw).map_err(|e| ShellDriverError::Config(e.to_string()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Palette::default(),
        Err(e) => return Err(ShellDriverError::Io(e)),
    };

    let theme = match fs::read_to_string(paths.theme_config()) {
        Ok(raw) => Theme::parse_json(&raw, &palette)
            .map_err(|e| ShellDriverError::Config(e.to_string()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Theme::from_palette(&palette),
        Err(e) => return Err(ShellDriverError::Io(e)),
    };

    let config = match fs::read_to_string(paths.shell_config()) {
        Ok(raw) => {
            ShellConfig::parse_json(&raw).map_err(|e| ShellDriverError::Config(e.to_string()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ShellConfig::default(),
        Err(e) => return Err(ShellDriverError::Io(e)),
    };

    let mut catalog = BTreeMap::new();
    let mut builtin_sources = BTreeMap::new();
    for bp in builtin_plugins() {
        catalog.insert(bp.manifest.id.clone(), bp.manifest.clone());
        builtin_sources.insert(bp.manifest.id.clone(), bp);
    }

    let mut plugin_roots = BTreeMap::new();
    if let Ok(user_plugins) = discover_plugins(&paths.user_plugins_dir(), PluginOrigin::User) {
        for dp in user_plugins {
            let id = dp.manifest.id.clone();
            catalog.insert(id.clone(), dp.manifest);
            plugin_roots.insert(id, dp.root);
        }
    }

    Ok((
        config,
        theme,
        builtin_sources,
        plugin_roots,
        catalog.into_values().collect(),
    ))
}

fn encode_response(resp: &Response) -> String {
    resp.encode_line()
        .unwrap_or_else(|_| r#"{"status":"error","message":"encode failed"}"#.to_owned())
}
