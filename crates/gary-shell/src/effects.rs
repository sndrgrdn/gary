//! Effect execution, plugin VM lifecycle, and capability command dispatch for [`ShellDriver`].

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use gary_caps::CapCommand;
use gary_config::SystemRestoreFile;
use gary_core::{Effect, Event, TimerCommand, VmId};
use gary_script::{CapabilityBinder, HostBinder, PluginVm, PluginVmConfig, precompile_sources};
use gary_types::{Instant, RestoreState, SlotKey, SurfaceLayer};
use rune_psychoscript::{Data, Sources};

use crate::disk::cached_builtin_sources;
use crate::driver::{LoadedVm, ShellDriver};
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
        preconverted_topic: Option<&(gary_types::Topic, Arc<Data>)>,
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
            } => self.start_vm(slot, vm, &entry_point, next),
            Effect::StopVm { slot, vm } => {
                if self.vms.get(&slot).is_some_and(|l| l.vm_id == vm) {
                    self.vms.remove(&slot);
                    self.release_slot_input_holds(&slot);
                    self.mark_slot_dirty(&slot);
                }
            }
            Effect::DeliverTopic { slot, topic, value } => {
                let data = match preconverted_topic {
                    Some((t, d)) if t == &topic => Arc::clone(d),
                    _ => {
                        let d = Arc::new(Data::from_json(&value));
                        self.bridge.set_latest_topic(topic.clone(), Arc::clone(&d));
                        d
                    }
                };
                if let Some(loaded) = self.vms.get(&slot)
                    && loaded.vm.deliver_topic_data(&topic, &data)
                {
                    self.mark_slot_dirty(&slot);
                }
            }
            Effect::ApplyMenuBarHidden(hidden) => {
                let _ok = self.platform.set_menubar_hidden(hidden);
            }
            Effect::ApplyDockReserve(reserve) => {
                if reserve.is_some() {
                    if self.dock_autohide_prior.is_none() {
                        self.dock_autohide_prior = self.platform.get_dock_autohide();
                    }
                    let _ok = self.platform.set_dock_reserve(reserve);
                } else {
                    let _ok = self.platform.set_dock_reserve(None);
                    if let Some(prior) = self.dock_autohide_prior.take() {
                        let _restored = self.platform.set_dock_autohide(prior);
                    }
                }
            }
            Effect::PersistSystemRestore(active) => {
                let path = self.paths.system_restore_file();
                if active {
                    if self.dock_autohide_prior.is_none() {
                        self.dock_autohide_prior = self.platform.get_dock_autohide();
                    }
                    let state = RestoreState {
                        pid: self.own_pid.get(),
                        menubar_hidden: self.shell.claims().menubar_hidden(),
                        dock_autohide_prior: self.dock_autohide_prior,
                    };
                    let _ignored = SystemRestoreFile::write(&path, &state);
                } else {
                    self.dock_autohide_prior = None;
                    let _ignored = SystemRestoreFile::clear(&path);
                }
            }
            Effect::IpcReply { response, .. } => {
                self.last_ipc_reply = Some(response);
            }
            Effect::Exit(code) => {
                self.exited = Some(code);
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
            Effect::SetBarContrastForeground { display, color } => {
                match color {
                    Some(c) => {
                        self.bar_contrast_fg.insert(display, c);
                    }
                    None => {
                        self.bar_contrast_fg.remove(&display);
                    }
                }
                self.dirty.bar_dirty = true;
            }
            Effect::RestoreAppFocus(pid) => {
                let _ok = self.platform.restore_app_focus(pid);
            }
            Effect::SyncBuiltinBar {
                enabled,
                displays,
                background,
            } => {
                self.dirty.bar_dirty = true;
                self.overlay_commands
                    .push_back(OverlayCommand::SyncBuiltinBar {
                        enabled,
                        displays,
                        background,
                    });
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
                self.dirty.dirty_surfaces.insert(slot.clone());
                self.overlay_commands
                    .push_back(OverlayCommand::MountSurface {
                        slot,
                        surface,
                        display,
                        layer,
                        focusable,
                        rect,
                    });
            }
            Effect::ParkSurface {
                slot,
                surface,
                display,
            } => {
                if let Some(loaded) = self.vms.get(&slot) {
                    loaded.vm.trim_idle();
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
                self.overlay_commands
                    .push_back(OverlayCommand::UnmountSurface {
                        slot,
                        surface,
                        display,
                    });
            }
            Effect::NotifyPluginDisabled { plugin, reason } => {
                self.push_toast(format!("Disabled {plugin}"), Some(reason), now, 5_000);
            }
            Effect::DispatchHotkey { slot, hotkey } => {
                if let Some(loaded) = self.vms.get(&slot) {
                    let arg = serde_json::Value::String(hotkey.to_string());
                    let _ignored = loaded.vm.call_json("onHotkey", &[arg]);
                }
            }
            Effect::SetClickOutsideMonitor(_)
            | Effect::DispatchMediaKey { .. }
            | Effect::Log { .. } => {}
        }
    }

    fn start_vm(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        entry_point: &str,
        next: &mut VecDeque<Event>,
    ) {
        let Some(manifest) = self.shell.catalog().get(&slot.plugin).cloned() else {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: "manifest missing".to_owned(),
            });
            return;
        };

        let sources = if let Some(cached) = cached_builtin_sources(&slot.plugin) {
            cached
        } else if let Some(bp) = self.builtin_sources.get(&slot.plugin) {
            match precompile_sources(bp.entry_file, &[(bp.entry_file, bp.source)]) {
                Ok(s) => s,
                Err(e) => {
                    next.push_back(Event::VmFailed {
                        slot,
                        vm: vm_id,
                        reason: e.message,
                    });
                    return;
                }
            }
        } else if let Some(root) = self.plugin_roots.get(&slot.plugin) {
            match Sources::from_dir(root) {
                Ok(s) => s.entry(entry_point),
                Err(e) => {
                    next.push_back(Event::VmFailed {
                        slot,
                        vm: vm_id,
                        reason: e.to_string(),
                    });
                    return;
                }
            }
        } else {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: "plugin source directory not found".to_owned(),
            });
            return;
        };

        // Fast-path keep-last-good in-place reload when this slot already has a live VM:
        // preserves saveHotState/loadHotState and avoids allocating a fresh Script runtime.
        if let Some(existing) = self.vms.get_mut(&slot) {
            match existing.vm.reload(sources) {
                Ok(_outcome) => {
                    existing.vm_id = vm_id;
                    existing.vm.trim_idle();
                    self.mark_slot_dirty(&slot);
                    next.push_back(Event::VmLoaded { slot, vm: vm_id });
                }
                Err(err) => {
                    next.push_back(Event::VmFailed {
                        slot,
                        vm: vm_id,
                        reason: err.message,
                    });
                }
            }
            return;
        }

        let allowed_uses = manifest.uses.get(&slot.kind).cloned().unwrap_or_default();
        let subscribed_topics = manifest
            .subscribes
            .get(&slot.kind)
            .cloned()
            .unwrap_or_default();
        let caps_dyn: Arc<dyn CapabilityBinder> =
            Arc::clone(&self.capabilities) as Arc<dyn CapabilityBinder>;
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses,
            subscribed_topics,
            bridge: Arc::clone(&self.bridge),
            capabilities: Some(caps_dyn),
        };

        let vm = PluginVm::start(
            slot.clone(),
            sources,
            binder,
            Some(Arc::clone(&self.symbols)),
            PluginVmConfig::default(),
        );
        if let Some(err) = vm.error() {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: err.message,
            });
            return;
        }
        self.vms.insert(slot.clone(), LoadedVm { vm_id, vm });
        self.mark_slot_dirty(&slot);
        next.push_back(Event::VmLoaded { slot, vm: vm_id });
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
            CapCommand::ShowToast {
                title,
                body,
                duration_ms,
                ..
            } => {
                self.push_toast(title, body, now, duration_ms);
            }
            CapCommand::SummonSurface { address, .. } => {
                next.push_back(Event::ShowSurface {
                    address,
                    origin: None,
                    layer: SurfaceLayer::Overlay,
                    focusable: true,
                });
            }
            CapCommand::HideSurface { address, .. } => {
                next.push_back(Event::HideSurface { address });
            }
            CapCommand::RegisterHotkey { owner, id, hotkey } => {
                self.plugin_hotkeys
                    .insert((owner.clone(), id.clone()), hotkey);
                self.overlay_commands
                    .push_back(OverlayCommand::RegisterHotkey {
                        slot: owner,
                        id,
                        hotkey,
                    });
            }
            CapCommand::UnregisterHotkey { owner, id } => {
                if self
                    .plugin_hotkeys
                    .remove(&(owner.clone(), id.clone()))
                    .is_some()
                {
                    self.overlay_commands
                        .push_back(OverlayCommand::UnregisterHotkey { slot: owner, id });
                }
            }
            CapCommand::SetHyperKey { owner, spec } => {
                self.hyperkey_holds.insert(owner, spec);
                let _ignored = self.platform.set_hyperkey(Some(spec));
            }
            CapCommand::ReleaseHyperKey { owner } => {
                if self.hyperkey_holds.remove(&owner).is_some() {
                    let active = self.hyperkey_holds.values().last().copied();
                    let _ignored = self.platform.set_hyperkey(active);
                }
            }
        }
    }

    pub(crate) fn release_slot_input_holds(&mut self, slot: &SlotKey) {
        if self.hyperkey_holds.remove(slot).is_some() {
            let active = self.hyperkey_holds.values().last().copied();
            let _ignored = self.platform.set_hyperkey(active);
        }
        let ids: Vec<String> = self
            .plugin_hotkeys
            .keys()
            .filter(|(s, _)| s == slot)
            .map(|(_, id)| id.clone())
            .collect();
        for id in ids {
            self.plugin_hotkeys.remove(&(slot.clone(), id.clone()));
            self.overlay_commands
                .push_back(OverlayCommand::UnregisterHotkey {
                    slot: slot.clone(),
                    id,
                });
        }
    }
}
