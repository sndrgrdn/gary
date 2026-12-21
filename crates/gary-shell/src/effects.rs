//! Effect execution and media-key delivery for [`ShellDriver`].

use std::collections::VecDeque;
use std::time::Duration;

use gary_config::SystemRestoreFile;
use gary_core::{Effect, Event, TimerCommand};
use gary_plugin_sdk::{MediaKeyEvent, Surface, SurfaceEvent, TopicPayload};
use gary_types::{Instant, RestoreState, WallTime};

use crate::driver::{DockAutohide, ProcessPhase, ShellDriver};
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
                    self.remove_loaded_slot(now, &slot, false, next);
                }
            }
            Effect::DeliverTopic { slot, value, .. } => {
                match &value {
                    TopicPayload::Clock(snap) => {
                        self.last_clock = Some(snap.clone());
                    }
                    TopicPayload::NowPlaying(snap) => {
                        self.last_artwork_url = snap.artwork.clone();
                    }
                    _ => {}
                }
                let _ = self.invoke_native_slot(now, &slot, "topic", next, |rt| {
                    rt.dispatch(|s| s.dispatch_topic(value))
                });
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
                self.drain_plugin_logs();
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
                self.open_surfaces
                    .insert((slot.clone(), surface_name.clone()));
                if surface_name == Surface::Panel.as_str() {
                    self.mark_bar_dirty();
                }
                if let Some(surf) = Surface::parse(&surface_name) {
                    self.notify_surface_event(
                        now,
                        &slot,
                        SurfaceEvent::Opened(surf),
                        "on_surface open",
                        next,
                    );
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
                    .open_surfaces
                    .remove(&(slot.clone(), surface_name.clone()));
                if was_open && surface_name == Surface::Panel.as_str() {
                    self.mark_bar_dirty();
                }
                if was_open && let Some(surf) = Surface::parse(&surface_name) {
                    self.notify_surface_event(
                        now,
                        &slot,
                        SurfaceEvent::Closed(surf),
                        "on_surface park",
                        next,
                    );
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
                    .open_surfaces
                    .remove(&(slot.clone(), surface_name.clone()))
                {
                    if surface_name == Surface::Panel.as_str() {
                        self.mark_bar_dirty();
                    }
                    if let Some(surf) = Surface::parse(&surface_name) {
                        self.notify_surface_event(
                            now,
                            &slot,
                            SurfaceEvent::Closed(surf),
                            "on_surface unmount",
                            next,
                        );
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
            Effect::DispatchMediaKey {
                slot,
                key,
                down,
                repeat,
                modifiers,
            } => {
                let ev = MediaKeyEvent {
                    key,
                    down,
                    is_repeat: repeat,
                    modifiers,
                };
                let _ = self.invoke_native_slot(now, &slot, "on_media_key", next, |rt| {
                    rt.dispatch(|s| s.dispatch_media_key(ev))
                });
            }
            Effect::NotifyPluginDisabled { plugin, reason } => {
                self.push_toast(format!("Disabled {plugin}"), Some(reason), now, 5_000);
            }
            Effect::DispatchHotkey { .. }
            | Effect::SetClickOutsideMonitor(_)
            | Effect::Log { .. } => {}
        }
    }

    /// Delivers a hardware media-key event from the native OS tap to all claiming plugin slots.
    pub fn handle_media_key_event(
        &mut self,
        now: Instant,
        wall: WallTime,
        ev: MediaKeyEvent,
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
