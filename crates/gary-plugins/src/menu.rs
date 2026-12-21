//! Built-in `gary.menu` plugin: menu bar item and panel for reload and power actions.

use gary_plugin_sdk::{
    CapabilityName, Effect, GaryPlugin, Icon, Input, InvariantViolation, ListRow, MenuBarItem,
    Never, PluginPresence, PowerAction, Surface, Symbol, TopicCapability, Topics, Ui,
};

/// UI actions emitted by [`MenuPlugin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuEvent {
    TogglePanel,
    ReloadConfig,
    Power(PowerAction),
}

/// Stateless menu bar item and panel exposing Reload Config, Lock Screen, and Sleep.
pub struct MenuPlugin;

impl GaryPlugin for MenuPlugin {
    type State = ();
    type Event = MenuEvent;
    type Timer = Never;

    const ID: &'static str = "gary.menu";
    const NAME: &'static str = "Gary Menu";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Power];
    const SUBSCRIBES: &'static [TopicCapability] = &[];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ((), Vec::new())
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        let effects = match input {
            Input::Action(MenuEvent::TogglePanel) => vec![Effect::SurfaceToggle(Surface::Panel)],
            Input::Action(MenuEvent::ReloadConfig) => {
                vec![Effect::SurfaceHide(Surface::Panel), Effect::ReloadConfig]
            }
            Input::Action(MenuEvent::Power(action)) => {
                vec![
                    Effect::SurfaceHide(Surface::Panel),
                    Effect::PowerExecute(action),
                ]
            }
            Input::Surface(_)
            | Input::AsyncCompleted { .. }
            | Input::Topic(_)
            | Input::MediaKey(_) => Vec::new(),
            Input::TimerFired(timer) => match timer {},
        };
        (state, effects)
    }

    fn render(_state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                ui.menu_bar_item(
                    MenuBarItem::new("Gary Menu")
                        .px(7.0)
                        .on_press(MenuEvent::TogglePanel),
                    |ui| {
                        ui.symbol(Symbol::new(Icon::Cat).size(13.5));
                    },
                );
            }
            Surface::Panel => {
                ui.panel(236.0, |ui| {
                    ui.list_row(
                        ListRow::new("Reload Config")
                            .icon(Icon::Refresh)
                            .on_press(MenuEvent::ReloadConfig),
                    );
                    ui.hairline();
                    ui.list_row(
                        ListRow::new("Lock Screen")
                            .icon(Icon::Lock)
                            .on_press(MenuEvent::Power(PowerAction::Lock)),
                    );
                    ui.list_row(
                        ListRow::new("Sleep")
                            .icon(Icon::Moon)
                            .on_press(MenuEvent::Power(PowerAction::Sleep)),
                    );
                });
            }
            Surface::Osd => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gary_plugin_sdk::testing::{FuzzConfig, Harness, fuzz_plugin};
    use gary_plugin_sdk::{HostEffect, UiEvent, UiNode};

    #[test]
    fn toggle_reload_and_power_actions() {
        let mut h = Harness::<MenuPlugin>::new();
        let bar = h.render(Surface::MenuBarItem).expect("bar tree");
        assert!(
            bar.nodes
                .iter()
                .any(|n| matches!(n, UiNode::Symbol(s) if s.icon == Icon::Cat))
        );
        let press = bar.nodes.iter().find_map(|n| {
            if let UiNode::MenuBarItem(p) = n {
                p.on_press
            } else {
                None
            }
        });
        h.dispatch_ui(UiEvent::Press(press.expect("bar press action")));
        h.observe(&[HostEffect::SurfaceToggle(Surface::Panel)]);

        h.click_row(Surface::Panel, "Reload Config");
        h.observe(&[
            HostEffect::SurfaceHide(Surface::Panel),
            HostEffect::ReloadConfig,
        ]);

        h.click_row(Surface::Panel, "Lock Screen");
        h.observe(&[
            HostEffect::SurfaceHide(Surface::Panel),
            HostEffect::PowerExecute(PowerAction::Lock),
        ]);

        h.click_row(Surface::Panel, "Sleep");
        h.observe(&[
            HostEffect::SurfaceHide(Surface::Panel),
            HostEffect::PowerExecute(PowerAction::Sleep),
        ]);
    }

    #[test]
    fn menu_plugin_passes_fuzz_plugin() {
        let report = fuzz_plugin::<MenuPlugin>(FuzzConfig {
            seed: 42,
            runs: 128,
            max_steps: 24,
        })
        .expect("menu plugin passes fuzz");
        assert_eq!(report.runs, 128);
    }
}
