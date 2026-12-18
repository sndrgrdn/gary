//! `ShellDriver`: single-threaded UI-thread host driver wiring `gary-core::Shell`, `PluginVm`s,
//! `CapabilityRegistry`, `gary_types::Platform`, active timers, ref-counted topic feeds, and
//! channel-bridged `gary-socket` IPC.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gary_caps::{CapCommand, CapabilityRegistry};
use gary_config::GaryPaths;
use gary_core::{Event, Input, Shell, TimerId, Tokens, VmId};
use gary_protocol::{ProcessExit, Request, Response};
use gary_script::{PluginVm, SharedHostBridge, SymbolProvider};
use gary_types::{
    BarBackground, BarSection, DisplayId, DisplayInfo, HyperKeySpec, Instant, Pid, Platform,
    PluginId, PluginKind, Rgba, SlotKey, WallTime,
};
use rune::Tx;
use rune_psychoscript::Data;

use crate::disk::load_disk_state;
use crate::feeds::TopicFeedScheduler;
use crate::inspect;
use crate::symbols::PlatformSymbolProvider;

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

pub(crate) struct LoadedVm {
    pub(crate) vm_id: VmId,
    pub(crate) vm: PluginVm,
}

/// Single-threaded UI-thread host driver coordinating `gary-core::Shell`, live `PluginVm`s,
/// capabilities, timers, ref-counted topic feeds, and Rune views strictly through `gary_types::Platform`.
pub struct ShellDriver {
    pub(crate) platform: Arc<dyn Platform>,
    pub(crate) paths: GaryPaths,
    pub(crate) own_pid: Pid,
    pub(crate) shell: Shell,
    pub(crate) plugin_roots: BTreeMap<PluginId, PathBuf>,
    pub(crate) bar_slots: BTreeMap<BarSection, Vec<SlotKey>>,
    pub(crate) bar_contrast_fg: BTreeMap<DisplayId, Rgba>,
    pub(crate) bridge: SharedHostBridge,
    pub(crate) capabilities: Arc<CapabilityRegistry>,
    pub(crate) symbols: Arc<dyn SymbolProvider>,
    pub(crate) vms: BTreeMap<SlotKey, LoadedVm>,
    pub(crate) armed_timers: BTreeMap<TimerId, Instant>,
    pub(crate) feeds: TopicFeedScheduler,
    pub(crate) overlay_commands: VecDeque<OverlayCommand>,
    pub(crate) dirty: DirtyOverlays,
    pub(crate) poll_cursor: usize,
    pub(crate) req_tokens: Tokens,
    pub(crate) last_ipc_reply: Option<Response>,
    pub(crate) cmd_scratch: Vec<CapCommand>,
    pub(crate) dock_autohide_prior: Option<bool>,
    pub(crate) hyperkey_holds: BTreeMap<SlotKey, HyperKeySpec>,
    pub(crate) plugin_hotkeys: BTreeMap<(SlotKey, String), gary_types::Hotkey>,
    pub(crate) toasts: VecDeque<ToastItem>,
    pub(crate) overlay_metrics: Vec<OverlaySurfaceMetrics>,
    pub(crate) exited: Option<ProcessExit>,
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
            bar_contrast_fg: BTreeMap::new(),
            bridge,
            capabilities,
            symbols,
            vms: BTreeMap::new(),
            armed_timers: BTreeMap::new(),
            feeds: TopicFeedScheduler::new(),
            overlay_commands: VecDeque::new(),
            dirty: DirtyOverlays {
                bar_dirty: true,
                toasts_dirty: false,
                dirty_surfaces: BTreeSet::new(),
            },
            poll_cursor: 0,
            req_tokens: Tokens::new(),
            last_ipc_reply: None,
            cmd_scratch: Vec::new(),
            dock_autohide_prior: None,
            hyperkey_holds: BTreeMap::new(),
            plugin_hotkeys: BTreeMap::new(),
            toasts: VecDeque::new(),
            overlay_metrics: Vec::new(),
            exited: None,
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
        let mut queue = VecDeque::new();
        self.drain_capability_commands_into(now, &mut queue);
        if !queue.is_empty() {
            self.drain_event_queue(now, wall, &mut queue);
        }
    }

    fn drain_capability_commands_into(&mut self, now: Instant, queue: &mut VecDeque<Event>) {
        let mut cmds = std::mem::take(&mut self.cmd_scratch);
        self.capabilities.drain_commands_into(&mut cmds);
        for cmd in cmds.drain(..) {
            self.handle_capability_command(now, cmd, queue);
        }
        self.cmd_scratch = cmds;
    }

    /// Steps `Shell` with `event`, executes every emitted [`Effect`], and drains queued capability commands.
    pub fn dispatch(&mut self, now: Instant, wall: WallTime, event: Event) {
        let mut queue = VecDeque::new();
        queue.push_back(event);
        self.drain_event_queue(now, wall, &mut queue);
    }

    fn drain_event_queue(&mut self, now: Instant, wall: WallTime, queue: &mut VecDeque<Event>) {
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
                self.execute_effect(now, effect, preconverted_topic.as_ref(), queue);
            }
            self.drain_capability_commands_into(now, queue);
        }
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
        for (topic, value) in updates {
            self.dispatch(now, wall, Event::TopicPublished { topic, value });
        }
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

    /// Reloads config, theme, palette, and discovered plugins from disk into `Shell`.
    pub fn reload_from_disk(
        &mut self,
        now: Instant,
        wall: WallTime,
    ) -> Result<(), ShellDriverError> {
        let disk = load_disk_state(&self.paths)?;
        self.plugin_roots = disk.plugin_roots;
        self.bar_slots = build_bar_slots(&disk.config);
        self.shell.set_palette(disk.palette);
        self.bridge.set_theme(&disk.theme);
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
                let mut result: Option<Result<serde_json::Value, String>> = None;
                for kind in PluginKind::HANDLER_ORDER {
                    let key = SlotKey::new(plugin.clone(), kind);
                    let Some(loaded) = self.vms.get(&key) else {
                        continue;
                    };
                    match loaded.vm.call_json(&method, &json_args) {
                        Ok(val) => {
                            result = Some(Ok(val));
                            break;
                        }
                        Err(e) if e.message.starts_with("no function ") => {
                            result.get_or_insert(Err(e.message));
                        }
                        Err(e) => {
                            result = Some(Err(e.message));
                            break;
                        }
                    }
                }
                self.flush_capability_commands(now, wall);
                match result {
                    Some(Ok(val)) => Response::ok_json(val),
                    Some(Err(msg)) => Response::err(msg),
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
            let _ignored = env.reply_tx.send(reply);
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
            let _ignored = env.reply_tx.send(reply);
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

    /// Returns the bar height in points for `display` (matches `display.band` on notched panels).
    #[must_use]
    pub fn bar_height_for(&self, display: &DisplayInfo) -> f32 {
        let theme_h = self.shell.theme().bar.height as f32;
        if display.notch.is_some() {
            (display.band as f32).max(theme_h)
        } else {
            theme_h
        }
    }

    fn render_bar_section<S: 'static>(
        &self,
        section: BarSection,
        item_gap: f32,
        cx: &rune::Cx<S>,
    ) -> rune::El {
        let mut group = rune::row().h_full().center_y().gap(item_gap);
        if let Some(slots) = self.bar_slots.get(&section) {
            for key in slots {
                if let Some(loaded) = self.vms.get(key) {
                    group = group.child(loaded.vm.view(cx));
                }
            }
        }
        group
    }

    fn section_has_vms(&self, section: BarSection) -> bool {
        self.bar_slots
            .get(&section)
            .is_some_and(|slots| slots.iter().any(|k| self.vms.contains_key(k)))
    }

    /// Renders the built-in 5-section bar for `display_index` into a Rune `El` (0 `SlotKey` clones).
    pub fn render_bar<S: 'static>(&self, display_index: usize, cx: &rune::Cx<S>) -> rune::El {
        let Some(display) = self.shell.surfaces().displays().get(display_index) else {
            return rune::el();
        };
        let theme = self.shell.theme();
        let height = self.bar_height_for(display);
        let pad_x = theme.bar.padding_x as f32;
        let section_gap = theme.spacing.section as f32;
        let item_gap = theme.spacing.item as f32;
        let mut bar = rune::row().w_full().h(height).center_y();
        let bg_rgba = theme
            .colors
            .get("background")
            .copied()
            .unwrap_or(Rgba::from_u8(20, 20, 24, 255));
        let bg_color = rune::Color::srgba_u8(
            (bg_rgba.r().clamp(0.0, 1.0) * 255.0).round() as u8,
            (bg_rgba.g().clamp(0.0, 1.0) * 255.0).round() as u8,
            (bg_rgba.b().clamp(0.0, 1.0) * 255.0).round() as u8,
            (bg_rgba.a().clamp(0.0, 1.0) * 255.0).round() as u8,
        );
        match theme.bar.background {
            BarBackground::Glassy => {
                let tint_alpha = (theme.bar.glassy_alpha as f32).clamp(0.0, 0.35);
                bar = bar
                    .fill(bg_color.alpha(tint_alpha))
                    .system_material(rune::SystemMaterial::Glass);
            }
            BarBackground::Solid => {
                bar = bar.fill(bg_color);
            }
            BarBackground::None => {}
        }

        let left = self.render_bar_section(BarSection::Left, item_gap, cx);
        let center_begin = self.render_bar_section(BarSection::CenterBegin, item_gap, cx);
        let center = self.render_bar_section(BarSection::Center, item_gap, cx);
        let center_end = self.render_bar_section(BarSection::CenterEnd, item_gap, cx);
        let right = self.render_bar_section(BarSection::Right, item_gap, cx);

        if let Some(notch) = display.notch {
            let left_w = (notch.left as f32).max(0.0);
            let notch_w = (notch.width() as f32).max(0.0);
            let left_wing = rune::row()
                .w(left_w)
                .h_full()
                .pl(pad_x)
                .pr(item_gap)
                .center_y()
                .child(left)
                .child(rune::spacer())
                .child(center_begin);

            let mut after_notch = rune::row().h_full().center_y().gap(section_gap);
            if self.section_has_vms(BarSection::Center) {
                after_notch = after_notch.child(center);
            }
            if self.section_has_vms(BarSection::CenterEnd) {
                after_notch = after_notch.child(center_end);
            }
            let right_wing = rune::row()
                .grow(1.0)
                .h_full()
                .pl(item_gap)
                .pr(pad_x)
                .center_y()
                .child(after_notch)
                .child(rune::spacer())
                .child(right);

            bar = bar
                .child(left_wing)
                .child(rune::el().w(notch_w).h_full())
                .child(right_wing);
        } else {
            let left_wing = rune::row()
                .grow(1.0)
                .h_full()
                .pl(pad_x)
                .pr(section_gap)
                .center_y()
                .child(left)
                .child(rune::spacer())
                .child(center_begin);
            let right_wing = rune::row()
                .grow(1.0)
                .h_full()
                .pl(section_gap)
                .pr(pad_x)
                .center_y()
                .child(center_end)
                .child(rune::spacer())
                .child(right);

            bar = bar.child(left_wing).child(center).child(right_wing);
        }
        bar
    }

    /// Renders a named plugin surface into a Rune `El` (`"main"` maps to `render(view)`).
    pub fn render_surface<S: 'static>(
        &self,
        slot: &SlotKey,
        surface: &str,
        cx: &rune::Cx<S>,
    ) -> rune::El {
        self.vms.get(slot).map_or_else(rune::el, |loaded| {
            if surface == "main" {
                loaded.vm.view(cx)
            } else {
                loaded.vm.surface(cx, surface)
            }
        })
    }

    /// Renders currently queued toasts into a Rune `El`.
    pub fn render_toasts<S: 'static>(&self, _cx: &rune::Cx<S>) -> rune::El {
        let mut stack = rune::col().gap(6.0);
        for item in &self.toasts {
            let mut card = rune::col().gap(2.0).child(rune::text(&item.title));
            if let Some(ref detail) = item.body {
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
    pub fn toasts(&self) -> &VecDeque<ToastItem> {
        &self.toasts
    }

    #[must_use]
    pub fn bar_contrast_foreground(&self, display: &DisplayId) -> Option<Rgba> {
        self.bar_contrast_fg.get(display).copied()
    }

    /// Stores live compositor frame/present counters sampled from active Rune overlays.
    pub fn set_overlay_metrics(&mut self, metrics: Vec<OverlaySurfaceMetrics>) {
        self.overlay_metrics = metrics;
    }

    #[must_use]
    pub fn overlay_metrics(&self) -> &[OverlaySurfaceMetrics] {
        &self.overlay_metrics
    }

    #[must_use]
    pub const fn exited(&self) -> Option<ProcessExit> {
        self.exited
    }
}

fn build_bar_slots(config: &gary_config::ShellConfig) -> BTreeMap<BarSection, Vec<SlotKey>> {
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
