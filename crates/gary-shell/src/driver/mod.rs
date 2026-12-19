//! `ShellDriver`: single-threaded UI-thread host driver wiring `gary-core::Shell`, `PluginVm`s,
//! `CapabilityRegistry`, `gary_types::Platform`, active timers, ref-counted topic feeds, and
//! channel-bridged `gary-socket` IPC.

mod invariants;
mod render;
mod state;
mod surface;
mod vm;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gary_caps::{CapCommand, CapabilityRegistry};
use gary_config::{GaryPaths, PluginManifest, ShellConfig};
use gary_core::{Event, Input, Shell, TimerId, Tokens};
use gary_protocol::{ProcessExit, Request, Response};
use gary_script::{SharedHostBridge, SymbolProvider};
use gary_types::{
    BarBackground, BarSection, DisplayId, DisplayInfo, HyperKeySpec, Instant, Pid, Platform,
    PluginId, PluginKind, Rgba, SlotKey, Topic, TopicPayload, WallTime,
};
use rune::Tx;
use rune_psychoscript::Data;

use crate::disk::load_disk_state;
use crate::feeds::TopicFeedScheduler;
use crate::inspect;
use crate::symbols::PlatformSymbolProvider;

pub(crate) use state::{
    BarDismiss, DockAutohide, LoadedVm, ManifestBindings, ProcessPhase, SyncState,
};

const FRAME_POLL_BUDGET: Duration = Duration::from_millis(4);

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
    AlreadyRunning(PathBuf),
}

impl fmt::Display for ShellDriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "shell driver I/O error: {e}"),
            Self::Config(msg) => write!(f, "shell driver config error: {msg}"),
            Self::AlreadyRunning(p) => write!(f, "gary is already running on {}", p.display()),
        }
    }
}

impl Error for ShellDriverError {}

pub use crate::ipc::{
    DirtyOverlays, IpcEnvelope, IpcInbox, OverlayCommand, OverlaySurfaceMetrics, ToastItem,
    start_ipc_server, start_ipc_server_with_wake,
};

/// Single-threaded UI-thread host driver coordinating `gary-core::Shell`, live `PluginVm`s,
/// capabilities, timers, ref-counted topic feeds, and Rune views strictly through `gary_types::Platform`.
pub struct ShellDriver {
    pub(crate) platform: Arc<dyn Platform>,
    pub(crate) paths: GaryPaths,
    pub(crate) own_pid: Pid,
    pub(crate) shell: Shell,
    pub(crate) plugin_roots: BTreeMap<PluginId, PathBuf>,
    pub(crate) bar_slots: BTreeMap<BarSection, Vec<SlotKey>>,
    pub(crate) bridge: SharedHostBridge,
    pub(crate) capabilities: Arc<CapabilityRegistry>,
    pub(crate) symbols: Arc<dyn SymbolProvider>,
    pub(crate) vms: BTreeMap<SlotKey, LoadedVm>,
    pub(crate) armed_timers: BTreeMap<TimerId, Instant>,
    pub(crate) feeds: TopicFeedScheduler,
    pub(crate) overlay_commands: VecDeque<OverlayCommand>,
    pub(crate) measured_surface_rects: BTreeMap<(SlotKey, String), gary_types::Rect>,
    pub(crate) surface_anchors: BTreeMap<(PluginId, String), gary_types::Rect>,
    pub(crate) bar_anchor_cache: BTreeMap<(DisplayId, PluginId), gary_types::Rect>,
    pub(crate) bar_dismiss: BarDismiss,
    pub(crate) bar_sync: Option<(bool, Vec<DisplayId>, BarBackground)>,
    pub(crate) dirty: DirtyOverlays,
    pub(crate) poll_cursor: usize,
    pub(crate) req_tokens: Tokens,
    pub(crate) last_ipc_reply: Option<Response>,
    pub(crate) cmd_scratch: Vec<CapCommand>,
    pub(crate) dock_autohide: DockAutohide,
    pub(crate) hyperkey_seq: u64,
    pub(crate) hyperkey_holds: BTreeMap<SlotKey, (u64, HyperKeySpec)>,
    pub(crate) hyperkey_state: SyncState<Option<HyperKeySpec>>,
    pub(crate) toasts: VecDeque<ToastItem>,
    pub(crate) overlay_metrics: Vec<OverlaySurfaceMetrics>,
    pub(crate) headless: crate::headless::HeadlessEngine,
    pub(crate) metrics_sampler: Option<Box<dyn Fn() -> Vec<OverlaySurfaceMetrics>>>,
    pub(crate) process_phase: ProcessPhase,
    pub(crate) event_queue: VecDeque<Event>,
}

impl ShellDriver {
    /// Boots a [`ShellDriver`] from `cfg`, loading config, palette, theme, and built-in/package/user plugins.
    pub fn boot(cfg: ShellDriverConfig) -> Result<Self, ShellDriverError> {
        let disk = load_disk_state(&cfg.paths)?;
        let bar_slots = build_bar_slots(&disk.config);
        let bridge = gary_script::HostBridge::new_with_storage(
            &disk.theme,
            BTreeMap::new(),
            Some(cfg.paths.storage_dir()),
        );
        bridge.set_all_plugin_settings(merge_plugin_settings(&disk.catalog, &disk.config.settings));
        let capabilities = Arc::new(CapabilityRegistry::new(
            Arc::clone(&cfg.platform),
            &cfg.paths.config_dir,
        ));
        let symbols: Arc<dyn SymbolProvider> =
            Arc::new(PlatformSymbolProvider::new(Arc::clone(&cfg.platform), 2));
        let mut shell = Shell::new(cfg.own_pid, cfg.drives_system);
        shell.set_palette(disk.palette);

        let mut driver = Self {
            platform: cfg.platform,
            paths: cfg.paths,
            own_pid: cfg.own_pid,
            shell,
            plugin_roots: disk.plugin_roots,
            bar_slots,
            bridge,
            capabilities,
            symbols,
            vms: BTreeMap::new(),
            armed_timers: BTreeMap::new(),
            feeds: TopicFeedScheduler::new(),
            overlay_commands: VecDeque::new(),
            measured_surface_rects: BTreeMap::new(),
            surface_anchors: BTreeMap::new(),
            bar_anchor_cache: BTreeMap::new(),
            bar_dismiss: BarDismiss::Idle,
            bar_sync: None,
            dirty: DirtyOverlays {
                bar_dirty: true,
                toasts_dirty: false,
                dirty_surfaces: BTreeSet::new(),
            },
            poll_cursor: 0,
            req_tokens: Tokens::new(),
            last_ipc_reply: None,
            cmd_scratch: Vec::new(),
            dock_autohide: DockAutohide::NotOwned,
            hyperkey_seq: 0,
            hyperkey_holds: BTreeMap::new(),
            hyperkey_state: SyncState::InSync { applied: None },
            toasts: VecDeque::new(),
            overlay_metrics: Vec::new(),
            headless: crate::headless::HeadlessEngine::new(),
            metrics_sampler: None,
            process_phase: ProcessPhase::Running,
            event_queue: VecDeque::new(),
        };

        driver.dispatch(
            Instant::from_millis(1),
            WallTime::EPOCH,
            Event::Started {
                own_pid: cfg.own_pid,
                drives_system: cfg.drives_system,
                displays: cfg.displays,
                config: disk.config,
                theme: disk.theme,
                catalog: disk.catalog,
            },
        );
        Ok(driver)
    }

    /// Drains any capability commands queued by plugin VM calls outside `dispatch` (such as
    /// `Request::Call`, UI inspection handlers, `onHotkey`, or `poll_vms`).
    pub fn flush_capability_commands(&mut self, now: Instant, wall: WallTime) {
        let mut queue = std::mem::take(&mut self.event_queue);
        self.drain_capability_commands_into(now, &mut queue);
        if !queue.is_empty() {
            self.process_event_queue(now, wall, &mut queue);
        }
        queue.clear();
        self.event_queue = queue;
    }

    fn drain_capability_commands_into(&mut self, now: Instant, queue: &mut VecDeque<Event>) {
        let mut call_budget = 64usize;
        loop {
            let mut progressed = false;
            for (plugin, value) in self.bridge.drain_published() {
                progressed = true;
                queue.push_back(Event::TopicPublished {
                    topic: Topic::Plugin(plugin),
                    value: TopicPayload::Json(Arc::new(value.to_json())),
                });
            }
            let calls = self.bridge.drain_calls();
            if !calls.is_empty() {
                progressed = true;
                for req in calls {
                    if call_budget == 0 {
                        req.completer
                            .reject("state.call exceeded per-turn recursion limit (64)");
                        continue;
                    }
                    call_budget -= 1;
                    match self.dispatch_call_data(&req.plugin, req.kind, &req.method, req.args) {
                        Ok(data) => req.completer.complete(data),
                        Err(err) => req.completer.reject(err),
                    }
                }
            }
            let mut cmds = std::mem::take(&mut self.cmd_scratch);
            self.capabilities.drain_commands_into(&mut cmds);
            if !cmds.is_empty() {
                progressed = true;
            }
            for cmd in cmds.drain(..) {
                self.handle_capability_command(now, cmd, queue);
            }
            self.cmd_scratch = cmds;
            if !progressed {
                break;
            }
        }
    }

    fn dispatch_call_data(
        &mut self,
        plugin: &PluginId,
        kind: Option<PluginKind>,
        method: &str,
        args: Vec<Data>,
    ) -> Result<Data, String> {
        if let Some(k) = kind {
            let key = SlotKey::new(plugin.clone(), k);
            let Some(loaded) = self.vms.get(&key) else {
                return Err(format!("slot {key} is not loaded"));
            };
            let res = loaded.vm.call_data(method, args).map_err(|e| e.message);
            if res.is_ok() {
                self.mark_slot_dirty(&key);
            }
            return res;
        }
        let mut first_err: Option<String> = None;
        for k in PluginKind::HANDLER_ORDER {
            let key = SlotKey::new(plugin.clone(), k);
            let Some(loaded) = self.vms.get(&key) else {
                continue;
            };
            match loaded.vm.call_data(method, args.clone()) {
                Ok(val) => {
                    self.mark_slot_dirty(&key);
                    return Ok(val);
                }
                Err(e) if e.message.starts_with("no function ") => {
                    first_err.get_or_insert(e.message);
                }
                Err(e) => return Err(e.message),
            }
        }
        Err(first_err.unwrap_or_else(|| format!("no running VM for plugin {plugin}")))
    }

    /// Invokes an exported method on a running plugin VM (targeting `kind` or searching `HANDLER_ORDER`).
    pub fn dispatch_call(
        &mut self,
        plugin: &PluginId,
        kind: Option<PluginKind>,
        method: &str,
        args: &[serde_json::Value],
    ) -> Result<serde_json::Value, String> {
        if let Some(k) = kind {
            let key = SlotKey::new(plugin.clone(), k);
            let Some(loaded) = self.vms.get(&key) else {
                return Err(format!("slot {key} is not loaded"));
            };
            let res = loaded.vm.call_json(method, args).map_err(|e| e.message);
            if res.is_ok() {
                self.mark_slot_dirty(&key);
            }
            return res;
        }
        let mut first_err: Option<String> = None;
        for k in PluginKind::HANDLER_ORDER {
            let key = SlotKey::new(plugin.clone(), k);
            let Some(loaded) = self.vms.get(&key) else {
                continue;
            };
            match loaded.vm.call_json(method, args) {
                Ok(val) => {
                    self.mark_slot_dirty(&key);
                    return Ok(val);
                }
                Err(e) if e.message.starts_with("no function ") => {
                    first_err.get_or_insert(e.message);
                }
                Err(e) => return Err(e.message),
            }
        }
        Err(first_err.unwrap_or_else(|| format!("no running VM for plugin {plugin}")))
    }

    /// Steps `Shell` with `event`, executes every emitted [`Effect`], and drains queued capability commands.
    pub fn dispatch(&mut self, now: Instant, wall: WallTime, event: Event) {
        self.event_queue.push_back(event);
        self.drain_event_queue(now, wall);
    }

    fn drain_event_queue(&mut self, now: Instant, wall: WallTime) {
        let mut queue = std::mem::take(&mut self.event_queue);
        self.process_event_queue(now, wall, &mut queue);
        queue.clear();
        self.event_queue = queue;
    }

    fn process_event_queue(&mut self, now: Instant, wall: WallTime, queue: &mut VecDeque<Event>) {
        while let Some(ev) = queue.pop_front() {
            if matches!(ev, Event::ShutdownRequested { .. }) {
                self.flush_storage_logging();
            }
            let effects = self.shell.step(Input {
                now,
                wall,
                event: ev,
            });
            let mut delivered: Option<(Topic, TopicPayload, Arc<Data>)> = None;
            for effect in effects {
                self.execute_effect(now, effect, &mut delivered, queue);
            }
            self.drain_capability_commands_into(now, queue);
        }
    }

    /// Installs an immediate wake callback fired whenever any plugin queues a host command.
    pub fn set_command_wake(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        self.capabilities.set_on_command(Arc::clone(&cb));
        self.bridge.set_on_publish(cb);
    }

    /// Returns the earliest deadline among all armed `gary-core` timers.
    #[must_use]
    pub fn next_timer_deadline(&self) -> Option<Instant> {
        self.armed_timers.values().copied().min()
    }

    /// Returns the earliest deadline across armed timers, active topic feeds, and toast expiry.
    #[must_use]
    pub fn next_wake_deadline(&self) -> Option<Instant> {
        let toast_exp = self.toasts.iter().map(|t| t.expires_at).min();
        [
            self.next_timer_deadline(),
            self.feeds.next_deadline(),
            toast_exp,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Samples due active topic feeds from `Platform` and expires due toasts.
    pub fn tick_feeds(&mut self, now: Instant, wall: WallTime) -> usize {
        let mut count = self.expire_toasts(now);
        let updates = self.feeds.sample_due(self.platform.as_ref(), now, wall);
        count += updates.len();
        if !updates.is_empty() {
            self.event_queue.extend(
                updates
                    .into_iter()
                    .map(|(topic, value)| Event::TopicPublished { topic, value }),
            );
            self.drain_event_queue(now, wall);
        }
        self.flush_storage_logging();
        count
    }

    fn expire_toasts(&mut self, now: Instant) -> usize {
        let before = self.toasts.len();
        self.toasts.retain(|t| t.expires_at > now);
        let removed = before.saturating_sub(self.toasts.len());
        if removed > 0 {
            self.dirty.toasts_dirty = true;
        }
        removed
    }

    pub(crate) fn flush_storage_logging(&mut self) {
        if let Err(errors) = self.bridge.flush_storage() {
            for (plugin, err) in errors {
                eprintln!("gary: storage flush ({plugin}): {err}");
            }
        }
    }

    /// Reloads config, theme, palette, and discovered plugins from disk into `Shell`.
    pub fn reload_from_disk(
        &mut self,
        now: Instant,
        wall: WallTime,
    ) -> Result<(), ShellDriverError> {
        let disk = load_disk_state(&self.paths)?;
        let prev_settings = self.shell.config().settings.clone();
        let next_settings = disk.config.settings.clone();
        let next_enabled = disk.config.enabled.clone();
        let next_catalog: BTreeMap<PluginId, PluginManifest> = disk
            .catalog
            .iter()
            .map(|manifest| (manifest.id.clone(), manifest.clone()))
            .collect();
        let prev_catalog = self.shell.catalog();
        let changed_plugins: Vec<PluginId> = next_enabled
            .iter()
            .filter(|id| {
                if !self.has_plugin_vm(id) {
                    return false;
                }
                let settings_changed = prev_settings.get(*id) != next_settings.get(*id);
                let bindings_changed = match (prev_catalog.get(*id), next_catalog.get(*id)) {
                    (Some(prev), Some(next)) => {
                        prev.uses != next.uses
                            || prev.subscribes != next.subscribes
                            || prev.entry_points != next.entry_points
                            || prev.kinds != next.kinds
                    }
                    (None, Some(_)) | (Some(_), None) => true,
                    (None, None) => false,
                };
                settings_changed || bindings_changed
            })
            .cloned()
            .collect();

        self.plugin_roots = disk.plugin_roots;
        self.bar_slots = build_bar_slots(&disk.config);
        self.shell.set_palette(disk.palette);
        self.bridge.set_theme(&disk.theme);
        self.bridge
            .set_all_plugin_settings(merge_plugin_settings(&disk.catalog, &disk.config.settings));
        self.dirty.bar_dirty = true;
        self.dispatch(
            now,
            wall,
            Event::ConfigReloaded {
                config: disk.config,
                theme: disk.theme,
                catalog: disk.catalog,
            },
        );
        for plugin_id in changed_plugins {
            let Some(req_id) = self.req_tokens.issue_request() else {
                break;
            };
            self.dispatch(
                now,
                wall,
                Event::IpcRequest {
                    id: req_id,
                    request: Request::ReloadPlugins {
                        plugin: Some(plugin_id),
                    },
                },
            );
        }
        Ok(())
    }

    /// Drains all queued native overlay lifecycle commands for `crate::live` (or tests).
    #[must_use]
    pub fn drain_overlay_commands(&mut self) -> Vec<OverlayCommand> {
        self.overlay_commands.drain(..).collect()
    }

    /// Takes and resets per-overlay dirty flags for targeted redraws.
    #[must_use]
    pub fn take_dirty_overlays(&mut self) -> DirtyOverlays {
        std::mem::take(&mut self.dirty)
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

    /// Returns whether any display currently has a mounted surface.
    #[must_use]
    pub(crate) fn has_any_surface_mounted(&self) -> bool {
        self.shell
            .surfaces()
            .mounts()
            .values()
            .any(|state| matches!(state, gary_core::MountState::Mounted { .. }))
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
            self.flush_capability_commands(now, wall);
            return encode_response(&resp);
        }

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
            Request::ReloadConfig | Request::RescanPlugins => {
                match self.reload_from_disk(now, wall) {
                    Ok(()) => Response::ok_text("reloaded"),
                    Err(e) => Response::err(e.to_string()),
                }
            }
            Request::Call {
                plugin,
                method,
                args,
            } => {
                let json_args: Vec<serde_json::Value> =
                    args.into_iter().map(serde_json::Value::String).collect();
                let result = self.dispatch_call(&plugin, None, &method, &json_args);
                self.flush_capability_commands(now, wall);
                match result {
                    Ok(val) => Response::ok_json(val),
                    Err(msg) => Response::err(msg),
                }
            }
            other => {
                let is_theme = matches!(other, Request::ApplyTheme { .. });
                let Some(req_id) = self.req_tokens.issue_request() else {
                    return encode_response(&Response::err("request token space exhausted"));
                };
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
                    self.dirty.bar_dirty = true;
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
            let _sent = env.reply.send(reply);
            handled += 1;
        }
        handled
    }

    /// Waits up to `timeout` for the next IPC request, then drains any queued follow-ups.
    pub fn wait_and_drain_ipc(
        &mut self,
        inbox: &IpcInbox,
        timeout: Duration,
        now: Instant,
        wall: WallTime,
    ) -> usize {
        let mut handled = 0usize;
        if let Ok(env) = inbox.rx.recv_timeout(timeout) {
            let reply = self.handle_ipc_line(now, wall, &env.line);
            let _sent = env.reply.send(reply);
            handled += 1;
            handled += self.drain_ipc(inbox, now, wall);
        }
        handled
    }

    /// Polls loaded plugin VMs under a cooperative 4 ms aggregate frame budget with fair
    /// round-robin rotation so many active plugins never blow a 120 Hz frame.
    pub fn poll_vms(&mut self, now_secs: f64, tx: &mut Tx) -> bool {
        let total = self.vms.len();
        if total == 0 {
            return false;
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "UI driver enforces cooperative 4ms per-frame VM poll budget"
        )]
        let frame_start = std::time::Instant::now();
        let start = self.poll_cursor % total;
        let mut dirty = false;
        let mut polled = 0usize;

        for (idx, (slot, loaded)) in self
            .vms
            .iter()
            .skip(start)
            .chain(self.vms.iter().take(start))
            .enumerate()
        {
            if idx > 0 && frame_start.elapsed() >= FRAME_POLL_BUDGET {
                break;
            }
            if loaded.vm.poll(now_secs, tx) {
                dirty = true;
                if slot.kind == PluginKind::BarWidget || slot.kind == PluginKind::Bar {
                    self.dirty.bar_dirty = true;
                } else {
                    self.dirty.dirty_surfaces.insert(slot.clone());
                }
            }
            polled += 1;
        }
        self.poll_cursor = (start + polled) % total;
        dirty
    }

    pub(crate) fn mark_slot_dirty(&mut self, slot: &SlotKey) {
        if slot.kind == PluginKind::BarWidget || slot.kind == PluginKind::Bar {
            self.dirty.bar_dirty = true;
        } else {
            self.dirty.dirty_surfaces.insert(slot.clone());
        }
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
    pub fn toasts(&self) -> &VecDeque<ToastItem> {
        &self.toasts
    }

    #[must_use]
    pub fn bar_contrast_foreground(&self, display: &DisplayId) -> Option<Rgba> {
        self.shell.bar().contrast_fg(display)
    }

    /// Stores live compositor frame/present counters sampled from active Rune overlays.
    pub fn set_overlay_metrics(&mut self, metrics: Vec<OverlaySurfaceMetrics>) {
        self.overlay_metrics = metrics;
    }

    /// Installs the lazy overlay-metrics sampler invoked only when handling `Request::Frames`.
    pub(crate) fn set_overlay_metrics_sampler(
        &mut self,
        sampler: Box<dyn Fn() -> Vec<OverlaySurfaceMetrics>>,
    ) {
        self.metrics_sampler = Some(sampler);
    }

    /// Samples live overlay metrics on demand when handling `Request::Frames`.
    pub(crate) fn refresh_overlay_metrics(&mut self) {
        if let Some(sampler) = &self.metrics_sampler {
            self.overlay_metrics = sampler();
        }
    }

    #[must_use]
    pub fn overlay_metrics(&self) -> &[OverlaySurfaceMetrics] {
        &self.overlay_metrics
    }

    #[must_use]
    pub fn exited(&self) -> Option<ProcessExit> {
        self.process_phase.exit()
    }
}

impl Drop for ShellDriver {
    fn drop(&mut self) {
        self.flush_storage_logging();
    }
}

fn merge_plugin_settings(
    catalog: &[PluginManifest],
    user_settings: &BTreeMap<PluginId, BTreeMap<String, serde_json::Value>>,
) -> BTreeMap<PluginId, BTreeMap<String, serde_json::Value>> {
    let mut merged: BTreeMap<PluginId, BTreeMap<String, serde_json::Value>> = BTreeMap::new();
    for manifest in catalog {
        if !manifest.default_settings.is_empty() {
            merged.insert(manifest.id.clone(), manifest.default_settings.clone());
        }
    }
    for (plugin, overrides) in user_settings {
        let entry = merged.entry(plugin.clone()).or_default();
        for (k, v) in overrides {
            entry.insert(k.clone(), v.clone());
        }
    }
    merged
}

fn build_bar_slots(config: &ShellConfig) -> BTreeMap<BarSection, Vec<SlotKey>> {
    let mut out = BTreeMap::new();
    for section in BarSection::ALL {
        let slots = config
            .bar
            .get(&section)
            .map(|ids| {
                ids.iter()
                    .map(|id| SlotKey::new(id.clone(), PluginKind::BarWidget))
                    .collect()
            })
            .unwrap_or_default();
        out.insert(section, slots);
    }
    out
}

fn encode_response(resp: &Response) -> String {
    resp.encode_line()
        .unwrap_or_else(|_| r#"{"status":"error","message":"encode failed"}"#.to_owned())
}
