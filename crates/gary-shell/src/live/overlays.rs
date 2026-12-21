//! Overlay, bar, toast, hotkey, and media-key command execution for the live Rune shell.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gary_types::{BarBackground, DisplayId, MediaKeyEvent, PluginKind, Rect, SurfaceLayer};
use rune::{
    Align, KeyPolicy, OverlayInput, OverlayOptions, OverlayPlacement, OverlaySpec, ScreenEdge,
    WindowBackdrop,
};

use crate::driver::{DirtyOverlays, OverlayCommand, SyncState};
use crate::scheduler::hotkey_to_rune_shortcut;

use super::{
    BackgroundSignal, BarOverlay, BarOverlayState, BuiltinBar, LiveAppState, SurfaceOverlay,
    SurfaceOverlayKey, SurfaceOverlayState, bar_view, display_target_for, on_surface_key,
    on_surface_outside_press, surface_view,
};

pub(super) fn apply_overlay_command(state: &mut LiveAppState, cmd: OverlayCommand) {
    let Some(app_h) = state.app_handle.get().cloned() else {
        return;
    };
    match cmd {
        OverlayCommand::SyncBuiltinBar {
            enabled,
            displays,
            background,
        } => {
            if !enabled {
                let previous = std::mem::replace(&mut state.builtin_bar, BuiltinBar::Disabled);
                if let BuiltinBar::Enabled { overlays } = previous {
                    for overlay in overlays.into_values() {
                        overlay.handle.close();
                    }
                }
                return;
            }
            let (default_height, notch_level, display_sizes): (
                f32,
                isize,
                BTreeMap<DisplayId, (f32, f32)>,
            ) = {
                let drv = state.driver.borrow();
                let h = drv.shell().theme().bar.height as f32;
                let lvl = drv.platform().window_level(SurfaceLayer::Notch);
                let sizes = drv
                    .shell()
                    .surfaces()
                    .displays()
                    .iter()
                    .map(|d| {
                        (
                            d.id.clone(),
                            (d.frame.size.width as f32, drv.bar_height_for(d)),
                        )
                    })
                    .collect();
                (h, lvl, sizes)
            };

            let backdrop = match background {
                BarBackground::Glassy | BarBackground::Solid | BarBackground::None => {
                    WindowBackdrop::None
                }
            };

            let previous = std::mem::replace(
                &mut state.builtin_bar,
                BuiltinBar::Enabled {
                    overlays: BTreeMap::new(),
                },
            );
            let mut overlays = match previous {
                BuiltinBar::Disabled => BTreeMap::new(),
                BuiltinBar::Enabled { overlays } => overlays,
            };
            let stale: Vec<DisplayId> = overlays
                .keys()
                .filter(|id| !displays.contains(id))
                .cloned()
                .collect();
            for id in stale {
                if let Some(overlay) = overlays.remove(&id) {
                    overlay.handle.close();
                }
            }

            for disp_id in &displays {
                let (raw_w, bar_height) = display_sizes
                    .get(disp_id)
                    .copied()
                    .unwrap_or((1440.0, default_height));
                let width = raw_w.max(320.0);
                if let Some(existing) = overlays.get(disp_id) {
                    existing.handle.resize((width, bar_height));
                    existing.handle.set_window_backdrop(backdrop);
                    existing.handle.show();
                } else {
                    let target = display_target_for(disp_id);
                    let display_id = disp_id.clone();
                    let handle = app_h.overlay(move || {
                        let spec = OverlaySpec::new("gary-bar", (width, bar_height), bar_view)
                            .edge(ScreenEdge::Top)
                            .align(Align::Center)
                            .margin(0.0)
                            .interactive(true)
                            .macos_level(notch_level)
                            .window_backdrop(backdrop)
                            .options(OverlayOptions {
                                display: target,
                                input: OverlayInput::All,
                                keys: KeyPolicy::None,
                                prewarm: true,
                                ..OverlayOptions::default()
                            });
                        (
                            spec,
                            BarOverlayState {
                                display: display_id,
                            },
                        )
                    });
                    handle.show();
                    overlays.insert(disp_id.clone(), BarOverlay { handle });
                }
            }
            state.builtin_bar = BuiltinBar::Enabled { overlays };
        }
        OverlayCommand::SetBarOverlayReveal { display, aside } => {
            let handle = match &state.builtin_bar {
                BuiltinBar::Enabled { overlays } => {
                    overlays.get(&display).map(|overlay| overlay.handle.clone())
                }
                BuiltinBar::Disabled => None,
            };
            if let Some(handle) = handle {
                let level = if aside {
                    23
                } else {
                    state
                        .driver
                        .borrow()
                        .platform()
                        .window_level(SurfaceLayer::Notch)
                };
                handle.set_macos_level(level);
            }
        }
        OverlayCommand::MountSurface {
            slot,
            surface,
            display,
            layer,
            focusable,
            rect,
        } => {
            let key = SurfaceOverlayKey {
                slot: slot.clone(),
                surface: surface.clone(),
                display: display.clone(),
            };
            let (level, display_origin) = {
                let drv = state.driver.borrow();
                let lvl = drv.platform().window_level(layer);
                let origin = drv
                    .shell()
                    .surfaces()
                    .displays()
                    .iter()
                    .find(|d| d.id == display)
                    .map_or(gary_types::Point::ZERO, |d| d.frame.origin);
                (lvl, origin)
            };
            let placement = rect_to_placement(rect, display_origin);
            let width = rect.size.width.max(1.0) as f32;
            let height = rect.size.height.max(1.0) as f32;

            let existing = state.surface_overlays.remove(&key);
            if let Some(overlay) = existing {
                if overlay.focusable() == focusable {
                    let handle = overlay.handle().clone();
                    handle.set_placement(Some(placement));
                    handle.resize((width, height));
                    handle.set_macos_level(level);
                    handle.update(|_, _| {});
                    handle.show();
                    if focusable {
                        handle.request_keys();
                    }
                    state
                        .surface_overlays
                        .insert(key, SurfaceOverlay::Mounted { handle, focusable });
                    return;
                }
                overlay.handle().close();
            }

            let target = display_target_for(&display);
            let bg_tx = state.bg_tx.clone();
            let app_handle_for_surf = Arc::clone(&state.app_handle);
            let handle = app_h.overlay(move || {
                let mut spec = OverlaySpec::new("gary-surface", (width, height), surface_view)
                    .interactive(focusable)
                    .macos_level(level)
                    .options(OverlayOptions {
                        display: target,
                        placement: Some(placement),
                        input: if focusable {
                            OverlayInput::All
                        } else {
                            OverlayInput::None
                        },
                        keys: if focusable {
                            KeyPolicy::OnDemand
                        } else {
                            KeyPolicy::None
                        },
                        prewarm: true,
                        ..OverlayOptions::default()
                    });
                if focusable {
                    spec.on_outside_press = Some(on_surface_outside_press);
                    spec.on_key = Some(on_surface_key);
                }
                (
                    spec,
                    SurfaceOverlayState {
                        slot,
                        surface,
                        bg_tx,
                        app_handle: app_handle_for_surf,
                    },
                )
            });
            handle.show();
            if focusable {
                handle.request_keys();
            }
            state
                .surface_overlays
                .insert(key, SurfaceOverlay::Mounted { handle, focusable });
        }
        OverlayCommand::ParkSurface {
            slot,
            surface,
            display,
        } => {
            let key = SurfaceOverlayKey {
                slot,
                surface,
                display,
            };
            if let Some(overlay) = state.surface_overlays.remove(&key) {
                overlay.handle().hide();
                let focusable = overlay.focusable();
                let handle = overlay.handle().clone();
                state
                    .surface_overlays
                    .insert(key, SurfaceOverlay::Parked { handle, focusable });
            }
        }
        OverlayCommand::UnmountSurface {
            slot,
            surface,
            display,
        } => {
            let key = SurfaceOverlayKey {
                slot,
                surface,
                display,
            };
            if let Some(overlay) = state.surface_overlays.remove(&key) {
                overlay.handle().close();
            }
        }
        OverlayCommand::RegisterHotkey { slot, id, hotkey } => {
            let key = (slot.clone(), id.clone());
            if let Some(prev) = state.registered_shortcuts.remove(&key) {
                drop(app_h.unregister_shortcut(prev));
            }
            match hotkey_to_rune_shortcut(hotkey) {
                Ok(shortcut) => {
                    let bg_tx = state.bg_tx.clone();
                    let wake_h = app_h.clone();
                    match app_h.register_shortcut(shortcut, move |_st, _tx| {
                        drop(bg_tx.send(BackgroundSignal::HotkeyPressed { hotkey }));
                        wake_h.wake();
                    }) {
                        Ok(sid) => {
                            state.registered_shortcuts.insert(key, sid);
                        }
                        Err(err) => {
                            eprintln!("gary: hotkey {hotkey} ({slot}/{id}): {err}");
                        }
                    }
                }
                Err(err) => {
                    eprintln!("gary: hotkey {hotkey} ({slot}/{id}): {err}");
                }
            }
        }
        OverlayCommand::UnregisterHotkey { slot, id } => {
            if let Some(sid) = state.registered_shortcuts.remove(&(slot, id)) {
                drop(app_h.unregister_shortcut(sid));
            }
        }
        OverlayCommand::SyncMediaKeys { keys } => {
            if matches!(&state.media_keys, SyncState::InSync { applied } if applied == &keys) {
                return;
            }
            install_media_keys(state, keys);
        }
    }
}

fn install_media_keys(state: &mut LiveAppState, keys: BTreeSet<gary_types::MediaKey>) {
    let result = {
        let drv = state.driver.borrow();
        if keys.is_empty() {
            drv.platform().set_media_key_claims(BTreeSet::new(), None)
        } else {
            let bg_tx = state.bg_tx.clone();
            let wake_h = state.app_handle.get().cloned();
            let cb: Arc<dyn Fn(MediaKeyEvent) + Send + Sync> = Arc::new(move |ev| {
                drop(bg_tx.send(BackgroundSignal::MediaKey(ev)));
                if let Some(handle) = &wake_h {
                    handle.wake();
                }
            });
            drv.platform().set_media_key_claims(keys.clone(), Some(cb))
        }
    };
    match result {
        Ok(()) => {
            state.media_keys = SyncState::InSync { applied: keys };
        }
        Err(err) => {
            let is_new = match &state.media_keys {
                SyncState::Failed { error, .. } => error != &err,
                SyncState::InSync { .. } => true,
            };
            if is_new {
                eprintln!("gary: mediakeys: {err}");
            }
            state.media_keys = SyncState::Failed {
                desired: keys,
                error: err,
            };
        }
    }
}

pub(super) fn retry_media_keys(state: &mut LiveAppState) {
    if let SyncState::Failed { desired, .. } = &state.media_keys {
        let keys = desired.clone();
        install_media_keys(state, keys);
    }
}

pub(super) fn repaint_dirty_overlays(state: &LiveAppState, dirty_flags: &DirtyOverlays) {
    if dirty_flags.bar_dirty {
        if let BuiltinBar::Enabled { overlays } = &state.builtin_bar {
            for overlay in overlays.values() {
                overlay.handle.update(|_, tx| {
                    tx.instant();
                });
            }
        }
        for (key, overlay) in &state.surface_overlays {
            if key.slot.kind == PluginKind::Bar && overlay.is_mounted() {
                overlay.handle().update(|_, tx| {
                    tx.instant();
                });
            }
        }
    }
    if !dirty_flags.dirty_surfaces.is_empty() {
        for (key, overlay) in &state.surface_overlays {
            if dirty_flags.dirty_surfaces.contains(&key.slot) && overlay.is_mounted() {
                if let Some((placement, width, height)) = remeasure_surface(state, key) {
                    overlay.handle().set_placement(Some(placement));
                    overlay.handle().resize((width, height));
                }
                let is_wasm = state.driver.borrow().is_wasm_slot(&key.slot);
                if is_wasm {
                    overlay.handle().update(|_, tx| {
                        tx.instant();
                    });
                } else {
                    overlay.handle().update(|_, _| {});
                }
            }
        }
    }
}

pub(super) fn remeasure_surface(
    state: &LiveAppState,
    key: &SurfaceOverlayKey,
) -> Option<(OverlayPlacement, f32, f32)> {
    let mut drv = state.driver.borrow_mut();
    let display_origin = drv
        .shell()
        .surfaces()
        .displays()
        .iter()
        .find(|d| d.id == key.display)
        .map_or(gary_types::Point::ZERO, |d| d.frame.origin);
    let fallback = Rect::new(display_origin.x, display_origin.y, 320.0, 200.0);
    let rect_key = (key.slot.clone(), key.surface.as_str().to_owned());
    let prev = drv.measured_surface_rects.get(&rect_key).copied();
    let rect = drv.fit_surface_rect(&key.slot, key.surface.as_str(), &key.display, fallback);
    drv.measured_surface_rects.insert(rect_key, rect);
    let changed = prev.is_none_or(|p| {
        (p.origin.x - rect.origin.x).abs() > 0.5
            || (p.origin.y - rect.origin.y).abs() > 0.5
            || (p.size.width - rect.size.width).abs() > 0.5
            || (p.size.height - rect.size.height).abs() > 0.5
    });
    if !changed {
        return None;
    }
    let placement = rect_to_placement(rect, display_origin);
    let width = rect.size.width.max(1.0) as f32;
    let height = rect.size.height.max(1.0) as f32;
    Some((placement, width, height))
}

fn rect_to_placement(rect: Rect, display_origin: gary_types::Point) -> OverlayPlacement {
    OverlayPlacement::Rect {
        x: (rect.origin.x - display_origin.x) as f32,
        y: (rect.origin.y - display_origin.y) as f32,
        width: rect.size.width.max(1.0) as f32,
        height: rect.size.height.max(1.0) as f32,
    }
}
