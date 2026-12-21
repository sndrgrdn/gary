//! Effect execution and media-key delivery for [`ShellDriver`].

use std::collections::VecDeque;
use std::time::Duration;

use gary_core::{Effect, Event, TimerCommand};
use gary_plugin_sdk::{MediaKeyEvent, Surface, SurfaceEvent, TopicPayload};
use gary_types::{CapabilityName, Instant, Topic, WallTime};

use crate::driver::{ProcessPhase, ShellDriver};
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
            Effect::RestoreAppFocus(pid) => {
                let _ok = self.platform.restore_app_focus(pid);
            }
            Effect::DeliverTopic { plugin, value, .. } => {
                match &value {
                    TopicPayload::NowPlaying(snap) => {
                        self.last_artwork_url = snap.artwork.clone();
                    }
                    TopicPayload::Clock(snap) => {
                        self.last_clock = Some(snap.clone());
                    }
                    _ => {}
                }
                self.invoke_native_plugin(now, &plugin, "topic", next, |rt| {
                    rt.dispatch(|s| s.dispatch_topic(value))
                });
            }
            Effect::IpcReply { response, .. } => {
                self.last_ipc_reply = Some(response);
            }
            Effect::Exit(code) => {
                self.process_phase = ProcessPhase::Exiting(code);
                self.wm_bridge = None;
                self.weather_bridge = None;
                self.sync_active_plugins(now, next);
                self.drain_plugin_logs();
            }
            Effect::StartTopicFeed(topic) => {
                let is_wm =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Wm);
                let is_weather =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Weather);
                self.feeds.start(topic, now);
                if is_wm && self.drives_system && self.wm_bridge.is_none() {
                    self.wm_bridge = Some(crate::wm_bridge::WmBridge::start(
                        self.paths.wm_socket(),
                        std::sync::Arc::clone(&self.ui_wake),
                    ));
                }
                if is_weather {
                    self.sync_weather_bridge();
                }
            }
            Effect::StopTopicFeed(topic) => {
                let is_wm =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Wm);
                let is_weather =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Weather);
                self.feeds.stop(&topic);
                if is_wm {
                    self.wm_bridge = None;
                    self.last_wm = None;
                }
                if is_weather {
                    self.weather_bridge = None;
                    self.last_weather = None;
                }
            }
            Effect::SampleWallpaperBand { display } => {
                if let Some(average) = self.platform.sample_wallpaper_band(&display) {
                    next.push_back(Event::WallpaperBandSampled { display, average });
                }
            }
            Effect::SetBarContrastForeground { .. } => {
                self.mark_bar_dirty();
            }
            Effect::SyncBuiltinBar {
                enabled,
                displays,
                background,
            } => {
                let height_bits = self.shell.bar().height().to_bits();
                let next_sig = (enabled, displays.clone(), background, height_bits);
                if self.bar_sync.as_ref() != Some(&next_sig) {
                    self.bar_sync = Some(next_sig);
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
                plugin,
                surface,
                display,
                layer,
                focusable,
                rect,
            } => {
                let surface_name = surface.as_str().to_owned();
                self.open_surfaces
                    .insert((plugin.clone(), surface_name.clone()));
                if surface_name == Surface::Panel.as_str() {
                    self.mark_bar_dirty();
                }
                if let Some(surf) = Surface::parse(&surface_name) {
                    self.notify_surface_event(
                        now,
                        &plugin,
                        SurfaceEvent::Opened(surf),
                        "on_surface open",
                        next,
                    );
                }
                let effective_rect =
                    self.fit_surface_rect(&plugin, surface.as_str(), &display, rect);
                self.measured_surface_rects
                    .insert((plugin.clone(), surface_name), effective_rect);
                self.dirty.dirty_surfaces.insert(plugin.clone());
                self.overlay_commands
                    .push_back(OverlayCommand::MountSurface {
                        plugin,
                        surface,
                        display,
                        layer,
                        focusable,
                        rect: effective_rect,
                    });
            }
            Effect::ParkSurface {
                plugin,
                surface,
                display,
            } => {
                let surface_name = surface.as_str().to_owned();
                let was_open = self
                    .open_surfaces
                    .remove(&(plugin.clone(), surface_name.clone()));
                if was_open && surface_name == Surface::Panel.as_str() {
                    self.mark_bar_dirty();
                }
                if was_open && let Some(surf) = Surface::parse(&surface_name) {
                    self.notify_surface_event(
                        now,
                        &plugin,
                        SurfaceEvent::Closed(surf),
                        "on_surface park",
                        next,
                    );
                }
                self.overlay_commands
                    .push_back(OverlayCommand::ParkSurface {
                        plugin,
                        surface,
                        display,
                    });
            }
            Effect::UnmountSurface {
                plugin,
                surface,
                display,
            } => {
                let surface_name = surface.as_str().to_owned();
                self.measured_surface_rects
                    .remove(&(plugin.clone(), surface_name.clone()));
                if self
                    .open_surfaces
                    .remove(&(plugin.clone(), surface_name.clone()))
                {
                    if surface_name == Surface::Panel.as_str() {
                        self.mark_bar_dirty();
                    }
                    if let Some(surf) = Surface::parse(&surface_name) {
                        self.notify_surface_event(
                            now,
                            &plugin,
                            SurfaceEvent::Closed(surf),
                            "on_surface unmount",
                            next,
                        );
                    }
                }
                self.overlay_commands
                    .push_back(OverlayCommand::UnmountSurface {
                        plugin,
                        surface,
                        display,
                    });
            }
            Effect::SyncMediaKeys { keys } => {
                self.overlay_commands
                    .push_back(OverlayCommand::SyncMediaKeys { keys });
            }
            Effect::DispatchMediaKey {
                plugin,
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
                self.invoke_native_plugin(now, &plugin, "on_media_key", next, |rt| {
                    rt.dispatch(|s| s.dispatch_media_key(ev))
                });
            }
        }
    }

    /// Pushes a transient host toast notification.
    pub fn show_toast(
        &mut self,
        title: String,
        body: Option<String>,
        now: Instant,
        duration_ms: u64,
    ) {
        self.push_toast(title, body, now, duration_ms);
    }

    /// Delivers a hardware media-key event from the native OS tap to all claiming plugins.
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
