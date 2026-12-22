//! Bar and surface view rendering helpers for [`ShellDriver`].

use std::collections::BTreeMap;

use gary_core::Shell;
use gary_plugin_sdk::Surface;
use gary_types::{BarBackground, BarSection, DisplayId, DisplayInfo, PluginId};

use crate::bar_layout::{
    BarSnapshot, bar_section_key, build_bar_el, default_surface_size, rgba_to_rune_color,
};
use crate::driver::{RenderCtx, ShellDriver, SlotRuntime};

impl ShellDriver {
    /// Applies a daemon theme update in memory with zero disk writes.
    ///
    /// Holds daemon override authority only while `preview` is `true` so background disk watches
    /// cannot clobber uncommitted previews, and releases back to disk authority on commit/revert
    /// (`preview == false`). Preserves the active `theme.json` layout fields (`font`, `spacing`,
    /// `radius`, `bar`) when the incoming daemon theme leaves them at defaults.
    pub fn apply_live_theme_with_preview(
        &mut self,
        mut theme: gary_config::Theme,
        preview: bool,
        now: gary_types::Instant,
        wall: gary_types::WallTime,
    ) {
        let default_theme = gary_config::Theme::from_palette(&gary_config::Palette::default());
        let baseline = &self.disk_theme;
        if theme.font == default_theme.font {
            theme.font = baseline.font.clone();
        }
        if theme.spacing == default_theme.spacing {
            theme.spacing = baseline.spacing;
        }
        if theme.radius == default_theme.radius {
            theme.radius = baseline.radius;
        }
        if theme.bar.height == default_theme.bar.height {
            theme.bar.height = baseline.bar.height;
        }
        if theme.bar.padding_x == default_theme.bar.padding_x {
            theme.bar.padding_x = baseline.bar.padding_x;
        }
        if theme.bar.background == default_theme.bar.background {
            theme.bar.background = baseline.bar.background;
        }
        if theme.bar.glassy_alpha == default_theme.bar.glassy_alpha {
            theme.bar.glassy_alpha = baseline.bar.glassy_alpha;
        }

        self.theme_source = if preview {
            crate::driver::state::ThemeSource::DaemonPreview
        } else {
            crate::driver::state::ThemeSource::Disk
        };
        if theme == *self.shell.theme() {
            return;
        }
        self.sync_theme(&theme);
        self.dispatch(now, wall, gary_core::Event::ThemeApplied { theme });
        self.invalidate_theme_views();
    }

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
            .open(&self.paths.log_path)
        {
            for (slot, level, message) in records {
                let message = message.trim_end_matches('\n');
                let line = format!("[plugin:{slot}] [{level}] {message}\n");
                drop(file.write_all(line.as_bytes()));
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
                .bar_plugins
                .get(&section)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| self.plugins.get(id).map(|rt| (id.clone(), rt.clone())))
                        .collect()
                })
                .unwrap_or_default();
            sections.insert(section, entries);
        }
        let contrast_fg = matches!(theme.bar.background, BarBackground::None)
            .then(|| self.shell.bar().contrast_fg(&display.id))
            .flatten();
        let open_panels = self
            .open_surfaces
            .iter()
            .filter(|(_, surface)| surface == Surface::Panel.as_str())
            .map(|(plugin, _)| plugin.clone())
            .collect();
        Some(BarSnapshot {
            display,
            height,
            theme,
            tokens: self.bar_tokens,
            sections,
            open_panels,
            contrast_fg,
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
                                .get(&(key.plugin.clone(), key.surface.as_str().to_owned()))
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
        self.open_surfaces
            .iter()
            .any(|(owner, surface)| owner == plugin && surface == Surface::Panel.as_str())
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
    pub fn render_bar<S: 'static>(&self, display_index: usize, cx: &mut rune::Cx<S>) -> rune::El {
        let Some(display) = self.shell.surfaces().displays().get(display_index) else {
            return rune::el();
        };
        let theme = self.shell.theme();
        let height = self.bar_height_for(display);
        if matches!(theme.bar.background, BarBackground::None)
            && let Some(color) = self.shell.bar().contrast_fg(&display.id)
        {
            cx.foreground(rgba_to_rune_color(color));
        }
        let render_sec = |section: BarSection, item_gap: f32| {
            let mut group = rune::row()
                .key(bar_section_key(section))
                .h_full()
                .center_y()
                .gap(item_gap);
            if let Some(ids) = self.bar_plugins.get(&section) {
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
            self.bar_plugins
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
