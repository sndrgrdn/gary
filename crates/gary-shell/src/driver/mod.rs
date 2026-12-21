//! `ShellDriver`: single-threaded UI-thread host driver wiring `gary-core::Shell`, compiled-in
//! `GaryPlugin` slots, `gary_types::Platform`, active timers, ref-counted topic feeds, and
//! channel-bridged `gary-socket` IPC.

mod invariants;
mod ipc_dispatch;
mod native;
mod native_async;
mod reload;
mod render;
mod state;
mod surface;
mod vm;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gary_config::GaryPaths;
use gary_core::{Event, Input, Shell, TimerId, Tokens};
use gary_plugin_sdk::UiEvent;
use gary_protocol::{ProcessExit, Response};
use gary_types::{
    BarBackground, BarSection, DisplayId, DisplayInfo, Instant, Pid, Platform, PluginId,
    PluginKind, Rgba, SlotKey, TopicPayload, WallTime,
};
use gary_widgets::BuiltinWidget;
use rune::Tx;

use crate::disk::load_disk_state;
use crate::feeds::TopicFeedScheduler;
use crate::symbols::PlatformSymbolProvider;
use crate::ui_lower::{ArtworkCache, IconCache, SymbolResolver};

use reload::build_bar_slots;
pub(crate) use state::{
    BarDismiss, DockAutohide, LoadedVm, ManifestBindings, ProcessPhase, RenderCtx, RenderFailures,
    SlotRuntime, SyncState, ThemeSource, WakeSlot,
};

/// Configuration for booting [`ShellDriver`].
pub struct ShellDriverConfig {
    pub platform: Arc<dyn Platform>,
    pub drives_system: bool,
    pub paths: GaryPaths,
    pub own_pid: Pid,
    pub displays: Vec<DisplayInfo>,
    pub extra_builtins: Vec<BuiltinWidget>,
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

/// Single-threaded UI-thread host driver coordinating `gary-core::Shell`, compiled-in `GaryPlugin`
/// slots, timers, ref-counted topic feeds, and Rune views strictly through `gary_types::Platform`.
pub struct ShellDriver {
    pub(crate) platform: Arc<dyn Platform>,
    pub(crate) paths: GaryPaths,
    pub(crate) own_pid: Pid,
    pub(crate) shell: Shell,
    pub(crate) builtins: Vec<BuiltinWidget>,
    pub(crate) bar_slots: BTreeMap<BarSection, Vec<SlotKey>>,
    pub(crate) symbol_resolver: SymbolResolver,
    pub(crate) vms: BTreeMap<SlotKey, LoadedVm>,
    pub(crate) plugin_timers: BTreeMap<(SlotKey, u64), Instant>,
    pub(crate) ui_event_queue: Rc<RefCell<Vec<(SlotKey, UiEvent)>>>,
    pub(crate) render_failures: RenderFailures,
    pub(crate) native_async: native_async::NativeAsyncRunner,
    pub(crate) artwork_cache: Rc<RefCell<ArtworkCache>>,
    pub(crate) last_artwork_url: Option<String>,
    pub(crate) artwork_ready: Arc<AtomicBool>,
    pub(crate) icon_cache: Rc<RefCell<IconCache>>,
    pub(crate) ui_wake: WakeSlot,
    pub(crate) open_surfaces: BTreeSet<(SlotKey, String)>,
    pub(crate) plugin_logs: Vec<(SlotKey, &'static str, String)>,
    pub(crate) armed_timers: BTreeMap<TimerId, Instant>,
    pub(crate) feeds: TopicFeedScheduler,
    pub(crate) overlay_commands: VecDeque<OverlayCommand>,
    pub(crate) measured_surface_rects: BTreeMap<(SlotKey, String), gary_types::Rect>,
    pub(crate) surface_anchors: BTreeMap<(PluginId, String), gary_types::Rect>,
    pub(crate) bar_anchor_cache: BTreeMap<(DisplayId, PluginId), gary_types::Rect>,
    pub(crate) bar_dismiss: BarDismiss,
    pub(crate) bar_sync: Option<(bool, Vec<DisplayId>, BarBackground, u64)>,
    pub(crate) theme_source: ThemeSource,
    pub(crate) disk_theme: gary_config::Theme,
    pub(crate) theme_tokens: gary_ui::ThemeTokens,
    pub(crate) dirty: DirtyOverlays,
    pub(crate) req_tokens: Tokens,
    pub(crate) last_ipc_reply: Option<Response>,
    pub(crate) dock_autohide: DockAutohide,
    pub(crate) awake_owner: Option<PluginId>,
    pub(crate) last_broadcast_awake: gary_types::AwakeMode,
    pub(crate) last_wall: WallTime,
    pub(crate) last_clock: Option<gary_types::topic_payload::ClockSnapshot>,
    pub(crate) toasts: VecDeque<ToastItem>,
    pub(crate) overlay_metrics: Vec<OverlaySurfaceMetrics>,
    pub(crate) headless: crate::headless::HeadlessEngine,
    pub(crate) metrics_sampler: Option<Box<dyn Fn() -> Vec<OverlaySurfaceMetrics>>>,
    pub(crate) process_phase: ProcessPhase,
    pub(crate) event_queue: VecDeque<Event>,
}

impl ShellDriver {
    /// Boots a [`ShellDriver`] from `cfg`, loading config, palette, theme, and compiled-in widgets.
    pub fn boot(cfg: ShellDriverConfig) -> Result<Self, ShellDriverError> {
        let mut builtins = crate::builtins::builtin_widgets();
        builtins.extend(cfg.extra_builtins);
        let disk = load_disk_state(&cfg.paths, &builtins)?;
        let bar_slots = build_bar_slots(&disk.config);
        let symbols = Arc::new(PlatformSymbolProvider::new(Arc::clone(&cfg.platform), 2));
        let symbol_resolver = crate::bar_layout::symbol_resolver(&symbols);
        let ui_wake: WakeSlot = Arc::new(Mutex::new(None));
        let artwork_ready = Arc::new(AtomicBool::new(false));
        let artwork_ready_cb = Arc::clone(&artwork_ready);
        let wake_for_artwork = Arc::clone(&ui_wake);
        let artwork_cache = Rc::new(RefCell::new(ArtworkCache::new(Arc::new(move || {
            artwork_ready_cb.store(true, Ordering::Release);
            state::fire_wake(&wake_for_artwork);
        }))));
        let icon_cache = Rc::new(RefCell::new(IconCache::new()));
        let theme_tokens = gary_ui::ThemeTokens::from_theme(&disk.theme);
        let headless = crate::headless::HeadlessEngine::with_assets(
            Some(symbol_resolver.clone()),
            Some(Rc::clone(&artwork_cache)),
            Some(Rc::clone(&icon_cache)),
        );
        let initial_awake = cfg.platform.stay_awake_mode();
        let mut shell = Shell::new(cfg.own_pid, cfg.drives_system);
        shell.set_palette(disk.palette);

        let mut driver = Self {
            platform: cfg.platform,
            paths: cfg.paths,
            own_pid: cfg.own_pid,
            shell,
            builtins,
            bar_slots,
            symbol_resolver,
            vms: BTreeMap::new(),
            plugin_timers: BTreeMap::new(),
            ui_event_queue: Rc::new(RefCell::new(Vec::new())),
            render_failures: Rc::new(RefCell::new(Vec::new())),
            native_async: native_async::NativeAsyncRunner::new(Arc::clone(&ui_wake)),
            artwork_cache,
            last_artwork_url: None,
            artwork_ready,
            icon_cache,
            ui_wake,
            open_surfaces: BTreeSet::new(),
            plugin_logs: Vec::new(),
            armed_timers: BTreeMap::new(),
            feeds: TopicFeedScheduler::new(),
            overlay_commands: VecDeque::new(),
            measured_surface_rects: BTreeMap::new(),
            surface_anchors: BTreeMap::new(),
            bar_anchor_cache: BTreeMap::new(),
            bar_dismiss: BarDismiss::Idle,
            bar_sync: None,
            theme_source: ThemeSource::Disk,
            disk_theme: disk.theme.clone(),
            theme_tokens,
            dirty: DirtyOverlays {
                bar_dirty: true,
                toasts_dirty: false,
                dirty_surfaces: BTreeSet::new(),
            },
            req_tokens: Tokens::new(),
            last_ipc_reply: None,
            dock_autohide: DockAutohide::NotOwned,
            awake_owner: None,
            last_broadcast_awake: initial_awake,
            last_wall: WallTime::EPOCH,
            last_clock: None,
            toasts: VecDeque::new(),
            overlay_metrics: Vec::new(),
            headless,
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

    /// Drains queued plugin UI events, async completions, render failures, artwork readiness,
    /// and logs into `Shell`.
    pub fn flush_plugin_events(&mut self, now: Instant, wall: WallTime) {
        self.last_wall = wall;
        let mut queue = std::mem::take(&mut self.event_queue);
        self.drain_plugin_events_into(now, &mut queue);
        if !queue.is_empty() {
            self.process_event_queue(now, wall, &mut queue);
        }
        queue.clear();
        self.event_queue = queue;
        self.drain_plugin_logs();
    }

    fn drain_plugin_events_into(&mut self, now: Instant, queue: &mut VecDeque<Event>) {
        loop {
            let mut progressed = false;
            if self.drain_render_failures(now, queue) {
                progressed = true;
            }
            if self.consume_artwork_ready() {
                progressed = true;
            }
            if self.drain_ui_events(now, queue) {
                progressed = true;
            }
            if self.drain_async_completions(now, queue) {
                progressed = true;
            }
            if !progressed {
                break;
            }
        }
    }

    /// Steps `Shell` with `event`, executes every emitted [`gary_core::Effect`], and drains
    /// follow-up plugin events.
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
        self.last_wall = wall;
        if wall != WallTime::EPOCH && self.last_clock.is_none() {
            self.last_clock = Some(crate::feeds::clock_snapshot_for_wall(
                wall,
                self.platform.local_utc_offset_secs(),
            ));
        }
        while let Some(ev) = queue.pop_front() {
            if let Event::TopicPublished {
                value: TopicPayload::Clock(ref snap),
                ..
            } = ev
            {
                self.last_clock = Some(snap.clone());
            }
            if matches!(ev, Event::ShutdownRequested { .. }) {
                self.drain_plugin_logs();
            }
            let effects = self.shell.step(Input {
                now,
                wall,
                event: ev,
            });
            for effect in effects {
                self.execute_effect(now, effect, queue);
            }
            self.drain_plugin_events_into(now, queue);
        }
    }

    /// Installs an immediate wake callback fired whenever any plugin UI control, artwork decode,
    /// or async host effect produces work for the UI thread, and enables non-blocking background
    /// execution for async host effects.
    pub fn set_command_wake(&mut self, cb: Arc<dyn Fn() + Send + Sync>) {
        state::set_wake(&self.ui_wake, cb);
        self.native_async.set_background(true);
    }

    /// Switches async host effects between background threads (`true`) and synchronous in-turn
    /// execution (`false`, the default for deterministic headless/unit tests).
    pub fn set_async_background(&mut self, enabled: bool) {
        self.native_async.set_background(enabled);
    }

    /// Returns the earliest deadline among all armed `gary-core` and plugin timers.
    #[must_use]
    pub fn next_timer_deadline(&self) -> Option<Instant> {
        self.armed_timers
            .values()
            .chain(self.plugin_timers.values())
            .copied()
            .min()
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
        self.drain_plugin_logs();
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

    /// Returns whether any running slot exists for `plugin`.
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

    /// Fires every armed `gary-core` and plugin timer whose deadline is `<= now`.
    pub fn fire_due_timers(&mut self, now: Instant, wall: WallTime) -> usize {
        let due: Vec<TimerId> = self
            .armed_timers
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(id, _)| id.clone())
            .collect();
        let mut count = due.len();
        for id in due {
            self.armed_timers.remove(&id);
            self.dispatch(now, wall, Event::Timer(id));
        }
        let mut queue = std::mem::take(&mut self.event_queue);
        count += self.fire_due_plugin_timers(now, &mut queue);
        if !queue.is_empty() {
            self.process_event_queue(now, wall, &mut queue);
        }
        queue.clear();
        self.event_queue = queue;
        count
    }

    /// Reports whether any native plugin UI events, async completions, render failures, or
    /// decoded artwork notifications are waiting to be flushed.
    pub fn poll_vms(&mut self, _now_secs: f64, _tx: &mut Tx) -> bool {
        self.consume_artwork_ready()
            || !self.ui_event_queue.borrow().is_empty()
            || !self.render_failures.borrow().is_empty()
            || self.has_pending_async_completions()
    }

    pub(crate) fn sync_theme(&mut self, theme: &gary_config::Theme) {
        self.theme_tokens = gary_ui::ThemeTokens::from_theme(theme);
    }

    pub(crate) fn mark_bar_dirty(&mut self) {
        self.dirty.bar_dirty = true;
        self.bar_anchor_cache.clear();
    }

    pub(crate) fn mark_slot_dirty(&mut self, slot: &SlotKey) {
        if slot.kind == PluginKind::BarWidget || slot.kind == PluginKind::Bar {
            self.mark_bar_dirty();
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
        self.drain_plugin_logs();
    }
}
