//! Disk config, palette, and theme reload logic for [`ShellDriver`].

use std::collections::{BTreeMap, VecDeque};

use gary_config::{PluginManifest, ShellConfig};
use gary_core::Event;
use gary_protocol::Request;
use gary_types::{BarSection, Instant, PluginId, PluginKind, SlotKey, WallTime};

use crate::disk::load_disk_state;
use crate::driver::state::ThemeSource;
use crate::driver::{ShellDriver, ShellDriverError};

impl ShellDriver {
    /// Reloads config, theme, and palette from disk into `Shell`, keeping compiled-in widgets.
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
        self.run_disk_reload(now, wall, false)
    }

    /// Explicit `reload-config` IPC entrypoint: resets theme authority to disk before reloading.
    pub(crate) fn reload_from_disk_explicit(
        &mut self,
        now: Instant,
        wall: WallTime,
    ) -> Result<(), ShellDriverError> {
        self.run_disk_reload(now, wall, true)
    }

    fn run_disk_reload(
        &mut self,
        now: Instant,
        wall: WallTime,
        reset_to_disk: bool,
    ) -> Result<(), ShellDriverError> {
        let mut queue = VecDeque::new();
        self.enqueue_disk_reload(&mut queue, reset_to_disk)?;
        if !queue.is_empty() {
            self.event_queue.extend(queue);
            self.drain_event_queue(now, wall);
        }
        Ok(())
    }

    pub(crate) fn enqueue_disk_reload(
        &mut self,
        queue: &mut VecDeque<Event>,
        reset_to_disk: bool,
    ) -> Result<(), ShellDriverError> {
        let disk = load_disk_state(&self.paths, &self.builtins)?;
        self.disk_theme = disk.theme.clone();
        if reset_to_disk {
            self.theme_source = ThemeSource::Disk;
        }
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

        self.shell.set_palette(disk.palette);

        if !config_changed && !catalog_changed {
            if theme_changed {
                self.sync_theme(&effective_theme);
                queue.push_back(Event::ThemeApplied {
                    theme: effective_theme,
                });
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

        self.bar_slots = build_bar_slots(&disk.config);
        if theme_changed {
            self.sync_theme(&effective_theme);
        }
        self.mark_bar_dirty();
        queue.push_back(Event::ConfigReloaded {
            config: disk.config,
            theme: effective_theme,
            catalog: disk.catalog,
        });
        if theme_changed {
            self.invalidate_theme_views();
        }
        for plugin_id in changed_plugins {
            let Some(req_id) = self.req_tokens.issue_request() else {
                break;
            };
            queue.push_back(Event::IpcRequest {
                id: req_id,
                request: Request::ReloadPlugins {
                    plugin: Some(plugin_id),
                },
            });
        }
        Ok(())
    }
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
