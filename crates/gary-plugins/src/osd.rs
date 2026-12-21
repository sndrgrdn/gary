//! Built-in `gary.osd` plugin: volume and brightness HUD/OSD driven by hardware media keys.

use gary_plugin_sdk::{
    Align, AudioScope, CapabilityName, Effect, GaryPlugin, Icon, Input, Label, MediaKey,
    MediaKeyEvent, Millis, Modifiers, Never, Percent, PluginPresence, ProgressTrack, Surface,
    Symbol, Tone, TopicCapability, Topics, Ui,
};

const AUDIO_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Audio) {
    Some(cap) => cap,
    None => panic!("audio publishes a topic"),
};

const BRIGHTNESS_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Brightness)
{
    Some(cap) => cap,
    None => panic!("brightness publishes a topic"),
};

const STEP: f32 = 1.0 / 16.0;
const FINE_STEP: f32 = STEP * 0.5;
const AUTO_HIDE_DELAY: Millis = Millis::from_clamped(1400);
const OSD_WIDTH: f32 = 240.0;

/// Timer key controlling automatic dismissal of the OSD surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OsdTimer {
    AutoHide,
}

/// Content currently presented on the OSD surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdKind {
    Volume { value: Percent, muted: bool },
    Brightness { value: Percent },
}

/// Explicit visibility state machine for [`OsdPlugin`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OsdState {
    #[default]
    Hidden,
    Showing(OsdKind),
}

/// Headless media-key-driven HUD/OSD plugin rendering volume and brightness overlays.
pub struct OsdPlugin;

impl GaryPlugin for OsdPlugin {
    type State = OsdState;
    type Event = Never;
    type Timer = OsdTimer;

    const ID: &'static str = "gary.osd";
    const NAME: &'static str = "OSD";
    const CAPABILITIES: &'static [CapabilityName] =
        &[CapabilityName::Audio, CapabilityName::Brightness];
    const SUBSCRIBES: &'static [TopicCapability] = &[AUDIO_TOPIC, BRIGHTNESS_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::Osd;
    const MEDIA_KEYS: &'static [MediaKey] = &[
        MediaKey::VolumeUp,
        MediaKey::VolumeDown,
        MediaKey::Mute,
        MediaKey::BrightnessUp,
        MediaKey::BrightnessDown,
    ];

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (OsdState::Hidden, Vec::new())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(action) => match action {},
            Input::Topic(_) | Input::Surface(_) | Input::AsyncCompleted { .. } => {
                (state, Vec::new())
            }
            Input::MediaKey(ev) => handle_media_key(state, ev, topics),
            Input::TimerFired(OsdTimer::AutoHide) => {
                (OsdState::Hidden, vec![Effect::SurfaceHide(Surface::Osd)])
            }
        }
    }

    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::Osd => {
                let OsdState::Showing(kind) = state else {
                    return;
                };
                let (icon, value, muted) = match *kind {
                    OsdKind::Volume { value, muted } => (volume_icon(value, muted), value, muted),
                    OsdKind::Brightness { value } => (Icon::SunMax, value, false),
                };
                let icon_tone = if muted { Tone::FgMuted } else { Tone::Fg };
                ui.osd(OSD_WIDTH, |ui| {
                    ui.symbol(Symbol::new(icon).size(16.0).tone(icon_tone));
                    ui.progress_track(ProgressTrack::new(value).muted(muted));
                    ui.label(
                        Label::new(value.pct())
                            .size(11.5)
                            .tabular()
                            .tone(Tone::FgMuted)
                            .width(34.0)
                            .align(Align::End),
                    );
                });
            }
            Surface::MenuBarItem | Surface::Panel => {}
        }
    }
}

fn handle_media_key(
    state: OsdState,
    ev: MediaKeyEvent,
    topics: &Topics,
) -> (OsdState, Vec<Effect<OsdTimer>>) {
    if !ev.down {
        return (state, Vec::new());
    }
    let magnitude = step_magnitude(ev.modifiers);
    match ev.key {
        MediaKey::VolumeUp => step_volume(magnitude, true, topics),
        MediaKey::VolumeDown => step_volume(-magnitude, false, topics),
        MediaKey::Mute => {
            let value = current_volume(topics);
            let next_muted = !current_muted(topics);
            let mut effects = vec![Effect::AudioSetMuted {
                muted: next_muted,
                scope: AudioScope::Output,
            }];
            push_show_effects(&mut effects);
            (
                OsdState::Showing(OsdKind::Volume {
                    value,
                    muted: next_muted,
                }),
                effects,
            )
        }
        MediaKey::BrightnessUp => step_brightness(magnitude, topics),
        MediaKey::BrightnessDown => step_brightness(-magnitude, topics),
        MediaKey::Play
        | MediaKey::Next
        | MediaKey::Previous
        | MediaKey::IlluminationUp
        | MediaKey::IlluminationDown => (state, Vec::new()),
    }
}

fn step_volume(
    delta: f32,
    unmute_if_muted: bool,
    topics: &Topics,
) -> (OsdState, Vec<Effect<OsdTimer>>) {
    let muted = current_muted(topics);
    let next = current_volume(topics).step(delta);
    let should_unmute = unmute_if_muted && muted;
    let next_muted = if should_unmute { false } else { muted };
    let mut effects = vec![Effect::AudioSetVolume {
        volume: next,
        scope: AudioScope::Output,
    }];
    if should_unmute {
        effects.push(Effect::AudioSetMuted {
            muted: false,
            scope: AudioScope::Output,
        });
    }
    push_show_effects(&mut effects);
    (
        OsdState::Showing(OsdKind::Volume {
            value: next,
            muted: next_muted,
        }),
        effects,
    )
}

fn step_brightness(delta: f32, topics: &Topics) -> (OsdState, Vec<Effect<OsdTimer>>) {
    let next = current_brightness(topics).step(delta);
    let mut effects = vec![Effect::BrightnessSet {
        level: next,
        display: None,
    }];
    push_show_effects(&mut effects);
    (
        OsdState::Showing(OsdKind::Brightness { value: next }),
        effects,
    )
}

fn push_show_effects(effects: &mut Vec<Effect<OsdTimer>>) {
    effects.push(Effect::TimerSet {
        key: OsdTimer::AutoHide,
        delay: AUTO_HIDE_DELAY,
    });
    effects.push(Effect::SurfaceSummon(Surface::Osd));
}

fn step_magnitude(modifiers: Modifiers) -> f32 {
    if modifiers.contains(Modifiers::SHIFT) && modifiers.contains(Modifiers::ALT) {
        FINE_STEP
    } else {
        STEP
    }
}

fn current_volume(topics: &Topics) -> Percent {
    topics
        .audio
        .as_deref()
        .and_then(|a| a.output.as_ref())
        .and_then(|o| o.volume)
        .map_or(Percent::ZERO, Percent::clamped)
}

fn current_muted(topics: &Topics) -> bool {
    topics
        .audio
        .as_deref()
        .and_then(|a| a.output.as_ref())
        .and_then(|o| o.muted)
        .unwrap_or(false)
}

fn current_brightness(topics: &Topics) -> Percent {
    let Some(snap) = topics.brightness.as_deref() else {
        return Percent::ZERO;
    };
    snap.displays
        .iter()
        .find(|d| d.builtin && d.brightness.is_some())
        .or_else(|| snap.displays.iter().find(|d| d.brightness.is_some()))
        .and_then(|d| d.brightness)
        .map_or(Percent::ZERO, Percent::clamped)
}

fn volume_icon(value: Percent, muted: bool) -> Icon {
    let v = value.value();
    if muted || v <= 0.0 {
        Icon::SpeakerSlash
    } else if v < 1.0 / 3.0 {
        Icon::SpeakerWave1
    } else if v < 2.0 / 3.0 {
        Icon::SpeakerWave2
    } else {
        Icon::SpeakerWave3
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{AudioSnapshot, BrightnessSnapshot, HostEffect, TopicPayload, UiNode};
    use gary_types::{AudioDeviceState, BrightnessDisplay};
    use tear_pbt::prelude::*;

    fn audio_topic(volume: Option<f32>, muted: Option<bool>) -> TopicPayload {
        TopicPayload::Audio(Arc::new(AudioSnapshot {
            output: Some(AudioDeviceState {
                id: "builtin-out".to_owned(),
                name: "Speakers".to_owned(),
                transport: "builtIn".to_owned(),
                volume,
                muted,
            }),
            ..AudioSnapshot::default()
        }))
    }

    fn brightness_topic(level: Option<f32>) -> TopicPayload {
        TopicPayload::Brightness(Arc::new(BrightnessSnapshot {
            displays: vec![BrightnessDisplay {
                id: "cg-1".to_owned(),
                builtin: true,
                brightness: level,
                control: level.map(|_| "displayservices".to_owned()),
            }],
        }))
    }

    fn key_event(key: MediaKey, down: bool, modifiers: Modifiers) -> MediaKeyEvent {
        MediaKeyEvent {
            key,
            down,
            is_repeat: false,
            modifiers,
        }
    }

    fn modifiers_gen() -> Gen<Modifiers> {
        gens::tuple((gens::bool(), gens::bool(), gens::bool(), gens::bool())).map(
            |(shift, alt, ctrl, cmd)| {
                let mut m = Modifiers::NONE;
                if shift {
                    m = m.union(Modifiers::SHIFT);
                }
                if alt {
                    m = m.union(Modifiers::ALT);
                }
                if ctrl {
                    m = m.union(Modifiers::CTRL);
                }
                if cmd {
                    m = m.union(Modifiers::CMD);
                }
                m
            },
        )
    }

    fn unit_gen() -> Gen<f32> {
        gens::u32_range(0..=100).map(|v| v as f32 / 100.0)
    }

    #[tear_pbt::test]
    fn volume_and_brightness_keys_step_unmute_toggle_and_render() {
        let key_gen = gens::constant_from([
            MediaKey::VolumeUp,
            MediaKey::VolumeDown,
            MediaKey::Mute,
            MediaKey::BrightnessUp,
            MediaKey::BrightnessDown,
            MediaKey::Play,
            MediaKey::Next,
            MediaKey::Previous,
            MediaKey::IlluminationUp,
            MediaKey::IlluminationDown,
        ]);

        property(
            gens::tuple((
                key_gen,
                gens::bool(),
                modifiers_gen(),
                unit_gen(),
                gens::bool(),
                unit_gen(),
            )),
            |_cx, (key, down, modifiers, volume, muted, brightness)| {
                let mut h = Harness::<OsdPlugin>::new();
                prop_assert_eq!(h.state(), &OsdState::Hidden);
                prop_assert_eq!(h.render(Surface::Osd), None);

                h.try_topic(audio_topic(Some(volume), Some(muted)))
                    .expect("audio topic");
                h.try_topic(brightness_topic(Some(brightness)))
                    .expect("brightness topic");
                h.clear_effects();

                h.try_media_key(key_event(key, down, modifiers))
                    .expect("media key");

                let handled = down
                    && matches!(
                        key,
                        MediaKey::VolumeUp
                            | MediaKey::VolumeDown
                            | MediaKey::Mute
                            | MediaKey::BrightnessUp
                            | MediaKey::BrightnessDown
                    );
                if !handled {
                    prop_assert_eq!(h.state(), &OsdState::Hidden);
                    prop_assert_eq!(h.render(Surface::Osd), None);
                    prop_assert!(h.recorded_effects.is_empty());
                    prop_assert!(h.active_timers().is_empty());
                    return;
                }

                let fine =
                    modifiers.contains(Modifiers::SHIFT) && modifiers.contains(Modifiers::ALT);
                let step = if fine { FINE_STEP } else { STEP };
                let timers = h.active_timers();
                let &[(timer_key, token)] = timers.as_slice() else {
                    prop_assert!(false, "expected exactly one active timer, got {timers:?}");
                    return;
                };
                prop_assert_eq!(timer_key, OsdTimer::AutoHide);

                let (expected_icon, expected_value, expected_muted) = match key {
                    MediaKey::VolumeUp => {
                        let next = Percent::clamped(volume).step(step);
                        let mut expected = vec![HostEffect::AudioSetVolume {
                            volume: next,
                            scope: AudioScope::Output,
                        }];
                        if muted {
                            expected.push(HostEffect::AudioSetMuted {
                                muted: false,
                                scope: AudioScope::Output,
                            });
                        }
                        expected.push(HostEffect::TimerSet {
                            key: token,
                            delay: AUTO_HIDE_DELAY,
                        });
                        expected.push(HostEffect::SurfaceSummon(Surface::Osd));
                        h.observe(&expected);
                        prop_assert_eq!(
                            h.state(),
                            &OsdState::Showing(OsdKind::Volume {
                                value: next,
                                muted: false,
                            })
                        );
                        (volume_icon(next, false), next, false)
                    }
                    MediaKey::VolumeDown => {
                        let next = Percent::clamped(volume).step(-step);
                        h.observe(&[
                            HostEffect::AudioSetVolume {
                                volume: next,
                                scope: AudioScope::Output,
                            },
                            HostEffect::TimerSet {
                                key: token,
                                delay: AUTO_HIDE_DELAY,
                            },
                            HostEffect::SurfaceSummon(Surface::Osd),
                        ]);
                        prop_assert_eq!(
                            h.state(),
                            &OsdState::Showing(OsdKind::Volume { value: next, muted })
                        );
                        (volume_icon(next, muted), next, muted)
                    }
                    MediaKey::Mute => {
                        let next_muted = !muted;
                        let value = Percent::clamped(volume);
                        h.observe(&[
                            HostEffect::AudioSetMuted {
                                muted: next_muted,
                                scope: AudioScope::Output,
                            },
                            HostEffect::TimerSet {
                                key: token,
                                delay: AUTO_HIDE_DELAY,
                            },
                            HostEffect::SurfaceSummon(Surface::Osd),
                        ]);
                        prop_assert_eq!(
                            h.state(),
                            &OsdState::Showing(OsdKind::Volume {
                                value,
                                muted: next_muted,
                            })
                        );
                        (volume_icon(value, next_muted), value, next_muted)
                    }
                    MediaKey::BrightnessUp | MediaKey::BrightnessDown => {
                        let delta = if matches!(key, MediaKey::BrightnessUp) {
                            step
                        } else {
                            -step
                        };
                        let next = Percent::clamped(brightness).step(delta);
                        h.observe(&[
                            HostEffect::BrightnessSet {
                                level: next,
                                display: None,
                            },
                            HostEffect::TimerSet {
                                key: token,
                                delay: AUTO_HIDE_DELAY,
                            },
                            HostEffect::SurfaceSummon(Surface::Osd),
                        ]);
                        prop_assert_eq!(
                            h.state(),
                            &OsdState::Showing(OsdKind::Brightness { value: next })
                        );
                        (Icon::SunMax, next, false)
                    }
                    MediaKey::Play
                    | MediaKey::Next
                    | MediaKey::Previous
                    | MediaKey::IlluminationUp
                    | MediaKey::IlluminationDown => return,
                };

                let Some(UiNode::Osd(osd)) = h.render(Surface::Osd) else {
                    prop_assert!(false, "expected Osd root node");
                    return;
                };
                prop_assert_eq!(osd.width, OSD_WIDTH);
                let [
                    UiNode::Symbol(sym),
                    UiNode::ProgressTrack(track),
                    UiNode::Label(label),
                ] = osd.children.as_slice()
                else {
                    prop_assert!(
                        false,
                        "expected [Symbol, ProgressTrack, Label] OSD children"
                    );
                    return;
                };
                prop_assert_eq!(sym.icon, expected_icon);
                prop_assert_eq!(
                    sym.tone,
                    Some(if expected_muted {
                        Tone::FgMuted
                    } else {
                        Tone::Fg
                    })
                );
                prop_assert_eq!(track.value, expected_value);
                prop_assert_eq!(track.muted, expected_muted);
                prop_assert_eq!(label.text, expected_value.pct());
                prop_assert!(label.tabular);
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn autohide_timer_resets_on_new_press_and_hides_on_expiry() {
        property(
            gens::tuple((
                unit_gen(),
                unit_gen(),
                gens::constant_from([
                    MediaKey::VolumeUp,
                    MediaKey::VolumeDown,
                    MediaKey::Mute,
                    MediaKey::BrightnessUp,
                    MediaKey::BrightnessDown,
                ]),
                gens::constant_from([
                    MediaKey::VolumeUp,
                    MediaKey::VolumeDown,
                    MediaKey::Mute,
                    MediaKey::BrightnessUp,
                    MediaKey::BrightnessDown,
                ]),
            )),
            |_cx, (volume, brightness, first_key, second_key)| {
                let mut h = Harness::<OsdPlugin>::new();
                h.try_topic(audio_topic(Some(volume), Some(false)))
                    .expect("audio topic");
                h.try_topic(brightness_topic(Some(brightness)))
                    .expect("brightness topic");
                h.clear_effects();

                h.try_media_key(key_event(first_key, true, Modifiers::NONE))
                    .expect("first press");
                let first_timers = h.active_timers();
                let &[(OsdTimer::AutoHide, first_token)] = first_timers.as_slice() else {
                    prop_assert!(
                        false,
                        "expected one AutoHide timer after first press, got {first_timers:?}"
                    );
                    return;
                };
                h.clear_effects();

                h.try_media_key(key_event(second_key, true, Modifiers::NONE))
                    .expect("second press");
                let second_timers = h.active_timers();
                let &[(OsdTimer::AutoHide, second_token)] = second_timers.as_slice() else {
                    prop_assert!(
                        false,
                        "expected one AutoHide timer after second press, got {second_timers:?}"
                    );
                    return;
                };
                prop_assert_ne!(first_token, second_token);
                prop_assert!(
                    h.recorded_effects
                        .contains(&HostEffect::TimerCancel(first_token))
                );
                prop_assert!(h.recorded_effects.contains(&HostEffect::TimerSet {
                    key: second_token,
                    delay: AUTO_HIDE_DELAY,
                }));
                h.clear_effects();

                let state_before_stale = *h.state();
                h.try_fire_timer(first_token).expect("stale timer");
                prop_assert_eq!(h.state(), &state_before_stale);
                prop_assert!(h.recorded_effects.is_empty());

                h.try_fire_timer(second_token).expect("active timer");
                prop_assert_eq!(h.state(), &OsdState::Hidden);
                prop_assert_eq!(h.render(Surface::Osd), None);
                h.observe(&[HostEffect::SurfaceHide(Surface::Osd)]);
                prop_assert!(h.active_timers().is_empty());
            },
        )
        .check();
    }
}
