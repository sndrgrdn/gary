//! Built-in `gary.menu` plugin: menu bar item and panel for reload and power actions.

use gary_plugin_sdk::{
    CapabilityName, Effect, GaryPlugin, Icon, Input, ListRow, MenuBarItem, Never, PluginPresence,
    PowerAction, Stack, Surface, Symbol, Topics, Ui,
};

/// UI actions emitted by [`MenuPlugin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuEvent {
    TogglePanel,
    ReloadConfig,
    Power(PowerAction),
}

/// Stateless menu bar item and panel exposing reload and power actions.
pub struct MenuPlugin;

impl GaryPlugin for MenuPlugin {
    type State = ();
    type Event = MenuEvent;
    type Timer = Never;

    const ID: &'static str = "gary.menu";
    const NAME: &'static str = "Gary Menu";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Power];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ((), Vec::new())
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
                    MenuBarItem::new("Gary Menu").on_press(MenuEvent::TogglePanel),
                    |ui| {
                        ui.symbol(Symbol::new(Icon::Cat).size(13.5));
                    },
                );
            }
            Surface::Panel => {
                ui.panel(236.0, |ui| {
                    ui.col(Stack::gap(6.0), |ui| {
                        ui.list_row(
                            ListRow::new("Reload Config")
                                .icon(Icon::Refresh)
                                .on_press(MenuEvent::ReloadConfig),
                        );
                        ui.hairline();
                        ui.col(Stack::gap(2.0), |ui| {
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
                    });
                });
            }
            Surface::Osd => {}
        }
    }
}
