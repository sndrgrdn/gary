//! Disk config, palette, and theme reload logic for [`ShellDriver`].

use std::collections::{BTreeMap, VecDeque};

use gary_config::{PluginManifest, ShellConfig};
use gary_core::Event;
use gary_types::{BarSection, Instant, PluginId, WallTime};

use crate::disk::load_disk_state;
use crate::driver::state::ThemeSource;
use crate::driver::{ShellDriver, ShellDriverError};

impl ShellDriver {
    /// Reloads config, theme, and palette from disk into `Shell`.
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

        self.bar_plugins = build_bar_plugins(&disk.config);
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
        Ok(())
    }
}

pub(crate) fn build_bar_plugins(config: &ShellConfig) -> BTreeMap<BarSection, Vec<PluginId>> {
    let mut out = BTreeMap::new();
    for section in BarSection::ALL {
        let ids = config.bar.get(&section).cloned().unwrap_or_default();
        out.insert(section, ids);
    }
    out
}
