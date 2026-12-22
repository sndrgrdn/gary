//! Built-in `gary.audio` plugin: menu bar volume item and audio routing panel.

use gary_plugin_sdk::{
    AirPlayTarget, Align, AsyncResult, AudioScope, CapabilityName, DragPhase, Effect, GaryPlugin,
    Icon, IconButton, Input, InvariantViolation, Label, ListRow, MenuBarItem, Never, Percent,
    PluginPresence, RequestId, Segmented, Slider, Stack, Surface, SurfaceEvent, Symbol, Tone,
    TopicCapability, Topics, Ui,
};
use gary_types::{AudioDeviceState, AudioOutputKind, EqualizerSummary};

use crate::request_seq::RequestSeq;

const AUDIO_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Audio) {
    Some(cap) => cap,
    None => panic!("audio publishes a topic"),
};

const VOLUME_STEP: f32 = 0.05;
const PANEL_WIDTH: f32 = 296.0;

/// Explicit AirPlay target discovery state for [`AudioPlugin`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AirplayPhase {
    #[default]
    Idle,
    Loading(RequestId),
    Loaded(Vec<AirPlayTarget>),
    Error(String),
}

/// Explicit slider drag state for [`AudioPlugin`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrubPhase {
    #[default]
    Idle,
    DraggingOutput(Percent),
    DraggingInput(Percent),
}

/// Pure state machine state for [`AudioPlugin`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioState {
    pub airplay: AirplayPhase,
    pub scrub: ScrubPhase,
    pub requests: RequestSeq,
}

/// UI actions emitted by [`AudioPlugin`].
#[derive(Clone, Debug, PartialEq)]
pub enum AudioEvent {
    TogglePanel,
    ToggleMute(AudioScope),
    ScrollOutput(f32),
    SetVolume(AudioScope, Percent, DragPhase),
    SelectDevice(AudioScope, String),
    RefreshAirplay,
    SelectAirplay(String),
    SelectQuickEq(u32),
    OpenEqualizer,
}

/// Menu bar item and panel for system output/input volume, devices, and AirPlay routing.
pub struct AudioPlugin;

impl GaryPlugin for AudioPlugin {
    type State = AudioState;
    type Event = AudioEvent;
    type Timer = Never;

    const ID: &'static str = "gary.audio";
    const NAME: &'static str = "Audio";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Audio];
    const SUBSCRIBES: &'static [TopicCapability] = &[AUDIO_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (AudioState::default(), Vec::new())
    }

    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation> {
        if let AirplayPhase::Loading(req) = state.airplay {
            state
                .requests
                .check_in_range("AudioPlugin", "airplay", req)?;
        }
        Ok(())
    }

    fn step(
        mut state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(AudioEvent::TogglePanel) => {
                (state, vec![Effect::SurfaceToggle(Surface::Panel)])
            }
            Input::Action(AudioEvent::ToggleMute(scope)) => {
                let effects = match channel_state(topics, scope) {
                    Some(dev) => vec![Effect::AudioSetMuted {
                        muted: !dev.muted.unwrap_or(false),
                        scope,
                    }],
                    None => Vec::new(),
                };
                (state, effects)
            }
            Input::Action(AudioEvent::ScrollOutput(dy)) => {
                let effects = match (
                    scroll_volume_delta(dy),
                    channel_state(topics, AudioScope::Output),
                ) {
                    (Some(delta), Some(out)) => vec![Effect::AudioSetVolume {
                        volume: device_volume(out).step(delta),
                        scope: AudioScope::Output,
                    }],
                    (Some(_), None) | (None, Some(_) | None) => Vec::new(),
                };
                (state, effects)
            }
            Input::Action(AudioEvent::SetVolume(scope, pct, phase)) => match phase {
                DragPhase::Start | DragPhase::Move => {
                    state.scrub = match scope {
                        AudioScope::Output => ScrubPhase::DraggingOutput(pct),
                        AudioScope::Input => ScrubPhase::DraggingInput(pct),
                    };
                    (state, Vec::new())
                }
                DragPhase::Cancel => {
                    state.scrub = ScrubPhase::Idle;
                    (state, Vec::new())
                }
                DragPhase::Commit => {
                    state.scrub = ScrubPhase::Idle;
                    (state, vec![Effect::AudioSetVolume { volume: pct, scope }])
                }
            },
            Input::Action(AudioEvent::SelectDevice(scope, id)) => {
                (state, vec![Effect::AudioSetDefaultDevice { id, scope }])
            }
            Input::Action(AudioEvent::SelectAirplay(name)) => match state.requests.alloc() {
                Some(id) => (state, vec![Effect::AudioSelectAirplay { id, name }]),
                None => (
                    state,
                    vec![Effect::LogWarn("audio request id exhausted".to_owned())],
                ),
            },
            Input::Action(AudioEvent::RefreshAirplay) => match state.requests.alloc() {
                Some(id) => {
                    state.airplay = AirplayPhase::Loading(id);
                    (state, vec![Effect::AudioLoadAirplay(id)])
                }
                None => {
                    state.airplay = AirplayPhase::Error("request id exhausted".to_owned());
                    (
                        state,
                        vec![Effect::LogWarn("audio request id exhausted".to_owned())],
                    )
                }
            },
            Input::Action(AudioEvent::SelectQuickEq(idx)) => {
                let kind = channel_state(topics, AudioScope::Output)
                    .map_or(AudioOutputKind::ExternalOutput, |o| {
                        AudioOutputKind::classify(&o.name, &o.transport)
                    });
                let preset_id = kind
                    .quick_presets()
                    .get(idx as usize)
                    .map_or("off", |p| p.id);
                (
                    state,
                    vec![Effect::EmitAction(format!(
                        "gary-equalizer:preset:{preset_id}"
                    ))],
                )
            }
            Input::Action(AudioEvent::OpenEqualizer) => (
                state,
                vec![
                    Effect::SurfaceHide(Surface::Panel),
                    Effect::EmitAction("gary-equalizer:toggle".to_owned()),
                ],
            ),
            Input::Surface(SurfaceEvent::Closed(Surface::Panel)) => {
                state.scrub = ScrubPhase::Idle;
                state.airplay = AirplayPhase::Idle;
                (state, Vec::new())
            }
            Input::Surface(
                SurfaceEvent::Opened(Surface::Panel | Surface::MenuBarItem | Surface::Osd)
                | SurfaceEvent::Closed(Surface::MenuBarItem | Surface::Osd),
            ) => (state, Vec::new()),
            Input::AsyncCompleted { id, result } => {
                if let AirplayPhase::Loading(expected) = state.airplay
                    && id == expected
                {
                    state.airplay = match result {
                        Ok(AsyncResult::AirplayTargets(targets)) => AirplayPhase::Loaded(targets),
                        Ok(AsyncResult::Unit | AsyncResult::WifiScan(_)) => {
                            AirplayPhase::Error("unexpected airplay response".to_owned())
                        }
                        Err(msg) => AirplayPhase::Error(msg),
                    };
                }
                (state, Vec::new())
            }
            Input::Topic(_) => {
                match state.scrub {
                    ScrubPhase::Idle => {}
                    ScrubPhase::DraggingOutput(_) => {
                        if channel_state(topics, AudioScope::Output).is_none() {
                            state.scrub = ScrubPhase::Idle;
                        }
                    }
                    ScrubPhase::DraggingInput(_) => {
                        if channel_state(topics, AudioScope::Input).is_none() {
                            state.scrub = ScrubPhase::Idle;
                        }
                    }
                }
                (state, Vec::new())
            }
            Input::MediaKey(_) => (state, Vec::new()),
            Input::TimerFired(timer) => match timer {},
        }
    }

    fn render(state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                let (vol, muted) = match channel_state(topics, AudioScope::Output) {
                    Some(out) => (device_volume(out), out.muted.unwrap_or(false)),
                    None => (Percent::ZERO, true),
                };
                ui.menu_bar_item(
                    MenuBarItem::new("Audio")
                        .on_press(AudioEvent::TogglePanel)
                        .on_middle_press(AudioEvent::ToggleMute(AudioScope::Output))
                        .on_scroll(AudioEvent::ScrollOutput),
                    |ui| {
                        ui.symbol(
                            Symbol::new(volume_icon(vol, muted))
                                .size(13.5)
                                .tone(if muted { Tone::FgMuted } else { Tone::Fg }),
                        );
                    },
                );
            }
            Surface::Panel => {
                ui.panel(PANEL_WIDTH, |ui| {
                    ui.panel_header("Audio");
                    let Some(snap) = topics.audio.as_deref() else {
                        ui.empty_state(Icon::SpeakerSlash, "Audio unavailable");
                        render_airplay_section(ui, &state.airplay);
                        return;
                    };

                    if let Some(out) = snap.output.as_ref() {
                        let out_vol = scrubbed_volume(state.scrub, AudioScope::Output, out);
                        let out_muted = out.muted.unwrap_or(false);
                        render_volume_section(ui, AudioScope::Output, out_vol, out_muted);

                        let active_id = Some(out.id.as_str());
                        for dev in snap.devices.iter().filter(|d| d.output) {
                            ui.list_row(
                                ListRow::new(&dev.name)
                                    .icon(device_icon(&dev.transport, AudioScope::Output))
                                    .selected(active_id == Some(dev.id.as_str()))
                                    .on_press(AudioEvent::SelectDevice(
                                        AudioScope::Output,
                                        dev.id.clone(),
                                    )),
                            );
                        }
                    } else {
                        ui.empty_state(Icon::SpeakerSlash, "No output device");
                    }

                    render_equalizer_section(ui, snap.output.as_ref(), snap.eq_summary.as_ref());
                    render_airplay_section(ui, &state.airplay);

                    if let Some(inp) = snap.input.as_ref() {
                        ui.hairline();
                        let in_vol = scrubbed_volume(state.scrub, AudioScope::Input, inp);
                        let in_muted = inp.muted.unwrap_or(false);
                        render_volume_section(ui, AudioScope::Input, in_vol, in_muted);

                        let input_devices: Vec<_> =
                            snap.devices.iter().filter(|d| d.input).collect();
                        if input_devices.len() > 1 {
                            let active_id = Some(inp.id.as_str());
                            for dev in input_devices {
                                ui.list_row(
                                    ListRow::new(&dev.name)
                                        .icon(Icon::Mic)
                                        .selected(active_id == Some(dev.id.as_str()))
                                        .on_press(AudioEvent::SelectDevice(
                                            AudioScope::Input,
                                            dev.id.clone(),
                                        )),
                                );
                            }
                        }
                    }
                });
            }
            Surface::Osd => {}
        }
    }
}

fn render_volume_section(ui: &mut Ui<AudioEvent>, scope: AudioScope, volume: Percent, muted: bool) {
    let (heading, icon, slider_label, mute_label) = match scope {
        AudioScope::Output => (
            "OUTPUT",
            volume_icon(volume, muted),
            "Output volume",
            if muted {
                "Unmute output"
            } else {
                "Mute output"
            },
        ),
        AudioScope::Input => (
            "INPUT",
            Icon::Mic,
            "Input volume",
            if muted { "Unmute input" } else { "Mute input" },
        ),
    };
    ui.col(Stack::gap(6.0), |ui| {
        ui.section_label(heading);
        ui.row(Stack::gap(8.0).align(Align::Center), |ui| {
            ui.icon_button(
                IconButton::new(icon, mute_label)
                    .size(26.0)
                    .icon_size(13.5)
                    .active(muted)
                    .tone(if muted { Tone::FgMuted } else { Tone::Fg })
                    .on_press(AudioEvent::ToggleMute(scope)),
            );
            ui.slider(
                Slider::new(volume, slider_label)
                    .on_drag(move |pct, phase| AudioEvent::SetVolume(scope, pct, phase)),
            );
            ui.label(
                Label::new(volume.pct())
                    .size(11.5)
                    .tabular()
                    .tone(Tone::FgMuted)
                    .width(34.0)
                    .align(Align::End),
            );
        });
    });
}

fn render_equalizer_section(
    ui: &mut Ui<AudioEvent>,
    output: Option<&AudioDeviceState>,
    summary: Option<&EqualizerSummary>,
) {
    ui.hairline();
    let kind = output.map_or(AudioOutputKind::ExternalOutput, |o| {
        AudioOutputKind::classify(&o.name, &o.transport)
    });
    let quick = kind.quick_presets();
    let (status_label, status_tone, selected_idx, meta) = match summary {
        Some(s) if s.bypassed => ("Bypassed", Tone::FgMuted, u32::MAX, "Bypassed"),
        Some(s) if s.active => (
            "Active",
            Tone::Accent,
            quick
                .iter()
                .position(|p| p.id == s.preset_id)
                .map_or(u32::MAX, |i| i as u32),
            s.preset_name.as_str(),
        ),
        Some(s) => (
            "Off",
            Tone::FgMuted,
            quick
                .iter()
                .position(|p| p.id == s.preset_id)
                .map_or(u32::MAX, |i| i as u32),
            s.preset_name.as_str(),
        ),
        None => ("Off", Tone::FgMuted, 0, "Off"),
    };
    ui.col(Stack::gap(4.0), |ui| {
        ui.row_between(|ui| {
            ui.section_label("EQUALIZER");
            ui.label(
                Label::new(status_label)
                    .size(11.0)
                    .tone(status_tone)
                    .align(Align::End),
            );
        });
        ui.segmented(
            Segmented::new(quick.map(|p| p.label), selected_idx)
                .on_select(AudioEvent::SelectQuickEq),
        );
        ui.list_row(
            ListRow::new("Equalizer…")
                .icon(Icon::SpeakerWave2)
                .meta(meta)
                .on_press(AudioEvent::OpenEqualizer),
        );
        if let Some(prob) = summary.and_then(|s| s.problem.as_deref()) {
            ui.text(prob, 11.0, Tone::Bad);
        }
    });
}

fn render_airplay_section(ui: &mut Ui<AudioEvent>, phase: &AirplayPhase) {
    ui.hairline();
    ui.row_between(|ui| {
        ui.section_label("AIRPLAY");
        ui.icon_button(
            IconButton::new(Icon::Refresh, "Refresh AirPlay")
                .size(22.0)
                .icon_size(13.0)
                .on_press(AudioEvent::RefreshAirplay),
        );
    });
    match phase {
        AirplayPhase::Idle => {
            ui.text("Refresh to search for AirPlay devices", 11.5, Tone::FgMuted);
        }
        AirplayPhase::Loading(_) => {
            ui.text("Searching...", 11.5, Tone::FgMuted);
        }
        AirplayPhase::Error(msg) => {
            ui.text(msg, 11.5, Tone::FgMuted);
        }
        AirplayPhase::Loaded(targets) => {
            if targets.is_empty() {
                ui.text("No AirPlay devices", 11.5, Tone::FgMuted);
            } else {
                for target in targets {
                    ui.list_row(
                        ListRow::new(&target.name)
                            .icon(Icon::AirplayAudio)
                            .selected(target.selected)
                            .on_press(AudioEvent::SelectAirplay(target.name.clone())),
                    );
                }
            }
        }
    }
}

fn channel_state(topics: &Topics, scope: AudioScope) -> Option<&AudioDeviceState> {
    let snap = topics.audio.as_deref()?;
    match scope {
        AudioScope::Output => snap.output.as_ref(),
        AudioScope::Input => snap.input.as_ref(),
    }
}

fn scrubbed_volume(scrub: ScrubPhase, scope: AudioScope, dev: &AudioDeviceState) -> Percent {
    match (scrub, scope) {
        (ScrubPhase::DraggingOutput(pct), AudioScope::Output)
        | (ScrubPhase::DraggingInput(pct), AudioScope::Input) => pct,
        (ScrubPhase::Idle, AudioScope::Output | AudioScope::Input)
        | (ScrubPhase::DraggingOutput(_), AudioScope::Input)
        | (ScrubPhase::DraggingInput(_), AudioScope::Output) => device_volume(dev),
    }
}

fn device_volume(dev: &AudioDeviceState) -> Percent {
    dev.volume.map_or(Percent::ZERO, Percent::clamped)
}

fn scroll_volume_delta(dy: f32) -> Option<f32> {
    if !dy.is_finite() || dy == 0.0 {
        return None;
    }
    Some(if dy > 0.0 { VOLUME_STEP } else { -VOLUME_STEP })
}

fn volume_icon(volume: Percent, muted: bool) -> Icon {
    let v = volume.value();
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

fn device_icon(transport: &str, scope: AudioScope) -> Icon {
    match scope {
        AudioScope::Input => Icon::Mic,
        AudioScope::Output => {
            if transport.eq_ignore_ascii_case("bluetooth") {
                Icon::Headphones
            } else if transport.eq_ignore_ascii_case("airplay") {
                Icon::AirplayAudio
            } else if transport.eq_ignore_ascii_case("hdmi")
                || transport.eq_ignore_ascii_case("displayport")
                || transport.eq_ignore_ascii_case("thunderbolt")
            {
                Icon::Display
            } else if transport.eq_ignore_ascii_case("continuity") {
                Icon::Iphone
            } else {
                Icon::HifiSpeaker
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{AudioSnapshot, HostEffect, TopicPayload, UiEvent, UiNode};
    use gary_types::AudioDeviceSummary;
    use tear_pbt::prelude::*;

    fn find_icon_button(tree: &UiNode, label: &str) -> Option<gary_plugin_sdk::ActionId> {
        tree.find_map(&mut |n| {
            if let UiNode::IconButton(btn) = n
                && btn.label == label
            {
                btn.on_press
            } else {
                None
            }
        })
    }

    fn find_list_row(tree: &UiNode, label: &str) -> Option<(gary_plugin_sdk::ActionId, bool)> {
        tree.find_map(&mut |n| {
            if let UiNode::ListRow(row) = n
                && row.label == label
            {
                Some((row.on_press?, row.selected))
            } else {
                None
            }
        })
    }

    fn find_slider(tree: &UiNode, label: &str) -> Option<(gary_plugin_sdk::ActionId, Percent)> {
        tree.find_map(&mut |n| {
            if let UiNode::Slider(s) = n
                && s.label == label
            {
                Some((s.on_change?, s.value))
            } else {
                None
            }
        })
    }

    fn has_label_text(tree: &UiNode, text: &str) -> bool {
        tree.find_map(&mut |n| {
            if let UiNode::Label(l) = n
                && l.text == text
            {
                Some(())
            } else {
                None
            }
        })
        .is_some()
    }

    fn sample_snapshot(
        out_vol: f32,
        out_muted: bool,
        has_input: bool,
        multi_input: bool,
        in_vol: f32,
        in_muted: bool,
    ) -> AudioSnapshot {
        let mut devices = vec![
            AudioDeviceSummary {
                id: "speakers".to_owned(),
                name: "Speakers".to_owned(),
                transport: "builtin".to_owned(),
                output: true,
                input: false,
            },
            AudioDeviceSummary {
                id: "airpods".to_owned(),
                name: "AirPods".to_owned(),
                transport: "bluetooth".to_owned(),
                output: true,
                input: false,
            },
        ];
        if has_input {
            devices.push(AudioDeviceSummary {
                id: "mic-1".to_owned(),
                name: "Built-in Mic".to_owned(),
                transport: "builtin".to_owned(),
                output: false,
                input: true,
            });
            if multi_input {
                devices.push(AudioDeviceSummary {
                    id: "mic-2".to_owned(),
                    name: "USB Mic".to_owned(),
                    transport: "usb".to_owned(),
                    output: false,
                    input: true,
                });
            }
        }
        AudioSnapshot {
            devices,
            output: Some(AudioDeviceState {
                id: "speakers".to_owned(),
                name: "Speakers".to_owned(),
                transport: "builtin".to_owned(),
                volume: Some(out_vol),
                muted: Some(out_muted),
            }),
            input: has_input.then(|| AudioDeviceState {
                id: "mic-1".to_owned(),
                name: "Built-in Mic".to_owned(),
                transport: "builtin".to_owned(),
                volume: Some(in_vol),
                muted: Some(in_muted),
            }),
            microphone: Vec::new(),
            equalizer: None,
            eq_summary: None,
        }
    }

    #[tear_pbt::test]
    fn volume_icon_mapping_is_total_and_monotonic() {
        fn rank(icon: Icon) -> Option<usize> {
            [
                Icon::SpeakerSlash,
                Icon::SpeakerWave1,
                Icon::SpeakerWave2,
                Icon::SpeakerWave3,
            ]
            .iter()
            .position(|&candidate| candidate == icon)
        }
        let pct_gen = gens::u32_range(0..=1000).map(|n| Percent::clamped(n as f32 / 1000.0));
        property(gens::tuple((pct_gen.clone(), pct_gen)), |_cx, (a, b)| {
            let (low, high) = if a <= b { (a, b) } else { (b, a) };
            prop_assert_eq!(volume_icon(low, true), Icon::SpeakerSlash);
            prop_assert_eq!(volume_icon(Percent::ZERO, false), Icon::SpeakerSlash);
            let rl = rank(volume_icon(low, false)).expect("speaker icon");
            let rh = rank(volume_icon(high, false)).expect("speaker icon");
            prop_assert!(rl <= rh);
            if low.value() > 0.0 {
                prop_assert!(rl >= 1);
            }
            prop_assert_eq!(volume_icon(Percent::ONE, false), Icon::SpeakerWave3);
        })
        .check();
    }

    #[tear_pbt::test]
    fn bar_panel_devices_mute_scroll_and_drag_match_contract() {
        let pct_gen = gens::u32_range(0..=100).map(|n| Percent::clamped(n as f32 / 100.0));
        let dy_gen = gens::constant_from([f32::NAN, f32::INFINITY, -0.0, 0.0, -12.0, 12.0]);
        let phase_gen = gens::constant_from([
            DragPhase::Start,
            DragPhase::Move,
            DragPhase::Cancel,
            DragPhase::Commit,
        ]);
        let drag_seq_gen = gens::vec(
            gens::tuple((gens::bool(), pct_gen.clone(), phase_gen)),
            0..=10,
        );

        property(
            gens::tuple((
                pct_gen.clone(),
                gens::bool(),
                gens::bool(),
                gens::bool(),
                pct_gen,
                gens::bool(),
                dy_gen,
                drag_seq_gen,
            )),
            |_cx, (out_vol, out_muted, has_input, multi_input, in_vol, in_muted, dy, drags)| {
                let mut h = Harness::<AudioPlugin>::new();
                let snap = sample_snapshot(
                    out_vol.value(),
                    out_muted,
                    has_input,
                    multi_input,
                    in_vol.value(),
                    in_muted,
                );
                h.try_topic(TopicPayload::Audio(Arc::new(snap)))
                    .expect("audio topic");

                let bar = h.render(Surface::MenuBarItem).expect("bar always renders");
                let (press, middle, scroll, bar_icon) = bar
                    .find_map(&mut |n| {
                        if let UiNode::MenuBarItem(item) = n {
                            let icon = item.children.iter().find_map(|c| {
                                if let UiNode::Symbol(s) = c {
                                    Some(s.icon)
                                } else {
                                    None
                                }
                            })?;
                            Some((item.on_press?, item.on_middle_press?, item.on_scroll?, icon))
                        } else {
                            None
                        }
                    })
                    .expect("menu bar actions and symbol");
                prop_assert_eq!(bar_icon, volume_icon(out_vol, out_muted));

                h.dispatch_ui(UiEvent::Press(press));
                h.observe(&[HostEffect::SurfaceToggle(Surface::Panel)]);

                h.dispatch_ui(UiEvent::MiddlePress(middle));
                h.observe(&[HostEffect::AudioSetMuted {
                    muted: !out_muted,
                    scope: AudioScope::Output,
                }]);

                h.dispatch_ui(UiEvent::Scroll { action: scroll, dy });
                match scroll_volume_delta(dy) {
                    Some(delta) => h.observe(&[HostEffect::AudioSetVolume {
                        volume: out_vol.step(delta),
                        scope: AudioScope::Output,
                    }]),
                    None => h.observe(&[]),
                }

                let panel = h.render(Surface::Panel).expect("panel renders");
                let (speakers_id, speakers_sel) =
                    find_list_row(&panel, "Speakers").expect("speakers row");
                let (airpods_id, airpods_sel) =
                    find_list_row(&panel, "AirPods").expect("airpods row");
                prop_assert!(speakers_sel);
                prop_assert!(!airpods_sel);
                h.dispatch_ui(UiEvent::Press(airpods_id));
                h.observe(&[HostEffect::AudioSetDefaultDevice {
                    id: "airpods".to_owned(),
                    scope: AudioScope::Output,
                }]);
                h.dispatch_ui(UiEvent::Press(speakers_id));
                h.observe(&[HostEffect::AudioSetDefaultDevice {
                    id: "speakers".to_owned(),
                    scope: AudioScope::Output,
                }]);

                let out_mute_label = if out_muted {
                    "Unmute output"
                } else {
                    "Mute output"
                };
                let out_mute_id = find_icon_button(&panel, out_mute_label).expect("out mute");
                h.dispatch_ui(UiEvent::Press(out_mute_id));
                h.observe(&[HostEffect::AudioSetMuted {
                    muted: !out_muted,
                    scope: AudioScope::Output,
                }]);

                let (out_slider_id, shown_out) =
                    find_slider(&panel, "Output volume").expect("output slider");
                prop_assert_eq!(shown_out, out_vol);

                let in_slider = find_slider(&panel, "Input volume");
                prop_assert_eq!(in_slider.is_some(), has_input);
                prop_assert_eq!(
                    find_list_row(&panel, "USB Mic").is_some(),
                    has_input && multi_input
                );
                prop_assert_eq!(
                    find_list_row(&panel, "Built-in Mic").is_some(),
                    has_input && multi_input
                );

                for (use_input, pct, phase) in drags {
                    let (scope, action) = if use_input && let Some((id, _)) = in_slider {
                        (AudioScope::Input, id)
                    } else {
                        (AudioScope::Output, out_slider_id)
                    };
                    h.dispatch_ui(UiEvent::Change {
                        action,
                        value: pct,
                        phase,
                    });
                    match phase {
                        DragPhase::Start | DragPhase::Move => {
                            let expected = match scope {
                                AudioScope::Output => ScrubPhase::DraggingOutput(pct),
                                AudioScope::Input => ScrubPhase::DraggingInput(pct),
                            };
                            prop_assert_eq!(h.state().scrub, expected);
                            h.observe(&[]);
                        }
                        DragPhase::Cancel => {
                            prop_assert_eq!(h.state().scrub, ScrubPhase::Idle);
                            h.observe(&[]);
                        }
                        DragPhase::Commit => {
                            prop_assert_eq!(h.state().scrub, ScrubPhase::Idle);
                            h.observe(&[HostEffect::AudioSetVolume { volume: pct, scope }]);
                        }
                    }
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn airplay_loads_only_on_refresh_ignores_stale_ids_and_resets_on_close() {
        property(
            gens::tuple((
                gens::bool(),
                gens::vec(gens::constant("Living Room"), 0..=2),
            )),
            |_cx, (succeed, names)| {
                let mut h = Harness::<AudioPlugin>::new();
                h.try_send(Input::Surface(SurfaceEvent::Opened(Surface::Panel)))
                    .expect("open panel");
                prop_assert_eq!(h.state().airplay, AirplayPhase::Idle);
                h.observe(&[]);

                let idle_panel = h.render(Surface::Panel).expect("panel");
                let refresh_id =
                    find_icon_button(&idle_panel, "Refresh AirPlay").expect("refresh button");
                prop_assert!(!has_label_text(&idle_panel, "Searching..."));
                prop_assert!(!has_label_text(&idle_panel, "No AirPlay devices"));

                h.dispatch_ui(UiEvent::Press(refresh_id));
                let first_id = match h.state().airplay {
                    AirplayPhase::Loading(id) => id,
                    AirplayPhase::Idle | AirplayPhase::Loaded(_) | AirplayPhase::Error(_) => {
                        prop_assert!(false, "expected loading after refresh");
                        return;
                    }
                };
                h.observe(&[HostEffect::AudioLoadAirplay(first_id)]);

                let loading_panel = h.render(Surface::Panel).expect("loading panel");
                prop_assert!(has_label_text(&loading_panel, "Searching..."));

                h.try_send(Input::Surface(SurfaceEvent::Closed(Surface::Panel)))
                    .expect("close panel");
                prop_assert_eq!(h.state().airplay, AirplayPhase::Idle);
                h.observe(&[]);

                h.try_send(Input::Surface(SurfaceEvent::Opened(Surface::Panel)))
                    .expect("reopen panel");
                prop_assert_eq!(h.state().airplay, AirplayPhase::Idle);
                h.observe(&[]);

                h.try_send(Input::Action(AudioEvent::RefreshAirplay))
                    .expect("refresh after reopen");
                let second_id = match h.state().airplay {
                    AirplayPhase::Loading(id) => id,
                    AirplayPhase::Idle | AirplayPhase::Loaded(_) | AirplayPhase::Error(_) => {
                        prop_assert!(false, "expected loading after second refresh");
                        return;
                    }
                };
                prop_assert!(second_id.0 > first_id.0);
                h.observe(&[HostEffect::AudioLoadAirplay(second_id)]);

                h.try_send(Input::AsyncCompleted {
                    id: first_id,
                    result: Ok(AsyncResult::AirplayTargets(vec![AirPlayTarget {
                        name: "Stale Speaker".to_owned(),
                        selected: true,
                    }])),
                })
                .expect("stale reply");
                prop_assert_eq!(h.state().airplay, AirplayPhase::Loading(second_id));

                let targets: Vec<AirPlayTarget> = names
                    .into_iter()
                    .enumerate()
                    .map(|(i, base)| AirPlayTarget {
                        name: format!("{base} {i}"),
                        selected: i == 0,
                    })
                    .collect();
                if succeed {
                    h.try_send(Input::AsyncCompleted {
                        id: second_id,
                        result: Ok(AsyncResult::AirplayTargets(targets.clone())),
                    })
                    .expect("fresh reply");
                    prop_assert_eq!(h.state().airplay, AirplayPhase::Loaded(targets.clone()));

                    let panel = h.render(Surface::Panel).expect("panel");
                    if let Some(first) = targets.first() {
                        let (row_id, selected) =
                            find_list_row(&panel, &first.name).expect("airplay row");
                        prop_assert_eq!(selected, first.selected);
                        let expected_sel_id = h.state().requests.next_req();
                        h.dispatch_ui(UiEvent::Press(row_id));
                        h.observe(&[HostEffect::AudioSelectAirplay {
                            id: expected_sel_id,
                            name: first.name.clone(),
                        }]);
                    } else {
                        prop_assert!(has_label_text(&panel, "No AirPlay devices"));
                    }
                } else {
                    h.try_send(Input::AsyncCompleted {
                        id: second_id,
                        result: Err("boom".to_owned()),
                    })
                    .expect("error reply");
                    prop_assert_eq!(h.state().airplay, AirplayPhase::Error("boom".to_owned()));
                    let panel = h.render(Surface::Panel).expect("error panel");
                    prop_assert!(has_label_text(&panel, "boom"));
                }
                prop_assert!(h.check_invariants().is_ok());
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn quick_eq_presets_follow_selected_output_source() {
        property(gens::constant(()), |_cx, ()| {
            let mut h = Harness::<AudioPlugin>::new();
            let mut snap = sample_snapshot(0.5, false, false, false, 0.0, false);
            snap.output = Some(AudioDeviceState {
                id: "mbp".to_owned(),
                name: "MacBook Pro Speakers".to_owned(),
                transport: "builtin".to_owned(),
                volume: Some(0.5),
                muted: Some(false),
            });
            h.try_topic(TopicPayload::Audio(Arc::new(snap.clone())))
                .expect("speakers topic");
            h.try_send(Input::Action(AudioEvent::SelectQuickEq(1)))
                .expect("eq 1");
            h.observe(&[HostEffect::EmitAction(
                "gary-equalizer:preset:macbook-balanced".to_owned(),
            )]);
            h.try_send(Input::Action(AudioEvent::SelectQuickEq(2)))
                .expect("eq 2");
            h.observe(&[HostEffect::EmitAction(
                "gary-equalizer:preset:warm-full".to_owned(),
            )]);

            snap.output = Some(AudioDeviceState {
                id: "airpods".to_owned(),
                name: "AirPods Pro".to_owned(),
                transport: "bluetooth".to_owned(),
                volume: Some(0.5),
                muted: Some(false),
            });
            h.try_topic(TopicPayload::Audio(Arc::new(snap.clone())))
                .expect("airpods topic");
            h.try_send(Input::Action(AudioEvent::SelectQuickEq(1)))
                .expect("eq 1");
            h.observe(&[HostEffect::EmitAction(
                "gary-equalizer:preset:airpods-pro2-autoeq".to_owned(),
            )]);
            h.try_send(Input::Action(AudioEvent::SelectQuickEq(2)))
                .expect("eq 2");
            h.observe(&[HostEffect::EmitAction(
                "gary-equalizer:preset:warm-full".to_owned(),
            )]);

            snap.output = Some(AudioDeviceState {
                id: "studio-display".to_owned(),
                name: "Studio Display XDR".to_owned(),
                transport: "usb".to_owned(),
                volume: Some(0.5),
                muted: Some(false),
            });
            h.try_topic(TopicPayload::Audio(Arc::new(snap)))
                .expect("studio display topic");
            h.try_send(Input::Action(AudioEvent::SelectQuickEq(1)))
                .expect("eq 1");
            h.observe(&[HostEffect::EmitAction(
                "gary-equalizer:preset:studio-display-flat".to_owned(),
            )]);
            h.try_send(Input::Action(AudioEvent::SelectQuickEq(2)))
                .expect("eq 2");
            h.observe(&[HostEffect::EmitAction(
                "gary-equalizer:preset:warm-full".to_owned(),
            )]);
        })
        .check();
    }
}
