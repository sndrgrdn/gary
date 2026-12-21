//! Disk config, palette, and theme loading paired with compiled-in native widget manifests.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use gary_config::{GaryPaths, Palette, PluginManifest, ShellConfig, Theme};
use gary_widgets::BuiltinWidget;

use crate::driver::ShellDriverError;

pub(crate) struct DiskState {
    pub config: ShellConfig,
    pub palette: Palette,
    pub theme: Theme,
    pub catalog: Vec<PluginManifest>,
}

pub(crate) fn load_disk_state(
    paths: &GaryPaths,
    builtins: &[BuiltinWidget],
) -> Result<DiskState, ShellDriverError> {
    let palette_path = paths.palette_config();
    let theme_path = paths.theme_config();

    let (palette, explicit_keys) = match fs::read_to_string(&palette_path) {
        Ok(raw) => Palette::parse_toml_with_keys(&raw)
            .map_err(|e| ShellDriverError::Config(e.to_string()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Palette::default(), BTreeSet::new()),
        Err(e) => return Err(ShellDriverError::Io(e)),
    };

    let mut theme = match fs::read_to_string(&theme_path) {
        Ok(raw) => Theme::parse_json(&raw, &palette)
            .map_err(|e| ShellDriverError::Config(e.to_string()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Theme::from_palette(&palette),
        Err(e) => return Err(ShellDriverError::Io(e)),
    };

    if !explicit_keys.is_empty() && palette_is_newer_than_theme(&palette_path, &theme_path) {
        for key in explicit_keys {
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
    for widget in builtins {
        catalog.insert(widget.manifest.id.clone(), widget.manifest.clone());
    }

    Ok(DiskState {
        config,
        palette,
        theme,
        catalog: catalog.into_values().collect(),
    })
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
