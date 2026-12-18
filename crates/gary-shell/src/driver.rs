//! `ShellDriver`: single-threaded UI-thread driver wiring `gary-core::Shell`, `PluginVm`s,
//! `CapabilityRegistry`, and channel-bridged `gary-socket` IPC.

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender};

use gary_caps::{CapCommand, CapabilityRegistry, CapabilityRuntimeMode};
use gary_config::{GaryPaths, Palette, PluginManifest, ShellConfig, Theme};
use gary_core::{Effect, Event, Input, Shell, Tokens, VmId};
use gary_macos::{RestoreState, SystemRestoreFile};
use gary_pkg::discover_plugins;
use gary_protocol::{ProcessExit, Request, Response};
use gary_script::{
    CapabilityBinder, HostBinder, PluginVm, PluginVmConfig, SharedHostBridge, SymbolProvider,
    precompile_sources,
};
use gary_types::{
    BarBackground, BarSection, DisplayInfo, Instant, Pid, PluginId, PluginKind, PluginOrigin,
    SlotKey, WallTime,
};
use rune::Tx;
use rune_psychoscript::Sources;

use crate::builtins::{BuiltinPlugin, builtin_plugins};
use crate::symbols::MacSymbolProvider;

/// Execution mode for [`ShellDriver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverMode {
    /// Hermetic mode: no macOS desktop mutations, safe for tests and CI.
    Hermetic,
    /// Production macOS desktop mode.
    LiveMacos,
}

/// Configuration for booting [`ShellDriver`].
#[derive(Debug, Clone)]
pub struct ShellDriverConfig {
    pub mode: DriverMode,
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

/// Starts an exclusive `gary-socket` server forwarding NDJSON lines over an `mpsc` channel to the UI thread.
pub fn start_ipc_server(
    socket_path: PathBuf,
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
/// capabilities, and Rune views.
pub struct ShellDriver {
    mode: DriverMode,
    paths: GaryPaths,
    own_pid: Pid,
    shell: Shell,
    config: ShellConfig,
    theme: Theme,
    catalog: BTreeMap<PluginId, PluginManifest>,
    plugin_roots: BTreeMap<PluginId, PathBuf>,
    builtin_sources: BTreeMap<PluginId, BuiltinPlugin>,
    bridge: SharedHostBridge,
    capabilities: Arc<CapabilityRegistry>,
    symbols: Arc<dyn SymbolProvider>,
    vms: BTreeMap<SlotKey, LoadedVm>,
    req_tokens: Tokens,
    pending_replies: BTreeMap<gary_core::RequestId, Response>,
    toasts: Vec<(String, Option<String>)>,
    exited: Option<ProcessExit>,
}

impl ShellDriver {
    /// Boots a [`ShellDriver`] from `cfg`, loading config, palette, theme, and built-in/user plugins.
    pub fn boot(cfg: ShellDriverConfig) -> Result<Self, ShellDriverError> {
        let palette = match fs::read_to_string(cfg.paths.palette_config()) {
            Ok(raw) => {
                Palette::parse_toml(&raw).map_err(|e| ShellDriverError::Config(e.to_string()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Palette::default(),
            Err(e) => return Err(ShellDriverError::Io(e)),
        };

        let theme = match fs::read_to_string(cfg.paths.theme_config()) {
            Ok(raw) => Theme::parse_json(&raw, &palette)
                .map_err(|e| ShellDriverError::Config(e.to_string()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Theme::from_palette(&palette),
            Err(e) => return Err(ShellDriverError::Io(e)),
        };

        let config = match fs::read_to_string(cfg.paths.shell_config()) {
            Ok(raw) => ShellConfig::parse_json(&raw)
                .map_err(|e| ShellDriverError::Config(e.to_string()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => ShellConfig::default(),
            Err(e) => return Err(ShellDriverError::Io(e)),
        };

        let cap_mode = match cfg.mode {
            DriverMode::Hermetic => CapabilityRuntimeMode::Hermetic,
            DriverMode::LiveMacos => CapabilityRuntimeMode::LiveMacos,
        };
        let bridge = HostBinder::new_bridge(&theme, BTreeMap::new());
        let capabilities = Arc::new(CapabilityRegistry::new(cap_mode, &cfg.paths.config_dir));
        let symbols: Arc<dyn SymbolProvider> = Arc::new(MacSymbolProvider::new(2));

        let mut catalog = BTreeMap::new();
        let mut builtin_sources = BTreeMap::new();
        for bp in builtin_plugins() {
            catalog.insert(bp.manifest.id.clone(), bp.manifest.clone());
            builtin_sources.insert(bp.manifest.id.clone(), bp);
        }

        let mut plugin_roots = BTreeMap::new();
        if let Ok(user_plugins) =
            discover_plugins(&cfg.paths.user_plugins_dir(), PluginOrigin::User)
        {
            for dp in user_plugins {
                let id = dp.manifest.id.clone();
                catalog.insert(id.clone(), dp.manifest);
                plugin_roots.insert(id, dp.root);
            }
        }

        let drives_system = cfg.mode == DriverMode::LiveMacos;
        let shell = Shell::new(cfg.own_pid, drives_system);

        let mut driver = Self {
            mode: cfg.mode,
            paths: cfg.paths,
            own_pid: cfg.own_pid,
            shell,
            config: config.clone(),
            theme: theme.clone(),
            catalog: catalog.clone(),
            plugin_roots,
            builtin_sources,
            bridge,
            capabilities,
            symbols,
            vms: BTreeMap::new(),
            req_tokens: Tokens::new(),
            pending_replies: BTreeMap::new(),
            toasts: Vec::new(),
            exited: None,
        };

        let catalog_vec: Vec<PluginManifest> = catalog.into_values().collect();
        driver.dispatch(
            Instant::from_millis(1),
            WallTime::EPOCH,
            Event::Started {
                own_pid: cfg.own_pid,
                drives_system,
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
            let effects = self.shell.step(Input {
                now,
                wall,
                event: ev,
            });
            for effect in effects {
                self.execute_effect(effect, &mut queue);
            }
            for cmd in self.capabilities.drain_commands() {
                self.handle_capability_command(cmd, &mut queue);
            }
        }
    }

    /// Handles one synchronous NDJSON IPC request line and returns the NDJSON response line.
    pub fn handle_ipc_line(&mut self, now: Instant, wall: WallTime, line: &str) -> String {
        let request = match Request::decode_line(line) {
            Ok(req) => req,
            Err(e) => {
                return Response::err(e.to_string())
                    .encode_line()
                    .unwrap_or_else(|_| {
                        r#"{"status":"error","message":"encode failed"}"#.to_owned()
                    });
            }
        };
        let req_id = self.req_tokens.issue_request();
        self.dispatch(
            now,
            wall,
            Event::IpcRequest {
                id: req_id,
                request,
            },
        );
        let reply = self
            .pending_replies
            .remove(&req_id)
            .unwrap_or_else(|| Response::err("no response produced"));
        reply
            .encode_line()
            .unwrap_or_else(|_| r#"{"status":"error","message":"encode failed"}"#.to_owned())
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

    /// Renders the built-in 5-section bar for `display_index` into a Rune `El`.
    pub fn render_bar<S: 'static>(&self, display_index: usize, cx: &rune::Cx<S>) -> rune::El {
        let Some(display) = self.shell.surfaces().displays().get(display_index) else {
            return rune::el();
        };
        let height = self.theme.bar.height as f32;
        let pad_x = self.theme.bar.padding_x as f32;
        let gap = self.theme.spacing.section as f32;
        let mut bar = rune::row().w_full().h(height).px(pad_x).gap(gap);
        if matches!(self.theme.bar.background, BarBackground::Glassy) {
            bar = bar.system_material(rune::SystemMaterial::Glass);
        }
        for section in BarSection::ALL {
            let mut group = rune::row().gap(self.theme.spacing.item as f32);
            if let Some(plugins) = self.config.bar.get(&section) {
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

    #[must_use]
    pub const fn shell(&self) -> &Shell {
        &self.shell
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
    pub fn toasts(&self) -> &[(String, Option<String>)] {
        &self.toasts
    }

    #[must_use]
    pub const fn exited(&self) -> Option<ProcessExit> {
        self.exited
    }

    fn execute_effect(&mut self, effect: Effect, next: &mut VecDeque<Event>) {
        match effect {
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
                if let Ok(mut guard) = self.bridge.write() {
                    guard.latest_topics.insert(topic.clone(), value.clone());
                }
                if let Some(loaded) = self.vms.get(&slot) {
                    let _delivered = loaded.vm.deliver_topic(&topic, &value);
                }
            }
            Effect::ApplyMenuBarHidden(hidden) => {
                if self.mode == DriverMode::LiveMacos {
                    #[cfg(target_os = "macos")]
                    {
                        let _ok = gary_macos::spi::set_menubar_hidden(hidden);
                    }
                }
            }
            Effect::PersistSystemRestore(active) => {
                let path = self.paths.system_restore_file();
                if active {
                    let state = RestoreState {
                        pid: self.own_pid.get(),
                        menubar_hidden: self.shell.claims().menubar_hidden(),
                        dock_autohide_prior: None,
                    };
                    let _ignored = SystemRestoreFile::write(&path, &state);
                } else {
                    let _ignored = SystemRestoreFile::clear(&path);
                }
            }
            Effect::IpcReply { id, response } => {
                self.pending_replies.insert(id, response);
            }
            Effect::Exit(code) => {
                self.exited = Some(code);
            }
            Effect::Timer(_)
            | Effect::MountSurface { .. }
            | Effect::ParkSurface { .. }
            | Effect::UnmountSurface { .. }
            | Effect::SetClickOutsideMonitor(_)
            | Effect::RestoreAppFocus(_)
            | Effect::SyncBuiltinBar { .. }
            | Effect::SetBarContrastForeground { .. }
            | Effect::SampleWallpaperBand { .. }
            | Effect::SetBarOverlayReveal { .. }
            | Effect::StartTopicFeed(_)
            | Effect::StopTopicFeed(_)
            | Effect::ApplyDockReserve(_)
            | Effect::DispatchHotkey { .. }
            | Effect::DispatchMediaKey { .. }
            | Effect::SummonOnboarding { .. }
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
        let Some(manifest) = self.catalog.get(&slot.plugin) else {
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
                self.toasts.push((title, body));
            }
            CapCommand::SummonSurface { address, .. } => {
                next.push_back(Event::ShowSurface {
                    address,
                    origin: None,
                    layer: gary_types::SurfaceLayer::Overlay,
                    focusable: true,
                });
            }
            CapCommand::HideSurface { address, .. } => {
                next.push_back(Event::HideSurface { address });
            }
            CapCommand::SetBrightness {
                display_id, level, ..
            } => {
                if self.mode == DriverMode::LiveMacos {
                    #[cfg(target_os = "macos")]
                    {
                        let id = display_id.unwrap_or_else(gary_macos::display::main_display_cg_id);
                        let _ok = gary_macos::spi::set_builtin_brightness(id, level);
                    }
                }
            }
            CapCommand::SetClipboardText { text, .. } => {
                if self.mode == DriverMode::LiveMacos {
                    #[cfg(target_os = "macos")]
                    {
                        let _ok = gary_macos::clipboard::write_text(&text);
                    }
                }
            }
            CapCommand::Notify { .. }
            | CapCommand::RequestPermission { .. }
            | CapCommand::Invoke { .. } => {}
        }
    }
}
