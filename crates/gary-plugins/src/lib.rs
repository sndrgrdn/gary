#![forbid(unsafe_code)]

//! Compiled-in native Gary shell plugins registered directly with `gary-shell`.
//!
//! Register a new plugin by adding its module and pushing `BuiltinPlugin::of::<MyPlugin>()`
//! in [`builtin_plugins`].

pub mod menu;

use gary_config::{ManifestError, PluginManifest};
use gary_plugin_sdk::{DynPluginSlot, GaryPlugin, Runtime, RuntimeError, manifest_for};

/// Descriptor pairing a built-in plugin's validated manifest with its slot constructor.
pub struct BuiltinPlugin {
    pub manifest: PluginManifest,
    pub instantiate: fn() -> Result<Box<dyn DynPluginSlot>, RuntimeError>,
}

impl BuiltinPlugin {
    /// Builds a validated descriptor for a compiled-in [`GaryPlugin`].
    pub fn of<P: GaryPlugin>() -> Result<Self, ManifestError> {
        Ok(Self {
            manifest: manifest_for::<P>()?,
            instantiate: || Ok(Box::new(Runtime::<P>::new_slot()?)),
        })
    }
}

fn register<P: GaryPlugin>() -> BuiltinPlugin {
    #[expect(
        clippy::expect_used,
        reason = "compiled-in plugin manifests are statically valid"
    )]
    BuiltinPlugin::of::<P>().expect("valid built-in plugin manifest")
}

/// Returns all compiled-in Gary plugins in deterministic registration order.
#[must_use]
pub fn builtin_plugins() -> Vec<BuiltinPlugin> {
    vec![register::<menu::MenuPlugin>()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use gary_plugin_sdk::testing::{FuzzConfig, fuzz_plugin};
    use gary_plugin_sdk::{
        CapabilityName, Effect, Input, InvariantViolation, Label, MenuBarItem, Never,
        PluginPresence, Surface, TopicCapability, Topics, Ui,
    };

    struct DummyPlugin;

    impl GaryPlugin for DummyPlugin {
        type State = u32;
        type Event = Never;
        type Timer = Never;

        const ID: &'static str = "test.dummy";
        const NAME: &'static str = "Dummy";
        const CAPABILITIES: &'static [CapabilityName] = &[];
        const SUBSCRIBES: &'static [TopicCapability] = &[];
        const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

        fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
            (0, Vec::new())
        }

        fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
            Ok(())
        }

        fn step(
            state: Self::State,
            _input: Input<Self::Event, Self::Timer>,
            _topics: &Topics,
        ) -> (Self::State, Vec<Effect<Self::Timer>>) {
            (state, Vec::new())
        }

        fn render(
            state: &Self::State,
            surface: Surface,
            _topics: &Topics,
            ui: &mut Ui<Self::Event>,
        ) {
            match surface {
                Surface::MenuBarItem => {
                    ui.menu_bar_item(MenuBarItem::new("Dummy"), |ui| {
                        ui.label(Label::new(state.to_string()));
                    });
                }
                Surface::Panel | Surface::Osd => {}
            }
        }
    }

    #[test]
    fn builtin_registry_contains_gary_menu() {
        let plugins = builtin_plugins();
        assert_eq!(plugins.len(), 1);
        let menu = plugins.first().expect("menu plugin present");
        assert_eq!(menu.manifest.id.as_str(), "gary.menu");
        menu.manifest.check_invariants().expect("menu invariants");
        let slot = (menu.instantiate)().expect("instantiate menu slot");
        assert_eq!(slot.plugin_id(), "gary.menu");
        slot.check_invariants().expect("menu slot invariants");
    }

    #[test]
    fn builtin_plugin_of_validates_manifest_and_instantiates_slot() {
        let entry = BuiltinPlugin::of::<DummyPlugin>().expect("valid dummy manifest");
        assert_eq!(entry.manifest.id.as_str(), "test.dummy");
        entry
            .manifest
            .check_invariants()
            .expect("manifest invariants");

        let slot = (entry.instantiate)().expect("instantiate dummy slot");
        assert_eq!(slot.plugin_id(), "test.dummy");
        slot.check_invariants().expect("slot invariants");
    }

    #[test]
    fn dummy_plugin_passes_fuzz_plugin() {
        let report = fuzz_plugin::<DummyPlugin>(FuzzConfig {
            seed: 7,
            runs: 64,
            max_steps: 16,
        })
        .expect("dummy plugin passes fuzz");
        assert_eq!(report.runs, 64);
    }
}
