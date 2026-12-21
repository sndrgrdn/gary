//! `tear-pbt`-powered invariant, UI-contract, and replay-determinism fuzzer.

use std::fmt;
use std::sync::Arc;

use gary_types::{
    AudioSnapshot, BatterySnapshot, BluetoothSnapshot, BrightnessDisplay, BrightnessSnapshot,
    ClockSnapshot, FocusSnapshot, MediaKey, MediaKeyEvent, Modifiers, NowPlayingSnapshot,
    TopicPayload, WifiSnapshot,
};
use tear_pbt::prelude::*;

use crate::effects::HostEffect;
use crate::plugin::{GaryPlugin, Input};
use crate::scalars::{Percent, Surface, SurfaceEvent};
use crate::testing::Harness;
use crate::ui::{DragPhase, UiEvent, UiTree};

/// Configuration for [`fuzz_plugin`].
#[derive(Clone, Copy, Debug)]
pub struct FuzzConfig {
    pub seed: u64,
    pub runs: usize,
    pub max_steps: usize,
}

impl Default for FuzzConfig {
    fn default() -> Self {
        Self {
            seed: 1,
            runs: 128,
            max_steps: 24,
        }
    }
}

/// One deterministic step replayed by [`fuzz_plugin`].
#[derive(Clone, Debug)]
pub enum FuzzStep {
    Topic(TopicPayload),
    MediaKey(MediaKeyEvent),
    Surface(SurfaceEvent),
    FireActiveTimer(usize),
    FireTimerToken(u64),
    CompleteAsync {
        index: usize,
        ok: bool,
    },
    UiAction {
        surface_index: usize,
        action_index: usize,
        option_index: u32,
        scalar: f32,
        flag: bool,
        phase: DragPhase,
    },
}

/// Summary of a passing [`fuzz_plugin`] run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzReport {
    pub seed: u64,
    pub runs: usize,
}

/// Shrunk failure report returned by [`fuzz_plugin`].
#[derive(Clone, Debug)]
pub struct FuzzFailure {
    pub seed: u64,
    pub message: String,
    pub report: String,
}

impl fmt::Display for FuzzFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "fuzz failure (seed={}): {}", self.seed, self.message)
    }
}

fn topic_gen() -> Gen<TopicPayload> {
    let clock = gens::tuple((
        gens::u64_range(0..=23),
        gens::u64_range(0..=59),
        gens::u64_range(0..=59),
        gens::constant_from(["", "   ", "09:41", "23:59"]),
    ))
    .map(|(h, m, s, text)| {
        let formatted: Arc<str> = if text.is_empty() {
            Arc::from(format!("{h:02}:{m:02}"))
        } else {
            Arc::from(text)
        };
        TopicPayload::Clock(ClockSnapshot {
            unix: 1_700_000_000,
            hour: h as i64,
            minute: m as i64,
            second: s as i64,
            text: Arc::from(text),
            formatted,
        })
    });
    let battery = gens::tuple((
        gens::bool(),
        gens::option(gens::constant_from([
            -5.0,
            0.0,
            24.9,
            25.0,
            50.0,
            75.0,
            100.0,
            120.0,
            f64::NAN,
        ])),
        gens::bool(),
    ))
    .map(|(present, percent, charging)| {
        TopicPayload::Battery(Arc::new(BatterySnapshot {
            present,
            percent,
            charging,
            source: if charging {
                "ac".to_owned()
            } else {
                "battery".to_owned()
            },
        }))
    });
    let brightness = gens::option(gens::f32_range(0.0..=1.0)).map(|b| {
        TopicPayload::Brightness(Arc::new(BrightnessSnapshot {
            displays: vec![BrightnessDisplay {
                id: "builtin".to_owned(),
                builtin: true,
                brightness: b,
                control: Some("displayservices".to_owned()),
            }],
        }))
    });
    gens::one_of([
        clock,
        battery,
        brightness,
        gens::constant(TopicPayload::Audio(Arc::new(AudioSnapshot::default()))),
        gens::constant(TopicPayload::Bluetooth(Arc::new(
            BluetoothSnapshot::default(),
        ))),
        gens::constant(TopicPayload::Focus(Arc::new(FocusSnapshot::default()))),
        gens::constant(TopicPayload::NowPlaying(Arc::new(
            NowPlayingSnapshot::default(),
        ))),
        gens::constant(TopicPayload::Wifi(Arc::new(WifiSnapshot::default()))),
    ])
}

fn step_gen() -> Gen<FuzzStep> {
    let media_key = gens::tuple((
        gens::constant_from(MediaKey::ALL),
        gens::bool(),
        gens::bool(),
    ))
    .map(|(key, down, is_repeat)| {
        FuzzStep::MediaKey(MediaKeyEvent {
            key,
            down,
            is_repeat,
            modifiers: Modifiers::NONE,
        })
    });
    let surface =
        gens::tuple((gens::constant_from(Surface::ALL), gens::bool())).map(|(s, open)| {
            FuzzStep::Surface(if open {
                SurfaceEvent::Opened(s)
            } else {
                SurfaceEvent::Closed(s)
            })
        });
    let ui_action = gens::tuple((
        gens::usize_range(0..=3),
        gens::usize_range(0..=8),
        gens::u32_range(0..=6),
        gens::constant_from([f32::NAN, f32::INFINITY, -1.0, 0.0, 0.5, 1.0, 2.0]),
        gens::bool(),
        gens::constant_from([
            DragPhase::Start,
            DragPhase::Move,
            DragPhase::Commit,
            DragPhase::Cancel,
        ]),
    ))
    .map(
        |(surface_index, action_index, option_index, scalar, flag, phase)| FuzzStep::UiAction {
            surface_index,
            action_index,
            option_index,
            scalar,
            flag,
            phase,
        },
    );
    gens::one_of([
        topic_gen().map(FuzzStep::Topic),
        media_key,
        surface,
        gens::usize_range(0..=4).map(FuzzStep::FireActiveTimer),
        gens::u64_range(1..=16).map(FuzzStep::FireTimerToken),
        gens::tuple((gens::usize_range(0..=4), gens::bool()))
            .map(|(index, ok)| FuzzStep::CompleteAsync { index, ok }),
        ui_action,
    ])
}

type ReplayTranscript<S> = (S, Vec<HostEffect>, Vec<Vec<Option<UiTree>>>);

fn render_all<P: GaryPlugin>(h: &mut Harness<P>) -> Result<Vec<Option<UiTree>>, String> {
    let surfaces = P::PRESENCE.surfaces();
    let mut frame = Vec::with_capacity(surfaces.len());
    for &surface in surfaces {
        frame.push(h.try_render(surface).map_err(|e| e.to_string())?);
    }
    Ok(frame)
}

fn replay_trace<P: GaryPlugin>(trace: &[FuzzStep]) -> Result<ReplayTranscript<P::State>, String> {
    let mut h = Harness::<P>::try_new().map_err(|e| e.to_string())?;
    h.check_invariants().map_err(|e| e.to_string())?;

    let mut frames = Vec::with_capacity(trace.len().saturating_add(1));
    frames.push(render_all(&mut h)?);

    for step in trace {
        match step {
            FuzzStep::Topic(payload) => {
                h.try_send(Input::Topic(payload.clone()))
                    .map_err(|e| e.to_string())?;
            }
            FuzzStep::MediaKey(ev) => {
                h.try_send(Input::MediaKey(*ev))
                    .map_err(|e| e.to_string())?;
            }
            FuzzStep::Surface(ev) => {
                h.try_send(Input::Surface(*ev)).map_err(|e| e.to_string())?;
            }
            FuzzStep::FireActiveTimer(slot) => {
                let len = h.host.active_timers.len();
                if let Some(&token) = (len > 0)
                    .then(|| h.host.active_timers.keys().nth(*slot % len))
                    .flatten()
                {
                    h.try_fire_timer(token).map_err(|e| e.to_string())?;
                }
            }
            FuzzStep::FireTimerToken(token) => {
                h.try_fire_timer(*token).map_err(|e| e.to_string())?;
            }
            FuzzStep::CompleteAsync { index, ok } => {
                let ids = h.host.pending_async_ids();
                if let Some(&id) = ids.get(index.checked_rem(ids.len()).unwrap_or(0)) {
                    let res = if *ok {
                        h.complete_async_ok(id)
                    } else {
                        h.complete_async_err(id, "simulated async failure")
                    };
                    let _ = res.map_err(|e| e.to_string())?;
                }
            }
            FuzzStep::UiAction {
                surface_index,
                action_index,
                option_index,
                scalar,
                flag,
                phase,
            } => {
                let surfaces = P::PRESENCE.surfaces();
                if let Some(&surface) =
                    surfaces.get(surface_index.checked_rem(surfaces.len()).unwrap_or(0))
                {
                    let events = h.registered_ui_events(surface);
                    if let Some(&ev) =
                        events.get(action_index.checked_rem(events.len()).unwrap_or(0))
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
        }
        frames.push(render_all(&mut h)?);
        h.check_invariants().map_err(|e| e.to_string())?;
    }
    Ok((h.state().clone(), h.host.recorded_effects, frames))
}

/// Checks boot/step invariants, UI validity, and bit-for-bit replay determinism via `tear-pbt`.
pub fn fuzz_plugin<P: GaryPlugin>(cfg: FuzzConfig) -> Result<FuzzReport, FuzzFailure> {
    let trace_gen = gens::vec(step_gen(), 1..=cfg.max_steps.max(1));
    let outcome = tear_pbt::property(trace_gen, |_cx, trace| {
        let first = replay_trace::<P>(&trace)?;
        let second = replay_trace::<P>(&trace)?;
        if first != second {
            return Err(
                "nondeterministic state, effects, or UI tree on identical trace replay".to_owned(),
            );
        }
        Ok(())
    })
    .id(format!("fuzz_plugin::{}", P::ID))
    .seed(cfg.seed)
    .runs(cfg.runs.max(1))
    .run_in(&mut tear_pbt::NoEnv);

    match outcome {
        Ok(report) => Ok(FuzzReport {
            seed: report.seed,
            runs: report.runs,
        }),
        Err(failure) => Err(FuzzFailure {
            seed: failure.master_seed,
            message: failure.message.clone(),
            report: failure.format_canonical(),
        }),
    }
}
