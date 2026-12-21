//! M0 `Shell`: root coordinator owning every pure shell machine with one total `step(Input) -> Vec<Effect>`.

mod ipc;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_protocol::ProcessExit;
use gary_types::{
    BarBackground, InvariantViolation, Pid, PluginId, Rect, Rgba, ScreenSelector, SurfaceAddress,
    SurfaceLayer, ensure,
};

use crate::bar::{BarController, MenuBarReveal};
use crate::diagnostics::Diagnostics;
use crate::effect::Effect;
use crate::event::{Event, Input};
use crate::input_gates::InputGates;
use crate::state_hub::StateHub;
use crate::surfaces::{MountKey, SurfaceManager};
use crate::timer::{TimerId, TimerKind, Tokens};

/// Top-level lifecycle phase of [`Shell`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellPhase {
    Booting,
    Running,
    ShuttingDown,
}

/// M0 root pure shell state machine (single source of truth for config, theme, catalog, and plugins).
#[derive(Debug, Clone, PartialEq)]
pub struct Shell {
    phase: ShellPhase,
    tokens: Tokens,
    config: ShellConfig,
    palette: Palette,
    theme: Theme,
    catalog: BTreeMap<PluginId, PluginManifest>,
    active_plugins: BTreeSet<PluginId>,
    surfaces: SurfaceManager,
    bar: BarController,
    reveal: MenuBarReveal,
    hub: StateHub,
    input_gates: InputGates,
    diagnostics: Diagnostics,
}

impl Shell {
    /// Creates a booting shell coordinator ready to receive [`Event::Started`].
    #[must_use]
    pub fn new(own_pid: Pid) -> Self {
        let palette = Palette::default();
        let theme = Theme::from_palette(&palette);
        let fg = theme
            .colors
            .get("foreground")
            .copied()
            .unwrap_or(Rgba::WHITE);
        Self {
            phase: ShellPhase::Booting,
            tokens: Tokens::new(),
            config: ShellConfig::default(),
            palette,
            theme,
            catalog: BTreeMap::new(),
            active_plugins: BTreeSet::new(),
            surfaces: SurfaceManager::new(own_pid),
            bar: BarController::new(BarBackground::Glassy, fg),
            reveal: MenuBarReveal::new(),
            hub: StateHub::new(),
            input_gates: InputGates::new(),
            diagnostics: Diagnostics::new(),
        }
    }

    /// Total transition function: consumes one deterministic [`Input`] and returns [`Effect`]s.
    #[must_use]
    pub fn step(&mut self, input: Input) -> Vec<Effect> {
        let Input { now, event, .. } = input;
        if self.phase == ShellPhase::ShuttingDown {
            return Vec::new();
        }
        if self.phase == ShellPhase::Booting
            && !matches!(
                event,
                Event::Started { .. } | Event::ShutdownRequested { .. }
            )
        {
            return Vec::new();
        }
        let mut effects = Vec::new();
        match event {
            Event::Started {
                displays,
                config,
                theme,
                catalog,
                ..
            } => {
                if self.phase != ShellPhase::Booting {
                    return effects;
                }
                self.phase = ShellPhase::Running;
                self.surfaces.set_displays(displays, None, &mut effects);
                self.apply_config_and_catalog(config, theme, catalog, &mut effects);
                self.diagnostics.record_trace(now, "shell.started");
            }
            Event::DisplaysChanged { displays, focused } => {
                self.surfaces.set_displays(displays, focused, &mut effects);
                self.reveal
                    .retain_displays(&self.surfaces.display_ids(), &mut effects);
                self.sync_bar(&mut effects);
                self.diagnostics.record_trace(now, "displays.changed");
            }
            Event::ConfigReloaded {
                config,
                theme,
                catalog,
            } => {
                self.apply_config_and_catalog(config, theme, catalog, &mut effects);
                self.diagnostics.record_trace(now, "config.reloaded");
            }
            Event::ThemeApplied { theme } => {
                self.theme = theme;
                self.sync_bar(&mut effects);
                self.diagnostics.record_trace(now, "theme.applied");
            }
            Event::WallpaperBandSampled { display, average } => {
                self.bar
                    .on_wallpaper_sampled(&display, average, &mut effects);
            }
            Event::ShowSurface {
                address,
                origin,
                layer,
                focusable,
            } => {
                drop(self.show_surface(&address, origin, layer, focusable, &mut effects));
            }
            Event::HideSurface { address } => {
                self.hide_surface(&address, &mut effects);
            }
            Event::ClickOutside => {
                self.surfaces
                    .on_click_outside(&mut self.tokens, &mut effects);
            }
            Event::TopEdgeEntered {
                display,
                native_menu_bar_shown,
            } => {
                if self.surfaces.display_ids().contains(&display) {
                    self.reveal.on_top_edge_entered(
                        display,
                        native_menu_bar_shown,
                        self.config.reveal_menu_bar,
                        false,
                        &mut effects,
                    );
                }
            }
            Event::MenuBarRevealSampled {
                display,
                pointer_in_band,
                native_menu_bar_revealed,
            } => {
                self.reveal.on_sample(
                    &display,
                    pointer_in_band,
                    native_menu_bar_revealed,
                    &mut effects,
                );
            }
            Event::TopicPublished { topic, value } => {
                self.hub.publish_live(topic, value, &mut effects);
            }
            Event::MediaKeyPressed {
                key,
                down,
                repeat,
                modifiers,
            } => {
                self.input_gates
                    .on_media_key(key, down, repeat, modifiers, &mut effects);
            }
            Event::IpcRequest { id, request } => {
                self.handle_ipc(id, request, now, &mut effects);
            }
            Event::Timer(timer_id) => {
                self.handle_timer(timer_id, &mut effects);
            }
            Event::ShutdownRequested { exit } => {
                self.shutdown(exit, &mut effects);
            }
        }
        effects
    }

    fn apply_config_and_catalog(
        &mut self,
        config: ShellConfig,
        theme: Theme,
        catalog: Vec<PluginManifest>,
        effects: &mut Vec<Effect>,
    ) {
        self.config = config;
        self.theme = theme;
        self.catalog = catalog.into_iter().map(|m| (m.id.clone(), m)).collect();

        let next_active: BTreeSet<PluginId> = self
            .config
            .enabled
            .iter()
            .filter(|id| self.catalog.contains_key(*id))
            .cloned()
            .collect();
        let removed: Vec<PluginId> = self
            .active_plugins
            .difference(&next_active)
            .cloned()
            .collect();
        for plugin in removed {
            self.surfaces.unmount_plugin(&plugin, effects);
            self.hub.unsubscribe_all(&plugin, effects);
        }
        self.active_plugins = next_active;

        let catalog = &self.catalog;
        let active = &self.active_plugins;
        self.surfaces.retain_declared(
            |key| {
                active.contains(&key.plugin)
                    && catalog
                        .get(&key.plugin)
                        .is_some_and(|manifest| manifest.surfaces.contains(&key.surface))
            },
            effects,
        );

        for plugin in &self.active_plugins {
            if let Some(manifest) = self.catalog.get(plugin) {
                self.hub
                    .set_subscriptions(plugin, &manifest.subscribes, effects);
            }
        }

        self.input_gates
            .sync_catalog(&self.active_plugins, &self.catalog, effects);
        if !self.config.reveal_menu_bar {
            self.reveal.restore_all(effects);
        }
        self.sync_bar(effects);
    }

    fn sync_bar(&mut self, effects: &mut Vec<Effect>) {
        let fg = self
            .theme
            .colors
            .get("foreground")
            .copied()
            .unwrap_or(Rgba::WHITE);
        let displays = self
            .surfaces
            .displays()
            .iter()
            .map(|d| d.id.clone())
            .collect();
        self.bar.sync(
            self.theme.bar.background,
            fg,
            self.theme.bar.height,
            displays,
            &mut self.tokens,
            effects,
        );
    }

    fn has_declared_surface(&self, addr: &SurfaceAddress) -> bool {
        self.active_plugins.contains(&addr.plugin)
            && self
                .catalog
                .get(&addr.plugin)
                .is_some_and(|m| m.surfaces.contains(&addr.surface))
    }

    fn show_surface(
        &mut self,
        addr: &SurfaceAddress,
        origin: Option<Rect>,
        layer: SurfaceLayer,
        focusable: bool,
        effects: &mut Vec<Effect>,
    ) -> Result<(), String> {
        if !self.has_declared_surface(addr) {
            return Err(format!("unknown surface {}:{}", addr.plugin, addr.surface));
        }
        let targets = ScreenSelector::Focused
            .select(self.surfaces.displays(), self.surfaces.focused_display());
        let Some(display) = targets.first() else {
            return Ok(());
        };
        let rect = origin.map(|r| display.attachment(r)).unwrap_or_else(|| {
            let w = 420.0_f64.min((display.frame.size.width - 32.0).max(160.0));
            let h = 240.0_f64.min((display.frame.size.height - display.band - 32.0).max(100.0));
            let x = display.frame.origin.x + ((display.frame.size.width - w) * 0.5).max(0.0);
            let y = display.frame.origin.y + display.band + 16.0;
            Rect::new(x, y, w, h)
        });
        if !rect.is_valid() {
            return Err("surface rect is invalid".into());
        }
        let key = MountKey {
            plugin: addr.plugin.clone(),
            surface: addr.surface.clone(),
            display: display.id.clone(),
        };
        self.surfaces.mount(key, layer, focusable, rect, effects);
        Ok(())
    }

    fn hide_surface(&mut self, addr: &SurfaceAddress, effects: &mut Vec<Effect>) {
        if !self.has_declared_surface(addr) {
            return;
        }
        let matching: Vec<Arc<MountKey>> = self
            .surfaces
            .mounts()
            .keys()
            .filter(|key| key.plugin == addr.plugin && key.surface == addr.surface)
            .cloned()
            .collect();
        for key in matching {
            self.surfaces.park(key.as_ref(), &mut self.tokens, effects);
        }
    }

    fn handle_timer(&mut self, timer: TimerId, effects: &mut Vec<Effect>) {
        match timer.kind {
            TimerKind::SurfacePark {
                plugin,
                surface,
                display,
            } => {
                let key = MountKey {
                    plugin,
                    surface,
                    display,
                };
                self.surfaces.on_park_expired(&key, timer.token, effects);
            }
            TimerKind::WallpaperResample(display) => {
                self.bar.on_resample_timer(&display, timer.token, effects);
            }
        }
    }

    fn shutdown(&mut self, exit: ProcessExit, effects: &mut Vec<Effect>) {
        self.phase = ShellPhase::ShuttingDown;
        self.reveal.restore_all(effects);
        self.bar.shutdown(effects);
        self.surfaces.unmount_all(effects);
        let all_plugins: Vec<PluginId> = self.active_plugins.iter().cloned().collect();
        for plugin in &all_plugins {
            self.hub.unsubscribe_all(plugin, effects);
        }
        self.active_plugins.clear();
        self.input_gates.clear(effects);
        effects.push(Effect::Exit(exit));
    }

    #[must_use]
    pub const fn phase(&self) -> ShellPhase {
        self.phase
    }

    #[must_use]
    pub const fn config(&self) -> &ShellConfig {
        &self.config
    }

    /// Updates the active palette used to resolve `Request::ApplyTheme` overrides.
    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
    }

    #[must_use]
    pub const fn theme(&self) -> &Theme {
        &self.theme
    }

    #[must_use]
    pub const fn catalog(&self) -> &BTreeMap<PluginId, PluginManifest> {
        &self.catalog
    }

    #[must_use]
    pub const fn active_plugins(&self) -> &BTreeSet<PluginId> {
        &self.active_plugins
    }

    #[must_use]
    pub const fn surfaces(&self) -> &SurfaceManager {
        &self.surfaces
    }

    #[must_use]
    pub const fn hub(&self) -> &StateHub {
        &self.hub
    }

    #[must_use]
    pub const fn bar(&self) -> &BarController {
        &self.bar
    }

    #[must_use]
    pub const fn reveal(&self) -> &MenuBarReveal {
        &self.reveal
    }

    #[must_use]
    pub const fn input_gates(&self) -> &InputGates {
        &self.input_gates
    }

    /// Checks every sub-machine's invariants and cross-machine invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.surfaces.check_invariants()?;
        self.bar.check_invariants()?;
        self.reveal.check_invariants()?;
        self.hub.check_invariants()?;
        self.input_gates.check_invariants()?;
        self.diagnostics.check_invariants()?;

        for plugin in &self.active_plugins {
            ensure(self.catalog.contains_key(plugin), "Shell", || {
                format!("active plugin {plugin} is not in catalog")
            })?;
            ensure(self.config.enabled.contains(plugin), "Shell", || {
                format!("active plugin {plugin} is not enabled")
            })?;
        }
        let valid_displays = self.surfaces.display_ids();
        for display in self.reveal.aside_displays().keys() {
            ensure(valid_displays.contains(display), "Shell", || {
                format!("MenuBarReveal tracks vanished display {display}")
            })?;
        }
        for subs in self.hub.subscribers().values() {
            for plugin in subs {
                ensure(self.active_plugins.contains(plugin), "Shell", || {
                    format!("StateHub subscriber {plugin} is not active")
                })?;
            }
        }
        for plugin in self.input_gates.target_plugins() {
            ensure(self.active_plugins.contains(&plugin), "Shell", || {
                format!("InputGates target {plugin} is not active")
            })?;
        }
        let surface_displays = self.surfaces.display_ids();
        ensure(self.bar.displays() == &surface_displays, "Shell", || {
            "BarController displays disagree with SurfaceManager displays".into()
        })?;
        for key in self.surfaces.mounts().keys() {
            let Some(manifest) = self.catalog.get(&key.plugin) else {
                return Err(InvariantViolation::new(
                    "Shell",
                    format!(
                        "mounted surface plugin {} is not in the catalog",
                        key.plugin
                    ),
                ));
            };
            ensure(self.active_plugins.contains(&key.plugin), "Shell", || {
                format!("mounted surface plugin {} is not active", key.plugin)
            })?;
            ensure(manifest.surfaces.contains(&key.surface), "Shell", || {
                format!(
                    "mounted surface {}:{} is not declared",
                    key.plugin, key.surface
                )
            })?;
        }
        Ok(())
    }
}
