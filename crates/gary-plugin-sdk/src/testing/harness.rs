//! Minimal in-memory plugin test harness owning a [`Runtime`] and recorded effects.

use gary_types::{InvariantViolation, MediaKeyEvent, TopicPayload};

use crate::effects::HostEffect;
use crate::plugin::{AsyncResult, GaryPlugin, Input, Runtime, RuntimeError};
use crate::scalars::{Percent, RequestId, Surface, SurfaceEvent};
use crate::ui::{DragPhase, UiEvent, UiNode, UiTree};

/// Test harness driving a [`Runtime<P>`] and recording emitted [`HostEffect`]s.
pub struct Harness<P: GaryPlugin> {
    runtime: Runtime<P>,
    pub recorded_effects: Vec<HostEffect>,
}

impl<P: GaryPlugin> Harness<P> {
    /// Initializes `P`, checks boot invariants, and records initial effects.
    pub fn try_new() -> Result<Self, RuntimeError> {
        let (runtime, initial) = Runtime::<P>::new()?;
        Ok(Self {
            runtime,
            recorded_effects: initial,
        })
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

    /// Borrows the current plugin state.
    #[must_use]
    pub const fn state(&self) -> &P::State {
        self.runtime.state()
    }

    /// Returns the active `(timer_key, host_token)` pairs inside the runtime.
    #[must_use]
    pub fn active_timers(&self) -> Vec<(P::Timer, u64)> {
        self.runtime
            .active_timers()
            .iter()
            .map(|(&k, &v)| (k, v))
            .collect()
    }

    /// Verifies runtime timer-map and plugin state invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.runtime.check_invariants()
    }

    /// Dispatches `input` and appends resulting host effects to `recorded_effects`.
    pub fn try_send(&mut self, input: Input<P::Event, P::Timer>) -> Result<(), RuntimeError> {
        let effects = self.runtime.dispatch(input)?;
        self.recorded_effects.extend(effects);
        Ok(())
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

    /// Fires a host timer token and records resulting effects.
    pub fn try_fire_timer(&mut self, token: u64) -> Result<(), RuntimeError> {
        let effects = self.runtime.dispatch_timer(token)?;
        self.recorded_effects.extend(effects);
        Ok(())
    }

    /// Delivers an async completion directly to the plugin.
    pub fn try_async_completed(
        &mut self,
        id: RequestId,
        result: Result<AsyncResult, String>,
    ) -> Result<(), RuntimeError> {
        self.try_send(Input::AsyncCompleted { id, result })
    }

    /// Renders `surface`, returning any declaration error.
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
        self.recorded_effects.extend(effects);
        Ok(())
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
        let Some(action) = tree.find_map(&mut |node| {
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
        let Some(action) = tree.find_map(&mut |node| {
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
        let Some(action) = tree.find_map(&mut |node| {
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
        self.recorded_effects.clear();
    }

    /// Drains recorded effects and asserts they match `expected` exactly.
    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn observe(&mut self, expected: &[HostEffect]) {
        let actual = std::mem::take(&mut self.recorded_effects);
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
