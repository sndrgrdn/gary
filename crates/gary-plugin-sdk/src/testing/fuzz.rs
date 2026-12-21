//! Deterministic invariant, UI-contract, and replay-determinism fuzzer with shrinking.

use std::fmt;
use std::num::NonZeroU64;

use crate::domain::{
    AirplayTarget, AudioSnapshot, AwakeMode, BatteryCell, BatterySnapshot, BluetoothDevice,
    BluetoothNearby, BluetoothPermission, BluetoothPowered, BluetoothRadioState, BluetoothSnapshot,
    BrightnessSnapshot, ClockSnapshot, DeviceKind, DeviceState, DeviceSummary, DisplayLevel,
    FocusMode, FocusSnapshot, Level, LocationPermission, MediaKey, MediaKeyEvent, Modifiers,
    NonNegF64, NowPlayingTrack, Percent, PowerSource, SurfaceEvent, TimerToken, TopicUpdate,
    Transport, WifiConnection, WifiNetwork, WifiRadioState, WifiSnapshot,
};
use crate::effects::Effect;
use crate::plugin::{GaryPlugin, Input};
use crate::testing::Harness;
use crate::ui::{DragPhase, UiEvent, UiTree};

/// Configuration for [`fuzz_plugin`].
#[derive(Clone, Debug)]
pub struct FuzzConfig {
    pub seed: u64,
    pub runs: usize,
    pub max_steps: usize,
    pub surfaces: &'static [&'static str],
}

/// One deterministic step generated or replayed by [`fuzz_plugin`].
#[derive(Clone, Debug)]
pub enum FuzzStep {
    Topic(TopicUpdate),
    MediaKey(MediaKeyEvent),
    Surface(SurfaceEvent),
    FireActiveTimer(usize),
    FireTimer(TimerToken),
    FailNextEffect(String),
    UiAction {
        surface: String,
        index: usize,
        option_index: u32,
        scalar: f32,
        flag: bool,
        phase: DragPhase,
    },
}

/// Summary of a passing [`fuzz_plugin`] run.
#[derive(Clone, Debug)]
pub struct FuzzReport {
    pub runs: usize,
    pub total_steps: usize,
}

/// Shrunk counterexample returned when [`fuzz_plugin`] detects a violation.
#[derive(Clone, Debug)]
pub struct FuzzFailure {
    pub seed: u64,
    pub original_len: usize,
    pub minimized_trace: Vec<FuzzStep>,
    pub error: String,
}

impl fmt::Display for FuzzFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "fuzz failure (seed={}, shrunk {} -> {} steps): {}",
            self.seed,
            self.original_len,
            self.minimized_trace.len(),
            self.error
        )?;
        for (i, step) in self.minimized_trace.iter().enumerate() {
            writeln!(f, "  [{i}] {step:?}")?;
        }
        Ok(())
    }
}

const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

struct XorShift64(u64);

impl XorShift64 {
    const fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        (self.next_u64() as usize) % bound
    }

    fn next_bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }

    fn next_unit_f32(&mut self) -> f32 {
        let raw = (self.next_u64() % 101) as f32;
        raw / 100.0
    }
}

fn sample_audio_devices() -> Vec<DeviceSummary> {
    vec![
        DeviceSummary {
            id: "builtin-out".to_owned(),
            name: "MacBook Pro Speakers".to_owned(),
            transport: Transport::BuiltIn,
            kind: DeviceKind::Speaker,
            output: true,
            input: false,
        },
        DeviceSummary {
            id: "airpods".to_owned(),
            name: "AirPods Pro".to_owned(),
            transport: Transport::Bluetooth,
            kind: DeviceKind::Headphones,
            output: true,
            input: false,
        },
        DeviceSummary {
            id: "builtin-mic".to_owned(),
            name: "MacBook Pro Microphone".to_owned(),
            transport: Transport::BuiltIn,
            kind: DeviceKind::Microphone,
            output: false,
            input: true,
        },
    ]
}

fn sample_audio_input() -> DeviceState {
    DeviceState {
        id: "builtin-mic".to_owned(),
        name: "MacBook Pro Microphone".to_owned(),
        transport: Transport::BuiltIn,
        kind: DeviceKind::Microphone,
        level: Level::Active(Percent::clamped(0.6)),
    }
}

fn gen_brightness(rng: &mut XorShift64) -> BrightnessSnapshot {
    let displays = match rng.next_usize(4) {
        0 => Vec::new(),
        1 => vec![DisplayLevel {
            id: "builtin-display".to_owned(),
            builtin: true,
            brightness: rng
                .next_bool()
                .then(|| Percent::clamped(rng.next_unit_f32())),
            control: Some("displayservices".to_owned()),
        }],
        2 => vec![
            DisplayLevel {
                id: "builtin-display".to_owned(),
                builtin: true,
                brightness: None,
                control: None,
            },
            DisplayLevel {
                id: "ext-1".to_owned(),
                builtin: false,
                brightness: Some(Percent::clamped(rng.next_unit_f32())),
                control: Some("ddc".to_owned()),
            },
        ],
        _ => vec![
            DisplayLevel {
                id: "builtin-display".to_owned(),
                builtin: true,
                brightness: Some(Percent::clamped(rng.next_unit_f32())),
                control: Some("displayservices".to_owned()),
            },
            DisplayLevel {
                id: "ext-1".to_owned(),
                builtin: false,
                brightness: Some(Percent::clamped(rng.next_unit_f32())),
                control: Some("ddc".to_owned()),
            },
        ],
    };
    BrightnessSnapshot { displays }
}

fn gen_bluetooth(rng: &mut XorShift64) -> BluetoothSnapshot {
    let permission = match rng.next_usize(4) {
        0 => BluetoothPermission::Unknown,
        1 => BluetoothPermission::Denied,
        2 => BluetoothPermission::Restricted,
        _ => BluetoothPermission::Allowed,
    };
    let radio = match rng.next_usize(4) {
        0 => BluetoothRadioState::Unavailable,
        1 => BluetoothRadioState::Off,
        2 => BluetoothRadioState::On(BluetoothPowered::default()),
        _ => BluetoothRadioState::On(BluetoothPowered {
            devices: vec![BluetoothDevice {
                address: "aa:bb:cc:dd:ee:01".to_owned(),
                name: rng.next_bool().then(|| "AirPods Pro".to_owned()),
                connected: rng.next_bool(),
                battery: rng.next_bool().then_some((rng.next_u64() % 101) as u8),
            }],
            nearby: if rng.next_bool() {
                vec![BluetoothNearby {
                    address: "aa:bb:cc:dd:ee:02".to_owned(),
                    name: rng.next_bool().then(|| "Keyboard".to_owned()),
                }]
            } else {
                Vec::new()
            },
        }),
    };
    BluetoothSnapshot { radio, permission }
}

fn gen_now_playing(rng: &mut XorShift64) -> Option<NowPlayingTrack> {
    if rng.next_usize(4) == 0 {
        return None;
    }
    let title = match rng.next_usize(4) {
        0 => String::new(),
        1 => "   ".to_owned(),
        2 => "Track".to_owned(),
        _ => "A Very Long Track Name That Truncates".to_owned(),
    };
    let duration_secs = match rng.next_usize(4) {
        0 => None,
        1 => Some(NonNegF64::ZERO),
        2 => Some(NonNegF64::clamped(240.0)),
        _ => Some(NonNegF64::clamped(7_200.0)),
    };
    let elapsed_secs = match rng.next_usize(4) {
        0 => None,
        1 => Some(NonNegF64::ZERO),
        2 => Some(NonNegF64::clamped((rng.next_u64() % 240) as f64)),
        _ => Some(NonNegF64::clamped(300.0)),
    };
    Some(NowPlayingTrack {
        title,
        artist: rng.next_bool().then(|| "Artist".to_owned()),
        album: rng.next_bool().then(|| "Album".to_owned()),
        playing: rng.next_bool(),
        elapsed_secs,
        duration_secs,
        has_artwork: rng.next_bool(),
    })
}

fn gen_wifi_scan(rng: &mut XorShift64) -> Result<Vec<WifiNetwork>, String> {
    match rng.next_usize(3) {
        0 => Err("scan failed".to_owned()),
        1 => Ok(Vec::new()),
        _ => Ok(vec![
            WifiNetwork {
                ssid: "Studio".to_owned(),
                bssid: Some("aa:bb:cc:dd:ee:ff".to_owned()),
                rssi_dbm: -50,
                noise_dbm: -90,
                channel: Some(36),
                secure: true,
                known: true,
            },
            WifiNetwork {
                ssid: "   ".to_owned(),
                bssid: None,
                rssi_dbm: -80,
                noise_dbm: -95,
                channel: None,
                secure: false,
                known: false,
            },
        ]),
    }
}

fn gen_airplay_targets(rng: &mut XorShift64) -> Result<Vec<AirplayTarget>, String> {
    match rng.next_usize(3) {
        0 => Err("airplay scan failed".to_owned()),
        1 => Ok(Vec::new()),
        _ => Ok(vec![
            AirplayTarget {
                name: "Living Room".to_owned(),
                selected: rng.next_bool(),
            },
            AirplayTarget {
                name: "Kitchen".to_owned(),
                selected: false,
            },
        ]),
    }
}

fn gen_scalar(rng: &mut XorShift64) -> f32 {
    match rng.next_usize(12) {
        0 => f32::NAN,
        1 => f32::INFINITY,
        2 => f32::NEG_INFINITY,
        3 => -0.0,
        4 => 0.0,
        5 => -0.001,
        6 => 0.001,
        7 => -1.0,
        8 => 1.0,
        9 => -10.0,
        10 => 10.0,
        _ => rng.next_unit_f32(),
    }
}

fn generate_step(rng: &mut XorShift64, surfaces: &[&'static str]) -> FuzzStep {
    match rng.next_usize(19) {
        0 => {
            let level = match rng.next_usize(3) {
                0 => Level::Unavailable,
                1 => Level::Muted(Percent::clamped(rng.next_unit_f32())),
                _ => Level::Active(Percent::clamped(rng.next_unit_f32())),
            };
            let output = rng.next_bool().then(|| DeviceState {
                id: if rng.next_bool() {
                    "builtin-out".to_owned()
                } else {
                    "airpods".to_owned()
                },
                name: "Speaker".to_owned(),
                transport: if rng.next_bool() {
                    Transport::BuiltIn
                } else {
                    Transport::Bluetooth
                },
                kind: if rng.next_bool() {
                    DeviceKind::Speaker
                } else {
                    DeviceKind::Headphones
                },
                level,
            });
            FuzzStep::Topic(TopicUpdate::Audio(AudioSnapshot {
                devices: if output.is_some() {
                    sample_audio_devices()
                } else {
                    Vec::new()
                },
                output,
                input: rng.next_bool().then(sample_audio_input),
            }))
        }
        1 => FuzzStep::Topic(TopicUpdate::Brightness(gen_brightness(rng))),
        2 => {
            let hour = (rng.next_u64() % 24) as i64;
            let minute = (rng.next_u64() % 60) as i64;
            let second = (rng.next_u64() % 60) as i64;
            let formatted = format!("{hour:02}:{minute:02}");
            FuzzStep::Topic(TopicUpdate::Clock(ClockSnapshot {
                unix: 1_700_000_000 + (rng.next_u64() % 10_000) as i64,
                hour,
                minute,
                second,
                text: formatted.clone(),
                formatted,
            }))
        }
        3 => FuzzStep::Topic(TopicUpdate::Bluetooth(gen_bluetooth(rng))),
        4 => {
            let snap = if rng.next_bool() {
                BatterySnapshot::Present(BatteryCell {
                    percent: Percent::clamped(rng.next_unit_f32()),
                    source: if rng.next_bool() {
                        PowerSource::Ac
                    } else {
                        PowerSource::Battery
                    },
                    charging: rng.next_bool(),
                })
            } else {
                BatterySnapshot::Absent
            };
            FuzzStep::Topic(TopicUpdate::Battery(snap))
        }
        5 => {
            let snap = match rng.next_usize(3) {
                0 => FocusSnapshot::Unavailable,
                1 => FocusSnapshot::Available(FocusMode::Inactive),
                _ => FocusSnapshot::Available(FocusMode::Active("Do Not Disturb".to_owned())),
            };
            FuzzStep::Topic(TopicUpdate::Focus(snap))
        }
        6 => FuzzStep::Topic(TopicUpdate::NowPlaying(gen_now_playing(rng))),
        7 => {
            let radio = match rng.next_usize(4) {
                0 => WifiRadioState::Unavailable,
                1 => WifiRadioState::Off,
                2 => WifiRadioState::Disconnected,
                _ => WifiRadioState::Connected(WifiConnection {
                    ssid: rng.next_bool().then(|| "Home".to_owned()),
                    rssi_dbm: rng.next_bool().then_some(-55),
                    transmit_rate_mbps: match rng.next_usize(3) {
                        0 => None,
                        1 => Some(NonNegF64::ZERO),
                        _ => Some(NonNegF64::clamped(866.0)),
                    },
                }),
            };
            let location = match rng.next_usize(4) {
                0 => LocationPermission::NotDetermined,
                1 => LocationPermission::Denied,
                2 => LocationPermission::Restricted,
                _ => LocationPermission::Allowed,
            };
            FuzzStep::Topic(TopicUpdate::Wifi(WifiSnapshot {
                radio,
                location,
                interface_name: Some("en0".to_owned()),
            }))
        }
        8 => FuzzStep::Topic(TopicUpdate::WifiScan(gen_wifi_scan(rng))),
        9 => FuzzStep::Topic(TopicUpdate::AirplayTargets(gen_airplay_targets(rng))),
        10 => {
            let mode = match rng.next_usize(3) {
                0 => AwakeMode::Off,
                1 => AwakeMode::System,
                _ => AwakeMode::Display,
            };
            FuzzStep::Topic(TopicUpdate::PowerAwake(mode))
        }
        11 => {
            let key = match rng.next_usize(5) {
                0 => MediaKey::VolumeUp,
                1 => MediaKey::VolumeDown,
                2 => MediaKey::Mute,
                3 => MediaKey::BrightnessUp,
                _ => MediaKey::BrightnessDown,
            };
            FuzzStep::MediaKey(MediaKeyEvent {
                key,
                down: rng.next_usize(4) != 0,
                modifiers: Modifiers {
                    shift: rng.next_bool(),
                    control: rng.next_bool(),
                    option: rng.next_bool(),
                    command: rng.next_bool(),
                },
            })
        }
        12 => {
            let surface = surfaces
                .get(rng.next_usize(surfaces.len()))
                .copied()
                .unwrap_or("main");
            if rng.next_bool() {
                FuzzStep::Surface(SurfaceEvent::Opened(surface.to_owned()))
            } else {
                FuzzStep::Surface(SurfaceEvent::Closed(surface.to_owned()))
            }
        }
        13 => FuzzStep::FireActiveTimer(rng.next_usize(4)),
        14 => {
            let raw = 1 + (rng.next_u64() % 8);
            let tok = TimerToken::new(raw).unwrap_or(TimerToken::from_non_zero(NonZeroU64::MIN));
            FuzzStep::FireTimer(tok)
        }
        15 => FuzzStep::FailNextEffect("simulated hardware error".to_owned()),
        _ => {
            let surface = surfaces
                .get(rng.next_usize(surfaces.len()))
                .copied()
                .unwrap_or("bar");
            FuzzStep::UiAction {
                surface: surface.to_owned(),
                index: rng.next_usize(8),
                option_index: (rng.next_u64() % 6) as u32,
                scalar: gen_scalar(rng),
                flag: rng.next_bool(),
                phase: match rng.next_usize(4) {
                    0 => DragPhase::Start,
                    1 => DragPhase::Move,
                    2 => DragPhase::Commit,
                    _ => DragPhase::Cancel,
                },
            }
        }
    }
}

type ReplayTranscript<S> = (S, Vec<Effect>, Vec<Vec<Option<UiTree>>>);

fn render_all<P: GaryPlugin>(
    h: &mut Harness<P>,
    surfaces: &[&'static str],
) -> Result<Vec<Option<UiTree>>, String> {
    let mut frame = Vec::with_capacity(surfaces.len());
    for surface in surfaces {
        let tree = h.try_render(surface).map_err(|e| e.to_string())?;
        frame.push(tree);
    }
    Ok(frame)
}

fn replay_trace<P: GaryPlugin>(
    trace: &[FuzzStep],
    surfaces: &[&'static str],
) -> Result<ReplayTranscript<P::State>, String> {
    let mut h = Harness::<P>::new();
    h.check_invariants().map_err(|e| e.to_string())?;

    let mut frames = Vec::with_capacity(trace.len().saturating_add(1));
    frames.push(render_all(&mut h, surfaces)?);
    h.check_invariants().map_err(|e| e.to_string())?;

    for step in trace {
        match step {
            FuzzStep::Topic(update) => {
                h.try_send(Input::Topic(update.clone()))
                    .map_err(|e| e.to_string())?;
            }
            FuzzStep::MediaKey(ev) => {
                h.try_send(Input::MediaKey(*ev))
                    .map_err(|e| e.to_string())?;
            }
            FuzzStep::Surface(ev) => {
                h.try_send(Input::Surface(ev.clone()))
                    .map_err(|e| e.to_string())?;
            }
            FuzzStep::FireActiveTimer(slot) => {
                let len = h.host.active_timers.len();
                if let Some(tok) = (len > 0)
                    .then(|| h.host.active_timers.iter().nth(*slot % len).copied())
                    .flatten()
                {
                    h.try_send(Input::TimerFired(tok))
                        .map_err(|e| e.to_string())?;
                }
            }
            FuzzStep::FireTimer(tok) => {
                h.try_send(Input::TimerFired(*tok))
                    .map_err(|e| e.to_string())?;
            }
            FuzzStep::FailNextEffect(msg) => {
                h.fail_next_effect(msg.clone());
            }
            FuzzStep::UiAction {
                surface,
                index,
                option_index,
                scalar,
                flag,
                phase,
            } => {
                let events = h.registered_ui_events(surface);
                if !events.is_empty()
                    && let Some(ev) = events.get(*index % events.len()).copied()
                {
                    let parameterized = match ev {
                        UiEvent::Press(id) => UiEvent::Press(id),
                        UiEvent::MiddlePress(id) => UiEvent::MiddlePress(id),
                        UiEvent::Scroll { action, .. } => UiEvent::Scroll {
                            action,
                            dy: *scalar,
                        },
                        UiEvent::Toggle { action, .. } => UiEvent::Toggle {
                            action,
                            checked: *flag,
                        },
                        UiEvent::Change { action, .. } => UiEvent::Change {
                            action,
                            value: Percent::clamped(*scalar),
                            phase: *phase,
                        },
                        UiEvent::Select { action, .. } => UiEvent::Select {
                            action,
                            index: *option_index,
                        },
                    };
                    h.try_dispatch_ui(parameterized)
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        frames.push(render_all(&mut h, surfaces)?);
        h.check_invariants().map_err(|e| e.to_string())?;
    }
    Ok((h.state().clone(), h.host.recorded_effects, frames))
}

/// Replays `trace` twice and verifies invariants, UI validity, and determinism.
pub(crate) fn check_trace<P: GaryPlugin>(
    trace: &[FuzzStep],
    surfaces: &[&'static str],
) -> Result<(), String> {
    let first = replay_trace::<P>(trace, surfaces)?;
    let second = replay_trace::<P>(trace, surfaces)?;
    if first != second {
        return Err(
            "nondeterministic state, effects, or UI tree on identical trace replay".to_owned(),
        );
    }
    Ok(())
}

fn shrink_trace<P: GaryPlugin>(
    initial: Vec<FuzzStep>,
    initial_err: String,
    surfaces: &[&'static str],
) -> (Vec<FuzzStep>, String) {
    let mut best = initial;
    let mut last_err = initial_err;

    let mut chunk = best.len() / 2;
    while chunk >= 1 {
        let mut idx = 0usize;
        while idx + chunk <= best.len() && best.len() > chunk {
            let mut candidate = Vec::with_capacity(best.len() - chunk);
            if let Some(head) = best.get(..idx) {
                candidate.extend_from_slice(head);
            }
            if let Some(tail) = best.get(idx + chunk..) {
                candidate.extend_from_slice(tail);
            }
            if let Err(err) = check_trace::<P>(&candidate, surfaces) {
                best = candidate;
                last_err = err;
            } else {
                idx = idx.saturating_add(chunk);
            }
        }
        chunk /= 2;
    }

    let mut changed = true;
    while changed {
        changed = false;
        let mut idx = 0usize;
        while idx < best.len() {
            let mut candidate = best.clone();
            candidate.remove(idx);
            if let Err(err) = check_trace::<P>(&candidate, surfaces) {
                best = candidate;
                last_err = err;
                changed = true;
            } else {
                idx = idx.saturating_add(1);
            }
        }
    }

    (best, last_err)
}

/// Runs randomized input traces against `P`, checking invariants, UI validity, and determinism.
pub fn fuzz_plugin<P: GaryPlugin>(cfg: FuzzConfig) -> Result<FuzzReport, FuzzFailure> {
    let mut total_steps = 0usize;

    for run in 0..cfg.runs {
        let run_seed = splitmix64(cfg.seed.wrapping_add(run as u64));
        let mut run_rng = XorShift64::new(run_seed);
        let len = 1 + run_rng.next_usize(cfg.max_steps.max(1));
        let mut trace = Vec::with_capacity(len);
        for _ in 0..len {
            trace.push(generate_step(&mut run_rng, cfg.surfaces));
        }
        total_steps = total_steps.saturating_add(len);

        if let Err(initial_err) = check_trace::<P>(&trace, cfg.surfaces) {
            let original_len = trace.len();
            let (minimized_trace, error) = shrink_trace::<P>(trace, initial_err, cfg.surfaces);
            return Err(FuzzFailure {
                seed: run_seed,
                original_len,
                minimized_trace,
                error,
            });
        }
    }

    Ok(FuzzReport {
        runs: cfg.runs,
        total_steps,
    })
}
