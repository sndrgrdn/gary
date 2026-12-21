#![forbid(unsafe_code)]

//! Compiled-in native Gary shell plugins registered directly with `gary-shell`.
//!
//! Register a new plugin by adding its module and pushing `register::<MyPlugin>()`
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
}
