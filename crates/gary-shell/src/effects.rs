//! Effect execution and media-key delivery for [`ShellDriver`].

use std::collections::{BTreeSet, VecDeque};

use gary_core::{Effect, Event, TimerCommand};
use gary_plugin_sdk::{MediaKeyEvent, Surface, SurfaceEvent, TopicPayload};
use gary_types::{CapabilityName, DisplayId, Instant, PluginId, Topic, WallTime};

use crate::driver::{ProcessPhase, ShellDriver};
use crate::ipc::OverlayCommand;

fn panel_capability(plugin: &PluginId) -> Option<CapabilityName> {
    match plugin.as_str() {
        "gary.agents" => Some(CapabilityName::Agents),
        "gary.clock" => Some(CapabilityName::Calendar),
        "gary.monitor" => Some(CapabilityName::Brightness),
        "gary.network" => Some(CapabilityName::WiFi),
        "gary.bluetooth" => Some(CapabilityName::Bluetooth),
        "gary.now-playing" => Some(CapabilityName::NowPlaying),
        _ => None,
    }
}

impl ShellDriver {
    pub(crate) fn mounted_panel_capabilities(&self) -> BTreeSet<CapabilityName> {
        self.shell
            .surfaces()
            .mounts()
            .iter()
            .filter(|(k, st)| {
                k.surface.as_str() == Surface::Panel.as_str()
                    && matches!(st, gary_core::MountState::Mounted { .. })
            })
            .filter_map(|(k, _)| panel_capability(&k.plugin))
            .collect()
    }

    pub(crate) fn reconcile_panel_capabilities(&mut self, now: Instant) {
        let desired = self.mounted_panel_capabilities();
        if desired == self.applied_panel_caps {
            return;
        }
        let closed: Vec<CapabilityName> = self
            .applied_panel_caps
            .difference(&desired)
            .copied()
            .collect();
        let opened: Vec<CapabilityName> = desired
            .difference(&self.applied_panel_caps)
            .copied()
            .collect();
        for cap in closed {
            self.platform.set_panel_open(cap, false);
            if cap == CapabilityName::NowPlaying {
                self.feeds.set_now_playing_panel_open(false, now);
            }
        }
        for cap in opened {
            self.platform.set_panel_open(cap, true);
            if cap == CapabilityName::NowPlaying {
                self.feeds.set_now_playing_panel_open(true, now);
            }
        }
        self.applied_panel_caps = desired;
        self.mark_bar_dirty();
    }

    pub(crate) fn execute_effect(
        &mut self,
        now: Instant,
        effect: Effect,
        prev_mounted: &BTreeSet<(PluginId, String, DisplayId)>,
        next: &mut VecDeque<Event>,
    ) {
        match effect {
            Effect::Timer(TimerCommand::Arm { id, after }) => {
                self.armed_timers.insert(id, now.saturating_add(after));
            }
            Effect::Timer(TimerCommand::Cancel(id)) => {
                self.armed_timers.remove(&id);
            }
            Effect::DeliverTopic { plugin, value, .. } => {
                match &value {
                    TopicPayload::NowPlaying(snap) => {
                        Self::update_now_playing_artwork(
                            &mut self.last_artwork_url,
                            &self.artwork_cache,
                            snap,
                        );
                    }
                    TopicPayload::Clock(snap) => {
                        self.last_clock = Some(snap.clone());
                    }
                    _ => {}
                }
                self.invoke_native_plugin(now, &plugin, "topic", next, |s| s.dispatch_topic(value));
            }
            Effect::IpcReply { response, .. } => {
                self.last_ipc_reply = Some(response);
            }
            Effect::Exit(code) => {
                self.process_phase = ProcessPhase::Exiting(code);
                self.wm_bridge = None;
                self.weather_bridge = None;
                self.agents_bridge = None;
                self.sync_active_plugins(now, next);
                self.drain_plugin_logs();
            }
            Effect::StartTopicFeed(topic) => {
                let is_wm =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Wm);
                let is_weather =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Weather);
                let is_agents =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Agents);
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
                if is_agents && self.drives_system && self.agents_bridge.is_none() {
                    self.agents_bridge = Some(crate::agents_bridge::AgentsBridge::start(
                        self.paths.config_dir.join("agents.json"),
                        std::sync::Arc::clone(&self.ui_wake),
                    ));
                }
            }
            Effect::StopTopicFeed(topic) => {
                let is_wm =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Wm);
                let is_weather =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Weather);
                let is_agents =
                    matches!(&topic, Topic::Capability(tc) if tc.get() == CapabilityName::Agents);
                self.feeds.stop(&topic);
                if is_wm {
                    self.wm_bridge = None;
                    self.last_wm = None;
                }
                if is_weather {
                    self.weather_bridge = None;
                    self.last_weather = None;
                }
                if is_agents {
                    self.agents_bridge = None;
                    self.last_agents = None;
                }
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
                if surface_name == Surface::Panel.as_str() {
                    self.mark_bar_dirty();
                    if let Some(cap) = panel_capability(&plugin) {
                        if cap == CapabilityName::Agents
                            && let Some(bridge) = self.agents_bridge.as_ref()
                        {
                            bridge.request_refresh(false);
                        }
                        if self.drives_system {
                            self.refresh_topic_now(now, cap, next);
                        }
                    }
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
                self.measured_surface_rects.insert(
                    (plugin.clone(), surface_name, display.clone()),
                    effective_rect,
                );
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
                self.measured_surface_rects.remove(&(
                    plugin.clone(),
                    surface_name.clone(),
                    display.clone(),
                ));
                if surface_name == Surface::Panel.as_str() {
                    self.mark_bar_dirty();
                }
                if let Some(surf) = Surface::parse(&surface_name) {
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
                let key = (plugin.clone(), surface_name.clone(), display.clone());
                self.measured_surface_rects.remove(&key);
                if prev_mounted.contains(&key) {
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
                self.invoke_native_plugin(now, &plugin, "on_media_key", next, |s| {
                    s.dispatch_media_key(ev)
                });
            }
        }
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
