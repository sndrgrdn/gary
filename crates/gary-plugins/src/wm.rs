//! Built-in `gary.wm` plugin: menu bar workspace switcher backed by `carapace.sock`.

use gary_plugin_sdk::{
    Align, CapabilityName, Effect, GaryPlugin, Icon, Input, Label, MenuBarItem, Never,
    PluginPresence, Stack, Surface, Symbol, Tone, TopicCapability, Topics, Ui, Weight,
};

const WM_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Wm) {
    Some(cap) => cap,
    None => panic!("wm publishes a topic"),
};

/// UI actions emitted by [`WmPlugin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WmEvent {
    SwitchWorkspace(String),
}

/// Stateless menu bar item displaying workspaces reported by `gary-wm`.
pub struct WmPlugin;

impl GaryPlugin for WmPlugin {
    type State = ();
    type Event = WmEvent;
    type Timer = Never;

    const ID: &'static str = "gary.wm";
    const NAME: &'static str = "Gary WM";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Wm];
    const SUBSCRIBES: &'static [TopicCapability] = &[WM_TOPIC];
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
            Input::Action(WmEvent::SwitchWorkspace(id)) => vec![Effect::WmSwitchWorkspace(id)],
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
                let Some(wm) = topics.wm.as_deref() else {
                    return;
                };
                if !wm.running || wm.workspaces.is_empty() {
                    return;
                }
                ui.row(Stack::gap(2.0).align(Align::Center), |ui| {
                    for ws in &wm.workspaces {
                        ui.menu_bar_item(
                            MenuBarItem::new(format!("Workspace {}", ws.id))
                                .active(ws.focused)
                                .px(6.0)
                                .on_press(WmEvent::SwitchWorkspace(ws.id.clone())),
                            |ui| {
                                if ws.focused {
                                    ui.symbol(Symbol::new(Icon::Dot).size(6.0).tone(Tone::Fg));
                                } else {
                                    let (weight, tone) = if ws.occupied {
                                        (Weight::Medium, Tone::FgSecondary)
                                    } else {
                                        (Weight::Regular, Tone::FgMuted)
                                    };
                                    ui.label(
                                        Label::new(&ws.id)
                                            .size(12.5)
                                            .tabular()
                                            .weight(weight)
                                            .tone(tone),
                                    );
                                }
                            },
                        );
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
    use gary_plugin_sdk::{HostEffect, TopicPayload, UiEvent, UiNode, WmSnapshot, WorkspaceInfo};
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn visibility_dot_and_switch_effect_hold_for_all_snapshots() {
        let ws = gens::tuple((
            gens::constant_from(["1", "2", "3", "4"]),
            gens::bool(),
            gens::bool(),
        ))
        .map(|(id, focused, occupied)| WorkspaceInfo {
            id: id.to_owned(),
            focused,
            visible: focused,
            occupied,
            monitor: "1".to_owned(),
        });
        property(
            gens::tuple((gens::bool(), gens::vec(ws, 0..=5))),
            |_cx, (running, workspaces)| {
                let mut h = Harness::<WmPlugin>::new();
                prop_assert_eq!(h.render(Surface::MenuBarItem), None);
                h.try_topic(TopicPayload::Wm(Arc::new(WmSnapshot {
                    running,
                    workspaces: workspaces.clone(),
                })))
                .expect("topic");
                let rendered = h.render(Surface::MenuBarItem);
                if !running || workspaces.is_empty() {
                    prop_assert_eq!(rendered, None);
                    return;
                }
                let bar = rendered.expect("bar tree");
                prop_assert_eq!(
                    bar.find_map(
                        &mut |n| matches!(n, UiNode::Symbol(s) if s.icon == Icon::Dot)
                            .then_some(())
                    )
                    .is_some(),
                    workspaces.iter().any(|w| w.focused)
                );
                let first = workspaces.first().expect("non-empty");
                let press = bar
                    .find_map(&mut |n| {
                        if let UiNode::MenuBarItem(p) = n
                            && p.label == format!("Workspace {}", first.id)
                        {
                            p.on_press
                        } else {
                            None
                        }
                    })
                    .expect("first workspace press");
                h.dispatch_ui(UiEvent::Press(press));
                h.observe(&[HostEffect::WmSwitchWorkspace(first.id.clone())]);
            },
        )
        .check();
    }
}
