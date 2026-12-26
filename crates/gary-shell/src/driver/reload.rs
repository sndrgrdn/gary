//! Runtime theme and in-memory shell config transitions for [`ShellDriver`].

use std::collections::{BTreeMap, VecDeque};

use gary_config::{PluginManifest, ShellConfig, Theme};
use gary_core::Event;
use gary_types::{Instant, PluginId, WallTime};

use crate::disk::builtin_state;
use crate::driver::{ShellDriver, ShellDriverError};

impl ShellDriver {
    /// Applies a new [`Theme`] immediately without touching disk config.
    pub fn apply_theme(&mut self, theme: Theme, now: Instant, wall: WallTime) {
        if theme == *self.shell.theme() {
            return;
        }
        self.event_queue.push_back(Event::ThemeApplied { theme });
        self.drain_event_queue(now, wall);
    }

    /// Toggles between the compiled-in dark and light themes.
    pub fn toggle_theme(&mut self, now: Instant, wall: WallTime) {
        let next = self.shell.theme().toggle_mode();
        self.apply_theme(next, now, wall);
    }

    /// Replaces the active in-memory [`ShellConfig`] while preserving the current theme.
    pub fn apply_config(&mut self, config: ShellConfig, now: Instant, wall: WallTime) {
        let current_theme = self.shell.theme().clone();
        let state = builtin_state(&self.builtins, Some(config), Some(current_theme));
        let next_catalog: BTreeMap<PluginId, PluginManifest> = state
            .catalog
            .iter()
            .map(|manifest| (manifest.id.clone(), manifest.clone()))
            .collect();
        let config_changed = state.config != *self.shell.config();
        let catalog_changed = next_catalog != *self.shell.catalog();
        if !config_changed && !catalog_changed {
            return;
        }
        self.event_queue.push_back(Event::ConfigReloaded {
            config: state.config,
            theme: state.theme,
            catalog: state.catalog,
        });
        self.drain_event_queue(now, wall);
    }

    /// Re-applies the compiled-in shell layout while preserving the current theme.
    pub fn reload_from_disk(
        &mut self,
        now: Instant,
        wall: WallTime,
    ) -> Result<(), ShellDriverError> {
        self.run_builtin_reload(now, wall)
    }

    /// Explicit `reload-config` IPC entrypoint.
    pub(crate) fn reload_from_disk_explicit(
        &mut self,
        now: Instant,
        wall: WallTime,
    ) -> Result<(), ShellDriverError> {
        self.run_builtin_reload(now, wall)
    }

    fn run_builtin_reload(&mut self, now: Instant, wall: WallTime) -> Result<(), ShellDriverError> {
        let mut queue = VecDeque::new();
        self.enqueue_disk_reload(&mut queue)?;
        if !queue.is_empty() {
            self.event_queue.extend(queue);
            self.drain_event_queue(now, wall);
        }
        Ok(())
    }

    pub(crate) fn enqueue_disk_reload(
        &mut self,
        queue: &mut VecDeque<Event>,
    ) -> Result<(), ShellDriverError> {
        let current_theme = self.shell.theme().clone();
        let state = builtin_state(&self.builtins, None, Some(current_theme));
        let next_catalog: BTreeMap<PluginId, PluginManifest> = state
            .catalog
            .iter()
            .map(|manifest| (manifest.id.clone(), manifest.clone()))
            .collect();
        let config_changed = state.config != *self.shell.config();
        let catalog_changed = next_catalog != *self.shell.catalog();
        if !config_changed && !catalog_changed {
            return Ok(());
        }
        queue.push_back(Event::ConfigReloaded {
            config: state.config,
            theme: state.theme,
            catalog: state.catalog,
        });
        Ok(())
    }
}
