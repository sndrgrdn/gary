//! Core plugin contract, topic cache, manifest builder, and invariant-checked runtime.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::{self, Debug};
use std::sync::Arc;

use gary_config::{ManifestError, PluginManifest};
use gary_types::{
    AirPlayTarget, AudioSnapshot, BatterySnapshot, BluetoothSnapshot, BrightnessSnapshot,
    CapabilityName, ClockSnapshot, FocusSnapshot, InvariantViolation, MediaKey, MediaKeyEvent,
    NowPlayingSnapshot, PluginId, PluginKind, SurfaceName, Topic, TopicCapability, TopicPayload,
    WifiNetwork, WifiSnapshot,
};

use crate::effects::{Effect, HostEffect};
use crate::scalars::{PluginPresence, RequestId, Surface, SurfaceEvent};
use crate::ui::{ActionMap, Ui, UiEvent, UiTree};

/// Empty event or timer type for plugins that do not use interactive events or timers.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Never {}

/// Payload returned by a completed asynchronous host effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AsyncResult {
    Unit,
    AirplayTargets(Vec<AirPlayTarget>),
    WifiScan(Vec<WifiNetwork>),
}

/// Input delivered to [`GaryPlugin::step`].
#[derive(Clone, Debug, PartialEq)]
pub enum Input<E, T = Never> {
    Action(E),
    Topic(TopicPayload),
    MediaKey(MediaKeyEvent),
    Surface(SurfaceEvent),
    TimerFired(T),
    AsyncCompleted {
        id: RequestId,
        result: Result<AsyncResult, String>,
    },
}

/// Cached topic snapshots subscribed to and observed by a plugin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Topics {
    pub clock: Option<ClockSnapshot>,
    pub audio: Option<Arc<AudioSnapshot>>,
    pub battery: Option<Arc<BatterySnapshot>>,
    pub bluetooth: Option<Arc<BluetoothSnapshot>>,
    pub brightness: Option<Arc<BrightnessSnapshot>>,
    pub focus: Option<Arc<FocusSnapshot>>,
    pub now_playing: Option<Arc<NowPlayingSnapshot>>,
    pub wifi: Option<Arc<WifiSnapshot>>,
}

impl Topics {
    /// Updates the cached snapshot matching `payload`.
    pub fn apply(&mut self, payload: &TopicPayload) {
        match payload {
            TopicPayload::Clock(snap) => self.clock = Some(snap.clone()),
            TopicPayload::Audio(snap) => self.audio = Some(Arc::clone(snap)),
            TopicPayload::Battery(snap) => self.battery = Some(Arc::clone(snap)),
            TopicPayload::Bluetooth(snap) => self.bluetooth = Some(Arc::clone(snap)),
            TopicPayload::Brightness(snap) => self.brightness = Some(Arc::clone(snap)),
            TopicPayload::Focus(snap) => self.focus = Some(Arc::clone(snap)),
            TopicPayload::NowPlaying(snap) => self.now_playing = Some(Arc::clone(snap)),
            TopicPayload::Wifi(snap) => self.wifi = Some(Arc::clone(snap)),
            TopicPayload::Apps(_)
            | TopicPayload::Calendar(_)
            | TopicPayload::Clipboard(_)
            | TopicPayload::Dock(_)
            | TopicPayload::NotificationsEmpty
            | TopicPayload::Screen(_)
            | TopicPayload::Session(_)
            | TopicPayload::System(_)
            | TopicPayload::Tray(_)
            | TopicPayload::Json(_) => {}
        }
    }
}

/// Error returned when a plugin violates invariants, declarations, or UI validity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeError {
    Invariant(InvariantViolation),
    UndeclaredCapability(CapabilityName),
    UndeclaredSurface(Surface),
    InvalidUiTree(String),
    TimerTokenExhausted,
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invariant(v) => write!(f, "{v}"),
            Self::UndeclaredCapability(cap) => {
                write!(
                    f,
                    "plugin emitted effect requiring undeclared capability {cap}"
                )
            }
            Self::UndeclaredSurface(surface) => {
                write!(f, "plugin referenced undeclared surface {surface}")
            }
            Self::InvalidUiTree(msg) => write!(f, "invalid ui tree: {msg}"),
            Self::TimerTokenExhausted => f.write_str("runtime timer token space exhausted"),
        }
    }
}

impl Error for RuntimeError {}

/// Pure, exhaustive, invariant-checked compiled-in Gary plugin contract.
pub trait GaryPlugin: 'static {
    type State: Clone + Debug + PartialEq;
    type Event: Clone + Debug;
    type Timer: Copy + Ord + Debug;

    const ID: &'static str;
    const NAME: &'static str;
    const CAPABILITIES: &'static [CapabilityName];
    const SUBSCRIBES: &'static [TopicCapability];
    const PRESENCE: PluginPresence;
    const MEDIA_KEYS: &'static [MediaKey] = &[];

    /// Returns the initial plugin state and boot effects.
    fn init() -> (Self::State, Vec<Effect<Self::Timer>>);

    /// Verifies plugin-specific state invariants after boot and every transition.
    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation>;

    /// Total state transition handling every plugin input variant.
    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>);

    /// Renders `surface` into `ui` without mutating state.
    fn render(state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>);
}

/// Builds a validated [`PluginManifest`] for a compiled-in [`GaryPlugin`].
pub fn manifest_for<P: GaryPlugin>() -> Result<PluginManifest, ManifestError> {
    let id = PluginId::parse(P::ID).map_err(|_| ManifestError::InvalidId(P::ID.to_owned()))?;
    let mut kinds = BTreeSet::new();
    let mut surfaces: BTreeMap<PluginKind, BTreeSet<SurfaceName>> = BTreeMap::new();

    for &surface in P::PRESENCE.surfaces() {
        match surface {
            Surface::MenuBarItem => {
                kinds.insert(PluginKind::BarWidget);
            }
            Surface::Panel => {
                kinds.insert(PluginKind::Panel);
                surfaces
                    .entry(PluginKind::Panel)
                    .or_default()
                    .insert(SurfaceName::main());
            }
            Surface::Osd => {
                kinds.insert(PluginKind::Overlay);
                if let Ok(name) = SurfaceName::parse(surface.as_str()) {
                    surfaces
                        .entry(PluginKind::Overlay)
                        .or_default()
                        .insert(name);
                }
            }
        }
    }

    let mut uses: BTreeMap<PluginKind, BTreeSet<CapabilityName>> = BTreeMap::new();
    let mut subscribes: BTreeMap<PluginKind, BTreeSet<Topic>> = BTreeMap::new();
    if !P::CAPABILITIES.is_empty() {
        let cap_set: BTreeSet<CapabilityName> = P::CAPABILITIES.iter().copied().collect();
        for &kind in &kinds {
            uses.insert(kind, cap_set.clone());
        }
    }
    if !P::SUBSCRIBES.is_empty() {
        let topic_set: BTreeSet<Topic> = P::SUBSCRIBES
            .iter()
            .copied()
            .map(Topic::Capability)
            .collect();
        for &kind in &kinds {
            subscribes.insert(kind, topic_set.clone());
        }
    }
    let mediakeys: BTreeSet<MediaKey> = P::MEDIA_KEYS.iter().copied().collect();
    PluginManifest::builtin(id, P::NAME, kinds, uses, subscribes, surfaces, mediakeys)
}

/// Object-safe runtime slot hosted by `gary-shell`.
pub trait DynPluginSlot {
    /// Returns the plugin's stable identifier.
    fn plugin_id(&self) -> &'static str;

    /// Takes boot effects emitted by `GaryPlugin::init` if created via [`Runtime::new_slot`].
    fn take_initial_effects(&mut self) -> Vec<HostEffect>;

    /// Delivers a topic payload update.
    fn dispatch_topic(&mut self, payload: TopicPayload) -> Result<Vec<HostEffect>, RuntimeError>;

    /// Delivers a UI event resolved against the last render of each surface.
    fn dispatch_ui_event(&mut self, ev: UiEvent) -> Result<Vec<HostEffect>, RuntimeError>;

    /// Delivers an intercepted hardware media key event.
    fn dispatch_media_key(&mut self, ev: MediaKeyEvent) -> Result<Vec<HostEffect>, RuntimeError>;

    /// Delivers a surface visibility event.
    fn dispatch_surface(&mut self, ev: SurfaceEvent) -> Result<Vec<HostEffect>, RuntimeError>;

    /// Delivers a host timer token expiry; stale tokens are silently ignored.
    fn dispatch_timer(&mut self, token: u64) -> Result<Vec<HostEffect>, RuntimeError>;

    /// Delivers a correlated asynchronous effect completion.
    fn dispatch_async(
        &mut self,
        id: RequestId,
        result: Result<AsyncResult, String>,
    ) -> Result<Vec<HostEffect>, RuntimeError>;

    /// Renders a declared `surface` and validates the resulting [`UiTree`].
    fn render(&mut self, surface: Surface) -> Result<Option<UiTree>, RuntimeError>;

    /// Verifies runtime timer-map and plugin state invariants.
    fn check_invariants(&self) -> Result<(), InvariantViolation>;
}

/// Invariant-checked state-machine runtime driving a compiled-in [`GaryPlugin`].
pub struct Runtime<P: GaryPlugin> {
    state: P::State,
    topics: Topics,
    actions_by_surface: BTreeMap<Surface, ActionMap<P::Event>>,
    active_timers: BTreeMap<P::Timer, u64>,
    token_to_timer: BTreeMap<u64, P::Timer>,
    next_timer_token: u64,
    pending_initial_effects: Vec<HostEffect>,
}

impl<P: GaryPlugin> Runtime<P> {
    /// Initializes `P`, checks boot invariants, validates boot effects, and returns both runtime
    /// and translated [`HostEffect`]s.
    pub fn new() -> Result<(Self, Vec<HostEffect>), RuntimeError> {
        let (state, raw_effects) = P::init();
        P::check_invariants(&state).map_err(RuntimeError::Invariant)?;
        validate_effects::<P>(&raw_effects)?;
        let mut rt = Self {
            state,
            topics: Topics::default(),
            actions_by_surface: BTreeMap::new(),
            active_timers: BTreeMap::new(),
            token_to_timer: BTreeMap::new(),
            next_timer_token: 1,
            pending_initial_effects: Vec::new(),
        };
        let host_effects = rt.translate_effects(raw_effects)?;
        Ok((rt, host_effects))
    }

    /// Initializes `P` with boot effects buffered for [`DynPluginSlot::take_initial_effects`].
    pub fn new_slot() -> Result<Self, RuntimeError> {
        let (mut rt, initial) = Self::new()?;
        rt.pending_initial_effects = initial;
        Ok(rt)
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

    /// Returns the currently active `(timer_key, host_token)` pairs.
    #[must_use]
    pub const fn active_timers(&self) -> &BTreeMap<P::Timer, u64> {
        &self.active_timers
    }

    /// Verifies bidirectional timer maps and plugin state invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if self.active_timers.len() != self.token_to_timer.len() {
            return Err(InvariantViolation::new(
                "Runtime",
                format!(
                    "timer map len mismatch: {} != {}",
                    self.active_timers.len(),
                    self.token_to_timer.len()
                ),
            ));
        }
        for (&key, &token) in &self.active_timers {
            if token == 0 || token >= self.next_timer_token {
                return Err(InvariantViolation::new(
                    "Runtime",
                    format!(
                        "active timer token {token} outside 1..{}",
                        self.next_timer_token
                    ),
                ));
            }
            if self.token_to_timer.get(&token) != Some(&key) {
                return Err(InvariantViolation::new(
                    "Runtime",
                    format!("timer token {token} reverse mapping mismatch"),
                ));
            }
        }
        P::check_invariants(&self.state)
    }

    /// Dispatches `input` atomically, rolling back state on invariant or effect-gate failure.
    pub fn dispatch(
        &mut self,
        input: Input<P::Event, P::Timer>,
    ) -> Result<Vec<HostEffect>, RuntimeError> {
        let next_topics = match &input {
            Input::Topic(payload) => {
                let mut t = self.topics.clone();
                t.apply(payload);
                Some(t)
            }
            Input::Action(_)
            | Input::MediaKey(_)
            | Input::Surface(_)
            | Input::TimerFired(_)
            | Input::AsyncCompleted { .. } => None,
        };
        let topics_ref = next_topics.as_ref().unwrap_or(&self.topics);
        let (next_state, raw_effects) = P::step(self.state.clone(), input, topics_ref);
        self.commit_step(next_state, raw_effects, next_topics, None)
    }

    /// Fires a host timer token, silently dropping tokens that are no longer active.
    pub fn dispatch_timer(&mut self, token: u64) -> Result<Vec<HostEffect>, RuntimeError> {
        let Some(&key) = self.token_to_timer.get(&token) else {
            return Ok(Vec::new());
        };
        let (next_state, raw_effects) =
            P::step(self.state.clone(), Input::TimerFired(key), &self.topics);
        self.commit_step(next_state, raw_effects, None, Some((key, token)))
    }

    fn commit_step(
        &mut self,
        next_state: P::State,
        raw_effects: Vec<Effect<P::Timer>>,
        next_topics: Option<Topics>,
        fired_timer: Option<(P::Timer, u64)>,
    ) -> Result<Vec<HostEffect>, RuntimeError> {
        P::check_invariants(&next_state).map_err(RuntimeError::Invariant)?;
        validate_effects::<P>(&raw_effects)?;
        let timer_sets = raw_effects
            .iter()
            .filter(|e| matches!(e, Effect::TimerSet { .. }))
            .count();
        self.ensure_timer_capacity(timer_sets)?;

        if let Some((key, token)) = fired_timer {
            self.token_to_timer.remove(&token);
            if self.active_timers.get(&key) == Some(&token) {
                self.active_timers.remove(&key);
            }
        }
        let host_effects = self.translate_effects(raw_effects)?;
        if let Some(t) = next_topics {
            self.topics = t;
        }
        self.state = next_state;
        Ok(host_effects)
    }

    /// Resolves `ev` against the latest rendered surface actions and dispatches the result.
    pub fn dispatch_ui_event(&mut self, ev: UiEvent) -> Result<Vec<HostEffect>, RuntimeError> {
        let resolved = self
            .actions_by_surface
            .values()
            .find_map(|map| map.resolve(ev));
        match resolved {
            Some(action) => self.dispatch(Input::Action(action)),
            None => Ok(Vec::new()),
        }
    }

    /// Renders `surface` after checking declaration and validates the emitted [`UiTree`].
    pub fn render(&mut self, surface: Surface) -> Result<Option<UiTree>, RuntimeError> {
        if !P::PRESENCE.surfaces().contains(&surface) {
            return Err(RuntimeError::UndeclaredSurface(surface));
        }
        let mut ui = Ui::for_surface(surface);
        P::render(&self.state, surface, &self.topics, &mut ui);
        let (maybe_tree, action_map) = ui.finish().map_err(RuntimeError::InvalidUiTree)?;
        if let Some(ref tree) = maybe_tree {
            tree.validate().map_err(RuntimeError::InvalidUiTree)?;
        }
        self.actions_by_surface.insert(surface, action_map);
        Ok(maybe_tree)
    }

    /// Returns representative [`UiEvent`]s registered during the last render of `surface`.
    #[must_use]
    pub fn registered_ui_events(&self, surface: Surface) -> Vec<UiEvent> {
        self.actions_by_surface
            .get(&surface)
            .map(ActionMap::registered_events)
            .unwrap_or_default()
    }

    fn ensure_timer_capacity(&self, count: usize) -> Result<(), RuntimeError> {
        let needed = u64::try_from(count).map_err(|_| RuntimeError::TimerTokenExhausted)?;
        let _ = self
            .next_timer_token
            .checked_add(needed)
            .ok_or(RuntimeError::TimerTokenExhausted)?;
        Ok(())
    }

    fn alloc_timer_token(&mut self) -> Result<u64, RuntimeError> {
        let token = self.next_timer_token;
        self.next_timer_token = token
            .checked_add(1)
            .ok_or(RuntimeError::TimerTokenExhausted)?;
        Ok(token)
    }

    fn translate_effects(
        &mut self,
        effects: Vec<Effect<P::Timer>>,
    ) -> Result<Vec<HostEffect>, RuntimeError> {
        let mut out = Vec::with_capacity(effects.len());
        for effect in effects {
            match effect {
                Effect::SurfaceSummon(s) => out.push(HostEffect::SurfaceSummon(s)),
                Effect::SurfaceHide(s) => out.push(HostEffect::SurfaceHide(s)),
                Effect::SurfaceToggle(s) => out.push(HostEffect::SurfaceToggle(s)),
                Effect::TimerSet { key, delay } => {
                    if let Some(old_token) = self.active_timers.remove(&key) {
                        self.token_to_timer.remove(&old_token);
                        out.push(HostEffect::TimerCancel(old_token));
                    }
                    let token = self.alloc_timer_token()?;
                    self.active_timers.insert(key, token);
                    self.token_to_timer.insert(token, key);
                    out.push(HostEffect::TimerSet { token, delay });
                }
                Effect::TimerCancel(key) => {
                    if let Some(old_token) = self.active_timers.remove(&key) {
                        self.token_to_timer.remove(&old_token);
                        out.push(HostEffect::TimerCancel(old_token));
                    }
                }
                Effect::AudioSetVolume { volume, scope } => {
                    out.push(HostEffect::AudioSetVolume { volume, scope });
                }
                Effect::AudioSetMuted { muted, scope } => {
                    out.push(HostEffect::AudioSetMuted { muted, scope });
                }
                Effect::AudioSetDefaultDevice { id, scope } => {
                    out.push(HostEffect::AudioSetDefaultDevice { id, scope });
                }
                Effect::AudioLoadAirplay(id) => out.push(HostEffect::AudioLoadAirplay(id)),
                Effect::AudioSelectAirplay { id, name } => {
                    out.push(HostEffect::AudioSelectAirplay { id, name });
                }
                Effect::BrightnessSet { level, display } => {
                    out.push(HostEffect::BrightnessSet { level, display });
                }
                Effect::BluetoothSetPower(b) => out.push(HostEffect::BluetoothSetPower(b)),
                Effect::BluetoothDiscover(b) => out.push(HostEffect::BluetoothDiscover(b)),
                Effect::BluetoothConnect { id, address } => {
                    out.push(HostEffect::BluetoothConnect { id, address });
                }
                Effect::BluetoothDisconnect { id, address } => {
                    out.push(HostEffect::BluetoothDisconnect { id, address });
                }
                Effect::BluetoothPair { id, address } => {
                    out.push(HostEffect::BluetoothPair { id, address });
                }
                Effect::BluetoothRequestAccess => out.push(HostEffect::BluetoothRequestAccess),
                Effect::NowPlayingControl(c) => out.push(HostEffect::NowPlayingControl(c)),
                Effect::NowPlayingSeek(s) => out.push(HostEffect::NowPlayingSeek(s)),
                Effect::WifiSetPower(b) => out.push(HostEffect::WifiSetPower(b)),
                Effect::WifiScan(id) => out.push(HostEffect::WifiScan(id)),
                Effect::WifiJoin { id, ssid, password } => {
                    out.push(HostEffect::WifiJoin { id, ssid, password });
                }
                Effect::WifiForget { id, ssid } => out.push(HostEffect::WifiForget { id, ssid }),
                Effect::WifiRequestLocation => out.push(HostEffect::WifiRequestLocation),
                Effect::PowerSetAwake(m) => out.push(HostEffect::PowerSetAwake(m)),
                Effect::PowerExecute(action) => {
                    out.push(HostEffect::PowerExecute(action));
                }
                Effect::LogInfo(m) => out.push(HostEffect::LogInfo(m)),
                Effect::LogWarn(m) => out.push(HostEffect::LogWarn(m)),
                Effect::LogError(m) => out.push(HostEffect::LogError(m)),
                Effect::ReloadConfig => out.push(HostEffect::ReloadConfig),
            }
        }
        Ok(out)
    }
}

fn validate_effects<P: GaryPlugin>(effects: &[Effect<P::Timer>]) -> Result<(), RuntimeError> {
    for effect in effects {
        if let Some(cap) = effect.required_capability()
            && !P::CAPABILITIES.contains(&cap)
        {
            return Err(RuntimeError::UndeclaredCapability(cap));
        }
        if let Some(surface) = effect.target_surface()
            && !P::PRESENCE.surfaces().contains(&surface)
        {
            return Err(RuntimeError::UndeclaredSurface(surface));
        }
    }
    Ok(())
}

impl<P: GaryPlugin> DynPluginSlot for Runtime<P> {
    fn plugin_id(&self) -> &'static str {
        P::ID
    }

    fn take_initial_effects(&mut self) -> Vec<HostEffect> {
        std::mem::take(&mut self.pending_initial_effects)
    }

    fn dispatch_topic(&mut self, payload: TopicPayload) -> Result<Vec<HostEffect>, RuntimeError> {
        self.dispatch(Input::Topic(payload))
    }

    fn dispatch_ui_event(&mut self, ev: UiEvent) -> Result<Vec<HostEffect>, RuntimeError> {
        Self::dispatch_ui_event(self, ev)
    }

    fn dispatch_media_key(&mut self, ev: MediaKeyEvent) -> Result<Vec<HostEffect>, RuntimeError> {
        self.dispatch(Input::MediaKey(ev))
    }

    fn dispatch_surface(&mut self, ev: SurfaceEvent) -> Result<Vec<HostEffect>, RuntimeError> {
        self.dispatch(Input::Surface(ev))
    }

    fn dispatch_timer(&mut self, token: u64) -> Result<Vec<HostEffect>, RuntimeError> {
        Self::dispatch_timer(self, token)
    }

    fn dispatch_async(
        &mut self,
        id: RequestId,
        result: Result<AsyncResult, String>,
    ) -> Result<Vec<HostEffect>, RuntimeError> {
        self.dispatch(Input::AsyncCompleted { id, result })
    }

    fn render(&mut self, surface: Surface) -> Result<Option<UiTree>, RuntimeError> {
        Self::render(self, surface)
    }

    fn check_invariants(&self) -> Result<(), InvariantViolation> {
        Self::check_invariants(self)
    }
}
