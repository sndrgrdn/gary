//! Built-in `gary.monitor` plugin: menu bar display brightness item and per-display panel.

use gary_plugin_sdk::{
    Align, CapabilityName, DragPhase, Effect, GaryPlugin, Icon, IconButton, Input,
    InvariantViolation, Label, MenuBarItem, Never, Percent, PluginPresence, Slider, Stack, Surface,
    SurfaceEvent, Symbol, Tone, TopicCapability, Topics, Ui,
};
use gary_types::{BrightnessDisplay, ensure};

const BRIGHTNESS_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Brightness)
{
    Some(cap) => cap,
    None => panic!("brightness publishes a topic"),
};

const BRIGHTNESS_STEP: f32 = 0.05;
const PANEL_WIDTH: f32 = 296.0;

/// Explicit slider drag state machine for [`MonitorPlugin`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MonitorState {
    #[default]
    Idle,
    Dragging {
        display: Option<String>,
        value: Percent,
    },
}

/// UI actions emitted by [`MonitorPlugin`].
#[derive(Clone, Debug, PartialEq)]
pub enum MonitorEvent {
    TogglePanel,
    ScrollPrimary(f32),
    SetBrightness {
        display: String,
        level: Percent,
        phase: DragPhase,
    },
}

/// Menu bar item and panel for per-display brightness control.
pub struct MonitorPlugin;

impl GaryPlugin for MonitorPlugin {
    type State = MonitorState;
    type Event = MonitorEvent;
    type Timer = Never;

    const ID: &'static str = "gary.monitor";
    const NAME: &'static str = "Monitor";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Brightness];
    const SUBSCRIBES: &'static [TopicCapability] = &[BRIGHTNESS_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (MonitorState::Idle, Vec::new())
    }

    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation> {
        if let MonitorState::Dragging {
            display: Some(id), ..
        } = state
        {
            ensure(!id.trim().is_empty(), "MonitorPlugin", || {
                "dragging brightness for empty display id".into()
            })?;
        }
        Ok(())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(MonitorEvent::TogglePanel) => {
                (state, vec![Effect::SurfaceToggle(Surface::Panel)])
            }
            Input::Action(MonitorEvent::ScrollPrimary(dy)) => {
                let effects = match (scroll_delta(dy), primary_brightness(topics)) {
                    (Some(delta), Some(current)) => vec![Effect::BrightnessSet {
                        level: current.step(delta),
                        display: None,
                    }],
                    (Some(_), None) | (None, Some(_) | None) => Vec::new(),
                };
                (state, effects)
            }
            Input::Action(MonitorEvent::SetBrightness {
                display,
                level,
                phase,
            }) => match phase {
                DragPhase::Start | DragPhase::Move => (
                    MonitorState::Dragging {
                        display: Some(display),
                        value: level,
                    },
                    Vec::new(),
                ),
                DragPhase::Cancel => (MonitorState::Idle, Vec::new()),
                DragPhase::Commit => (
                    MonitorState::Idle,
                    vec![Effect::BrightnessSet {
                        level,
                        display: Some(display),
                    }],
                ),
            },
            Input::Surface(SurfaceEvent::Closed(Surface::Panel)) => {
                (MonitorState::Idle, Vec::new())
            }
            Input::Surface(
                SurfaceEvent::Opened(Surface::Panel | Surface::MenuBarItem | Surface::Osd)
                | SurfaceEvent::Closed(Surface::MenuBarItem | Surface::Osd),
            ) => (state, Vec::new()),
            Input::Topic(_) => {
                let next = match state {
                    MonitorState::Dragging {
                        display: Some(ref id),
                        ..
                    } if !controllable_displays(topics).any(|(d, _)| d.id == *id) => {
                        MonitorState::Idle
                    }
                    MonitorState::Idle
                    | MonitorState::Dragging {
                        display: Some(_) | None,
                        ..
                    } => state,
                };
                (next, Vec::new())
            }
            Input::AsyncCompleted { .. } | Input::MediaKey(_) => (state, Vec::new()),
            Input::TimerFired(timer) => match timer {},
        }
    }

    fn render(state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                ui.menu_bar_item(
                    MenuBarItem::new("Monitor")
                        .on_press(MonitorEvent::TogglePanel)
                        .on_scroll(MonitorEvent::ScrollPrimary),
                    |ui| {
                        ui.symbol(Symbol::new(Icon::Display).size(13.5).tone(Tone::Fg));
                    },
                );
            }
            Surface::Panel => {
                ui.panel(PANEL_WIDTH, |ui| {
                    ui.panel_header("Displays");
                    let displays: Vec<_> = controllable_displays(topics).collect();
                    if displays.is_empty() {
                        ui.empty_state(Icon::Display, "No controllable displays");
                        return;
                    }
                    for (idx, (display, live_level)) in displays.into_iter().enumerate() {
                        if idx > 0 {
                            ui.hairline();
                        }
                        let label = display_label(display);
                        let level = displayed_level(state, &display.id, live_level);
                        let display_id = display.id.clone();
                        ui.col(Stack::gap(6.0), |ui| {
                            ui.section_label(label);
                            ui.row(Stack::gap(8.0).align(Align::Center), |ui| {
                                ui.icon_button(
                                    IconButton::new(brightness_icon(level), label)
                                        .size(18.0)
                                        .icon_size(13.5)
                                        .tone(Tone::Fg),
                                );
                                ui.slider(Slider::new(level, label).on_drag(move |pct, phase| {
                                    MonitorEvent::SetBrightness {
                                        display: display_id.clone(),
                                        level: pct,
                                        phase,
                                    }
                                }));
                                ui.label(
                                    Label::new(level.pct())
                                        .size(11.5)
                                        .tabular()
                                        .tone(Tone::FgMuted)
                                        .width(34.0)
                                        .align(Align::End),
                                );
                            });
                        });
                    }
                });
            }
            Surface::Osd => {}
        }
    }
}

fn controllable_displays(topics: &Topics) -> impl Iterator<Item = (&BrightnessDisplay, Percent)> {
    topics
        .brightness
        .iter()
        .flat_map(|snap| snap.displays.iter())
        .filter_map(|d| d.brightness.map(|raw| (d, Percent::clamped(raw))))
}

fn primary_brightness(topics: &Topics) -> Option<Percent> {
    controllable_displays(topics)
        .find(|(d, _)| d.builtin)
        .or_else(|| controllable_displays(topics).next())
        .map(|(_, level)| level)
}

fn display_label(display: &BrightnessDisplay) -> &str {
    if display.builtin {
        "Built-in Display"
    } else {
        display.id.as_str()
    }
}

fn displayed_level(state: &MonitorState, display_id: &str, live: Percent) -> Percent {
    match state {
        MonitorState::Dragging {
            display: Some(active),
            value,
        } if active == display_id => *value,
        MonitorState::Idle
        | MonitorState::Dragging {
            display: Some(_) | None,
            ..
        } => live,
    }
}

fn scroll_delta(dy: f32) -> Option<f32> {
    if !dy.is_finite() || dy == 0.0 {
        return None;
    }
    Some(if dy > 0.0 {
        BRIGHTNESS_STEP
    } else {
        -BRIGHTNESS_STEP
    })
}

fn brightness_icon(level: Percent) -> Icon {
    if level.value() < 0.5 {
        Icon::SunMin
    } else {
        Icon::SunMax
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{
        ActionId, BrightnessSnapshot, HostEffect, TopicPayload, UiEvent, UiNode,
    };
    use tear_pbt::prelude::*;

    fn find_slider(tree: &UiNode, label: &str) -> Option<(ActionId, Percent)> {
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

    fn find_empty_message(tree: &UiNode) -> Option<String> {
        tree.find_map(&mut |n| {
            if let UiNode::EmptyState(e) = n {
                Some(e.message.clone())
            } else {
                None
            }
        })
    }

    fn find_bar_actions(tree: &UiNode) -> Option<(ActionId, ActionId, Icon, Tone)> {
        tree.find_map(&mut |n| {
            if let UiNode::MenuBarItem(item) = n {
                let (icon, tone) = item.children.iter().find_map(|c| {
                    if let UiNode::Symbol(s) = c {
                        Some((s.icon, s.tone.unwrap_or(Tone::Fg)))
                    } else {
                        None
                    }
                })?;
                Some((item.on_press?, item.on_scroll?, icon, tone))
            } else {
                None
            }
        })
    }

    fn sample_snapshot(builtin_level: Option<f32>, ext_level: Option<f32>) -> BrightnessSnapshot {
        let mut displays = Vec::new();
        if let Some(level) = builtin_level {
            displays.push(BrightnessDisplay {
                id: "cg-1".to_owned(),
                builtin: true,
                brightness: Some(level),
            });
        }
        if let Some(level) = ext_level {
            displays.push(BrightnessDisplay {
                id: "cg-2".to_owned(),
                builtin: false,
                brightness: Some(level),
            });
        }
        BrightnessSnapshot { displays }
    }

    #[tear_pbt::test]
    fn scroll_steps_primary_display_and_ignores_invalid_deltas() {
        let pct_gen = gens::u32_range(0..=100).map(|n| Percent::clamped(n as f32 / 100.0));
        let dy_gen = gens::constant_from([
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -0.0,
            0.0,
            -12.0,
            12.0,
        ]);

        property(
            gens::tuple((gens::bool(), pct_gen, dy_gen)),
            |_cx, (has_builtin, primary_pct, dy)| {
                let mut h = Harness::<MonitorPlugin>::new();
                let snap = if has_builtin {
                    sample_snapshot(Some(primary_pct.value()), Some(0.2))
                } else {
                    sample_snapshot(None, Some(primary_pct.value()))
                };
                h.try_topic(TopicPayload::Brightness(Arc::new(snap)))
                    .expect("brightness topic");

                let bar = h.render(Surface::MenuBarItem).expect("bar renders");
                let (press, scroll, icon, tone) = find_bar_actions(&bar).expect("bar item");
                prop_assert_eq!(icon, Icon::Display);
                prop_assert_eq!(tone, Tone::Fg);

                h.dispatch_ui(UiEvent::Press(press));
                h.observe(&[HostEffect::SurfaceToggle(Surface::Panel)]);

                h.dispatch_ui(UiEvent::Scroll { action: scroll, dy });
                match scroll_delta(dy) {
                    Some(delta) => h.observe(&[HostEffect::BrightnessSet {
                        level: primary_pct.step(delta),
                        display: None,
                    }]),
                    None => h.observe(&[]),
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn slider_drag_transitions_per_display_and_resets_on_panel_close() {
        let pct_gen = gens::u32_range(0..=100).map(|n| Percent::clamped(n as f32 / 100.0));
        let phase_gen = gens::constant_from([
            DragPhase::Start,
            DragPhase::Move,
            DragPhase::Cancel,
            DragPhase::Commit,
        ]);
        let seq_gen = gens::vec(
            gens::tuple((gens::bool(), pct_gen.clone(), phase_gen)),
            1..=10,
        );

        property(
            gens::tuple((pct_gen.clone(), pct_gen, seq_gen)),
            |_cx, (builtin_pct, ext_pct, steps)| {
                let mut h = Harness::<MonitorPlugin>::new();
                let snap = sample_snapshot(Some(builtin_pct.value()), Some(ext_pct.value()));
                h.try_topic(TopicPayload::Brightness(Arc::new(snap)))
                    .expect("brightness topic");

                let panel = h.render(Surface::Panel).expect("panel renders");
                let (builtin_action, shown_builtin) =
                    find_slider(&panel, "Built-in Display").expect("builtin slider");
                let (ext_action, shown_ext) = find_slider(&panel, "cg-2").expect("ext slider");
                prop_assert_eq!(shown_builtin, builtin_pct);
                prop_assert_eq!(shown_ext, ext_pct);

                for (target_ext, pct, phase) in steps {
                    let (action, expected_id) = if target_ext {
                        (ext_action, "cg-2")
                    } else {
                        (builtin_action, "cg-1")
                    };
                    h.dispatch_ui(UiEvent::Change {
                        action,
                        value: pct,
                        phase,
                    });
                    match phase {
                        DragPhase::Start | DragPhase::Move => {
                            prop_assert_eq!(
                                h.state(),
                                &MonitorState::Dragging {
                                    display: Some(expected_id.to_owned()),
                                    value: pct,
                                }
                            );
                            h.observe(&[]);

                            let rendered = h.render(Surface::Panel).expect("panel during drag");
                            let (_, b_val) =
                                find_slider(&rendered, "Built-in Display").expect("builtin");
                            let (_, e_val) = find_slider(&rendered, "cg-2").expect("ext");
                            if target_ext {
                                prop_assert_eq!(b_val, builtin_pct);
                                prop_assert_eq!(e_val, pct);
                            } else {
                                prop_assert_eq!(b_val, pct);
                                prop_assert_eq!(e_val, ext_pct);
                            }
                        }
                        DragPhase::Cancel => {
                            prop_assert_eq!(h.state(), &MonitorState::Idle);
                            h.observe(&[]);
                        }
                        DragPhase::Commit => {
                            prop_assert_eq!(h.state(), &MonitorState::Idle);
                            h.observe(&[HostEffect::BrightnessSet {
                                level: pct,
                                display: Some(expected_id.to_owned()),
                            }]);
                        }
                    }
                }

                h.dispatch_ui(UiEvent::Change {
                    action: ext_action,
                    value: Percent::clamped(0.42),
                    phase: DragPhase::Start,
                });
                prop_assert_eq!(
                    h.state(),
                    &MonitorState::Dragging {
                        display: Some("cg-2".to_owned()),
                        value: Percent::clamped(0.42),
                    }
                );

                h.try_send(Input::Surface(SurfaceEvent::Closed(Surface::Panel)))
                    .expect("close panel");
                prop_assert_eq!(h.state(), &MonitorState::Idle);
                h.observe(&[]);

                h.dispatch_ui(UiEvent::Change {
                    action: ext_action,
                    value: Percent::clamped(0.3),
                    phase: DragPhase::Move,
                });
                h.try_topic(TopicPayload::Brightness(Arc::new(sample_snapshot(
                    Some(0.5),
                    None,
                ))))
                .expect("unplug ext");
                prop_assert_eq!(h.state(), &MonitorState::Idle);
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn empty_or_uncontrollable_displays_render_empty_state_and_ignore_scroll() {
        let mode_gen = gens::u32_range(0..=2);
        property(mode_gen, |_cx, mode| {
            let mut h = Harness::<MonitorPlugin>::new();
            match mode {
                0 => {}
                1 => {
                    h.try_topic(TopicPayload::Brightness(Arc::new(
                        BrightnessSnapshot::default(),
                    )))
                    .expect("empty topic");
                }
                _ => {
                    h.try_topic(TopicPayload::Brightness(Arc::new(BrightnessSnapshot {
                        displays: vec![BrightnessDisplay {
                            id: "cg-9".to_owned(),
                            builtin: false,
                            brightness: None,
                        }],
                    })))
                    .expect("uncontrollable topic");
                }
            }

            let panel = h.render(Surface::Panel).expect("panel renders");
            prop_assert_eq!(
                find_empty_message(&panel).as_deref(),
                Some("No controllable displays")
            );

            let bar = h.render(Surface::MenuBarItem).expect("bar renders");
            let (_, scroll, _, _) = find_bar_actions(&bar).expect("bar item");
            h.dispatch_ui(UiEvent::Scroll {
                action: scroll,
                dy: 10.0,
            });
            h.observe(&[]);
        })
        .check();
    }
}
