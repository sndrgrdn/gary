//! Compiled-in shell layout, theme, and plugin catalog assembly.

use std::collections::BTreeMap;

use gary_config::{PluginManifest, ShellConfig, Theme};
use gary_plugins::BuiltinPlugin;

pub(crate) struct BuiltinState {
    pub config: ShellConfig,
    pub theme: Theme,
    pub catalog: Vec<PluginManifest>,
}

pub(crate) fn builtin_state(
    builtins: &[BuiltinPlugin],
    config: Option<ShellConfig>,
    theme: Option<Theme>,
) -> BuiltinState {
    let mut catalog = BTreeMap::new();
    for plugin in builtins {
        catalog.insert(plugin.manifest.id.clone(), plugin.manifest.clone());
    }

    BuiltinState {
        config: config.unwrap_or_else(ShellConfig::builtin),
        theme: theme.unwrap_or_else(Theme::builtin_dark),
        catalog: catalog.into_values().collect(),
    }
}
