//! Surface placement, bar anchoring, desktop click dismissal, and recent-toggle guards for
//! [`ShellDriver`].

use gary_core::Event;
use gary_types::{
    DisplayId, Instant, PluginId, PluginKind, Rect, SlotKey, SurfaceAddress, SurfaceLayer, WallTime,
};

use crate::driver::ShellDriver;
use crate::driver::state::BarDismiss;

const TOGGLE_GUARD_NS: u64 = 350_000_000;

impl ShellDriver {
    pub(crate) fn fit_surface_rect(
        &mut self,
        slot: &SlotKey,
        surface: &str,
        display_id: &DisplayId,
        fallback: Rect,
    ) -> Rect {
        let Some(loaded) = self.vms.get(slot) else {
            return fallback;
        };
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
            loaded.runtime.clone(),
            surface,
            self.theme_tokens,
            self.last_artwork_url.as_deref(),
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
                .get(&(slot.plugin.clone(), surface.to_owned()))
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
                let ideal_y = if slot.kind == PluginKind::Overlay {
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
        owner: &SlotKey,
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
        let target_is_overlay = self.shell.catalog().get(&address.plugin).is_some_and(|m| {
            m.kinds.contains(&PluginKind::Overlay) && !m.kinds.contains(&PluginKind::Menu)
        });
        if !target_is_overlay {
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
        let anchor_key = (address.plugin.clone(), address.surface.as_str().to_owned());
        let origin = if owner.kind == PluginKind::BarWidget {
            let rect = self.bar_widget_anchor_rect(&owner.plugin);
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
            focusable: !target_is_overlay,
        });
    }

    /// Returns true if `address` currently has a mounted surface on any display.
    #[must_use]
    pub(crate) fn is_surface_mounted(&self, address: &SurfaceAddress) -> bool {
        self.shell.surfaces().mounts().iter().any(|(key, state)| {
            key.slot.plugin == address.plugin
                && key.surface == address.surface
                && matches!(state, gary_core::MountState::Mounted { .. })
        })
    }

    /// Returns currently mounted `Menu` surface addresses (plugin + surface name).
    #[must_use]
    pub(crate) fn mounted_menu_addresses(&self) -> Vec<(PluginId, String)> {
        self.shell
            .surfaces()
            .mounts()
            .iter()
            .filter(|(key, state)| {
                matches!(key.slot.kind, PluginKind::Menu | PluginKind::Panel)
                    && matches!(state, gary_core::MountState::Mounted { .. })
            })
            .map(|(key, _)| (key.slot.plugin.clone(), key.surface.as_str().to_owned()))
            .collect()
    }

    /// Returns true when `address` was dismissed by a click inside the bar band within 350 ms,
    /// preventing the bar widget's `onPress` from immediately re-opening a menu it just closed.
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

    /// Handles a global/local desktop mouse-down at top-down logical point `(x, y)`.
    /// Dismisses open menus when the click lands outside every open surface, and remembers
    /// bar-band dismissals so clicking an active icon toggles cleanly instead of re-opening.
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
                .get(&(key.slot.clone(), key.surface.as_str().to_owned()))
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
                addresses: open_menus.clone(),
            };
        } else {
            self.bar_dismiss = BarDismiss::Idle;
        }
        self.dismiss_open_surfaces(now, wall, &open_menus);
        true
    }

    pub(crate) fn dismiss_open_surfaces(
        &mut self,
        now: Instant,
        wall: WallTime,
        open_menus: &[(PluginId, String)],
    ) {
        self.dispatch(now, wall, Event::ClickOutside);
        // `gary-core::SurfaceManager::on_click_outside` only parks `PluginKind::Menu`;
        // explicitly hide mounted `PluginKind::Panel` popovers emitted by `gary-plugin-sdk`.
        for (plugin, surf_name) in open_menus {
            if let Ok(surface) = gary_types::SurfaceName::parse(surf_name) {
                let address = SurfaceAddress::new(plugin.clone(), surface);
                if self.is_surface_mounted(&address) {
                    self.dispatch(now, wall, Event::HideSurface { address });
                }
            }
        }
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
