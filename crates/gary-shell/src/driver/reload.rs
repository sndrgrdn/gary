//! Disk config, palette, theme, and plugin-catalog reload logic for [`ShellDriver`].

use std::collections::BTreeMap;

use gary_config::{PluginManifest, ShellConfig};
use gary_core::Event;
use gary_protocol::Request;
use gary_types::{BarSection, Instant, PluginId, PluginKind, SlotKey, WallTime};

use crate::disk::load_disk_state;
use crate::driver::state::ThemeSource;
use crate::driver::{ShellDriver, ShellDriverError};

impl ShellDriver {
    /// Reloads config, theme, palette, and discovered plugins from disk into `Shell`.
    ///
    /// When `ThemeSource::DaemonPreview` is active, keeps the live preview theme so background
    /// file watches never clobber uncommitted `garyd` previews. Skips redundant `ConfigReloaded`
    /// work when disk state matches what is already applied, and uses lightweight
    /// [`Event::ThemeApplied`] when only the theme changed.
    pub fn reload_from_disk(
        &mut self,
        now: Instant,
        wall: WallTime,
    ) -> Result<(), ShellDriverError> {
        let disk = load_disk_state(&self.paths)?;
        self.disk_theme = disk.theme.clone();
        let effective_theme = match self.theme_source {
            ThemeSource::DaemonPreview => self.shell.theme().clone(),
            ThemeSource::Disk => disk.theme,
        };
        let theme_changed = effective_theme != *self.shell.theme();

        let next_catalog: BTreeMap<PluginId, PluginManifest> = disk
            .catalog
            .iter()
            .map(|manifest| (manifest.id.clone(), manifest.clone()))
            .collect();
        let config_changed = disk.config != *self.shell.config();
        let catalog_changed = next_catalog != *self.shell.catalog();
        let roots_changed = disk.plugin_roots != self.plugin_roots;

        self.shell.set_palette(disk.palette);

        if !config_changed && !catalog_changed && !roots_changed {
            if theme_changed {
                self.bridge.set_theme(&effective_theme);
                self.dispatch(
                    now,
                    wall,
                    Event::ThemeApplied {
                        theme: effective_theme,
                    },
                );
                self.invalidate_theme_views();
            }
            return Ok(());
        }

        let prev_settings = self.shell.config().settings.clone();
        let next_settings = disk.config.settings.clone();
        let next_enabled = disk.config.enabled.clone();
        let prev_catalog = self.shell.catalog();
        let changed_plugins: Vec<PluginId> = next_enabled
            .iter()
            .filter(|id| {
                if !self.has_plugin_vm(id) {
                    return false;
                }
                let settings_changed = prev_settings.get(*id) != next_settings.get(*id);
                let bindings_changed = match (prev_catalog.get(*id), next_catalog.get(*id)) {
                    (Some(prev), Some(next)) => {
                        prev.uses != next.uses
                            || prev.subscribes != next.subscribes
                            || prev.entry_points != next.entry_points
                            || prev.kinds != next.kinds
                    }
                    (None, Some(_)) | (Some(_), None) => true,
                    (None, None) => false,
                };
                settings_changed || bindings_changed
            })
            .cloned()
            .collect();

        self.plugin_roots = disk.plugin_roots;
        self.bar_slots = build_bar_slots(&disk.config);
        self.bridge
            .set_all_plugin_settings(merge_plugin_settings(&disk.catalog, &disk.config.settings));
        if theme_changed {
            self.bridge.set_theme(&effective_theme);
        }
        self.dirty.bar_dirty = true;
        self.dispatch(
            now,
            wall,
            Event::ConfigReloaded {
                config: disk.config,
                theme: effective_theme,
                catalog: disk.catalog,
            },
        );
        if theme_changed {
            self.invalidate_theme_views();
        }
        for plugin_id in changed_plugins {
            let Some(req_id) = self.req_tokens.issue_request() else {
                break;
            };
            self.dispatch(
                now,
                wall,
                Event::IpcRequest {
                    id: req_id,
                    request: Request::ReloadPlugins {
                        plugin: Some(plugin_id),
                    },
                },
            );
        }
        Ok(())
    }

    /// Explicit `reload-config` IPC entrypoint: resets theme authority to disk before reloading.
    pub(crate) fn reload_from_disk_explicit(
        &mut self,
        now: Instant,
        wall: WallTime,
    ) -> Result<(), ShellDriverError> {
        self.theme_source = ThemeSource::Disk;
        self.reload_from_disk(now, wall)
    }
}

pub(crate) fn merge_plugin_settings(
    catalog: &[PluginManifest],
    user_settings: &BTreeMap<PluginId, BTreeMap<String, serde_json::Value>>,
) -> BTreeMap<PluginId, BTreeMap<String, serde_json::Value>> {
    let mut merged: BTreeMap<PluginId, BTreeMap<String, serde_json::Value>> = BTreeMap::new();
    for manifest in catalog {
        if !manifest.default_settings.is_empty() {
            merged.insert(manifest.id.clone(), manifest.default_settings.clone());
        }
    }
    for (plugin, overrides) in user_settings {
        let entry = merged.entry(plugin.clone()).or_default();
        for (k, v) in overrides {
            entry.insert(k.clone(), v.clone());
        }
    }
    merged
}

pub(crate) fn build_bar_slots(config: &ShellConfig) -> BTreeMap<BarSection, Vec<SlotKey>> {
    let mut out = BTreeMap::new();
    for section in BarSection::ALL {
        let slots = config
            .bar
            .get(&section)
            .map(|ids| {
                ids.iter()
                    .map(|id| SlotKey::new(id.clone(), PluginKind::BarWidget))
                    .collect()
            })
            .unwrap_or_default();
        out.insert(section, slots);
    }
    out
}
