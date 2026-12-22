//! `ShellDriver`: single-threaded UI-thread host driver wiring `gary-core::Shell`, compiled-in
//! `GaryPlugin` instances, `gary_types::Platform`, active timers, ref-counted topic feeds, and
//! channel-bridged `gary-socket` IPC.

mod invariants;
mod ipc_dispatch;
mod native;
mod native_async;
mod reload;
mod render;
mod state;
mod surface;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use gary_config::GaryPaths;
use gary_core::{Event, Input, Shell, TimerId, Tokens};
use gary_plugin_sdk::UiEvent;
use gary_plugins::BuiltinPlugin;
use gary_protocol::{ProcessExit, Response};
use gary_types::{
    BarBackground, BarSection, DisplayId, DisplayInfo, Instant, Pid, Platform, PluginId,
    TopicPayload, WallTime,
};

use crate::disk::load_disk_state;
use crate::feeds::TopicFeedScheduler;
use crate::symbols::PlatformSymbolProvider;
use crate::ui_lower::{ArtworkCache, IconCache, SymbolResolver};

use reload::build_bar_plugins;
pub(crate) use state::{
    BarDismiss, ProcessPhase, RenderCtx, SlotRuntime, SyncState, ThemeSource, WakeSlot, fire_wake,
};

/// Configuration for booting [`ShellDriver`].
pub struct ShellDriverConfig {
    pub platform: Arc<dyn Platform>,
    pub drives_system: bool,
    pub paths: GaryPaths,
    pub own_pid: Pid,
    pub displays: Vec<DisplayInfo>,
    pub extra_builtins: Vec<BuiltinPlugin>,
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
    DirtyOverlays, IpcEnvelope, IpcInbox, OverlayCommand, OverlaySurfaceMetrics, start_ipc_server,
    start_ipc_server_with_wake,
};

/// Single-threaded UI-thread host driver coordinating `gary-core::Shell`, compiled-in `GaryPlugin`
/// instances (one runtime per enabled plugin), timers, topic feeds, and Rune views.
pub struct ShellDriver {
    pub(crate) platform: Arc<dyn Platform>,
    pub(crate) drives_system: bool,
    pub(crate) paths: GaryPaths,
    pub(crate) shell: Shell,
    pub(crate) builtins: Vec<BuiltinPlugin>,
    pub(crate) bar_plugins: BTreeMap<BarSection, Vec<PluginId>>,
    pub(crate) symbol_resolver: SymbolResolver,
    pub(crate) plugins: BTreeMap<PluginId, SlotRuntime>,
    pub(crate) plugin_timers: BTreeMap<(PluginId, u64), Instant>,
    pub(crate) ui_event_queue: Rc<RefCell<Vec<(PluginId, UiEvent)>>>,
    pub(crate) native_async: native_async::NativeAsyncRunner,
    pub(crate) wm_bridge: Option<crate::wm_bridge::WmBridge>,
    pub(crate) last_wm: Option<Arc<gary_types::WmSnapshot>>,
    pub(crate) weather_bridge: Option<crate::weather_bridge::WeatherBridge>,
    pub(crate) last_weather: Option<Arc<gary_types::WeatherSnapshot>>,
    pub(crate) agents_bridge: Option<crate::agents_bridge::AgentsBridge>,
    pub(crate) last_agents: Option<Arc<gary_types::AgentsSnapshot>>,
    pub(crate) artwork_cache: Rc<RefCell<ArtworkCache>>,
    pub(crate) last_artwork_url: Option<Arc<str>>,
    pub(crate) artwork_ready: Arc<AtomicBool>,
    pub(crate) feed_dirty_bits: Arc<AtomicU32>,
    pub(crate) icon_cache: Rc<RefCell<IconCache>>,
    pub(crate) ui_wake: WakeSlot,
    pub(crate) open_surfaces: BTreeSet<(PluginId, String)>,
    pub(crate) plugin_logs: Vec<(PluginId, &'static str, String)>,
    pub(crate) pending_actions: Vec<String>,
    pub(crate) armed_timers: BTreeMap<TimerId, Instant>,
    pub(crate) feeds: TopicFeedScheduler,
    pub(crate) overlay_commands: VecDeque<OverlayCommand>,
    pub(crate) measured_surface_rects: BTreeMap<(PluginId, String), gary_types::Rect>,
    pub(crate) surface_anchors: BTreeMap<(PluginId, String), gary_types::Rect>,
    pub(crate) bar_anchor_cache: BTreeMap<(DisplayId, PluginId), gary_types::Rect>,
    pub(crate) bar_dismiss: BarDismiss,
    pub(crate) bar_sync: Option<(bool, Vec<DisplayId>, BarBackground, u64)>,
    pub(crate) theme_source: ThemeSource,
    pub(crate) disk_theme: gary_config::Theme,
    pub(crate) theme_tokens: gary_ui::ThemeTokens,
    pub(crate) bar_tokens: gary_ui::ThemeTokens,
    pub(crate) dirty: DirtyOverlays,
    pub(crate) req_tokens: Tokens,
    pub(crate) last_ipc_reply: Option<Response>,
    pub(crate) awake_owner: Option<PluginId>,
    pub(crate) last_broadcast_awake: gary_types::AwakeMode,
    pub(crate) last_wall: WallTime,
    pub(crate) last_clock: Option<gary_types::topic_payload::ClockSnapshot>,
    pub(crate) last_eq_summary: Option<gary_types::EqualizerSummary>,
    pub(crate) last_audio_snapshot: Option<Arc<gary_types::AudioSnapshot>>,
    pub(crate) last_audio_output_id: Option<String>,
    pub(crate) pending_audio_outputs: Vec<Option<gary_types::AudioDeviceState>>,
    pub(crate) overlay_metrics: Vec<OverlaySurfaceMetrics>,
    pub(crate) headless: crate::headless::HeadlessEngine,
    pub(crate) metrics_sampler: Option<Box<dyn Fn() -> Vec<OverlaySurfaceMetrics>>>,
    pub(crate) process_phase: ProcessPhase,
    pub(crate) event_queue: VecDeque<Event>,
}

impl ShellDriver {
    /// Boots a [`ShellDriver`] from `cfg`, loading config, palette, theme, and compiled-in plugins.
    pub fn boot(cfg: ShellDriverConfig) -> Result<Self, ShellDriverError> {
        let mut builtins = gary_plugins::builtin_plugins();
        builtins.extend(cfg.extra_builtins);
        let disk = load_disk_state(&cfg.paths, &builtins)?;
        let bar_plugins = build_bar_plugins(&disk.config);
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
        let bar_tokens = gary_ui::ThemeTokens::for_bar(&disk.theme);
        let headless = crate::headless::HeadlessEngine::with_assets(
            Some(symbol_resolver.clone()),
            Some(Rc::clone(&artwork_cache)),
            Some(Rc::clone(&icon_cache)),
        );
        let initial_awake = cfg.platform.stay_awake_mode();
        let mut shell = Shell::new(cfg.own_pid);
        shell.set_palette(disk.palette);

        let mut feeds = TopicFeedScheduler::new();
        feeds.set_push_capabilities(cfg.platform.push_capabilities());

        let mut driver = Self {
            platform: cfg.platform,
            drives_system: cfg.drives_system,
            paths: cfg.paths,
            shell,
            builtins,
            bar_plugins,
            symbol_resolver,
            plugins: BTreeMap::new(),
            plugin_timers: BTreeMap::new(),
            ui_event_queue: Rc::new(RefCell::new(Vec::new())),
            native_async: native_async::NativeAsyncRunner::new(Arc::clone(&ui_wake)),
            wm_bridge: None,
            last_wm: None,
            weather_bridge: None,
            last_weather: None,
            agents_bridge: None,
            last_agents: None,
            artwork_cache,
            last_artwork_url: None,
            artwork_ready,
            feed_dirty_bits: Arc::new(AtomicU32::new(0)),
            icon_cache,
            ui_wake,
            open_surfaces: BTreeSet::new(),
            plugin_logs: Vec::new(),
            pending_actions: Vec::new(),
            armed_timers: BTreeMap::new(),
            feeds,
            overlay_commands: VecDeque::new(),
            measured_surface_rects: BTreeMap::new(),
            surface_anchors: BTreeMap::new(),
            bar_anchor_cache: BTreeMap::new(),
            bar_dismiss: BarDismiss::Idle,
            bar_sync: None,
            theme_source: ThemeSource::Disk,
            disk_theme: disk.theme.clone(),
            theme_tokens,
            bar_tokens,
            dirty: DirtyOverlays {
                bar_dirty: true,
                dirty_surfaces: BTreeSet::new(),
            },
            req_tokens: Tokens::new(),
            last_ipc_reply: None,
            awake_owner: None,
            last_broadcast_awake: initial_awake,
            last_wall: WallTime::EPOCH,
            last_clock: None,
            last_eq_summary: None,
            last_audio_snapshot: None,
            last_audio_output_id: None,
            pending_audio_outputs: Vec::new(),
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
                displays: cfg.displays,
                config: disk.config,
                theme: disk.theme,
                catalog: disk.catalog,
            },
        );
        Ok(driver)
    }

    /// Drains queued plugin UI events, async completions, artwork readiness, and logs.
    ///
    /// Returns `true` if any plugin event, artwork update, or bridge snapshot was processed.
    pub fn flush_plugin_events(&mut self, now: Instant, wall: WallTime) -> bool {
        self.last_wall = wall;
        let mut queue = std::mem::take(&mut self.event_queue);
        let mut progressed = self.drain_plugin_events_into(now, &mut queue);
        if !queue.is_empty() {
            progressed = true;
            self.process_event_queue(now, wall, &mut queue);
        }
        queue.clear();
        self.event_queue = queue;
        self.drain_plugin_logs();
        progressed
    }

    fn drain_plugin_events_into(&mut self, now: Instant, queue: &mut VecDeque<Event>) -> bool {
        let mut any = false;
        loop {
            let mut progressed = false;
            if self.consume_artwork_ready() {
                progressed = true;
            }
            if self.drain_feed_wakes(now, queue) {
                progressed = true;
            }
            if self.drain_wm_updates(queue) {
                progressed = true;
            }
            if self.drain_weather_updates(queue) {
                progressed = true;
            }
            if self.drain_agents_updates(queue) {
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
            any = true;
        }
        any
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
        while let Some(mut ev) = queue.pop_front() {
            if let Event::TopicPublished {
                value: TopicPayload::Clock(ref snap),
                ..
            } = ev
            {
                self.last_clock = Some(snap.clone());
            } else if let Event::TopicPublished {
                value: TopicPayload::Audio(ref mut snap),
                ..
            } = ev
            {
                if let Some(ref summary) = self.last_eq_summary
                    && snap.eq_summary.as_ref() != Some(summary)
                {
                    Arc::make_mut(snap).eq_summary = Some(summary.clone());
                }
                self.last_audio_snapshot = Some(Arc::clone(snap));
                let next_id = snap.output.as_ref().map(|o| o.id.as_str());
                if next_id != self.last_audio_output_id.as_deref() {
                    self.last_audio_output_id = next_id.map(ToOwned::to_owned);
                    self.pending_audio_outputs.push(snap.output.clone());
                }
            }
            let sync_plugins = matches!(
                ev,
                Event::Started { .. }
                    | Event::ConfigReloaded { .. }
                    | Event::ShutdownRequested { .. }
            );
            if matches!(ev, Event::ShutdownRequested { .. }) {
                self.drain_plugin_logs();
            }
            let is_reload = matches!(ev, Event::ConfigReloaded { .. });
            let effects = self.shell.step(Input {
                now,
                wall,
                event: ev,
            });
            if sync_plugins {
                self.sync_active_plugins(now, queue);
            }
            if is_reload {
                self.sync_weather_bridge();
            }
            for effect in effects {
                self.execute_effect(now, effect, queue);
            }
            self.drain_plugin_events_into(now, queue);
        }
    }

    /// Installs an immediate wake callback fired when background work finishes.
    pub fn set_command_wake(&mut self, cb: Arc<dyn Fn() + Send + Sync>) {
        state::set_wake(&self.ui_wake, cb);
        self.native_async.set_background(true);
        let bits = Arc::clone(&self.feed_dirty_bits);
        let wake = Arc::clone(&self.ui_wake);
        self.platform.set_feed_wake(Some(Arc::new(move |cap| {
            bits.fetch_or(cap.bit(), Ordering::AcqRel);
            state::fire_wake(&wake);
        })));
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

    /// Returns the earliest deadline across armed timers and active topic feeds.
    #[must_use]
    pub fn next_wake_deadline(&self) -> Option<Instant> {
        [self.next_timer_deadline(), self.feeds.next_deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    /// Samples due active topic feeds from `Platform`.
    pub fn tick_feeds(&mut self, now: Instant, wall: WallTime) -> usize {
        let updates = self.feeds.sample_due(self.platform.as_ref(), now, wall);
        let count = updates.len();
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

    /// Returns whether `plugin` currently has an active runtime.
    #[must_use]
    pub fn has_plugin(&self, plugin: &PluginId) -> bool {
        self.plugins.contains_key(plugin)
    }

    /// Drains host actions emitted by plugins (such as `"gary-theme:toggle"`).
    pub fn drain_pending_actions(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_actions)
    }

    /// Drains audio output device transitions observed on `TopicPayload::Audio`.
    pub fn drain_pending_audio_outputs(&mut self) -> Vec<Option<gary_types::AudioDeviceState>> {
        std::mem::take(&mut self.pending_audio_outputs)
    }

    /// Updates the cached equalizer summary and republishes `TopicPayload::Audio` without blocking
    /// on CoreAudio IPC when a snapshot is already cached.
    pub fn set_equalizer_summary(
        &mut self,
        now: Instant,
        wall: WallTime,
        summary: Option<gary_types::EqualizerSummary>,
    ) {
        self.last_eq_summary.clone_from(&summary);
        let Some(tc) = gary_types::TopicCapability::try_new(gary_types::CapabilityName::Audio)
        else {
            return;
        };
        let mut snap = match self.last_audio_snapshot.clone() {
            Some(cached) => cached,
            None => Arc::new(self.platform.audio_snapshot()),
        };
        Arc::make_mut(&mut snap).eq_summary = summary;
        self.dispatch(
            now,
            wall,
            Event::TopicPublished {
                topic: gary_types::Topic::Capability(tc),
                value: TopicPayload::Audio(snap),
            },
        );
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

    pub(crate) fn sync_theme(&mut self, theme: &gary_config::Theme) {
        self.theme_tokens = gary_ui::ThemeTokens::from_theme(theme);
        self.bar_tokens = gary_ui::ThemeTokens::for_bar(theme);
    }

    pub(crate) fn mark_bar_dirty(&mut self) {
        self.dirty.bar_dirty = true;
        self.bar_anchor_cache.clear();
    }

    pub(crate) fn mark_plugin_dirty(&mut self, plugin: &PluginId) {
        let Some((has_bar, has_surfaces)) = self
            .shell
            .catalog()
            .get(plugin)
            .map(|m| (m.has_bar_item, !m.surfaces.is_empty()))
        else {
            return;
        };
        if has_bar {
            self.mark_bar_dirty();
        }
        if has_surfaces {
            self.dirty.dirty_surfaces.insert(plugin.clone());
        }
    }

    #[must_use]
    pub fn platform(&self) -> &dyn Platform {
        self.platform.as_ref()
    }

    #[must_use]
    pub fn loaded_plugin_count(&self) -> usize {
        self.plugins.len()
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
