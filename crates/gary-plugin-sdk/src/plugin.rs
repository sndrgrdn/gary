//! Core plugin trait, bounded dispatch loop, and invariant checks.

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::fmt::{self, Debug};

use crate::domain::{AirplayTarget, MediaKeyEvent, SurfaceEvent, TopicUpdate, Topics, WifiNetwork};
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
    TimerScheduled(u64),
    TimerFired(u64),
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

    fn id() -> &'static str;
    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation>;
    fn render(state: &Self::State, surface: &str, topics: &Topics, ui: &mut Ui<Self::Event>);

    fn on_action(
        state: Self::State,
        _event: Self::Event,
        _topics: &Topics,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    fn on_topic(
        state: Self::State,
        _update: TopicUpdate,
        _topics: &Topics,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    fn on_media_key(
        state: Self::State,
        _ev: MediaKeyEvent,
        _topics: &Topics,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    fn on_surface(
        state: Self::State,
        _ev: SurfaceEvent,
        _topics: &Topics,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    fn on_timer_scheduled(state: Self::State, _token: u64) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    fn on_timer_fired(state: Self::State, _token: u64) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    fn on_airplay_loaded(
        state: Self::State,
        _targets: Vec<AirplayTarget>,
    ) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    fn on_wifi_scanned(state: Self::State, _networks: Vec<WifiNetwork>) -> (Self::State, Effects) {
        (state, Effects::none())
    }

    fn on_effect_failed(state: Self::State, _message: String) -> (Self::State, Effects) {
        (state, Effects::none())
    }
}

/// Host or mock executor for [`Effect`] values returned by transitions.
pub trait EffectRunner {
    fn run<E>(&mut self, effect: Effect) -> Option<Input<E>>;
}

/// Bounded state-machine runtime driving any [`GaryPlugin`].
pub struct Runtime<P: GaryPlugin> {
    state: P::State,
    topics: Topics,
    actions_by_surface: BTreeMap<String, ActionMap<P::Event>>,
    next_action_id: u32,
}

impl<P: GaryPlugin> Default for Runtime<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: GaryPlugin> Runtime<P> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: P::State::default(),
            topics: Topics::default(),
            actions_by_surface: BTreeMap::new(),
            next_action_id: 1,
        }
    }

    #[must_use]
    pub const fn state(&self) -> &P::State {
        &self.state
    }

    #[must_use]
    pub const fn topics(&self) -> &Topics {
        &self.topics
    }

    /// Verifies runtime and plugin state invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if self.next_action_id < 1 {
            return Err(InvariantViolation("next_action_id must be >= 1".to_owned()));
        }
        P::check_invariants(&self.state)
    }

    pub fn topics_mut(&mut self) -> &mut Topics {
        &mut self.topics
    }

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

            if let Input::Topic(ref update) = input {
                self.topics.apply(update.clone());
            }

            let prev = std::mem::take(&mut self.state);
            let (next, effects) = match input {
                Input::Action(event) => P::on_action(prev, event, &self.topics),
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

    pub fn render(&mut self, surface: &str) -> Result<Option<UiTree>, RuntimeError> {
        let mut ui = Ui::new(self.next_action_id);
        P::render(&self.state, surface, &self.topics, &mut ui);
        let (maybe_tree, action_map, next_id) = ui.finish();
        self.next_action_id = next_id;
        if let Some(ref tree) = maybe_tree {
            tree.validate().map_err(RuntimeError::InvalidUiTree)?;
        }
        self.actions_by_surface
            .insert(surface.to_owned(), action_map);
        Ok(maybe_tree)
    }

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

    #[must_use]
    pub fn registered_ui_events(&self, surface: &str) -> Vec<UiEvent> {
        self.actions_by_surface
            .get(surface)
            .map(ActionMap::registered_events)
            .unwrap_or_default()
    }
}
