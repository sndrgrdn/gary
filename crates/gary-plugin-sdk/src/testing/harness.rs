//! High-level plugin test harness owning a [`Runtime`] and [`MockHost`].

use gary_types::{AirPlayTarget, InvariantViolation, MediaKeyEvent, TopicPayload, WifiNetwork};

use crate::effects::HostEffect;
use crate::plugin::{AsyncResult, GaryPlugin, Input, Runtime, RuntimeError};
use crate::scalars::{Percent, RequestId, Surface, SurfaceEvent};
use crate::testing::MockHost;
use crate::ui::{DragPhase, UiEvent, UiNode, UiTree};

/// Test harness driving a [`Runtime<P>`] against a capability-checking [`MockHost`].
pub struct Harness<P: GaryPlugin> {
    runtime: Runtime<P>,
    pub host: MockHost,
}

impl<P: GaryPlugin> Harness<P> {
    /// Initializes `P`, checks boot invariants, and ingests initial effects into [`MockHost`].
    pub fn try_new() -> Result<Self, RuntimeError> {
        let (runtime, initial) = Runtime::<P>::new()?;
        let mut host = MockHost::for_plugin::<P>();
        host.ingest(initial)?;
        Ok(Self { runtime, host })
    }

    /// Initializes `P` and panics if boot invariants or boot effects fail validation.
    #[must_use]
    #[track_caller]
    #[expect(clippy::panic, reason = "test harness constructor helper")]
    pub fn new() -> Self {
        match Self::try_new() {
            Ok(h) => h,
            Err(err) => panic!("plugin init failed: {err}"),
        }
    }

    /// Seeds the mock host's AirPlay target fixture list.
    #[must_use]
    pub fn with_airplay(mut self, targets: Vec<AirPlayTarget>) -> Self {
        self.host.airplay_targets = targets;
        self
    }

    /// Seeds the mock host's Wi-Fi scan result fixture list.
    #[must_use]
    pub fn with_wifi_networks(mut self, networks: Vec<WifiNetwork>) -> Self {
        self.host.wifi_networks = networks;
        self
    }

    /// Borrows the current plugin state.
    #[must_use]
    pub const fn state(&self) -> &P::State {
        self.runtime.state()
    }

    /// Borrows the active timer map inside the runtime.
    #[must_use]
    pub fn active_timers(&self) -> Vec<(P::Timer, u64)> {
        self.runtime
            .active_timers()
            .iter()
            .map(|(&k, &v)| (k, v))
            .collect()
    }

    /// Verifies runtime, plugin state, mock host, and cross-side timer sync invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.runtime.check_invariants()?;
        self.host.check_invariants()?;
        let rt_tokens: std::collections::BTreeSet<u64> =
            self.runtime.active_timers().values().copied().collect();
        let host_tokens: std::collections::BTreeSet<u64> =
            self.host.active_timers.keys().copied().collect();
        if rt_tokens != host_tokens {
            return Err(InvariantViolation::new(
                "Harness",
                format!(
                    "runtime/host active timer mismatch: runtime={rt_tokens:?}, host={host_tokens:?}"
                ),
            ));
        }
        Ok(())
    }

    /// Dispatches `input` and ingests resulting host effects into [`MockHost`].
    pub fn try_send(&mut self, input: Input<P::Event, P::Timer>) -> Result<(), RuntimeError> {
        let effects = self.runtime.dispatch(input)?;
        self.host.ingest(effects)
    }

    /// Dispatches `input` and panics on any runtime error.
    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn send(&mut self, input: Input<P::Event, P::Timer>) {
        if let Err(err) = self.try_send(input) {
            panic!("plugin dispatch failed: {err}");
        }
    }

    /// Delivers a topic payload update.
    pub fn try_topic(&mut self, payload: TopicPayload) -> Result<(), RuntimeError> {
        self.try_send(Input::Topic(payload))
    }

    /// Delivers a media key event.
    pub fn try_media_key(&mut self, ev: MediaKeyEvent) -> Result<(), RuntimeError> {
        self.try_send(Input::MediaKey(ev))
    }

    /// Delivers a surface visibility event.
    pub fn try_surface(&mut self, ev: SurfaceEvent) -> Result<(), RuntimeError> {
        self.try_send(Input::Surface(ev))
    }

    /// Fires a host timer token, removing it from `host.active_timers` once runtime accepts it.
    pub fn try_fire_timer(&mut self, token: u64) -> Result<(), RuntimeError> {
        let effects = self.runtime.dispatch_timer(token)?;
        self.host.active_timers.remove(&token);
        self.host.ingest(effects)
    }

    /// Delivers an async completion directly to the plugin.
    pub fn try_async_completed(
        &mut self,
        id: RequestId,
        result: Result<AsyncResult, String>,
    ) -> Result<(), RuntimeError> {
        self.try_send(Input::AsyncCompleted { id, result })
    }

    /// Pops queued async request `id` and delivers its fixture `Ok(AsyncResult)` on success.
    pub fn complete_async_ok(&mut self, id: RequestId) -> Result<bool, RuntimeError> {
        let Some(result) = self.host.peek_async_ok(id) else {
            return Ok(false);
        };
        let effects = self.runtime.dispatch(Input::AsyncCompleted {
            id,
            result: Ok(result),
        })?;
        self.host.commit_async_ok(id);
        self.host.ingest(effects)?;
        Ok(true)
    }

    /// Pops queued async request `id` and delivers `Err(message)` on success.
    pub fn complete_async_err(
        &mut self,
        id: RequestId,
        message: impl Into<String>,
    ) -> Result<bool, RuntimeError> {
        if !self.host.pending_async.contains_key(&id) {
            return Ok(false);
        }
        let effects = self.runtime.dispatch(Input::AsyncCompleted {
            id,
            result: Err(message.into()),
        })?;
        self.host.pending_async.remove(&id);
        self.host.ingest(effects)?;
        Ok(true)
    }

    /// Renders `surface`, returning any validation or declaration error.
    pub fn try_render(&mut self, surface: Surface) -> Result<Option<UiTree>, RuntimeError> {
        self.runtime.render(surface)
    }

    /// Renders `surface` and panics on error.
    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn render(&mut self, surface: Surface) -> Option<UiTree> {
        match self.try_render(surface) {
            Ok(tree) => tree,
            Err(err) => panic!("plugin render({surface}) failed: {err}"),
        }
    }

    /// Dispatches a raw [`UiEvent`], returning any runtime or invariant error.
    pub fn try_dispatch_ui(&mut self, ev: UiEvent) -> Result<(), RuntimeError> {
        let effects = self.runtime.dispatch_ui_event(ev)?;
        self.host.ingest(effects)
    }

    /// Dispatches a raw [`UiEvent`] and panics on error.
    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn dispatch_ui(&mut self, ev: UiEvent) {
        if let Err(err) = self.try_dispatch_ui(ev) {
            panic!("plugin ui dispatch failed: {err}");
        }
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    fn render_tree(&mut self, surface: Surface) -> UiTree {
        match self.render(surface) {
            Some(tree) => tree,
            None => panic!("surface {surface} rendered None"),
        }
    }

    /// Renders `surface` and clicks the first enabled list row matching `label`.
    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn click_row(&mut self, surface: Surface, label: &str) {
        let tree = self.render_tree(surface);
        let Some(action) = tree.nodes.iter().find_map(|node| {
            if let UiNode::ListRow(p) = node
                && p.label == label
                && !p.disabled
            {
                p.on_press
            } else {
                None
            }
        }) else {
            panic!("surface {surface} has no enabled clickable row {label:?}");
        };
        self.dispatch_ui(UiEvent::Press(action));
    }

    /// Renders `surface` and sends a drag event on the first enabled slider matching `label`.
    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn drag(&mut self, surface: Surface, label: &str, value: Percent, phase: DragPhase) {
        let tree = self.render_tree(surface);
        let Some(action) = tree.nodes.iter().find_map(|node| {
            if let UiNode::Slider(p) = node
                && p.label == label
                && !p.disabled
            {
                p.on_change
            } else {
                None
            }
        }) else {
            panic!("surface {surface} has no enabled slider {label:?}");
        };
        self.dispatch_ui(UiEvent::Change {
            action,
            value,
            phase,
        });
    }

    /// Renders `surface` and selects option `index` on the first enabled segmented control.
    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn select_segmented(&mut self, surface: Surface, index: u32) {
        let tree = self.render_tree(surface);
        let Some(action) = tree.nodes.iter().find_map(|node| {
            if let UiNode::Segmented(p) = node
                && !p.disabled
                && (index as usize) < p.options.len()
            {
                p.on_select
            } else {
                None
            }
        }) else {
            panic!(
                "surface {surface} has no enabled segmented control accepting option index {index}"
            );
        };
        self.dispatch_ui(UiEvent::Select { action, index });
    }

    /// Clears recorded host effects without asserting them.
    pub fn clear_effects(&mut self) {
        self.host.recorded_effects.clear();
    }

    /// Drains recorded effects and asserts they match `expected` exactly.
    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn observe(&mut self, expected: &[HostEffect]) {
        let actual = std::mem::take(&mut self.host.recorded_effects);
        if actual != expected {
            panic!("observed effects mismatch\nexpected: {expected:#?}\n  actual: {actual:#?}");
        }
    }

    /// Returns representative [`UiEvent`]s registered during the last render of `surface`.
    #[must_use]
    pub fn registered_ui_events(&self, surface: Surface) -> Vec<UiEvent> {
        self.runtime.registered_ui_events(surface)
    }
}

impl<P: GaryPlugin> Default for Harness<P> {
    fn default() -> Self {
        Self::new()
    }
}
