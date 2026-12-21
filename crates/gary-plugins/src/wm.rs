//! Built-in `gary.wm` plugin: menu bar workspace switcher backed by `gary-wm.sock`.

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

    fn sample_wm(running: bool, workspaces: Vec<WorkspaceInfo>) -> TopicPayload {
        TopicPayload::Wm(Arc::new(WmSnapshot {
            running,
            workspaces,
        }))
    }

    #[test]
    fn hidden_until_running_with_workspaces() {
        let mut h = Harness::<WmPlugin>::new();
        assert_eq!(h.render(Surface::MenuBarItem), None);

        h.try_topic(sample_wm(false, Vec::new())).expect("topic");
        assert_eq!(h.render(Surface::MenuBarItem), None);

        h.try_topic(sample_wm(true, Vec::new())).expect("topic");
        assert_eq!(h.render(Surface::MenuBarItem), None);
    }

    #[test]
    fn renders_dot_for_focused_and_switches_on_press() {
        let mut h = Harness::<WmPlugin>::new();
        h.try_topic(sample_wm(
            true,
            vec![
                WorkspaceInfo {
                    id: "1".to_owned(),
                    focused: false,
                    visible: false,
                    occupied: true,
                    monitor: "1".to_owned(),
                },
                WorkspaceInfo {
                    id: "2".to_owned(),
                    focused: true,
                    visible: true,
                    occupied: true,
                    monitor: "1".to_owned(),
                },
                WorkspaceInfo {
                    id: "3".to_owned(),
                    focused: false,
                    visible: false,
                    occupied: false,
                    monitor: "1".to_owned(),
                },
            ],
        ))
        .expect("topic");

        let bar = h.render(Surface::MenuBarItem).expect("bar tree");
        assert!(
            bar.find_map(
                &mut |n| matches!(n, UiNode::Symbol(s) if s.icon == Icon::Dot).then_some(())
            )
            .is_some()
        );
        assert!(
            bar.find_map(&mut |n| {
                matches!(n, UiNode::Label(l) if l.text == "1" && l.tone == Some(Tone::FgSecondary))
                    .then_some(())
            })
            .is_some()
        );
        assert!(
            bar.find_map(&mut |n| {
                matches!(n, UiNode::Label(l) if l.text == "3" && l.tone == Some(Tone::FgMuted))
                    .then_some(())
            })
            .is_some()
        );

        let ws3_press = bar
            .find_map(&mut |n| {
                if let UiNode::MenuBarItem(p) = n
                    && p.label == "Workspace 3"
                {
                    p.on_press
                } else {
                    None
                }
            })
            .expect("workspace 3 press");
        h.dispatch_ui(UiEvent::Press(ws3_press));
        h.observe(&[HostEffect::WmSwitchWorkspace("3".to_owned())]);
    }
}
