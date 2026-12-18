//! M0 `Shell`: root coordinator owning every pure shell machine with one total `step(Input) -> Vec<Effect>`.
//!
//! Permissions are handled in their own dedicated flat layer (`PermissionsPort`), completely
//! decoupled from `Shell` and plugin catalogs.

use std::collections::BTreeMap;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_protocol::{ProcessExit, Request, Response};
use gary_types::{
    BarBackground, Instant, InvariantViolation, Pid, PluginId, PluginKind, Rect, Rgba,
    ScreenSelector, SlotKey, SurfaceAddress, SurfaceLayer, ensure,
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
                own_pid,
                drives_system,
                displays,
                config,
                theme,
                catalog,
            } => {
                if self.phase != ShellPhase::Booting {
                    return effects;
                }
                self.phase = ShellPhase::Running;
                self.surfaces = SurfaceManager::new(own_pid);
                effects.extend(self.claims.set_drives_system(drives_system));
                if self.claims.menubar_hidden() {
                    effects.extend(self.reveal.restore_all());
                }
                effects.extend(self.surfaces.set_displays(displays, None));
                effects.extend(self.reveal.retain_displays(&self.surfaces.display_ids()));
                self.apply_config_and_catalog(config, theme, catalog, &mut effects);
                self.diagnostics.record_trace(now, "shell.started");
            }
            Event::DisplaysChanged { displays, focused } => {
                effects.extend(self.surfaces.set_displays(displays, focused));
                effects.extend(self.reveal.retain_displays(&self.surfaces.display_ids()));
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
            Event::WallpaperChanged => {
                effects.extend(self.bar.on_wallpaper_changed(&mut self.tokens));
            }
            Event::WallpaperBandSampled { display, average } => {
                effects.extend(self.bar.on_wallpaper_sampled(&display, average));
            }
            Event::VmLoaded { slot, vm } => {
                let (slot_effects, accepted) = self.slots.on_vm_loaded(&slot, vm);
                effects.extend(slot_effects);
                if accepted {
                    self.sync_slot_subscriptions(&slot, &mut effects);
                    self.sync_input_gates();
                    self.sync_bar(&mut effects);
                }
            }
            Event::VmFailed { slot, vm, reason } => {
                let (slot_effects, took_down) =
                    self.slots
                        .on_vm_failed(&slot, vm, reason, now, &mut self.tokens);
                effects.extend(slot_effects);
                if took_down {
                    effects.extend(self.surfaces.unmount_slot(&slot));
                    effects.extend(self.hub.unsubscribe_all(&slot));
                    effects.extend(self.claims.release_slot(&slot));
                    self.sync_input_gates();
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
                    effects.extend(self.surfaces.park(&key, &mut self.tokens));
                }
            }
            Event::ClickOutside { .. } => {
                effects.extend(self.surfaces.on_click_outside(&mut self.tokens));
            }
            Event::UnhandledKey {
                slot,
                surface,
                display,
                key,
            } => {
                let mk = MountKey {
                    slot,
                    surface,
                    display,
                };
                effects.extend(self.surfaces.on_unhandled_key(&mk, &key, &mut self.tokens));
            }
            Event::TopEdgeEntered {
                display,
                native_menu_bar_shown,
            } => {
                if self.surfaces.display_ids().contains(&display) {
                    effects.extend(self.reveal.on_top_edge_entered(
                        display,
                        native_menu_bar_shown,
                        self.config.reveal_menu_bar,
                        self.claims.menubar_hidden(),
                        &mut self.tokens,
                    ));
                }
            }
            Event::MenuBarRevealSampled {
                display,
                pointer_in_band,
                native_menu_bar_revealed,
            } => {
                effects.extend(self.reveal.on_sample(
                    &display,
                    pointer_in_band,
                    native_menu_bar_revealed,
                ));
            }
            Event::TopicPublished { topic, value } => {
                effects.extend(self.hub.publish_live(topic, value));
            }
            Event::BeginReplay {
                records,
                scoped_plugin,
            } => {
                let topics = records.iter().map(|r| r.topic.clone()).collect();
                effects.extend(self.hub.begin_replay(topics, scoped_plugin));
                for rec in records {
                    effects.extend(
                        self.hub
                            .publish_replay(rec.topic, std::sync::Arc::new(rec.value)),
                    );
                }
            }
            Event::EndReplay => {
                effects.extend(self.hub.end_replay());
            }
            Event::ClaimMenuBarHide { owner } => {
                if self.slots.is_running(&owner) {
                    effects.extend(self.claims.claim_menubar_hide(owner));
                    if self.claims.menubar_hidden() {
                        effects.extend(self.reveal.restore_all());
                    }
                }
            }
            Event::ReleaseMenuBarHide { owner } => {
                effects.extend(self.claims.release_menubar_hide(&owner));
            }
            Event::ClaimDockReserve { owner, edge, size } => {
                if self.slots.is_running(&owner) {
                    effects.extend(self.claims.claim_dock_reserve(owner, edge, size));
                }
            }
            Event::ReleaseDockReserve { owner } => {
                effects.extend(self.claims.release_dock_reserve(&owner));
            }
            Event::HotkeyPressed { hotkey } => {
                effects.extend(self.input_gates.on_hotkey(hotkey));
            }
            Event::MediaKeyPressed { key, down } => {
                effects.extend(self.input_gates.on_media_key(key, down));
            }
            Event::FrameRecorded {
                duration_ns,
                interval_ns,
            } => {
                self.diagnostics.record_frame(now, duration_ns, interval_ns);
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

        let (slot_effects, stopped) =
            self.slots
                .sync_catalog(&self.config.enabled, &self.catalog, &mut self.tokens);
        effects.extend(slot_effects);
        for slot in stopped {
            effects.extend(self.surfaces.unmount_slot(&slot));
            effects.extend(self.hub.unsubscribe_all(&slot));
            effects.extend(self.claims.release_slot(&slot));
        }

        // Unmount any surface whose name was removed from its plugin's manifest while staying enabled.
        let catalog = &self.catalog;
        effects.extend(self.surfaces.retain_declared(|key| {
            catalog
                .get(&key.slot.plugin)
                .and_then(|m| m.surfaces.get(&key.slot.kind))
                .is_some_and(|names| names.contains(&key.surface))
        }));

        // Resync StateHub subscriptions for already-running slots whose manifest subscribes changed.
        let running_slots: Vec<SlotKey> = self
            .slots
            .slots()
            .iter()
            .filter(|(_, rec)| matches!(rec.phase, crate::plugin_slots::SlotPhase::Running { .. }))
            .map(|(k, _)| k.clone())
            .collect();
        for slot in running_slots {
            self.sync_slot_subscriptions(&slot, effects);
        }

        self.sync_input_gates();
        if !self.config.reveal_menu_bar {
            effects.extend(self.reveal.restore_all());
        }
        self.sync_bar(effects);
    }

    fn sync_input_gates(&mut self) {
        let disabled = self.slots.disabled_slots();
        self.input_gates
            .sync_catalog(&self.config.enabled, &self.catalog, &disabled);
    }

    fn sync_slot_subscriptions(&mut self, slot: &SlotKey, effects: &mut Vec<Effect>) {
        if let Some(manifest) = self.catalog.get(&slot.plugin) {
            let wanted = manifest
                .subscribes
                .get(&slot.kind)
                .cloned()
                .unwrap_or_default();
            effects.extend(self.hub.set_subscriptions(slot, &wanted));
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
        effects.extend(self.bar.sync(
            self.slots.custom_bar_running(),
            self.theme.bar.background,
            fg,
            displays,
            &mut self.tokens,
        ));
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
        let load_effects = self.slots.ensure_loaded(&slot, &mut self.tokens)?;
        effects.extend(load_effects);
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
        let key = MountKey {
            slot,
            surface: addr.surface.clone(),
            display: display.id.clone(),
        };
        effects.extend(self.surfaces.mount(key, layer, focusable, rect));
        Ok(())
    }

    fn hide_surface(&mut self, addr: &SurfaceAddress, effects: &mut Vec<Effect>) {
        let Some(slot) = self.find_surface_slot(addr) else {
            return;
        };
        let matching: Vec<MountKey> = self
            .surfaces
            .mounts()
            .keys()
            .filter(|k| k.slot == slot && k.surface == addr.surface)
            .cloned()
            .collect();
        for key in matching {
            effects.extend(self.surfaces.park(&key, &mut self.tokens));
        }
    }

    fn handle_timer(&mut self, timer: TimerId, effects: &mut Vec<Effect>) {
        match timer.kind {
            TimerKind::PluginRestart(slot) => {
                effects.extend(
                    self.slots
                        .on_restart_timer(&slot, timer.token, &mut self.tokens),
                );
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
                effects.extend(self.surfaces.on_park_expired(&key, timer.token));
            }
            TimerKind::BarContrastResample(display) => {
                effects.extend(self.bar.on_resample_timer(&display, timer.token));
            }
            TimerKind::MenuBarRevealPoll => {
                effects.extend(self.reveal.on_poll_timer(timer.token, &mut self.tokens));
            }
            TimerKind::PluginIdle(_)
            | TimerKind::DockReapply
            | TimerKind::ConfigDebounce
            | TimerKind::DragTileTimeout
            | TimerKind::TraceIdle
            | TimerKind::SupervisorPause => {}
        }
    }

    fn handle_ipc(
        &mut self,
        id: crate::timer::RequestId,
        request: Request,
        now: Instant,
        effects: &mut Vec<Effect>,
    ) {
        if !matches!(request, Request::Trace { .. }) {
            self.diagnostics.record_trace(now, "ipc.request");
        }
        // Exhaustive match over every Request variant — zero silent wildcard catch-alls.
        match request {
            Request::Ping => {
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_text("pong"),
                });
            }
            Request::Quit => {
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_text("quitting"),
                });
                self.shutdown(ProcessExit::Ok, effects);
            }
            Request::Summon { target } => {
                let response =
                    match self.show_surface(&target, None, SurfaceLayer::Overlay, true, effects) {
                        Ok(()) => Response::ok_text("ok"),
                        Err(msg) => Response::err(msg),
                    };
                effects.push(Effect::IpcReply { id, response });
            }
            Request::Hide { target } => {
                if self.find_surface_slot(&target).is_none() {
                    effects.push(Effect::IpcReply {
                        id,
                        response: Response::err(format!(
                            "unknown surface {}:{}",
                            target.plugin, target.surface
                        )),
                    });
                } else {
                    self.hide_surface(&target, effects);
                    effects.push(Effect::IpcReply {
                        id,
                        response: Response::ok_text("ok"),
                    });
                }
            }
            Request::Toggle { target } => {
                let Some(slot) = self.find_surface_slot(&target) else {
                    effects.push(Effect::IpcReply {
                        id,
                        response: Response::err(format!(
                            "unknown surface {}:{}",
                            target.plugin, target.surface
                        )),
                    });
                    return;
                };
                let is_mounted = self.surfaces.mounts().iter().any(|(k, v)| {
                    k.slot == slot
                        && k.surface == target.surface
                        && matches!(v, crate::surfaces::MountState::Mounted { .. })
                });
                let response = if is_mounted {
                    self.hide_surface(&target, effects);
                    Response::ok_text("ok")
                } else {
                    match self.show_surface(&target, None, SurfaceLayer::Overlay, true, effects) {
                        Ok(()) => Response::ok_text("ok"),
                        Err(msg) => Response::err(msg),
                    }
                };
                effects.push(Effect::IpcReply { id, response });
            }
            Request::ReloadPlugins { plugin } => {
                effects.extend(self.slots.request_reload(plugin.as_ref(), &mut self.tokens));
                self.sync_input_gates();
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_text("reloading"),
                });
            }
            Request::ListPlugins => {
                let list: Vec<serde_json::Value> = self
                    .slots
                    .slots()
                    .iter()
                    .map(|(k, rec)| {
                        serde_json::json!({
                            "plugin": k.plugin.as_str(),
                            "kind": k.kind.as_str(),
                            "phase": format!("{:?}", rec.phase),
                        })
                    })
                    .collect();
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_json(serde_json::Value::Array(list)),
                });
            }
            Request::Stats => {
                let st = self.diagnostics.frame_stats();
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_json(serde_json::json!({
                        "frames": st.count,
                        "p50Ns": st.p50_ns,
                        "p95Ns": st.p95_ns,
                        "p99Ns": st.p99_ns,
                        "maxNs": st.max_ns,
                        "slots": self.slots.slots().len(),
                        "mounts": self.surfaces.mounts().len(),
                    })),
                });
            }
            Request::Trace { cursor } => {
                let entries: Vec<serde_json::Value> = self
                    .diagnostics
                    .trace_since(cursor)
                    .into_iter()
                    .map(|e| {
                        serde_json::json!({
                            "seq": e.seq,
                            "at": e.at.as_nanos(),
                            "summary": e.summary,
                        })
                    })
                    .collect();
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_json(serde_json::Value::Array(entries)),
                });
            }
            Request::Replay { jsonl, plugin, .. } => {
                match gary_protocol::parse_replay_jsonl(&jsonl) {
                    Ok(records) => {
                        let topics = records.iter().map(|r| r.topic.clone()).collect();
                        effects.extend(self.hub.begin_replay(topics, plugin));
                        for rec in records {
                            effects.extend(
                                self.hub
                                    .publish_replay(rec.topic, std::sync::Arc::new(rec.value)),
                            );
                        }
                        effects.extend(self.hub.end_replay());
                        effects.push(Effect::IpcReply {
                            id,
                            response: Response::ok_text("replayed"),
                        });
                    }
                    Err(e) => {
                        effects.push(Effect::IpcReply {
                            id,
                            response: Response::err(e.to_string()),
                        });
                    }
                }
            }
            Request::ApplyTheme { theme_json } => {
                match Theme::parse_json(&theme_json, &self.palette) {
                    Ok(theme) => {
                        self.theme = theme;
                        self.sync_bar(effects);
                        effects.push(Effect::IpcReply {
                            id,
                            response: Response::ok_text("applied"),
                        });
                    }
                    Err(e) => {
                        effects.push(Effect::IpcReply {
                            id,
                            response: Response::err(e.to_string()),
                        });
                    }
                }
            }
            Request::RescanPlugins
            | Request::ReloadConfig
            | Request::Doctor
            | Request::Permissions
            | Request::RequestPermission { .. }
            | Request::Call { .. }
            | Request::Frames { .. }
            | Request::Action { .. }
            | Request::Key { .. }
            | Request::Scroll { .. }
            | Request::Hover { .. }
            | Request::Click { .. }
            | Request::Tree { .. }
            | Request::Capture { .. } => {
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::err("request must be handled by the host shell driver"),
                });
            }
        }
    }

    fn shutdown(&mut self, exit: ProcessExit, effects: &mut Vec<Effect>) {
        self.phase = ShellPhase::ShuttingDown;
        effects.extend(self.reveal.restore_all());
        effects.extend(self.claims.release_all());
        effects.extend(self.bar.shutdown());
        effects.extend(self.surfaces.unmount_all());
        let all_slots: Vec<SlotKey> = self.slots.slots().keys().cloned().collect();
        for slot in &all_slots {
            effects.extend(self.hub.unsubscribe_all(slot));
        }
        effects.extend(self.hub.end_replay());
        effects.extend(self.slots.stop_all());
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

    /// Checks every sub-machine's invariants and cross-machine invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.tokens.check_invariants()?;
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
        for d in self.reveal.aside_displays().keys() {
            ensure(valid_displays.contains(d), "Shell", || {
                format!("MenuBarReveal tracks vanished display {d}")
            })?;
        }
        for subs in self.hub.subscribers().values() {
            for slot in subs {
                ensure(self.slots.get(slot).is_some(), "Shell", || {
                    format!("StateHub subscriber {slot} not in PluginSlots")
                })?;
            }
        }
        for owner in self.claims.all_owners() {
            ensure(self.slots.is_running(&owner), "Shell", || {
                format!("SystemClaims owner {owner} is not a running slot")
            })?;
        }
        Ok(())
    }
}
