//! M0 `Shell`: root coordinator owning every pure shell machine with one total `step(Input) -> Vec<Effect>`.
//!
//! Permissions are handled in their own dedicated flat layer (`PermissionsPort`), completely
//! decoupled from `Shell` and plugin catalogs.

mod ipc;

use std::collections::BTreeMap;
use std::sync::Arc;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_protocol::{ProcessExit, TopicRecord};
use gary_types::{
    BarBackground, InvariantViolation, Pid, PluginId, PluginKind, Rect, Rgba, ScreenSelector,
    SlotKey, SurfaceAddress, SurfaceLayer, Topic, TopicPayload, ensure,
};

use crate::bar::{BarController, MenuBarReveal};
use crate::claims::SystemClaims;
use crate::diagnostics::Diagnostics;
use crate::effect::Effect;
use crate::event::{Event, Input};
use crate::input_gates::InputGates;
use crate::plugin_slots::PluginSlots;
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

/// M0 root pure shell state machine (single source of truth for config, theme, catalog, and slots).
#[derive(Debug, Clone, PartialEq)]
pub struct Shell {
    phase: ShellPhase,
    tokens: Tokens,
    config: ShellConfig,
    palette: Palette,
    theme: Theme,
    catalog: BTreeMap<PluginId, PluginManifest>,
    slots: PluginSlots,
    surfaces: SurfaceManager,
    bar: BarController,
    reveal: MenuBarReveal,
    hub: StateHub,
    claims: SystemClaims,
    input_gates: InputGates,
    diagnostics: Diagnostics,
}

impl Shell {
    /// Creates a booting shell coordinator ready to receive [`Event::Started`].
    #[must_use]
    pub fn new(own_pid: Pid, drives_system: bool) -> Self {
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
            slots: PluginSlots::new(),
            surfaces: SurfaceManager::new(own_pid),
            bar: BarController::new(BarBackground::Glassy, fg),
            reveal: MenuBarReveal::new(),
            hub: StateHub::new(),
            claims: SystemClaims::new(drives_system),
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
                if self.claims.menubar_hidden() {
                    self.reveal.restore_all(&mut effects);
                }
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
            Event::WallpaperChanged => {
                self.bar
                    .on_wallpaper_changed(&mut self.tokens, &mut effects);
            }
            Event::WallpaperBandSampled { display, average } => {
                self.bar
                    .on_wallpaper_sampled(&display, average, &mut effects);
            }
            Event::VmLoaded { slot, vm } => {
                let accepted = self.slots.on_vm_loaded(&slot, vm, &mut effects);
                if accepted {
                    self.sync_slot_subscriptions(&slot, &mut effects);
                    self.sync_input_gates(&mut effects);
                    self.sync_bar(&mut effects);
                }
            }
            Event::VmFailed { slot, vm, reason } => {
                let took_down =
                    self.slots
                        .on_vm_failed(&slot, vm, reason, now, &mut self.tokens, &mut effects);
                if took_down {
                    self.surfaces.unmount_slot(&slot, &mut effects);
                    self.hub.unsubscribe_all(&slot, &mut effects);
                    self.claims.release_slot(&slot, &mut effects);
                    self.input_gates.remove_slot(&slot, &mut effects);
                    self.sync_input_gates(&mut effects);
                    self.sync_bar(&mut effects);
                }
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
            Event::SurfaceFocusLost {
                slot,
                surface,
                display,
            } => {
                if slot.kind == PluginKind::Menu {
                    let key = MountKey {
                        slot,
                        surface,
                        display,
                    };
                    self.surfaces.park(&key, &mut self.tokens, &mut effects);
                }
            }
            Event::ClickOutside => {
                self.surfaces
                    .on_click_outside(&mut self.tokens, &mut effects);
            }
            Event::UnhandledKey {
                slot,
                surface,
                display,
                key,
            } => {
                let mount_key = MountKey {
                    slot,
                    surface,
                    display,
                };
                self.surfaces
                    .on_unhandled_key(&mount_key, &key, &mut self.tokens, &mut effects);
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
                        self.claims.menubar_hidden(),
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
            Event::BeginReplay {
                records,
                scoped_plugin,
            } => {
                self.run_replay(records, scoped_plugin, false, &mut effects);
            }
            Event::EndReplay => {
                self.hub.end_replay(&mut effects);
            }
            Event::ClaimMenuBarHide { owner } => {
                if self.slots.is_running(&owner) {
                    self.claims.claim_menubar_hide(owner, &mut effects);
                    if self.claims.menubar_hidden() {
                        self.reveal.restore_all(&mut effects);
                    }
                }
            }
            Event::ReleaseMenuBarHide { owner } => {
                self.claims.release_menubar_hide(&owner, &mut effects);
            }
            Event::ClaimDockReserve { owner, edge, size } => {
                if self.slots.is_running(&owner) {
                    self.claims
                        .claim_dock_reserve(owner, edge, size, &mut effects);
                }
            }
            Event::ReleaseDockReserve { owner } => {
                self.claims.release_dock_reserve(&owner, &mut effects);
            }
            Event::HotkeyPressed { hotkey } => {
                self.input_gates.on_hotkey(hotkey, &mut effects);
            }
            Event::RegisterPluginHotkey { slot, id, hotkey } => {
                if self.slots.is_running(&slot) {
                    self.input_gates
                        .register_plugin_hotkey(slot, id, hotkey, &mut effects);
                }
            }
            Event::UnregisterPluginHotkey { slot, id } => {
                self.input_gates
                    .unregister_plugin_hotkey(&slot, &id, &mut effects);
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
            Event::FrameRecorded { duration_ns } => {
                self.diagnostics.record_frame(duration_ns);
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

        let stopped = self.slots.sync_catalog(
            &self.config.enabled,
            &self.catalog,
            &mut self.tokens,
            effects,
        );
        for slot in stopped {
            self.surfaces.unmount_slot(&slot, effects);
            self.hub.unsubscribe_all(&slot, effects);
            self.claims.release_slot(&slot, effects);
            self.input_gates.remove_slot(&slot, effects);
        }

        let catalog = &self.catalog;
        self.surfaces.retain_declared(
            |key| {
                catalog
                    .get(&key.slot.plugin)
                    .and_then(|manifest| manifest.surfaces.get(&key.slot.kind))
                    .is_some_and(|names| names.contains(&key.surface))
            },
            effects,
        );

        let running_slots = self.slots.running_slots();
        for slot in &running_slots {
            self.sync_slot_subscriptions(slot, effects);
        }

        self.sync_input_gates(effects);
        if !self.config.reveal_menu_bar {
            self.reveal.restore_all(effects);
        }
        self.sync_bar(effects);
    }

    fn sync_input_gates(&mut self, effects: &mut Vec<Effect>) {
        let running = self.slots.running_slots();
        self.input_gates
            .sync_catalog(&self.config.enabled, &self.catalog, &running, effects);
    }

    fn sync_slot_subscriptions(&mut self, slot: &SlotKey, effects: &mut Vec<Effect>) {
        if let Some(manifest) = self.catalog.get(&slot.plugin) {
            let wanted = manifest
                .subscribes
                .get(&slot.kind)
                .cloned()
                .unwrap_or_default();
            self.hub.set_subscriptions(slot, &wanted, effects);
        }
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
            self.slots.custom_bar_running(),
            self.theme.bar.background,
            fg,
            self.theme.bar.height,
            displays,
            &mut self.tokens,
            effects,
        );
    }

    fn find_surface_slot(&self, addr: &SurfaceAddress) -> Option<SlotKey> {
        let manifest = self.catalog.get(&addr.plugin)?;
        for (&kind, names) in &manifest.surfaces {
            if names.contains(&addr.surface) {
                return Some(SlotKey::new(addr.plugin.clone(), kind));
            }
        }
        None
    }

    fn show_surface(
        &mut self,
        addr: &SurfaceAddress,
        origin: Option<Rect>,
        layer: SurfaceLayer,
        focusable: bool,
        effects: &mut Vec<Effect>,
    ) -> Result<(), String> {
        let Some(slot) = self.find_surface_slot(addr) else {
            return Err(format!("unknown surface {}:{}", addr.plugin, addr.surface));
        };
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
            slot: slot.clone(),
            surface: addr.surface.clone(),
            display: display.id.clone(),
        };
        self.slots.ensure_loaded(&slot, &mut self.tokens, effects)?;
        self.surfaces.mount(key, layer, focusable, rect, effects);
        Ok(())
    }

    fn hide_surface(&mut self, addr: &SurfaceAddress, effects: &mut Vec<Effect>) {
        let Some(slot) = self.find_surface_slot(addr) else {
            return;
        };
        let matching: Vec<Arc<MountKey>> = self
            .surfaces
            .mounts()
            .keys()
            .filter(|key| key.slot == slot && key.surface == addr.surface)
            .cloned()
            .collect();
        for key in matching {
            self.surfaces.park(key.as_ref(), &mut self.tokens, effects);
        }
    }

    fn run_replay(
        &mut self,
        records: Vec<TopicRecord>,
        scoped_plugin: Option<PluginId>,
        end: bool,
        effects: &mut Vec<Effect>,
    ) {
        let topics: std::collections::BTreeSet<Topic> =
            records.iter().map(|record| record.topic.clone()).collect();
        self.hub.begin_replay(topics, scoped_plugin, effects);
        for record in records {
            self.hub
                .publish_replay(record.topic, TopicPayload::from(record.value), effects);
        }
        if end {
            self.hub.end_replay(effects);
        }
    }

    fn handle_timer(&mut self, timer: TimerId, effects: &mut Vec<Effect>) {
        match timer.kind {
            TimerKind::PluginRestart(slot) => {
                self.slots
                    .on_restart_timer(&slot, timer.token, &mut self.tokens, effects);
            }
            TimerKind::SurfacePark {
                slot,
                surface,
                display,
            } => {
                let key = MountKey {
                    slot,
                    surface,
                    display,
                };
                self.surfaces.on_park_expired(&key, timer.token, effects);
            }
            TimerKind::WallpaperResample(display) => {
                self.bar.on_resample_timer(&display, timer.token, effects);
            }
            TimerKind::ReplayStep => {}
        }
    }

    fn shutdown(&mut self, exit: ProcessExit, effects: &mut Vec<Effect>) {
        self.phase = ShellPhase::ShuttingDown;
        self.reveal.restore_all(effects);
        self.claims.release_all(effects);
        self.bar.shutdown(effects);
        self.surfaces.unmount_all(effects);
        let all_slots: Vec<SlotKey> = self.slots.slots().keys().cloned().collect();
        for slot in &all_slots {
            self.hub.unsubscribe_all(slot, effects);
        }
        self.hub.end_replay(effects);
        self.input_gates.clear(effects);
        self.slots.stop_all(effects);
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
    pub const fn slots(&self) -> &PluginSlots {
        &self.slots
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
    pub const fn claims(&self) -> &SystemClaims {
        &self.claims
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
        self.slots.check_invariants()?;
        self.surfaces.check_invariants()?;
        self.bar.check_invariants()?;
        self.reveal.check_invariants()?;
        self.hub.check_invariants()?;
        self.claims.check_invariants()?;
        self.input_gates.check_invariants()?;
        self.diagnostics.check_invariants()?;

        if self.claims.menubar_hidden() {
            ensure(self.reveal.is_empty(), "Shell", || {
                "MenuBarReveal has aside displays while menubar is hidden by claim".into()
            })?;
        }
        let valid_displays = self.surfaces.display_ids();
        for display in self.reveal.aside_displays().keys() {
            ensure(valid_displays.contains(display), "Shell", || {
                format!("MenuBarReveal tracks vanished display {display}")
            })?;
        }
        for subs in self.hub.subscribers().values() {
            for slot in subs {
                ensure(self.slots.is_running(slot), "Shell", || {
                    format!("StateHub subscriber {slot} is not a running slot")
                })?;
            }
        }
        for owner in self.claims.all_owners() {
            ensure(self.slots.is_running(&owner), "Shell", || {
                format!("SystemClaims owner {owner} is not a running slot")
            })?;
        }
        for slot in self.input_gates.target_slots() {
            ensure(self.catalog.contains_key(&slot.plugin), "Shell", || {
                format!("InputGates target {slot} is not in the catalog")
            })?;
            ensure(self.slots.is_running(&slot), "Shell", || {
                format!("InputGates target {slot} is not a running slot")
            })?;
        }
        let surface_displays = self.surfaces.display_ids();
        ensure(self.bar.displays() == &surface_displays, "Shell", || {
            "BarController displays disagree with SurfaceManager displays".into()
        })?;
        for key in self.surfaces.mounts().keys() {
            let Some(manifest) = self.catalog.get(&key.slot.plugin) else {
                return Err(InvariantViolation::new(
                    "Shell",
                    format!("mounted surface slot {} is not in the catalog", key.slot),
                ));
            };
            ensure(
                self.config.enabled.contains(&key.slot.plugin),
                "Shell",
                || format!("mounted surface plugin {} is not enabled", key.slot.plugin),
            )?;
            ensure(self.slots.get(&key.slot).is_some(), "Shell", || {
                format!("mounted surface slot {} is not in PluginSlots", key.slot)
            })?;
            ensure(manifest.kinds.contains(&key.slot.kind), "Shell", || {
                format!("mounted surface kind {} is not declared", key.slot.kind)
            })?;
            ensure(
                manifest
                    .surfaces
                    .get(&key.slot.kind)
                    .is_some_and(|names| names.contains(&key.surface)),
                "Shell",
                || {
                    format!(
                        "mounted surface {}:{} is not declared",
                        key.slot, key.surface
                    )
                },
            )?;
        }
        Ok(())
    }
}
