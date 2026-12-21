//! Effect execution, plugin VM lifecycle, and capability command dispatch for [`ShellDriver`].

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use gary_caps::CapCommand;
use gary_config::SystemRestoreFile;
use gary_core::{Effect, Event, TimerCommand};
use gary_types::{
    Instant, Modifiers, PluginKind, RestoreState, SlotKey, Topic, TopicPayload, WallTime,
};
use rune_psychoscript::Data;

use crate::driver::{DockAutohide, ProcessPhase, ShellDriver, SlotRuntime, SyncState};
use crate::ipc::{OverlayCommand, ToastItem};

const MAX_TOASTS: usize = 32;

impl ShellDriver {
    fn push_toast(&mut self, title: String, body: Option<String>, now: Instant, duration_ms: u64) {
        if self.toasts.len() == MAX_TOASTS {
            self.toasts.pop_front();
        }
        let ttl = Duration::from_millis(duration_ms.clamp(200, 30_000));
        self.toasts.push_back(ToastItem {
            title,
            body,
            expires_at: now.saturating_add(ttl),
        });
        self.dirty.toasts_dirty = true;
    }

    pub(crate) fn execute_effect(
        &mut self,
        now: Instant,
        effect: Effect,
        delivered: &mut Option<(Topic, TopicPayload, Arc<Data>)>,
        next: &mut VecDeque<Event>,
    ) {
        match effect {
            Effect::Timer(TimerCommand::Arm { id, after }) => {
                self.armed_timers.insert(id, now.saturating_add(after));
            }
            Effect::Timer(TimerCommand::Cancel(id)) => {
                self.armed_timers.remove(&id);
            }
            Effect::StartVm {
                slot,
                vm,
                entry_point,
            } => self.start_vm(now, slot, vm, &entry_point, next),
            Effect::StopVm { slot, vm } => {
                if self.vms.get(&slot).is_some_and(|l| l.vm_id == vm) {
                    let removed = self.vms.remove(&slot);
                    self.clear_wasm_timers_for(&slot);
                    self.wasm_async.purge_slot(&slot);
                    self.open_wasm_surfaces.retain(|(owner, _)| owner != &slot);
                    if removed.as_ref().is_some_and(|r| r.runtime.is_wasm()) {
                        self.platform.stop_plugin_resources(&slot.to_string());
                    }
                    self.release_slot_input_holds(&slot);
                    if !self.has_plugin_vm(&slot.plugin) {
                        self.platform
                            .stop_plugin_resources(&slot.plugin.to_string());
                        self.release_awake_owner_if_gone(now, &slot.plugin, next);
                    }
                    self.mark_slot_dirty(&slot);
                }
            }
            Effect::DeliverTopic { slot, topic, value } => {
                if let TopicPayload::Clock(ref snap) = value {
                    self.last_clock = Some(snap.clone());
                }
                let runtime = self.vms.get(&slot).map(|loaded| loaded.runtime.clone());
                match runtime {
                    Some(SlotRuntime::Script(vm)) => {
                        let data = match delivered {
                            Some((cached_topic, cached_value, cached_data))
                                if cached_topic == &topic
                                    && topic_payload_same(cached_value, &value) =>
                            {
                                Arc::clone(cached_data)
                            }
                            _ => {
                                let converted = gary_script::serialize_to_data(&value)
                                    .unwrap_or_else(|_| Data::from_json(&value.to_json()));
                                let shared = Arc::new(converted);
                                self.bridge
                                    .set_latest_topic(topic.clone(), Arc::clone(&shared));
                                *delivered =
                                    Some((topic.clone(), value.clone(), Arc::clone(&shared)));
                                shared
                            }
                        };
                        if vm.deliver_topic_data(&topic, &data) {
                            self.mark_slot_dirty(&slot);
                        }
                    }
                    Some(SlotRuntime::Wasm(_))
                        if self.invoke_wasm_slot_bool(now, &slot, "topic", next, |w| {
                            w.deliver_topic(&value)
                        }) =>
                    {
                        self.mark_slot_dirty(&slot);
                    }
                    Some(SlotRuntime::Wasm(_)) | None => {}
                }
            }
            Effect::ApplyMenuBarHidden(hidden) => {
                let _ok = self.platform.set_menubar_hidden(hidden);
            }
            Effect::ApplyDockReserve(reserve) => {
                if let Some(reserve) = reserve {
                    if matches!(self.dock_autohide, DockAutohide::NotOwned) {
                        let prior = self.platform.get_dock_autohide();
                        let _ok = self.platform.set_dock_reserve(Some(reserve));
                        self.dock_autohide = DockAutohide::Owned { prior };
                    } else {
                        let _ok = self.platform.set_dock_reserve(Some(reserve));
                    }
                } else {
                    let _ok = self.platform.set_dock_reserve(None);
                    if let DockAutohide::Owned { prior } = self.dock_autohide {
                        if let Some(prior) = prior {
                            let _restored = self.platform.set_dock_autohide(prior);
                        }
                        self.dock_autohide = DockAutohide::NotOwned;
                    }
                }
            }
            Effect::PersistSystemRestore(active) => {
                let path = self.paths.system_restore_file();
                if active {
                    let state = RestoreState {
                        pid: self.own_pid.get(),
                        menubar_hidden: self.shell.claims().menubar_hidden(),
                        dock_autohide_prior: self.dock_autohide.prior(),
                    };
                    let _ignored = SystemRestoreFile::write(&path, &state);
                } else {
                    let _ignored = SystemRestoreFile::clear(&path);
                }
            }
            Effect::IpcReply { response, .. } => {
                self.last_ipc_reply = Some(response);
            }
            Effect::Exit(code) => {
                self.process_phase = ProcessPhase::Exiting(code);
                self.flush_storage_logging();
            }
            Effect::StartTopicFeed(topic) => {
                self.feeds.start(topic, now);
            }
            Effect::StopTopicFeed(topic) => {
                self.feeds.stop(&topic);
            }
            Effect::SampleWallpaperBand { display } => {
                if let Some(average) = self.platform.sample_wallpaper_band(&display) {
                    next.push_back(Event::WallpaperBandSampled { display, average });
                }
            }
            Effect::SetBarContrastForeground { .. } => {
                self.mark_bar_dirty();
            }
            Effect::RestoreAppFocus(pid) => {
                let _ok = self.platform.restore_app_focus(pid);
            }
            Effect::SyncBuiltinBar {
                enabled,
                displays,
                background,
            } => {
                let height_bits = self.shell.theme().bar.height.to_bits();
                let signature = (enabled, displays.clone(), background, height_bits);
                if self.bar_sync.as_ref() != Some(&signature) {
                    self.bar_sync = Some(signature);
                    self.mark_bar_dirty();
                    self.overlay_commands
                        .push_back(OverlayCommand::SyncBuiltinBar {
                            enabled,
                            displays,
                            background,
                        });
                }
            }
            Effect::SetBarOverlayReveal { display, aside } => {
                self.overlay_commands
                    .push_back(OverlayCommand::SetBarOverlayReveal { display, aside });
            }
            Effect::MountSurface {
                slot,
                surface,
                display,
                layer,
                focusable,
                rect,
            } => {
                let surface_name = surface.as_str().to_owned();
                self.open_wasm_surfaces
                    .insert((slot.clone(), surface_name.clone()));
                self.invoke_wasm_slot(now, &slot, "on_surface open", next, |w| {
                    w.on_surface_opened(&surface_name)
                });
                let bar_slot = SlotKey::new(slot.plugin.clone(), PluginKind::BarWidget);
                if bar_slot != slot
                    && self.is_wasm_slot(&bar_slot)
                    && self.invoke_wasm_slot(now, &bar_slot, "on_surface open (bar)", next, |w| {
                        w.on_surface_opened(&surface_name)
                    })
                {
                    self.mark_slot_dirty(&bar_slot);
                }
                let effective_rect = self.fit_surface_rect(&slot, surface.as_str(), &display, rect);
                self.measured_surface_rects
                    .insert((slot.clone(), surface_name), effective_rect);
                self.dirty.dirty_surfaces.insert(slot.clone());
                self.overlay_commands
                    .push_back(OverlayCommand::MountSurface {
                        slot,
                        surface,
                        display,
                        layer,
                        focusable,
                        rect: effective_rect,
                    });
            }
            Effect::ParkSurface {
                slot,
                surface,
                display,
            } => {
                let surface_name = surface.as_str().to_owned();
                let was_open = self
                    .open_wasm_surfaces
                    .remove(&(slot.clone(), surface_name.clone()));
                if let Some(loaded) = self.vms.get(&slot)
                    && let Some(vm) = loaded.runtime.as_script()
                {
                    vm.trim_idle();
                } else if was_open {
                    self.invoke_wasm_slot(now, &slot, "on_surface park", next, |w| {
                        w.on_surface_closed(&surface_name)
                    });
                }
                if was_open {
                    let bar_slot = SlotKey::new(slot.plugin.clone(), PluginKind::BarWidget);
                    if bar_slot != slot
                        && self.is_wasm_slot(&bar_slot)
                        && self.invoke_wasm_slot(
                            now,
                            &bar_slot,
                            "on_surface park (bar)",
                            next,
                            |w| w.on_surface_closed(&surface_name),
                        )
                    {
                        self.mark_slot_dirty(&bar_slot);
                    }
                }
                self.overlay_commands
                    .push_back(OverlayCommand::ParkSurface {
                        slot,
                        surface,
                        display,
                    });
            }
            Effect::UnmountSurface {
                slot,
                surface,
                display,
            } => {
                let surface_name = surface.as_str().to_owned();
                self.measured_surface_rects
                    .remove(&(slot.clone(), surface_name.clone()));
                if self
                    .open_wasm_surfaces
                    .remove(&(slot.clone(), surface_name.clone()))
                {
                    self.invoke_wasm_slot(now, &slot, "on_surface unmount", next, |w| {
                        w.on_surface_closed(&surface_name)
                    });
                    let bar_slot = SlotKey::new(slot.plugin.clone(), PluginKind::BarWidget);
                    if bar_slot != slot
                        && self.is_wasm_slot(&bar_slot)
                        && self.invoke_wasm_slot(
                            now,
                            &bar_slot,
                            "on_surface unmount (bar)",
                            next,
                            |w| w.on_surface_closed(&surface_name),
                        )
                    {
                        self.mark_slot_dirty(&bar_slot);
                    }
                }
                self.overlay_commands
                    .push_back(OverlayCommand::UnmountSurface {
                        slot,
                        surface,
                        display,
                    });
            }
            Effect::RegisterHotkey { slot, id, hotkey } => {
                self.overlay_commands
                    .push_back(OverlayCommand::RegisterHotkey { slot, id, hotkey });
            }
            Effect::UnregisterHotkey { slot, id } => {
                self.overlay_commands
                    .push_back(OverlayCommand::UnregisterHotkey { slot, id });
            }
            Effect::SyncMediaKeys { keys } => {
                self.overlay_commands
                    .push_back(OverlayCommand::SyncMediaKeys { keys });
            }
            Effect::DispatchHotkey { slot, id, hotkey } => {
                if let Some(loaded) = self.vms.get(&slot)
                    && let Some(vm) = loaded.runtime.as_script()
                {
                    let args = vec![Data::String(id), Data::String(hotkey.to_string())];
                    match vm.call_data("onHotkey", args) {
                        Ok(_) => {
                            if slot.kind != PluginKind::Service {
                                self.mark_slot_dirty(&slot);
                            }
                        }
                        Err(err) => eprintln!("gary: onHotkey ({slot}): {}", err.message),
                    }
                }
            }
            Effect::DispatchMediaKey {
                slot,
                key,
                down,
                repeat,
                modifiers,
            } => {
                let runtime = self.vms.get(&slot).map(|loaded| loaded.runtime.clone());
                match runtime {
                    Some(SlotRuntime::Script(vm)) => {
                        let arg = media_key_payload(key, down, repeat, modifiers);
                        match vm.call_data("onMediaKey", vec![arg]) {
                            Ok(_) => self.mark_slot_dirty(&slot),
                            Err(err) => eprintln!("gary: onMediaKey ({slot}): {}", err.message),
                        }
                    }
                    Some(SlotRuntime::Wasm(_))
                        if self.invoke_wasm_slot_bool(now, &slot, "on_media_key", next, |w| {
                            w.on_media_key(key, down, modifiers)
                        }) =>
                    {
                        self.mark_slot_dirty(&slot);
                    }
                    Some(SlotRuntime::Wasm(_)) | None => {}
                }
            }
            Effect::NotifyPluginDisabled { plugin, reason } => {
                self.push_toast(format!("Disabled {plugin}"), Some(reason), now, 5_000);
            }
            Effect::SetClickOutsideMonitor(_) | Effect::Log { .. } => {}
        }
    }

    pub(crate) fn handle_capability_command(
        &mut self,
        now: Instant,
        cmd: CapCommand,
        next: &mut VecDeque<Event>,
    ) {
        match cmd {
            CapCommand::ClaimMenuBarHide { owner } => {
                next.push_back(Event::ClaimMenuBarHide { owner });
            }
            CapCommand::ReleaseMenuBarHide { owner } => {
                next.push_back(Event::ReleaseMenuBarHide { owner });
            }
            CapCommand::ClaimDockReserve { owner, edge, size } => {
                next.push_back(Event::ClaimDockReserve { owner, edge, size });
            }
            CapCommand::ReleaseDockReserve { owner } => {
                next.push_back(Event::ReleaseDockReserve { owner });
            }
            CapCommand::DockSetAutohide { hidden, .. } => {
                if hidden {
                    if matches!(self.dock_autohide, DockAutohide::NotOwned) {
                        let prior = self.platform.get_dock_autohide();
                        if self.platform.set_dock_autohide(true) {
                            self.dock_autohide = DockAutohide::Owned { prior };
                        }
                    } else {
                        let _ok = self.platform.set_dock_autohide(true);
                    }
                } else {
                    let _ok = self.platform.set_dock_autohide(false);
                }
            }
            CapCommand::ShowToast {
                title,
                body,
                duration_ms,
                ..
            } => {
                self.push_toast(title, body, now, duration_ms);
            }
            CapCommand::SummonSurface { owner, address } => {
                self.handle_surface_request(
                    now,
                    &owner,
                    address,
                    owner.kind == PluginKind::BarWidget,
                    next,
                );
            }
            CapCommand::ToggleSurface { owner, address } => {
                self.handle_surface_request(now, &owner, address, true, next);
            }
            CapCommand::HideSurface { address, .. } => {
                next.push_back(Event::HideSurface { address });
            }
            CapCommand::RegisterHotkey { owner, id, hotkey } => {
                next.push_back(Event::RegisterPluginHotkey {
                    slot: owner,
                    id,
                    hotkey,
                });
            }
            CapCommand::UnregisterHotkey { owner, id } => {
                next.push_back(Event::UnregisterPluginHotkey { slot: owner, id });
            }
            CapCommand::SetHyperKey { owner, spec } => {
                self.hyperkey_seq = self.hyperkey_seq.saturating_add(1);
                self.hyperkey_holds.insert(owner, (self.hyperkey_seq, spec));
                self.sync_hyperkey_platform();
            }
            CapCommand::ReleaseHyperKey { owner } => {
                if self.hyperkey_holds.remove(&owner).is_some() {
                    self.sync_hyperkey_platform();
                }
            }
        }
    }

    pub(crate) fn active_hyperkey_spec(&self) -> Option<gary_types::HyperKeySpec> {
        self.hyperkey_holds
            .values()
            .max_by_key(|(seq, _)| *seq)
            .map(|(_, spec)| *spec)
    }

    pub(crate) fn sync_hyperkey_platform(&mut self) {
        let desired = self.active_hyperkey_spec();
        if self.hyperkey_state.applied() == Some(&desired) {
            return;
        }
        match self.platform.set_hyperkey(desired) {
            Ok(()) => {
                self.hyperkey_state = SyncState::InSync { applied: desired };
            }
            Err(err) => {
                let is_new = match &self.hyperkey_state {
                    SyncState::Failed { error, .. } => error != &err,
                    SyncState::InSync { .. } => true,
                };
                if is_new {
                    eprintln!("gary: hyperkey: {err}");
                }
                self.hyperkey_state = SyncState::Failed {
                    desired,
                    error: err,
                };
            }
        }
    }

    #[must_use]
    pub(crate) fn needs_hyperkey_retry(&self) -> bool {
        self.hyperkey_state.is_failed()
    }

    pub(crate) fn retry_hyperkey_if_needed(&mut self) {
        if self.needs_hyperkey_retry() {
            self.sync_hyperkey_platform();
        }
    }

    pub(crate) fn release_slot_input_holds(&mut self, slot: &SlotKey) {
        if self.hyperkey_holds.remove(slot).is_some() {
            self.sync_hyperkey_platform();
        }
    }

    /// Delivers a hardware media-key event from the native OS tap to all claiming plugin slots.
    pub fn handle_media_key_event(
        &mut self,
        now: Instant,
        wall: WallTime,
        ev: gary_types::MediaKeyEvent,
    ) -> bool {
        if self
            .shell
            .input_gates()
            .media_key_targets(ev.key)
            .is_empty()
        {
            return false;
        }
        self.dispatch(
            now,
            wall,
            Event::MediaKeyPressed {
                key: ev.key,
                down: ev.down,
                repeat: ev.is_repeat,
                modifiers: ev.modifiers,
            },
        );
        true
    }
}

fn topic_payload_same(a: &TopicPayload, b: &TopicPayload) -> bool {
    match (a, b) {
        (TopicPayload::Apps(x), TopicPayload::Apps(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Audio(x), TopicPayload::Audio(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Battery(x), TopicPayload::Battery(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Bluetooth(x), TopicPayload::Bluetooth(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Brightness(x), TopicPayload::Brightness(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Calendar(x), TopicPayload::Calendar(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Clipboard(x), TopicPayload::Clipboard(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Clock(x), TopicPayload::Clock(y)) => x == y,
        (TopicPayload::Dock(x), TopicPayload::Dock(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Focus(x), TopicPayload::Focus(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::NotificationsEmpty, TopicPayload::NotificationsEmpty) => true,
        (TopicPayload::NowPlaying(x), TopicPayload::NowPlaying(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Screen(x), TopicPayload::Screen(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Session(x), TopicPayload::Session(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::System(x), TopicPayload::System(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Tray(x), TopicPayload::Tray(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Wifi(x), TopicPayload::Wifi(y)) => Arc::ptr_eq(x, y),
        (TopicPayload::Json(x), TopicPayload::Json(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

fn media_key_payload(
    key: gary_types::MediaKey,
    down: bool,
    repeat: bool,
    modifiers: Modifiers,
) -> Data {
    let mut names = Vec::new();
    if modifiers.contains(Modifiers::SHIFT) {
        names.push(Data::String("shift".to_owned()));
    }
    if modifiers.contains(Modifiers::CTRL) {
        names.push(Data::String("control".to_owned()));
    }
    if modifiers.contains(Modifiers::ALT) {
        names.push(Data::String("option".to_owned()));
    }
    if modifiers.contains(Modifiers::CMD) {
        names.push(Data::String("command".to_owned()));
    }
    let mut map = BTreeMap::new();
    map.insert("key".to_owned(), Data::String(key.as_str().to_owned()));
    map.insert("down".to_owned(), Data::Bool(down));
    map.insert("repeat".to_owned(), Data::Bool(repeat));
    map.insert("modifiers".to_owned(), Data::List(names));
    Data::Map(map)
}
