//! Core plugin trait, bounded dispatch loop, and invariant checks.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::fmt::{self, Debug};

use crate::domain::{
    AirplayTarget, MediaKeyEvent, SurfaceEvent, TimerToken, TopicUpdate, Topics, WifiNetwork,
};
use crate::effects::{Effect, Effects};
use crate::ui::{ActionMap, Ui, UiEvent, UiTree};

/// Upper bound on cascaded follow-up dispatches per incoming event.
pub const MAX_EFFECT_STEPS: usize = 32;

/// Reported when `GaryPlugin::check_invariants` fails after a state transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvariantViolation(pub String);

impl fmt::Display for InvariantViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invariant violation: {}", self.0)
    }
}

impl Error for InvariantViolation {}

/// Empty event type for plugins with no interactive UI actions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Never {}

/// Input delivered to [`Runtime::dispatch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input<E> {
    Action(E),
    Topic(TopicUpdate),
    MediaKey(MediaKeyEvent),
    Surface(SurfaceEvent),
    TimerScheduled(TimerToken),
    TimerFired(TimerToken),
    AirplayLoaded(Vec<AirplayTarget>),
    WifiScanned(Vec<WifiNetwork>),
    EffectFailed(String),
}

/// Runtime error returned when a plugin violates invariants, effect bounds, or UI tree validity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeError {
    Invariant(InvariantViolation),
    EffectLoopExceeded(usize),
    InvalidUiTree(String),
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invariant(v) => write!(f, "{v}"),
            Self::EffectLoopExceeded(limit) => {
                write!(f, "effect loop exceeded bounded limit of {limit} steps")
            }
            Self::InvalidUiTree(msg) => write!(f, "invalid ui tree: {msg}"),
        }
    }
}

impl Error for RuntimeError {}

/// Pure, invariant-checked Gary plugin contract.
pub trait GaryPlugin: 'static {
    type State: Default + Clone + Debug + PartialEq;
    type Event: Clone + Debug;

    /// Returns the stable plugin identifier (for example `"sndrgrdn.audio"`).
    fn id() -> &'static str;

    /// Verifies plugin-specific state invariants after boot and every transition.
    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation>;

    /// Renders `surface` into `ui` without mutating state.
    fn render(state: &Self::State, surface: &str, topics: &Topics, ui: &mut Ui<Self::Event>);

    /// Handles a resolved UI action event.
    fn on_action(
        state: Self::State,
        _event: Self::Event,
        _topics: &Topics,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    /// Handles an incoming host topic snapshot push.
    fn on_topic(
        state: Self::State,
        _update: TopicUpdate,
        _topics: &Topics,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    /// Handles an intercepted hardware media key event.
    fn on_media_key(
        state: Self::State,
        _ev: MediaKeyEvent,
        _topics: &Topics,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    /// Handles a host surface lifecycle notification.
    fn on_surface(
        state: Self::State,
        _ev: SurfaceEvent,
        _topics: &Topics,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    /// Handles confirmation that a timer requested via [`Effect::TimerAfter`] was scheduled.
    fn on_timer_scheduled(state: Self::State, _token: TimerToken) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    /// Handles a timer expiry for `token`.
    fn on_timer_fired(state: Self::State, _token: TimerToken) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    /// Handles AirPlay targets returned from [`Effect::AudioLoadAirplay`].
    fn on_airplay_loaded(
        state: Self::State,
        _targets: Vec<AirplayTarget>,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    /// Handles Wi-Fi networks discovered by [`Effect::WifiScan`].
    fn on_wifi_scanned(state: Self::State, _networks: Vec<WifiNetwork>) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    /// Handles an error reported by a fallible host effect.
    fn on_effect_failed(state: Self::State, _message: String) -> (Self::State, Effects) {
        (state, Effects::none())
    }
}

/// Host or mock executor for [`Effect`] values returned by transitions.
pub trait EffectRunner {
    /// Executes `effect`, optionally returning a synchronous follow-up [`Input`].
    fn run<E>(&mut self, effect: Effect) -> Option<Input<E>>;
}

/// Bounded state-machine runtime driving any [`GaryPlugin`].
pub struct Runtime<P: GaryPlugin> {
    state: P::State,
    topics: Topics,
    actions_by_surface: BTreeMap<String, ActionMap<P::Event>>,
    surface_slots: BTreeMap<String, u16>,
    next_surface_slot: u16,
}

impl<P: GaryPlugin> Default for Runtime<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: GaryPlugin> Runtime<P> {
    /// Creates a new runtime initialized with `P::State::default()`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: P::State::default(),
            topics: Topics::default(),
            actions_by_surface: BTreeMap::new(),
            surface_slots: BTreeMap::new(),
            next_surface_slot: 1,
        }
    }

    /// Borrows the current plugin state.
    #[must_use]
    pub const fn state(&self) -> &P::State {
        &self.state
    }

    /// Borrows the cached host topic snapshots.
    #[must_use]
    pub const fn topics(&self) -> &Topics {
        &self.topics
    }

    /// Verifies runtime action-table, cached topic, and plugin state invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let mut seen_slots = BTreeSet::new();
        for (surface, &slot) in &self.surface_slots {
            if slot < 1 {
                return Err(InvariantViolation(format!(
                    "surface {surface:?} has invalid slot 0"
                )));
            }
            if !seen_slots.insert(slot) {
                return Err(InvariantViolation(format!(
                    "duplicate surface slot {slot} for surface {surface:?}"
                )));
            }
            if self.next_surface_slot != 0 && slot >= self.next_surface_slot {
                return Err(InvariantViolation(format!(
                    "surface {surface:?} slot {slot} must be < next_surface_slot {}",
                    self.next_surface_slot
                )));
            }
        }
        let mut seen_ids = BTreeSet::new();
        for (surface, map) in &self.actions_by_surface {
            let Some(&expected_slot) = self.surface_slots.get(surface) else {
                return Err(InvariantViolation(format!(
                    "rendered surface {surface:?} missing assigned surface slot"
                )));
            };
            for id in map.action_ids() {
                let slot_part = id >> 16;
                let local_part = id & 0xFFFF;
                if slot_part != u32::from(expected_slot) || local_part < 1 {
                    return Err(InvariantViolation(format!(
                        "surface {surface:?} registered out-of-slot action id {id:#x} (expected slot {expected_slot})"
                    )));
                }
                if !seen_ids.insert(id) {
                    return Err(InvariantViolation(format!(
                        "duplicate action id {id:#x} across rendered surfaces"
                    )));
                }
            }
        }
        self.topics.check_invariants()?;
        P::check_invariants(&self.state)
    }

    /// Mutably borrows the cached topic snapshots.
    pub fn topics_mut(&mut self) -> &mut Topics {
        &mut self.topics
    }

    fn slot_for_surface(&mut self, surface: &str) -> Result<u16, RuntimeError> {
        if let Some(&slot) = self.surface_slots.get(surface) {
            return Ok(slot);
        }
        let slot = self.next_surface_slot;
        if slot == 0 {
            return Err(RuntimeError::InvalidUiTree(
                "surface action slot space exhausted".to_owned(),
            ));
        }
        self.next_surface_slot = slot.checked_add(1).unwrap_or(0);
        self.surface_slots.insert(surface.to_owned(), slot);
        Ok(slot)
    }

    /// Dispatches `initial` and any bounded follow-up inputs returned by `runner`.
    pub fn dispatch<R: EffectRunner>(
        &mut self,
        initial: Input<P::Event>,
        runner: &mut R,
    ) -> Result<(), RuntimeError> {
        let mut queue = VecDeque::new();
        queue.push_back(initial);
        let mut steps = 0usize;

        while let Some(input) = queue.pop_front() {
            if steps >= MAX_EFFECT_STEPS {
                return Err(RuntimeError::EffectLoopExceeded(MAX_EFFECT_STEPS));
            }
            steps = steps.saturating_add(1);

            if let Input::Topic(ref update) = input
                && !matches!(
                    update,
                    TopicUpdate::WifiScan(_) | TopicUpdate::AirplayTargets(_)
                )
            {
                self.topics.apply(update.clone());
            }

            let prev = self.state.clone();
            let (next, effects) = match input {
                Input::Action(event) => P::on_action(prev, event, &self.topics),
                Input::Topic(TopicUpdate::AirplayTargets(Ok(targets))) => {
                    P::on_airplay_loaded(prev, targets)
                }
                Input::Topic(TopicUpdate::AirplayTargets(Err(message))) => {
                    P::on_effect_failed(prev, message)
                }
                Input::Topic(TopicUpdate::WifiScan(Ok(networks))) => {
                    P::on_wifi_scanned(prev, networks)
                }
                Input::Topic(TopicUpdate::WifiScan(Err(message))) => {
                    P::on_effect_failed(prev, message)
                }
                Input::Topic(update) => P::on_topic(prev, update, &self.topics),
                Input::MediaKey(ev) => P::on_media_key(prev, ev, &self.topics),
                Input::Surface(ev) => P::on_surface(prev, ev, &self.topics),
                Input::TimerScheduled(token) => P::on_timer_scheduled(prev, token),
                Input::TimerFired(token) => P::on_timer_fired(prev, token),
                Input::AirplayLoaded(targets) => P::on_airplay_loaded(prev, targets),
                Input::WifiScanned(networks) => P::on_wifi_scanned(prev, networks),
                Input::EffectFailed(message) => P::on_effect_failed(prev, message),
            };
            P::check_invariants(&next).map_err(RuntimeError::Invariant)?;
            self.state = next;

            for effect in effects.into_vec() {
                if let Some(follow_up) = runner.run::<P::Event>(effect) {
                    queue.push_back(follow_up);
                }
            }
        }
        Ok(())
    }

    /// Renders `surface`, validates the emitted [`UiTree`], and records its action bindings.
    pub fn render(&mut self, surface: &str) -> Result<Option<UiTree>, RuntimeError> {
        let slot = self.slot_for_surface(surface)?;
        let mut ui = Ui::new(slot);
        P::render(&self.state, surface, &self.topics, &mut ui);
        let (maybe_tree, action_map) = ui.finish().map_err(RuntimeError::InvalidUiTree)?;
        if let Some(ref tree) = maybe_tree {
            tree.validate().map_err(RuntimeError::InvalidUiTree)?;
        }
        self.actions_by_surface
            .insert(surface.to_owned(), action_map);
        Ok(maybe_tree)
    }

    /// Resolves `ev` against registered surface actions and dispatches the resulting event.
    pub fn dispatch_ui_event<R: EffectRunner>(
        &mut self,
        ev: UiEvent,
        runner: &mut R,
    ) -> Result<(), RuntimeError> {
        let resolved = self
            .actions_by_surface
            .values()
            .find_map(|map| map.resolve(ev));
        if let Some(action) = resolved {
            self.dispatch(Input::Action(action), runner)?;
        }
        Ok(())
    }

    /// Returns representative [`UiEvent`]s registered during the last render of `surface`.
    #[must_use]
    pub fn registered_ui_events(&self, surface: &str) -> Vec<UiEvent> {
        self.actions_by_surface
            .get(surface)
            .map(ActionMap::registered_events)
            .unwrap_or_default()
    }
}
