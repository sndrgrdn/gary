//! Disk config loading, user + managed package plugin discovery, and process-cached `.psbc`
//! precompilation for built-in plugins.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

use gary_config::{GaryPaths, Palette, PluginManifest, ShellConfig, Theme};
use gary_pkg::discover_plugins;
use gary_script::precompile_sources;
use gary_types::{PluginId, PluginOrigin};
use rune_psychoscript::{Compiled, Sources};

use crate::builtins::builtin_plugins;
use crate::driver::ShellDriverError;

pub(crate) struct DiskState {
    pub config: ShellConfig,
    pub palette: Palette,
    pub theme: Theme,
    pub plugin_roots: BTreeMap<PluginId, PathBuf>,
    pub catalog: Vec<PluginManifest>,
}

/// Process-cached precompiled sources and compiled module bundle for one built-in plugin.
#[derive(Clone)]
pub(crate) struct CachedBuiltin {
    pub sources: Sources,
    pub compiled: Compiled,
}

static PRECOMPILED_BUILTINS: OnceLock<BTreeMap<PluginId, CachedBuiltin>> = OnceLock::new();

/// Returns the process-cached [`Sources`] plus pre-compiled bundle for a built-in plugin.
pub(crate) fn cached_builtin(id: &PluginId) -> Option<CachedBuiltin> {
    let map = PRECOMPILED_BUILTINS.get_or_init(|| {
        let mut out = BTreeMap::new();
        for bp in builtin_plugins() {
            if let Ok(src) = precompile_sources(bp.entry_file, &[(bp.entry_file, bp.source)])
                && let Ok(compiled) = src.compile()
            {
                out.insert(
                    bp.manifest.id,
                    CachedBuiltin {
                        sources: src,
                        compiled,
                    },
                );
            }
        }
        out
    });
    map.get(id).cloned()
}

pub(crate) fn load_disk_state(paths: &GaryPaths) -> Result<DiskState, ShellDriverError> {
    let palette = match fs::read_to_string(paths.palette_config()) {
        Ok(raw) => {
            Palette::parse_toml(&raw).map_err(|e| ShellDriverError::Config(e.to_string()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Palette::default(),
        Err(e) => return Err(ShellDriverError::Io(e)),
    };

    let theme = match fs::read_to_string(paths.theme_config()) {
        Ok(raw) => Theme::parse_json(&raw, &palette)
            .map_err(|e| ShellDriverError::Config(e.to_string()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Theme::from_palette(&palette),
        Err(e) => return Err(ShellDriverError::Io(e)),
    };

    let config = match fs::read_to_string(paths.shell_config()) {
        Ok(raw) => {
            ShellConfig::parse_json(&raw).map_err(|e| ShellDriverError::Config(e.to_string()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ShellConfig::default(),
        Err(e) => return Err(ShellDriverError::Io(e)),
    };

    let mut catalog = BTreeMap::new();
    for bp in builtin_plugins() {
        catalog.insert(bp.manifest.id.clone(), bp.manifest);
    }

    let mut plugin_roots = BTreeMap::new();
    // 1. Managed package store plugins (`packages_dir()`).
    if let Ok(pkg_plugins) = discover_plugins(&paths.packages_dir(), PluginOrigin::User) {
        for dp in pkg_plugins {
            let id = dp.manifest.id.clone();
            catalog.insert(id.clone(), dp.manifest);
            plugin_roots.insert(id, dp.root);
        }
    }
    // 2. Local user plugins (`user_plugins_dir()`) override packages with the same id.
    if let Ok(user_plugins) = discover_plugins(&paths.user_plugins_dir(), PluginOrigin::User) {
        for dp in user_plugins {
            let id = dp.manifest.id.clone();
            catalog.insert(id.clone(), dp.manifest);
            plugin_roots.insert(id, dp.root);
        }
    }

    Ok(DiskState {
        config,
        palette,
        theme,
        plugin_roots,
        catalog: catalog.into_values().collect(),
    })
}
