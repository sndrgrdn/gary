//! Per-slot `PluginVm` wrapping `rune_psychoscript::Script` with cooperative `PollBudget`,
//! 80 ms runaway watchdog, off-thread `.psbc` precompilation, and keep-last-good hot reload.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gary_types::{PluginKind, SlotKey, Topic};
use rune::{Cx, El, Tx};
use rune_psychoscript::{
    Compiled, Data, LogLevel, Palette, PollBudget, Reload, Script, ScriptOptions, Sources,
    default_palette, precompile_module,
};

use crate::host_nodes::{SymbolProvider, build_host_nodes, build_shadows};
use crate::modules::{HostBinder, LogRecord, topic_signal_name};
use crate::serde_bridge::serialize_to_data;

pub use rune_psychoscript::ScriptError;

/// Runtime resource budgets for one plugin VM slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginVmConfig {
    /// Runaway CPU watchdog limit (sticky fatal on timeout until reload).
    pub time_limit: Duration,
    /// Reachable JS heap cap in bytes.
    pub memory_limit: usize,
    /// Cooperative callback limit per 120 Hz UI poll.
    pub poll_max_callbacks: usize,
    /// Cooperative duration cutoff per 120 Hz UI poll.
    pub poll_max_duration: Duration,
}

impl Default for PluginVmConfig {
    fn default() -> Self {
        Self {
            time_limit: Duration::from_millis(80),
            memory_limit: 16 * 1024 * 1024,
            poll_max_callbacks: 32,
            poll_max_duration: Duration::from_millis(3),
        }
    }
}

/// Timing summary returned after a successful keep-last-good hot reload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReloadOutcome {
    pub compile: Duration,
    pub swap: Duration,
    pub hot_state_preserved: bool,
}

/// Precompiles every TypeScript/TSX/JS/JSX source file in `files` into `.psbc` bytecode off the UI thread.
pub fn precompile_sources(entry: &str, files: &[(&str, &str)]) -> Result<Sources, ScriptError> {
    let mut sources = Sources::new();
    for &(path, code) in files {
        let bytes = precompile_module(path, code)?;
        sources = sources.with_psbc(path, bytes);
    }
    Ok(sources.entry(entry))
}

#[derive(Default)]
struct HotStateTracker {
    has_save: AtomicBool,
    has_load: AtomicBool,
    save_failed: AtomicBool,
}

/// Running `rune-psychoscript` VM owned by one `(PluginId, PluginKind)` slot.
pub struct PluginVm {
    slot: SlotKey,
    script: Script,
    palette: Palette,
    signal_names: BTreeMap<Topic, String>,
    hot_state: Arc<HotStateTracker>,
}

impl PluginVm {
    /// Boots a new plugin VM with Gary's default resource budgets, host modules, and custom nodes.
    #[must_use]
    pub fn start(
        slot: SlotKey,
        sources: Sources,
        binder: HostBinder,
        symbols: Option<Arc<dyn SymbolProvider>>,
        cfg: PluginVmConfig,
    ) -> Self {
        let with_ui = slot.kind != PluginKind::Service;
        let palette = default_palette();
        let signal_names: BTreeMap<Topic, String> = binder
            .subscribed_topics
            .iter()
            .map(|topic| (topic.clone(), topic_signal_name(topic)))
            .collect();
        let hot_state = Arc::new(HotStateTracker::default());
        let start_tracker = Arc::clone(&hot_state);
        let log_tracker = Arc::clone(&hot_state);
        let log_bridge = Arc::clone(&binder.bridge);
        let log_slot = slot.clone();
        let mut opts = ScriptOptions::new()
            .with_ui(with_ui)
            .palette(Rc::clone(&palette))
            .time_limit(cfg.time_limit)
            .memory_limit(cfg.memory_limit)
            .poll_budget(
                PollBudget::callbacks(cfg.poll_max_callbacks).with_duration(cfg.poll_max_duration),
            )
            .on_log(move |level, message| {
                if level == LogLevel::Warn && message.starts_with("saveHotState:") {
                    log_tracker.save_failed.store(true, Ordering::Relaxed);
                }
                let level_name = match level {
                    LogLevel::Info => "info",
                    LogLevel::Warn => "warn",
                    LogLevel::Error => "error",
                };
                log_bridge.push_log(LogRecord {
                    slot: log_slot.clone(),
                    level: level_name,
                    message: message.to_owned(),
                });
            })
            .start(move |ctx, module, _vm_id| {
                let has_save = ctx
                    .obj_get_str(module, "saveHotState")
                    .is_some_and(|value| ctx.is_fn(value));
                let has_load = ctx
                    .obj_get_str(module, "loadHotState")
                    .is_some_and(|value| ctx.is_fn(value));
                start_tracker.has_save.store(has_save, Ordering::Relaxed);
                start_tracker.has_load.store(has_load, Ordering::Relaxed);
                Ok(())
            })
            .setup(move |host| binder.install(host));

        if with_ui {
            opts = opts.shadows(build_shadows());
            for node in build_host_nodes(symbols) {
                opts = opts.node(node);
            }
        }

        let name = slot.to_string();
        let script = Script::with_options(&name, sources, opts);
        Self {
            slot,
            script,
            palette,
            signal_names,
            hot_state,
        }
    }

    /// Invalidates cached `view()` and `surface()` element trees so the next render re-evaluates
    /// JS against updated `@gary/theme` snapshots.
    pub fn invalidate_views(&self) {
        self.script.set_palette(Rc::clone(&self.palette));
    }

    #[must_use]
    pub const fn slot(&self) -> &SlotKey {
        &self.slot
    }

    #[must_use]
    pub fn error(&self) -> Option<ScriptError> {
        self.script.error()
    }

    /// Returns error-level diagnostic messages recorded by the VM (including render-time throws).
    #[must_use]
    pub fn error_logs(&self) -> Vec<String> {
        self.script
            .log()
            .into_iter()
            .filter(|line| matches!(line.level, rune_psychoscript::LogLevel::Error))
            .map(|line| line.message)
            .collect()
    }

    /// Prewarms a replacement VM so the next [`reload`](Self::reload) swaps in ~0.1 ms.
    pub fn prewarm(&self) {
        self.script.prewarm();
    }

    fn reload_outcome(&self, timing: Reload, prev_has_save: bool) -> ReloadOutcome {
        let preserved = prev_has_save
            && !self.hot_state.save_failed.load(Ordering::Relaxed)
            && self.hot_state.has_load.load(Ordering::Relaxed);
        ReloadOutcome {
            compile: timing.compile,
            swap: timing.swap,
            hot_state_preserved: preserved,
        }
    }

    /// Hot-reloads the VM from precompiled or source [`Sources`], preserving `saveHotState` /
    /// `loadHotState` when exported. On failure, `rune-psychoscript` keeps the previous VM live.
    ///
    /// `Script::reload` runs both hot-state hooks internally exactly once per successful swap.
    pub fn reload(&self, sources: Sources) -> Result<ReloadOutcome, ScriptError> {
        let prev_has_save = self.hot_state.has_save.load(Ordering::Relaxed);
        let prev_has_load = self.hot_state.has_load.load(Ordering::Relaxed);
        self.hot_state.save_failed.store(false, Ordering::Relaxed);
        let timing = match self.script.reload(sources) {
            Ok(timing) => timing,
            Err(error) => {
                self.hot_state
                    .has_save
                    .store(prev_has_save, Ordering::Relaxed);
                self.hot_state
                    .has_load
                    .store(prev_has_load, Ordering::Relaxed);
                return Err(error);
            }
        };
        Ok(self.reload_outcome(timing, prev_has_save))
    }

    /// Hot-reloads the VM from a precompiled [`Compiled`] bundle validated off the UI thread.
    pub fn reload_compiled(
        &self,
        sources: Sources,
        compiled: Compiled,
        compile: Duration,
    ) -> Result<ReloadOutcome, ScriptError> {
        let prev_has_save = self.hot_state.has_save.load(Ordering::Relaxed);
        let prev_has_load = self.hot_state.has_load.load(Ordering::Relaxed);
        self.hot_state.save_failed.store(false, Ordering::Relaxed);
        let timing = match self.script.reload_compiled(sources, compiled, compile) {
            Ok(timing) => timing,
            Err(error) => {
                self.hot_state
                    .has_save
                    .store(prev_has_save, Ordering::Relaxed);
                self.hot_state
                    .has_load
                    .store(prev_has_load, Ordering::Relaxed);
                return Err(error);
            }
        };
        Ok(self.reload_outcome(timing, prev_has_save))
    }

    /// Advances cooperative timers, completions, and deferred tasks under `PollBudget`.
    /// Returns `true` if more work remains for the next frame.
    pub fn poll(&self, now_secs: f64, tx: &mut Tx) -> bool {
        self.script.poll(now_secs, tx)
    }

    /// Renders the plugin's primary view (`export function render(view)`).
    pub fn view<S: 'static>(&self, cx: &Cx<S>) -> El {
        self.script.view(cx)
    }

    /// Renders a named surface (`export function <name>(view)`).
    pub fn surface<S: 'static>(&self, cx: &Cx<S>, name: &str) -> El {
        self.script.surface(cx, name)
    }

    /// Delivers a `StateHub` topic update by firing the plugin's `@gary/state` host signal.
    pub fn deliver_topic(&self, topic: &Topic, value: &serde_json::Value) -> bool {
        self.deliver_topic_data(topic, &Data::from_json(value))
    }

    /// Delivers a typed state-hub payload without an intermediate `serde_json::Value`.
    pub fn deliver_topic_payload(&self, topic: &Topic, payload: &gary_types::TopicPayload) -> bool {
        let Some(name) = self.signal_names.get(topic) else {
            return false;
        };
        match serialize_to_data(payload) {
            Ok(data) => self.fire_signal(name, &data),
            Err(_) => false,
        }
    }

    /// Delivers a pre-converted [`Data`] payload without re-parsing JSON per subscriber.
    pub fn deliver_topic_data(&self, topic: &Topic, data: &Data) -> bool {
        let Some(name) = self.signal_names.get(topic) else {
            return false;
        };
        self.fire_signal(name, data)
    }

    fn fire_signal(&self, name: &str, data: &Data) -> bool {
        self.script.fire(name, std::iter::once(data).cloned())
    }

    /// Invokes an exported plugin function and returns its [`Data`] result.
    pub fn call_data(&self, method: &str, args: Vec<Data>) -> Result<Data, ScriptError> {
        self.script.query(method, args)
    }

    /// Invokes an exported plugin function and decodes its return value as JSON.
    pub fn call_json(
        &self,
        method: &str,
        args: &[serde_json::Value],
    ) -> Result<serde_json::Value, ScriptError> {
        let data_args: Vec<Data> = args.iter().map(Data::from_json).collect();
        let out = self.script.query(method, data_args)?;
        Ok(out.to_json())
    }

    /// Trims idle caches or triggers GC when parked.
    pub fn trim_idle(&self) {
        self.script.trim_idle();
    }
}
