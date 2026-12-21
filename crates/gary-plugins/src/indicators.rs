//! Built-in `gary.indicators` plugin: transient menu bar indicators for Focus, microphone use, and
//! Stay Awake.

use gary_plugin_sdk::{
    AwakeMode, CapabilityName, Effect, GaryPlugin, Icon, Input, MenuBarItem, Never, PluginPresence,
    Surface, Symbol, Tone, TopicCapability, Topics, Ui,
};

const FOCUS_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Focus) {
    Some(cap) => cap,
    None => panic!("focus publishes a topic"),
};

const AUDIO_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Audio) {
    Some(cap) => cap,
    None => panic!("audio publishes a topic"),
};

const POWER_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Power) {
    Some(cap) => cap,
    None => panic!("power publishes a topic"),
};

/// Stateless menu bar item shown only when Focus/DND, microphone use, or Stay Awake is active.
pub struct IndicatorsPlugin;

impl GaryPlugin for IndicatorsPlugin {
    type State = ();
    type Event = Never;
    type Timer = Never;

    const ID: &'static str = "gary.indicators";
    const NAME: &'static str = "Indicators";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] = &[FOCUS_TOPIC, AUDIO_TOPIC, POWER_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ((), Vec::new())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        let effects = match input {
            Input::Action(action) => match action {},
            Input::Surface(_)
            | Input::AsyncCompleted { .. }
            | Input::Topic(_)
            | Input::MediaKey(_) => Vec::new(),
            Input::TimerFired(timer) => match timer {},
        };
        (state, effects)
    }

    fn render(_state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                let focus_active = topics.focus.as_deref().is_some_and(|f| f.active);
                let mic_active = topics
                    .audio
                    .as_deref()
                    .is_some_and(|a| !a.microphone.is_empty());
                let awake_active = topics.power.is_some_and(|m| m != AwakeMode::Off);
                if !focus_active && !mic_active && !awake_active {
                    return;
                }
                ui.menu_bar_item(MenuBarItem::new("Indicators"), |ui| {
                    if focus_active {
                        ui.symbol(Symbol::new(Icon::Moon).size(13.0).tone(Tone::Accent));
                    }
                    if mic_active {
                        ui.symbol(Symbol::new(Icon::Mic).size(13.0).tone(Tone::Warn));
                    }
                    if awake_active {
                        ui.symbol(Symbol::new(Icon::CupSaucer).size(13.0).tone(Tone::Warn));
                    }
                });
            }
            Surface::Panel | Surface::Osd => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{AudioSnapshot, FocusSnapshot, TopicPayload, UiNode};
    use gary_types::AudioMicUser;
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn visibility_and_icon_tones_match_focus_mic_and_awake_state() {
        let mic_user = gens::tuple((
            gens::i32_range(1..=99_999),
            gens::constant_from([None, Some("Zoom"), Some("OBS")]),
            gens::constant_from([None, Some("us.zoom.xos")]),
        ))
        .map(|(pid, app, bundle_id)| AudioMicUser {
            pid,
            app: app.map(str::to_owned),
            bundle_id: bundle_id.map(str::to_owned),
        });

        property(
            gens::tuple((
                gens::bool(),
                gens::bool(),
                gens::constant_from([
                    None,
                    Some(AwakeMode::Off),
                    Some(AwakeMode::System),
                    Some(AwakeMode::Display),
                ]),
                gens::bool(),
                gens::bool(),
                gens::bool(),
                gens::constant_from([None, Some("Do Not Disturb")]),
                gens::vec(mic_user, 1..=3),
            )),
            |_cx,
             (
                focus_active,
                mic_active,
                power,
                focus_present,
                audio_present,
                available,
                name,
                users,
            )| {
                let mut h = Harness::<IndicatorsPlugin>::new();
                prop_assert_eq!(h.render(Surface::MenuBarItem), None);

                if focus_active || focus_present {
                    h.try_topic(TopicPayload::Focus(Arc::new(FocusSnapshot {
                        available,
                        active: focus_active,
                        mode: focus_active
                            .then(|| "com.apple.donotdisturb.mode.default".to_owned()),
                        name: name.map(str::to_owned),
                    })))
                    .expect("focus topic");
                }
                if mic_active || audio_present {
                    h.try_topic(TopicPayload::Audio(Arc::new(AudioSnapshot {
                        microphone: if mic_active { users } else { Vec::new() },
                        ..AudioSnapshot::default()
                    })))
                    .expect("audio topic");
                }
                if let Some(mode) = power {
                    h.try_topic(TopicPayload::Power(mode)).expect("power topic");
                }

                let awake_active = power.is_some_and(|m| m != AwakeMode::Off);
                let rendered = h.render(Surface::MenuBarItem);
                if !focus_active && !mic_active && !awake_active {
                    prop_assert_eq!(rendered, None);
                    return;
                }

                let Some(UiNode::MenuBarItem(item)) = rendered else {
                    prop_assert!(false, "expected MenuBarItem root when active");
                    return;
                };
                prop_assert_eq!(item.label.as_str(), "Indicators");
                prop_assert!(item.on_press.is_none());
                prop_assert!(item.on_middle_press.is_none());

                let icons: Vec<(Icon, Option<f32>, Option<Tone>)> = item
                    .children
                    .iter()
                    .map(|node| {
                        if let UiNode::Symbol(sym) = node {
                            Some((sym.icon, sym.size, sym.tone))
                        } else {
                            None
                        }
                    })
                    .collect::<Option<Vec<_>>>()
                    .expect("only Symbol children");

                let mut expected = Vec::new();
                if focus_active {
                    expected.push((Icon::Moon, Some(13.0), Some(Tone::Accent)));
                }
                if mic_active {
                    expected.push((Icon::Mic, Some(13.0), Some(Tone::Warn)));
                }
                if awake_active {
                    expected.push((Icon::CupSaucer, Some(13.0), Some(Tone::Warn)));
                }
                prop_assert_eq!(icons, expected);
            },
        )
        .check();
    }
}
