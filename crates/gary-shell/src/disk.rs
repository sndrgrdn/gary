//! Disk config loading, user + managed package plugin discovery, and process-cached `.psbc`
//! precompilation for built-in plugins.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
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
    let palette_path = paths.palette_config();
    let theme_path = paths.theme_config();

    let palette_raw = match fs::read_to_string(&palette_path) {
        Ok(raw) => Some(raw),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(ShellDriverError::Io(e)),
    };
    let palette = match &palette_raw {
        Some(raw) => {
            Palette::parse_toml(raw).map_err(|e| ShellDriverError::Config(e.to_string()))?
        }
        None => Palette::default(),
    };

    let mut theme = match fs::read_to_string(&theme_path) {
        Ok(raw) => Theme::parse_json(&raw, &palette)
            .map_err(|e| ShellDriverError::Config(e.to_string()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Theme::from_palette(&palette),
        Err(e) => return Err(ShellDriverError::Io(e)),
    };

    if let Some(raw) = &palette_raw
        && palette_is_newer_than_theme(&palette_path, &theme_path)
    {
        for key in explicit_palette_keys(raw) {
            if let Some(color) = palette.get(&key) {
                theme.colors.insert(key, color);
            }
        }
    }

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

fn explicit_palette_keys(raw: &str) -> BTreeSet<String> {
    raw.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return None;
            }
            let (raw_key, _) = trimmed.split_once('=')?;
            let key = raw_key.trim().trim_matches('"').trim_matches('\'');
            (key != "mode" && !key.is_empty()).then(|| key.to_owned())
        })
        .collect()
}

fn palette_is_newer_than_theme(palette_path: &Path, theme_path: &Path) -> bool {
    let Ok(palette_mtime) = fs::metadata(palette_path).and_then(|meta| meta.modified()) else {
        return false;
    };
    let Ok(theme_mtime) = fs::metadata(theme_path).and_then(|meta| meta.modified()) else {
        return false;
    };
    palette_mtime > theme_mtime
}
