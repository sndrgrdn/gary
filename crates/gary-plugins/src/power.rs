//! Built-in `gary.power` plugin: menu bar battery indicator and power/stay-awake panel.

use gary_plugin_sdk::{
    AwakeMode, BatterySnapshot, CapabilityName, Effect, GaryPlugin, Icon, Input, ListRow,
    MenuBarItem, Never, PluginPresence, PowerAction, Segmented, Stack, Surface, Symbol, Tone,
    TopicCapability, Topics, Ui,
};

const BATTERY_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Battery) {
    Some(cap) => cap,
    None => panic!("battery publishes a topic"),
};

const POWER_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Power) {
    Some(cap) => cap,
    None => panic!("power publishes a topic"),
};

const PANEL_WIDTH: f32 = 264.0;
const AWAKE_LABELS: [&str; 3] = ["Off", "System", "Display"];
const POWER_ROWS: [(&str, Icon, PowerAction); 4] = [
    ("Lock Screen", Icon::Lock, PowerAction::Lock),
    ("Sleep", Icon::Moon, PowerAction::Sleep),
    ("Restart", Icon::RotateCcw, PowerAction::Restart),
    ("Shut Down", Icon::Power, PowerAction::ShutDown),
];

/// Pure state machine state for [`PowerPlugin`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerState {
    pub awake: AwakeMode,
}

/// UI actions emitted by [`PowerPlugin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerEvent {
    TogglePanel,
    SetAwake(AwakeMode),
    Execute(PowerAction),
}

/// Menu bar battery item and panel for Stay Awake modes and system power actions.
pub struct PowerPlugin;

impl GaryPlugin for PowerPlugin {
    type State = PowerState;
    type Event = PowerEvent;
    type Timer = Never;

    const ID: &'static str = "gary.power";
    const NAME: &'static str = "Power";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Power];
    const SUBSCRIBES: &'static [TopicCapability] = &[BATTERY_TOPIC, POWER_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (PowerState::default(), Vec::new())
    }

    fn step(
        mut state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(PowerEvent::TogglePanel) => {
                (state, vec![Effect::SurfaceToggle(Surface::Panel)])
            }
            Input::Action(PowerEvent::SetAwake(mode)) => {
                state.awake = mode;
                (state, vec![Effect::PowerSetAwake(mode)])
            }
            Input::Action(PowerEvent::Execute(action)) => (
                state,
                vec![
                    Effect::SurfaceHide(Surface::Panel),
                    Effect::PowerExecute(action),
                ],
            ),
            Input::Topic(_) => {
                if let Some(live) = topics.power {
                    state.awake = live;
                }
                (state, Vec::new())
            }
            Input::Surface(_) | Input::AsyncCompleted { .. } | Input::MediaKey(_) => {
                (state, Vec::new())
            }
            Input::TimerFired(timer) => match timer {},
        }
    }

    fn render(state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                let (icon, tone) = battery_icon_and_tone(topics.battery.as_deref());
                ui.menu_bar_item(
                    MenuBarItem::new("Power").on_press(PowerEvent::TogglePanel),
                    |ui| {
                        ui.symbol(Symbol::new(icon).size(13.5).tone(tone));
                    },
                );
            }
            Surface::Panel => {
                ui.panel(PANEL_WIDTH, |ui| {
                    match battery_subtitle(topics.battery.as_deref()) {
                        Some(subtitle) => ui.panel_header_subtitle("Power", subtitle),
                        None => ui.panel_header("Power"),
                    }
                    ui.col(Stack::gap(6.0), |ui| {
                        ui.section_label("Stay awake");
                        let active_awake = topics.power.unwrap_or(state.awake);
                        ui.segmented(
                            Segmented::new(AWAKE_LABELS, awake_index(active_awake))
                                .on_select(|idx| PowerEvent::SetAwake(awake_from_index(idx))),
                        );
                    });
                    ui.hairline();
                    ui.col(Stack::gap(2.0), |ui| {
                        for (label, icon, action) in POWER_ROWS {
                            ui.list_row(
                                ListRow::new(label)
                                    .icon(icon)
                                    .on_press(PowerEvent::Execute(action)),
                            );
                        }
                    });
                });
            }
            Surface::Osd => {}
        }
    }
}

const fn awake_index(mode: AwakeMode) -> u32 {
    match mode {
        AwakeMode::Off => 0,
        AwakeMode::System => 1,
        AwakeMode::Display => 2,
    }
}

const fn awake_from_index(idx: u32) -> AwakeMode {
    match idx {
        1 => AwakeMode::System,
        2 => AwakeMode::Display,
        _ => AwakeMode::Off,
    }
}

fn clamped_percent(raw: Option<f64>) -> Option<f64> {
    raw.filter(|p| p.is_finite()).map(|p| p.clamp(0.0, 100.0))
}

fn battery_icon_and_tone(snap: Option<&BatterySnapshot>) -> (Icon, Tone) {
    let Some(bat) = snap.filter(|b| b.present) else {
        return (Icon::Bolt, Tone::Fg);
    };
    if bat.charging {
        return (Icon::BatteryCharging, Tone::Good);
    }
    if bat.source.eq_ignore_ascii_case("ac") {
        return (Icon::BatteryCharging, Tone::Fg);
    }
    let pct = clamped_percent(bat.percent);
    let icon = match pct {
        Some(p) if p >= 87.5 => Icon::BatteryFull,
        Some(p) if p >= 62.5 => Icon::Battery75,
        Some(p) if p >= 37.5 => Icon::Battery50,
        Some(p) if p >= 12.5 => Icon::Battery25,
        Some(_) | None => Icon::Battery0,
    };
    let tone = match pct {
        Some(p) if p <= 20.0 => Tone::Warn,
        Some(_) | None => Tone::Fg,
    };
    (icon, tone)
}

fn battery_subtitle(snap: Option<&BatterySnapshot>) -> Option<String> {
    let bat = snap?;
    if !bat.present {
        return Some("AC Power".to_owned());
    }
    let status = if bat.charging {
        Some("Charging")
    } else if bat.source.eq_ignore_ascii_case("ac") {
        Some("AC Power")
    } else {
        None
    };
    let text = match (clamped_percent(bat.percent), status) {
        (Some(p), Some(s)) => format!("{}% · {s}", p.round() as u32),
        (Some(p), None) => format!("{}%", p.round() as u32),
        (None, Some(s)) => s.to_owned(),
        (None, None) => "Battery".to_owned(),
    };
    Some(text)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{ActionId, HostEffect, PanelTrailing, TopicPayload, UiEvent, UiNode};
    use tear_pbt::prelude::*;

    fn find_bar_symbol(tree: &UiNode) -> Option<(ActionId, Icon, Tone)> {
        tree.find_map(&mut |n| {
            if let UiNode::MenuBarItem(item) = n
                && item.label == "Power"
            {
                let (icon, tone) = item.children.iter().find_map(|c| {
                    if let UiNode::Symbol(s) = c {
                        Some((s.icon, s.tone?))
                    } else {
                        None
                    }
                })?;
                Some((item.on_press?, icon, tone))
            } else {
                None
            }
        })
    }

    fn find_segmented(tree: &UiNode) -> Option<(ActionId, Vec<String>, u32)> {
        tree.find_map(&mut |n| {
            if let UiNode::Segmented(s) = n {
                Some((s.on_select?, s.options.clone(), s.selected))
            } else {
                None
            }
        })
    }

    fn find_list_row(tree: &UiNode, label: &str) -> Option<(ActionId, Icon)> {
        tree.find_map(&mut |n| {
            if let UiNode::ListRow(row) = n
                && row.label == label
            {
                Some((row.on_press?, row.icon?))
            } else {
                None
            }
        })
    }

    fn find_header(tree: &UiNode) -> Option<(String, Option<String>)> {
        tree.find_map(&mut |n| {
            if let UiNode::PanelHeader(hdr) = n {
                let subtitle = match &hdr.trailing {
                    Some(PanelTrailing::Subtitle(s)) => Some(s.clone()),
                    Some(PanelTrailing::Node(_)) | None => None,
                };
                Some((hdr.title.clone(), subtitle))
            } else {
                None
            }
        })
    }

    #[tear_pbt::test]
    fn battery_icon_tone_and_subtitle_cover_all_states() {
        let pct_gen = gens::one_of([
            gens::constant(None),
            gens::constant(Some(f64::NAN)),
            gens::constant(Some(f64::INFINITY)),
            gens::constant(Some(-5.0)),
            gens::constant(Some(105.0)),
            gens::i32_range(0..=100).map(|p| Some(f64::from(p))),
        ]);
        let source_gen = gens::constant_from(["battery", "ac"]);

        property(
            gens::tuple((gens::bool(), pct_gen, gens::bool(), source_gen)),
            |_cx, (present, percent, charging, source)| {
                let snap = BatterySnapshot {
                    present,
                    percent,
                    charging,
                    source: source.to_owned(),
                };
                let (icon, tone) = battery_icon_and_tone(Some(&snap));
                let subtitle = battery_subtitle(Some(&snap));

                if !present {
                    prop_assert_eq!(icon, Icon::Bolt);
                    prop_assert_eq!(tone, Tone::Fg);
                    prop_assert_eq!(subtitle, Some("AC Power".to_owned()));
                } else if charging {
                    let norm = clamped_percent(percent);
                    prop_assert_eq!(icon, Icon::BatteryCharging);
                    prop_assert_eq!(tone, Tone::Good);
                    match norm {
                        Some(p) => {
                            prop_assert_eq!(
                                subtitle,
                                Some(format!("{}% · Charging", p.round() as u32))
                            );
                        }
                        None => prop_assert_eq!(subtitle, Some("Charging".to_owned())),
                    }
                } else if source.eq_ignore_ascii_case("ac") {
                    prop_assert_eq!(icon, Icon::BatteryCharging);
                    prop_assert_eq!(tone, Tone::Fg);
                } else {
                    let norm = clamped_percent(percent);
                    match norm {
                        Some(p) if p <= 20.0 => prop_assert_eq!(tone, Tone::Warn),
                        Some(_) | None => prop_assert_eq!(tone, Tone::Fg),
                    }
                    match norm {
                        Some(p) if p >= 87.5 => prop_assert_eq!(icon, Icon::BatteryFull),
                        Some(p) if p >= 62.5 => prop_assert_eq!(icon, Icon::Battery75),
                        Some(p) if p >= 37.5 => prop_assert_eq!(icon, Icon::Battery50),
                        Some(p) if p >= 12.5 => prop_assert_eq!(icon, Icon::Battery25),
                        Some(_) | None => prop_assert_eq!(icon, Icon::Battery0),
                    }
                }

                let mut h = Harness::<PowerPlugin>::new();
                h.try_topic(TopicPayload::Battery(Arc::new(snap)))
                    .expect("battery topic");
                let bar = h.render(Surface::MenuBarItem).expect("bar renders");
                let (_, bar_icon, bar_tone) = find_bar_symbol(&bar).expect("power bar item");
                prop_assert_eq!(bar_icon, icon);
                prop_assert_eq!(bar_tone, tone);

                let panel = h.render(Surface::Panel).expect("panel renders");
                let (title, actual_sub) = find_header(&panel).expect("panel header");
                prop_assert_eq!(title, "Power");
                prop_assert_eq!(actual_sub, subtitle);
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn bar_icon_defaults_to_bolt_without_topic_and_stay_awake_and_actions_hold() {
        let mode_gen = gens::constant_from([AwakeMode::Off, AwakeMode::System, AwakeMode::Display]);
        let row_gen = gens::constant_from(POWER_ROWS);
        let steps_gen = gens::vec(
            gens::one_of([
                mode_gen.map(PowerEvent::SetAwake),
                row_gen.map(|(_, _, action)| PowerEvent::Execute(action)),
                gens::constant(PowerEvent::TogglePanel),
            ]),
            0..=16,
        );

        property(steps_gen, |_cx, steps| {
            let mut h = Harness::<PowerPlugin>::new();
            let bar = h.render(Surface::MenuBarItem).expect("bar renders");
            let (bar_press, bar_icon, bar_tone) = find_bar_symbol(&bar).expect("power bar item");
            prop_assert_eq!(bar_icon, Icon::Bolt);
            prop_assert_eq!(bar_tone, Tone::Fg);

            let empty_panel = h.render(Surface::Panel).expect("panel renders");
            prop_assert_eq!(find_header(&empty_panel), Some(("Power".to_owned(), None)));

            let mut expected_awake = AwakeMode::Off;
            for step in steps {
                let panel = h.render(Surface::Panel).expect("panel renders");
                let (seg_action, options, selected) =
                    find_segmented(&panel).expect("stay awake segmented control");
                prop_assert_eq!(options, vec!["Off", "System", "Display"]);
                prop_assert_eq!(selected, awake_index(expected_awake));

                match step {
                    PowerEvent::TogglePanel => {
                        h.dispatch_ui(UiEvent::Press(bar_press));
                        h.observe(&[HostEffect::SurfaceToggle(Surface::Panel)]);
                    }
                    PowerEvent::SetAwake(mode) => {
                        h.dispatch_ui(UiEvent::Select {
                            action: seg_action,
                            index: awake_index(mode),
                        });
                        expected_awake = mode;
                        h.observe(&[HostEffect::PowerSetAwake(mode)]);
                    }
                    PowerEvent::Execute(action) => {
                        let (label, icon, _) = POWER_ROWS
                            .into_iter()
                            .find(|(_, _, a)| *a == action)
                            .expect("power row");
                        let (row_press, row_icon) =
                            find_list_row(&panel, label).expect("power list row");
                        prop_assert_eq!(row_icon, icon);
                        h.dispatch_ui(UiEvent::Press(row_press));
                        h.observe(&[
                            HostEffect::SurfaceHide(Surface::Panel),
                            HostEffect::PowerExecute(action),
                        ]);
                    }
                }
                prop_assert_eq!(h.state().awake, expected_awake);
                prop_assert!(h.check_invariants().is_ok());
            }
        })
        .check();
    }
}
