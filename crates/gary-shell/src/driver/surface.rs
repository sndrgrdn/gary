//! Surface placement, bar anchoring, desktop click dismissal, and recent-toggle guards for
//! [`ShellDriver`].

use gary_core::Event;
use gary_types::{DisplayId, Instant, PluginId, Rect, SurfaceAddress, SurfaceLayer, WallTime};

use crate::driver::ShellDriver;
use crate::driver::state::BarDismiss;

const TOGGLE_GUARD_NS: u64 = 350_000_000;

impl ShellDriver {
    /// Measures and positions a plugin surface on `display_id` without depending on hover state.
    pub fn fit_surface_rect(
        &mut self,
        plugin: &PluginId,
        surface: &str,
        display_id: &DisplayId,
        fallback: Rect,
    ) -> Rect {
        let Some(runtime) = self.plugins.get(plugin).cloned() else {
            return fallback;
        };
        let is_osd = self.shell.catalog().get(plugin).is_some_and(|m| m.is_osd);
        let disp = self
            .shell
            .surfaces()
            .displays()
            .iter()
            .find(|d| &d.id == display_id);
        let max_w = disp
            .map(|d| (d.frame.size.width - 32.0).max(160.0) as f32)
            .unwrap_or(960.0);
        let max_h = disp
            .map(|d| (d.frame.size.height - d.band - 32.0).max(100.0) as f32)
            .unwrap_or(800.0);
        let Some((mw, mh)) = self.headless.measure_surface_size(
            runtime,
            surface,
            self.theme_tokens,
            None,
            (max_w, max_h),
        ) else {
            return fallback;
        };
        let w = f64::from(mw);
        let h = f64::from(mh);
        if let Some(d) = disp {
            let bar_h = f64::from(self.bar_height_for(d));
            let anchor = self
                .surface_anchors
                .get(&(plugin.clone(), surface.to_owned()))
                .copied();
            let (x, y) = if let Some(anchor_rect) = anchor {
                let min_x = d.frame.origin.x - 6.0;
                let max_x = (d.frame.origin.x + d.frame.size.width - w + 6.0).max(min_x);
                let ideal_x = anchor_rect.origin.x + (anchor_rect.size.width - w) * 0.5;
                let clamped_x = ideal_x.clamp(min_x, max_x);
                let ideal_y = d.frame.origin.y + bar_h - 6.0;
                let max_y = (d.frame.origin.y + d.frame.size.height - h).max(d.frame.origin.y);
                (clamped_x, ideal_y.clamp(d.frame.origin.y, max_y))
            } else {
                let centered_x = (d.frame.origin.x + ((d.frame.size.width - w) * 0.5).max(0.0))
                    .clamp(
                        d.frame.origin.x,
                        (d.frame.origin.x + d.frame.size.width - w).max(d.frame.origin.x),
                    );
                let ideal_y = if is_osd {
                    d.frame.origin.y + d.frame.size.height - h - 64.0
                } else {
                    d.frame.origin.y + (d.frame.size.height * 0.20).max(bar_h + 48.0)
                };
                let min_y = d.frame.origin.y + bar_h;
                let max_y = (d.frame.origin.y + d.frame.size.height - h).max(min_y);
                (centered_x, ideal_y.clamp(min_y, max_y))
            };
            Rect::new(x, y, w, h)
        } else {
            Rect::new(fallback.origin.x, fallback.origin.y, w, h)
        }
    }

    pub(crate) fn handle_surface_request(
        &mut self,
        now: Instant,
        owner: &PluginId,
        address: SurfaceAddress,
        allow_toggle: bool,
        next: &mut std::collections::VecDeque<Event>,
    ) {
        if allow_toggle && self.consume_recent_bar_dismiss(&address, now) {
            return;
        }
        if allow_toggle && self.is_surface_mounted(&address) {
            next.push_back(Event::HideSurface { address });
            return;
        }
        let target_is_osd = self
            .shell
            .catalog()
            .get(&address.plugin)
            .is_some_and(|m| m.is_osd);
        if !target_is_osd {
            for (plugin, surf_name) in self.mounted_menu_addresses() {
                if (plugin != address.plugin || surf_name != address.surface.as_str())
                    && let Ok(other_surf) = gary_types::SurfaceName::parse(&surf_name)
                {
                    next.push_back(Event::HideSurface {
                        address: SurfaceAddress::new(plugin, other_surf),
                    });
                }
            }
        }
        let has_bar_item = self
            .shell
            .catalog()
            .get(owner)
            .is_some_and(|m| m.has_bar_item);
        let anchor_key = (address.plugin.clone(), address.surface.as_str().to_owned());
        let origin = if has_bar_item {
            let rect = self.bar_widget_anchor_rect(owner);
            if let Some(r) = rect {
                self.surface_anchors.insert(anchor_key, r);
            } else {
                self.surface_anchors.remove(&anchor_key);
            }
            rect
        } else {
            self.surface_anchors.remove(&anchor_key);
            None
        };
        next.push_back(Event::ShowSurface {
            address,
            origin,
            layer: SurfaceLayer::Overlay,
            focusable: !target_is_osd,
        });
    }

    /// Returns true if `address` currently has a mounted surface on any display.
    #[must_use]
    pub(crate) fn is_surface_mounted(&self, address: &SurfaceAddress) -> bool {
        self.shell.surfaces().mounts().iter().any(|(key, state)| {
            key.plugin == address.plugin
                && key.surface == address.surface
                && matches!(state, gary_core::MountState::Mounted { .. })
        })
    }

    /// Returns currently mounted focusable panel surface addresses.
    #[must_use]
    pub(crate) fn mounted_menu_addresses(&self) -> Vec<(PluginId, String)> {
        self.shell
            .surfaces()
            .mounts()
            .iter()
            .filter(|(_, state)| {
                matches!(
                    state,
                    gary_core::MountState::Mounted {
                        focusable: true,
                        ..
                    }
                )
            })
            .map(|(key, _)| (key.plugin.clone(), key.surface.as_str().to_owned()))
            .collect()
    }

    /// Returns true when `address` was dismissed by a click inside the bar band within 350 ms.
    pub(crate) fn consume_recent_bar_dismiss(
        &mut self,
        address: &SurfaceAddress,
        now: Instant,
    ) -> bool {
        let BarDismiss::Armed { at, addresses } = &self.bar_dismiss else {
            return false;
        };
        let elapsed = now.as_nanos().saturating_sub(at.as_nanos());
        if elapsed > TOGGLE_GUARD_NS {
            self.bar_dismiss = BarDismiss::Idle;
            return false;
        }
        let target = (address.plugin.clone(), address.surface.as_str().to_owned());
        if addresses.contains(&target) {
            self.bar_dismiss = BarDismiss::Idle;
            return true;
        }
        false
    }

    /// Handles a desktop mouse-down at top-down logical point `(x, y)`.
    pub fn handle_desktop_click(&mut self, now: Instant, wall: WallTime, x: f64, y: f64) -> bool {
        let open_menus = self.mounted_menu_addresses();
        if open_menus.is_empty() {
            return false;
        }
        let inside_any_surface = self.shell.surfaces().mounts().iter().any(|(key, state)| {
            let gary_core::MountState::Mounted { rect, .. } = state else {
                return false;
            };
            let effective = self
                .measured_surface_rects
                .get(&(
                    key.plugin.clone(),
                    key.surface.as_str().to_owned(),
                    key.display.clone(),
                ))
                .copied()
                .unwrap_or(*rect);
            x >= effective.min_x()
                && x <= effective.max_x()
                && y >= effective.min_y()
                && y <= effective.max_y()
        });
        if inside_any_surface {
            return false;
        }
        let in_bar_band = self.shell.surfaces().displays().iter().any(|d| {
            let bar_h = f64::from(self.bar_height_for(d));
            x >= d.frame.min_x()
                && x <= d.frame.max_x()
                && y >= d.frame.min_y()
                && y <= d.frame.min_y() + bar_h
        });
        if in_bar_band {
            self.bar_dismiss = BarDismiss::Armed {
                at: now,
                addresses: open_menus,
            };
        } else {
            self.bar_dismiss = BarDismiss::Idle;
        }
        self.dismiss_open_surfaces(now, wall);
        true
    }

    pub(crate) fn dismiss_open_surfaces(&mut self, now: Instant, wall: WallTime) {
        self.dispatch(now, wall, Event::ClickOutside);
    }

    /// Computes (and caches per display) the global top-down bounding rect of a bar widget on the
    /// focused display using Rune's exact bar layout so menus anchor directly below their icon.
    pub(crate) fn bar_widget_anchor_rect(&mut self, plugin: &PluginId) -> Option<Rect> {
        let displays = self.shell.surfaces().displays();
        let focused = self.shell.surfaces().focused_display();
        let disp_idx = focused
            .and_then(|id| displays.iter().position(|d| &d.id == id))
            .unwrap_or(0);
        let display = displays.get(disp_idx)?.clone();
        if let Some(cached) = self
            .bar_anchor_cache
            .get(&(display.id.clone(), plugin.clone()))
        {
            return Some(*cached);
        }
        let snap = self.bar_snapshot(disp_idx)?;
        for (key, elem_rect) in self.headless.measure_bar_widget_rects(snap) {
            if let Some(pid_raw) = crate::bar_layout::parse_bar_widget_key(&key)
                && let Ok(pid) = PluginId::parse(pid_raw)
            {
                let rect = Rect::new(
                    display.frame.origin.x + f64::from(elem_rect[0]),
                    display.frame.origin.y + f64::from(elem_rect[1]),
                    f64::from(elem_rect[2]).max(1.0),
                    f64::from(elem_rect[3]).max(1.0),
                );
                self.bar_anchor_cache
                    .insert((display.id.clone(), pid), rect);
            }
        }
        self.bar_anchor_cache
            .get(&(display.id, plugin.clone()))
            .copied()
    }
}
