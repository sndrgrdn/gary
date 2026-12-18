//! Per-slot `PluginVm` wrapping `rune_psychoscript::Script` with cooperative `PollBudget`,
//! 80 ms runaway watchdog, off-thread `.psbc` precompilation, and keep-last-good hot reload.

use std::sync::Arc;
use std::time::Duration;

use gary_types::{PluginKind, SlotKey, Topic};
use rune::{Cx, El, Tx};
use rune_psychoscript::{Data, PollBudget, Script, ScriptOptions, Sources, precompile_module};

use crate::host_nodes::{SymbolProvider, build_host_nodes};
use crate::modules::{HostBinder, topic_signal_name};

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

/// Running `rune-psychoscript` VM owned by one `(PluginId, PluginKind)` slot.
pub struct PluginVm {
    slot: SlotKey,
    script: Script,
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
        let mut opts = ScriptOptions::new()
            .with_ui(with_ui)
            .time_limit(cfg.time_limit)
            .memory_limit(cfg.memory_limit)
            .poll_budget(
                PollBudget::callbacks(cfg.poll_max_callbacks).with_duration(cfg.poll_max_duration),
            )
            .setup(move |host| binder.install(host));

        if with_ui {
            for node in build_host_nodes(symbols) {
                opts = opts.node(node);
            }
        }

        let name = slot.to_string();
        let script = Script::with_options(&name, sources, opts);
        Self { slot, script }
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

    /// Hot-reloads the VM from precompiled or source [`Sources`], preserving `saveHotState` /
    /// `loadHotState` when exported. On failure, `rune-psychoscript` keeps the previous VM live.
    pub fn reload(&self, sources: Sources) -> Result<ReloadOutcome, ScriptError> {
        let saved = self.script.query("saveHotState", []).ok();
        let timing = self.script.reload(sources)?;
        let mut preserved = false;
        if let Some(state) = saved
            && self.script.query("loadHotState", [state]).is_ok()
        {
            preserved = true;
        }
        Ok(ReloadOutcome {
            compile: timing.compile,
            swap: timing.swap,
            hot_state_preserved: preserved,
        })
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

    /// Delivers a pre-converted [`Data`] payload without re-parsing JSON per subscriber.
    pub fn deliver_topic_data(&self, topic: &Topic, data: &Data) -> bool {
        let name = topic_signal_name(topic);
        self.script.fire(&name, [data.clone()])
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
