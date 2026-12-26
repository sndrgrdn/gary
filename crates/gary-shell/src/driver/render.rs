//! Bar and surface view rendering helpers for [`ShellDriver`].

use std::collections::BTreeMap;

use gary_core::Shell;
use gary_plugin_sdk::Surface;
use gary_types::{BarSection, DisplayId, DisplayInfo, PluginId};

use crate::bar_layout::{BarSnapshot, bar_section_key, build_bar_el, default_surface_size};
use crate::driver::{RenderCtx, ShellDriver, SlotRuntime};

impl ShellDriver {
    /// Invalidates cached plugin UI trees and marks the bar and all surface plugins dirty.
    pub(crate) fn invalidate_theme_views(&mut self) {
        for runtime in self.plugins.values() {
            runtime.invalidate_views();
        }
        self.mark_bar_dirty();
        self.dirty.dirty_surfaces.extend(
            self.plugins
                .keys()
                .filter(|id| {
                    self.shell
                        .catalog()
                        .get(*id)
                        .is_some_and(|m| !m.surfaces.is_empty())
                })
                .cloned(),
        );
    }

    /// Drains buffered plugin log records and appends them to `self.paths.log_path`, returning
    /// the number of records drained.
    pub fn drain_plugin_logs(&mut self) -> usize {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let records = self.drain_plugin_logs_for_disk();
        if records.is_empty() {
            return 0;
        }
        let count = records.len();
        if let Some(parent) = self.paths.log_path.parent()
            && !parent.as_os_str().is_empty()
        {
            drop(std::fs::create_dir_all(parent));
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.paths.log_path)
        {
            for (slot, level, message) in records {
                let message = message.trim_end_matches('\n');
                if writeln!(file, "[plugin:{slot}] [{level}] {message}").is_err() {
                    break;
                }
            }
            if let Err(err) = file.flush() {
                eprintln!("gary: plugin log flush failed: {err}");
            }
        }
        count
    }

    /// Returns the bar height in points for `display` (matches `display.band` on notched panels).
    #[must_use]
    pub fn bar_height_for(&self, display: &DisplayInfo) -> f32 {
        let theme_h = self.shell.theme().bar.height as f32;
        if display.notch.is_some() {
            (display.band as f32).max(theme_h)
        } else {
            theme_h
        }
    }

    /// Builds an owned snapshot of display `display_index`'s bar layout and live widget runtimes
    /// for headless Rune tree inspection and PNG capture.
    pub(crate) fn bar_snapshot(&self, display_index: usize) -> Option<BarSnapshot> {
        let display = self.shell.surfaces().displays().get(display_index)?.clone();
        let height = self.bar_height_for(&display);
        let theme = self.shell.theme().clone();
        let mut sections: BTreeMap<BarSection, Vec<(PluginId, SlotRuntime)>> = BTreeMap::new();
        for section in BarSection::ALL {
            let entries: Vec<(PluginId, SlotRuntime)> = self
                .shell
                .config()
                .bar
                .get(&section)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| self.plugins.get(id).map(|rt| (id.clone(), rt.clone())))
                        .collect()
                })
                .unwrap_or_default();
            sections.insert(section, entries);
        }
        let open_panels = self
            .shell
            .surfaces()
            .mounts()
            .iter()
            .filter(|(key, st)| {
                key.surface.as_str() == Surface::Panel.as_str()
                    && matches!(st, gary_core::MountState::Mounted { .. })
            })
            .map(|(key, _)| key.plugin.clone())
            .collect();
        Some(BarSnapshot {
            display,
            height,
            theme,
            tokens: self.bar_tokens,
            sections,
            open_panels,
            symbols: Some(self.symbol_resolver.clone()),
            icon_cache: Some(std::rc::Rc::clone(&self.icon_cache)),
        })
    }

    /// Resolves the live runtime and logical capture dimensions for `plugin` + `surface`.
    pub(crate) fn resolve_surface_vm(
        &self,
        plugin: &PluginId,
        surface: &str,
    ) -> Option<(PluginId, SlotRuntime, (f32, f32))> {
        let runtime = self.plugins.get(plugin)?;
        for (key, state) in self.shell.surfaces().mounts() {
            if &key.plugin == plugin && key.surface.as_str() == surface {
                let size = match state {
                    gary_core::MountState::Mounted { rect, .. } => {
                        if self.dirty.dirty_surfaces.contains(plugin) {
                            default_surface_size(surface, self.shell.theme().bar.height as f32)
                        } else {
                            let effective = self
                                .measured_surface_rects
                                .get(&(
                                    key.plugin.clone(),
                                    key.surface.as_str().to_owned(),
                                    key.display.clone(),
                                ))
                                .copied()
                                .unwrap_or(*rect);
                            (
                                (effective.size.width as f32).max(1.0),
                                (effective.size.height as f32).max(1.0),
                            )
                        }
                    }
                    gary_core::MountState::Parked { .. } => {
                        default_surface_size(surface, self.shell.theme().bar.height as f32)
                    }
                };
                return Some((plugin.clone(), runtime.clone(), size));
            }
        }
        let size = default_surface_size(surface, self.shell.theme().bar.height as f32);
        Some((plugin.clone(), runtime.clone(), size))
    }

    pub(crate) fn is_panel_open(&self, plugin: &PluginId) -> bool {
        self.shell.surfaces().mounts().iter().any(|(key, st)| {
            &key.plugin == plugin
                && key.surface.as_str() == Surface::Panel.as_str()
                && matches!(st, gary_core::MountState::Mounted { .. })
        })
    }

    fn live_render_ctx<'a>(&'a self, plugin: &'a PluginId, with_artwork: bool) -> RenderCtx<'a> {
        let rt = self.plugins.get(plugin);
        RenderCtx {
            sink: rt
                .and_then(SlotRuntime::event_sink)
                .or_else(|| Some(self.ui_event_sink(plugin))),
            symbols: Some(&self.symbol_resolver),
            artwork_cache: with_artwork.then_some(&self.artwork_cache),
            artwork_url: with_artwork
                .then_some(self.last_artwork_url.as_deref())
                .flatten(),
            icon_cache: Some(&self.icon_cache),
            hovered_marquees: rt.map(SlotRuntime::hovered_marquees),
            scroll_accums: rt.map(SlotRuntime::scroll_accums),
            panel_open: self.is_panel_open(plugin),
        }
    }

    /// Renders the built-in 5-section bar for `display_index` into a Rune `El`.
    pub fn render_bar<S: 'static>(&self, display_index: usize, _cx: &mut rune::Cx<S>) -> rune::El {
        let Some(display) = self.shell.surfaces().displays().get(display_index) else {
            return rune::el();
        };
        let theme = self.shell.theme();
        let height = self.bar_height_for(display);
        let render_sec = |section: BarSection, item_gap: f32| {
            let mut group = rune::row()
                .key(bar_section_key(section))
                .h_full()
                .center_y()
                .gap(item_gap);
            if let Some(ids) = self.shell.config().bar.get(&section) {
                for id in ids {
                    if let Some(rt) = self.plugins.get(id) {
                        group = group.child(rt.render_bar_el(
                            id,
                            &self.bar_tokens,
                            self.live_render_ctx(id, false),
                        ));
                    }
                }
            }
            group
        };
        let has_vms = |section: BarSection| {
            self.shell
                .config()
                .bar
                .get(&section)
                .is_some_and(|ids| ids.iter().any(|k| self.plugins.contains_key(k)))
        };
        build_bar_el(display, theme, height, render_sec, has_vms)
    }

    /// Renders the built-in bar for the display identified by `display`, resolving its current
    /// index from live display state rather than a stale cached index.
    pub fn render_bar_for_display<S: 'static>(
        &self,
        display: &DisplayId,
        cx: &mut rune::Cx<S>,
    ) -> rune::El {
        let Some(index) = self
            .shell
            .surfaces()
            .displays()
            .iter()
            .position(|d| &d.id == display)
        else {
            return rune::el();
        };
        self.render_bar(index, cx)
    }

    /// Renders a named plugin surface into a Rune `El`.
    pub fn render_surface<S: 'static>(
        &self,
        plugin: &PluginId,
        surface: &str,
        _cx: &rune::Cx<S>,
    ) -> rune::El {
        self.plugins.get(plugin).map_or_else(rune::el, |runtime| {
            runtime.render_surface_el(
                surface,
                &self.theme_tokens,
                self.live_render_ctx(plugin, true),
            )
        })
    }

    /// Replaces the active [`gary_ui::ThemeTokens`] used by render calls and returns the prior
    /// value so callers (such as Tear visual checks) can temporarily render another theme.
    pub fn swap_theme_tokens(&mut self, next: gary_ui::ThemeTokens) -> gary_ui::ThemeTokens {
        self.bar_tokens = next;
        std::mem::replace(&mut self.theme_tokens, next)
    }

    #[must_use]
    pub const fn shell(&self) -> &Shell {
        &self.shell
    }
}
