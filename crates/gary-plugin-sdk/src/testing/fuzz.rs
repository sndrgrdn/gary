//! Deterministic invariant, UI-contract, and replay-determinism fuzzer with shrinking.

use std::fmt;

use crate::domain::{
    AudioSnapshot, AwakeMode, BatteryCell, BatterySnapshot, BluetoothDevice, BluetoothNearby,
    BluetoothSnapshot, BrightnessSnapshot, ClockSnapshot, DeviceKind, DeviceState, DisplayLevel,
    FocusMode, FocusSnapshot, Level, LocationPermission, MediaKey, MediaKeyEvent, Modifiers,
    NowPlayingTrack, Percent, PowerSource, SurfaceEvent, TopicUpdate, Transport, WifiConnection,
    WifiRadioState, WifiSnapshot,
};
use crate::plugin::{GaryPlugin, Input};
use crate::testing::{Harness, MockHost};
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
    FireTimer(u64),
    FailNextEffect(String),
    UiAction {
        surface: String,
        index: usize,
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

fn generate_step(rng: &mut XorShift64, surfaces: &[&'static str]) -> FuzzStep {
    match rng.next_usize(16) {
        0 => {
            let level = match rng.next_usize(3) {
                0 => Level::Unavailable,
                1 => Level::Muted(Percent::clamped(rng.next_unit_f32())),
                _ => Level::Active(Percent::clamped(rng.next_unit_f32())),
            };
            let output = if rng.next_bool() {
                Some(DeviceState {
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
                })
            } else {
                None
            };
            let sample = MockHost::new().audio;
            FuzzStep::Topic(TopicUpdate::Audio(AudioSnapshot {
                devices: if output.is_some() {
                    sample.devices
                } else {
                    Vec::new()
                },
                output,
                input: sample.input,
            }))
        }
        1 => FuzzStep::Topic(TopicUpdate::Brightness(BrightnessSnapshot {
            displays: vec![DisplayLevel {
                id: "builtin-display".to_owned(),
                builtin: true,
                brightness: if rng.next_bool() {
                    Some(Percent::clamped(rng.next_unit_f32()))
                } else {
                    None
                },
                control: Some("displayservices".to_owned()),
            }],
        })),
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
        3 => FuzzStep::Topic(TopicUpdate::Bluetooth(BluetoothSnapshot {
            available: rng.next_bool(),
            permission: if rng.next_bool() {
                "allowed".to_owned()
            } else {
                "denied".to_owned()
            },
            power: match rng.next_usize(3) {
                0 => None,
                1 => Some(false),
                _ => Some(true),
            },
            devices: vec![BluetoothDevice {
                address: "aa:bb:cc:dd:ee:01".to_owned(),
                name: Some("AirPods Pro".to_owned()),
                connected: rng.next_bool(),
                battery: rng.next_bool().then_some((rng.next_u64() % 101) as u8),
            }],
            nearby: if rng.next_bool() {
                vec![BluetoothNearby {
                    address: "aa:bb:cc:dd:ee:02".to_owned(),
                    name: Some("Keyboard".to_owned()),
                }]
            } else {
                Vec::new()
            },
        })),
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
        6 => {
            let snap = if rng.next_bool() {
                Some(NowPlayingTrack {
                    title: "Track".to_owned(),
                    artist: rng.next_bool().then(|| "Artist".to_owned()),
                    album: rng.next_bool().then(|| "Album".to_owned()),
                    playing: rng.next_bool(),
                    elapsed_secs: rng.next_bool().then_some((rng.next_u64() % 240) as f64),
                    duration_secs: rng.next_bool().then_some(240.0),
                    has_artwork: rng.next_bool(),
                })
            } else {
                None
            };
            FuzzStep::Topic(TopicUpdate::NowPlaying(snap))
        }
        7 => {
            let radio = match rng.next_usize(4) {
                0 => WifiRadioState::Unavailable,
                1 => WifiRadioState::Off,
                2 => WifiRadioState::Disconnected,
                _ => WifiRadioState::Connected(WifiConnection {
                    ssid: rng.next_bool().then(|| "Home".to_owned()),
                    rssi_dbm: rng.next_bool().then_some(-55),
                    transmit_rate_mbps: rng.next_bool().then_some(866.0),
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
        8 => {
            let mode = match rng.next_usize(3) {
                0 => AwakeMode::Off,
                1 => AwakeMode::System,
                _ => AwakeMode::Display,
            };
            FuzzStep::Topic(TopicUpdate::PowerAwake(mode))
        }
        9 => {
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
                    control: false,
                    option: rng.next_bool(),
                    command: false,
                },
            })
        }
        10 => {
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
        11 => FuzzStep::FireTimer(1 + (rng.next_u64() % 5)),
        12 => FuzzStep::FailNextEffect("simulated hardware error".to_owned()),
        _ => {
            let surface = surfaces
                .get(rng.next_usize(surfaces.len()))
                .copied()
                .unwrap_or("bar");
            FuzzStep::UiAction {
                surface: surface.to_owned(),
                index: rng.next_usize(8),
                scalar: if rng.next_bool() {
                    rng.next_unit_f32()
                } else {
                    -1.0
                },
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

fn replay_trace<P: GaryPlugin>(
    trace: &[FuzzStep],
    surfaces: &[&'static str],
) -> Result<(P::State, Vec<Option<UiTree>>), String> {
    let mut h = Harness::<P>::new();
    let mut trees = Vec::new();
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
                scalar,
                flag,
                phase,
            } => {
                let events = h.registered_ui_events(surface);
                if !events.is_empty() {
                    let chosen = events.get(*index % events.len()).copied();
                    if let Some(ev) = chosen {
                        let parameterized = match ev {
                            UiEvent::Press(id) => UiEvent::Press(id),
                            UiEvent::MiddlePress(id) => UiEvent::MiddlePress(id),
                            UiEvent::Scroll { action, .. } => UiEvent::Scroll {
                                action,
                                dy: if *scalar >= 0.0 { 1.0 } else { -1.0 },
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
                                index: u32::try_from(*index).unwrap_or(0),
                            },
                        };
                        h.try_dispatch_ui(parameterized)
                            .map_err(|e| e.to_string())?;
                    }
                }
            }
        }
        trees.clear();
        for surface in surfaces {
            let tree = h.try_render(surface).map_err(|e| e.to_string())?;
            trees.push(tree);
        }
    }
    Ok((h.state().clone(), trees))
}

fn check_trace<P: GaryPlugin>(trace: &[FuzzStep], surfaces: &[&'static str]) -> Result<(), String> {
    let first = replay_trace::<P>(trace, surfaces)?;
    let second = replay_trace::<P>(trace, surfaces)?;
    if first != second {
        return Err("nondeterministic state or UI tree on identical trace replay".to_owned());
    }
    Ok(())
}

fn shrink_trace<P: GaryPlugin>(
    initial: Vec<FuzzStep>,
    surfaces: &[&'static str],
) -> (Vec<FuzzStep>, String) {
    let mut best = initial;
    let mut last_err = check_trace::<P>(&best, surfaces).err().unwrap_or_default();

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
        let run_seed = cfg.seed.wrapping_add(run as u64);
        let mut run_rng = XorShift64::new(run_seed);
        let len = 1 + run_rng.next_usize(cfg.max_steps.max(1));
        let mut trace = Vec::with_capacity(len);
        for _ in 0..len {
            trace.push(generate_step(&mut run_rng, cfg.surfaces));
        }
        total_steps = total_steps.saturating_add(len);

        if check_trace::<P>(&trace, cfg.surfaces).is_err() {
            let original_len = trace.len();
            let (minimized_trace, error) = shrink_trace::<P>(trace, cfg.surfaces);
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
