//! Live Rune overlay host wiring the cover-flow theme switcher into `gary-shell`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use gary_shell::live::{LiveAppState, LiveShellBridge};
use gary_types::{Platform, SurfaceLayer};
use gary_ui::ThemeTokens;
use rune::{
    Align, App, DisplayTarget, El, Image, ImageCache, Key, KeyEvent, KeyPolicy, OverlayHandle,
    OverlayInput, OverlayLevel, OverlayOptions, OverlaySpec, Pixels, ScreenEdge, Tx,
    WindowBackdrop,
};

use crate::asset_loader::{
    BACKDROP_CACHE_CAP, BACKDROP_MAX_SIDE, CloseTimer, FADE_OUT_MS, FLANKING_PREVIEW_MAX_SIDE,
    PREVIEW_MAX_SIDE, PREVIEW_SCALE, backdrop_cache_key, prewarm_plan, theme_backdrop_limits,
    theme_flanking_preview_limits, theme_preview_limits,
};
use crate::catalog::{NamedPalette, default_theme_dirs, load_catalog_from_dirs, load_theme_state};
use crate::layout::{CarouselLayout, compute_layout, hit_test, visible_slots};
use crate::state::{ThemePickerEffect, ThemePickerEvent, ThemePickerState, filter_catalog};
use crate::targets::{ExternalTargetPaths, TargetSyncWorker, WallpaperHook};
use crate::view::{CardClickFn, CardHoverFn, DismissFn, render_theme_picker_with_filtered};

/// Action emitted by `gary.menu` and `gary-launcher` to open/close the theme switcher.
pub const TOGGLE_ACTION: &str = "gary-theme:toggle";
/// Action emitted by `gary.menu` and `gary-launcher` to advance the active theme's wallpaper.
pub const NEXT_WALLPAPER_ACTION: &str = "gary-theme:next-wallpaper";

/// Live overlay state backing the attached `gary-theme` Rune window.
pub struct ThemeOverlayState {
    picker: ThemePickerState,
    catalog: Vec<NamedPalette>,
    tokens: ThemeTokens,
    committed_theme: gary_config::Theme,
    state_file: PathBuf,
    saved_backgrounds: BTreeMap<String, usize>,
    saved_bg_stamp: Option<(SystemTime, u64)>,
    bridge: LiveShellBridge,
    platform: Arc<dyn Platform>,
    worker: Option<TargetSyncWorker>,
    close_timer: Option<CloseTimer>,
    image_cache: RefCell<ImageCache>,
    images: RefCell<BTreeMap<String, (u32, Image)>>,
    pending_hi: RefCell<BTreeMap<String, Image>>,
    prewarm_queue: RefCell<Vec<String>>,
    prewarm_active_id: RefCell<Option<String>>,
    visible_previews: RefCell<BTreeMap<String, Pixels>>,
    failed_previews: RefCell<BTreeSet<String>>,
    backdrops: RefCell<BTreeMap<String, (PathBuf, Image)>>,
    failed_backdrops: RefCell<BTreeSet<(String, PathBuf)>>,
    handle: Arc<OnceLock<OverlayHandle<Self>>>,
    on_click: CardClickFn,
    on_hover: CardHoverFn,
    on_dismiss: DismissFn,
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Updates overlay `tokens` for a transition effect without flipping tint during `Closing` fade-out.
pub fn apply_token_effect(
    tokens: &mut ThemeTokens,
    committed_theme: &gary_config::Theme,
    picker: &ThemePickerState,
    fx: &ThemePickerEffect,
) {
    match fx {
        ThemePickerEffect::Show | ThemePickerEffect::Hide => {
            *tokens = ThemeTokens::from_theme(committed_theme);
        }
        ThemePickerEffect::PreviewTheme(theme) | ThemePickerEffect::CommitTheme(theme) => {
            *tokens = ThemeTokens::from_theme(theme);
        }
        ThemePickerEffect::RevertPreview if picker.is_open() => {
            *tokens = ThemeTokens::from_theme(committed_theme);
        }
        ThemePickerEffect::RevertPreview
        | ThemePickerEffect::ReleaseInput
        | ThemePickerEffect::BeginFadeOut { .. }
        | ThemePickerEffect::SyncTargets(_)
        | ThemePickerEffect::NextWallpaper(_) => {}
    }
}

impl ThemeOverlayState {
    fn layout(&self, display_w: f32, display_h: f32) -> CarouselLayout {
        compute_layout(display_w, display_h)
    }

    fn current_display_size(&self) -> (f32, f32) {
        self.bridge
            .display_frame_for_pointer()
            .map_or((1512.0, 982.0), |r| {
                (r.size.width as f32, r.size.height as f32)
            })
    }

    fn refresh_saved_backgrounds(&mut self) {
        let stamp = file_stamp(&self.state_file);
        if stamp.is_some() && stamp == self.saved_bg_stamp {
            return;
        }
        self.saved_backgrounds = load_theme_state(&self.state_file).backgrounds;
        self.saved_bg_stamp = stamp;
    }

    fn backdrop_path_for<'a>(&self, palette: &'a NamedPalette) -> Option<&'a Path> {
        let idx = self
            .saved_backgrounds
            .get(&palette.id)
            .copied()
            .unwrap_or(0);
        palette.background_at(idx)
    }

    fn queue_preview(
        &self,
        palette: &NamedPalette,
        target_width: f32,
        max_side: u32,
    ) -> Option<Pixels> {
        let existing = self.images.borrow().get(&palette.id).cloned();
        let limits = if max_side <= FLANKING_PREVIEW_MAX_SIDE {
            theme_flanking_preview_limits()
        } else {
            theme_preview_limits()
        };
        let target_px = (target_width * PREVIEW_SCALE).min(max_side as f32);

        if let Some((tier, img)) = existing {
            if let Some(err) = img.error() {
                self.images.borrow_mut().remove(&palette.id);
                if self.failed_previews.borrow_mut().insert(palette.id.clone()) {
                    eprintln!(
                        "gary-theme: preview decode failed for {}: {err:?}",
                        palette.id
                    );
                }
                return None;
            }
            if tier < max_side && !self.failed_previews.borrow().contains(&palette.id) {
                let pending = self.pending_hi.borrow().get(&palette.id).cloned();
                if let Some(hi) = pending {
                    if hi.error().is_some() {
                        self.pending_hi.borrow_mut().remove(&palette.id);
                    } else {
                        let out = {
                            let px = hi.pixels();
                            let (w, h) = px.size();
                            (w > 0 && h > 0).then(|| px.clone())
                        };
                        if let Some(out) = out {
                            self.pending_hi.borrow_mut().remove(&palette.id);
                            self.images
                                .borrow_mut()
                                .insert(palette.id.clone(), (max_side, hi));
                            return Some(out);
                        }
                    }
                } else if let Some(path) = palette.preview.as_deref() {
                    let hi = self
                        .image_cache
                        .borrow_mut()
                        .file_scaled_with_limits(path, target_px, 1.0, limits);
                    self.pending_hi.borrow_mut().insert(palette.id.clone(), hi);
                }
            }
            let px = img.pixels();
            let (w, h) = px.size();
            return (w > 0 && h > 0).then(|| px.clone());
        }

        let path = palette.preview.as_deref()?;
        if self.failed_previews.borrow().contains(&palette.id) {
            return None;
        }
        let loaded = self
            .image_cache
            .borrow_mut()
            .file_scaled_with_limits(path, target_px, 1.0, limits);
        self.images
            .borrow_mut()
            .insert(palette.id.clone(), (max_side, loaded.clone()));
        let px = loaded.pixels();
        let (w, h) = px.size();
        (w > 0 && h > 0).then(|| px.clone())
    }

    fn queue_backdrop(&self, palette: &NamedPalette, target_width: f32) -> Option<Pixels> {
        let path = self.backdrop_path_for(palette)?;
        let cache_key = backdrop_cache_key(&palette.id);
        let existing = self.backdrops.borrow().get(&cache_key).cloned();
        let img = if let Some((cached_path, img)) = existing
            && cached_path == path
        {
            img
        } else {
            let req_key = (cache_key.clone(), path.to_path_buf());
            if self.failed_backdrops.borrow().contains(&req_key) {
                return None;
            }
            let target_px = (target_width * PREVIEW_SCALE).min(BACKDROP_MAX_SIDE as f32);
            let loaded = self.image_cache.borrow_mut().file_scaled_with_limits(
                path,
                target_px,
                1.0,
                theme_backdrop_limits(),
            );
            self.backdrops
                .borrow_mut()
                .insert(cache_key.clone(), (path.to_path_buf(), loaded.clone()));
            loaded
        };
        if let Some(err) = img.error() {
            self.backdrops.borrow_mut().remove(&cache_key);
            let req_key = (cache_key, path.to_path_buf());
            if self.failed_backdrops.borrow_mut().insert(req_key) {
                eprintln!(
                    "gary-theme: backdrop decode failed for {}: {err:?}",
                    palette.id
                );
            }
            return None;
        }
        let px = img.pixels();
        let (w, h) = px.size();
        (w > 0 && h > 0).then(|| px.clone())
    }

    fn evict_previews(&self, keep: &BTreeSet<String>, cap: usize) {
        self.pending_hi.borrow_mut().retain(|k, _| keep.contains(k));
        let mut map = self.images.borrow_mut();
        if map.len() > cap {
            map.retain(|k, _| keep.contains(k));
        }
    }

    fn evict_backdrops(&self, keep: &BTreeSet<String>) {
        let mut map = self.backdrops.borrow_mut();
        if map.len() <= BACKDROP_CACHE_CAP {
            return;
        }
        let evict_keys: Vec<String> = map
            .keys()
            .filter(|k| !keep.contains(*k))
            .take(map.len() - BACKDROP_CACHE_CAP)
            .cloned()
            .collect();
        for key in evict_keys {
            map.remove(&key);
        }
    }

    fn drain_prewarm_batch(&self) {
        if self.prewarm_queue.borrow().is_empty() {
            return;
        }
        let (dw, dh) = self.current_display_size();
        let layout = self.layout(dw, dh);
        let mut queued = 0usize;
        while queued < 2 {
            let Some(id) = self.prewarm_queue.borrow_mut().pop() else {
                break;
            };
            let Some(palette) = self.catalog.iter().find(|p| p.id == id) else {
                continue;
            };
            let before = (self.images.borrow().len(), self.pending_hi.borrow().len());
            let _ = self.queue_preview(palette, layout.expanded_width, FLANKING_PREVIEW_MAX_SIDE);
            let after = (self.images.borrow().len(), self.pending_hi.borrow().len());
            if after.0 > before.0 || after.1 > before.1 {
                queued += 1;
            }
        }
        if self.prewarm_queue.borrow().is_empty() {
            self.platform.trim_memory();
        }
    }

    fn prewarm_assets(&self) {
        let active_id = self.picker.active_id();
        let same_in_progress = !self.prewarm_queue.borrow().is_empty()
            && self.prewarm_active_id.borrow().as_deref() == Some(active_id);
        let (dw, dh) = self.current_display_size();
        let layout = self.layout(dw, dh);
        let (preview_ids, backdrop_ids) = prewarm_plan(&self.catalog, active_id, layout.radius);
        let keep_previews: BTreeSet<String> = preview_ids.iter().cloned().collect();
        if let Some(center_id) = preview_ids.first()
            && let Some(palette) = self.catalog.iter().find(|p| p.id == *center_id)
        {
            let _ = self.queue_preview(palette, layout.expanded_width, PREVIEW_MAX_SIDE);
        }
        if !same_in_progress {
            *self.prewarm_active_id.borrow_mut() = Some(active_id.to_owned());
            let mut q = self.prewarm_queue.borrow_mut();
            q.clear();
            for id in preview_ids.into_iter().skip(1).rev() {
                q.push(id);
            }
            drop(q);
            self.drain_prewarm_batch();
        }
        let max_previews = (layout.radius as usize) * 2 + 3;
        self.evict_previews(&keep_previews, max_previews);
        let mut keep_backdrops = BTreeSet::new();
        for id in backdrop_ids {
            if let Some(palette) = self.catalog.iter().find(|p| p.id == id) {
                keep_backdrops.insert(backdrop_cache_key(&palette.id));
                let _ = self.queue_backdrop(palette, dw);
            }
        }
        self.evict_backdrops(&keep_backdrops);
    }

    fn trim_caches_on_hide(&self) {
        self.visible_previews.borrow_mut().clear();
        self.pending_hi.borrow_mut().clear();
        self.prewarm_queue.borrow_mut().clear();
        let (dw, dh) = self.current_display_size();
        let layout = self.layout(dw, dh);
        let (preview_ids, backdrop_ids) =
            prewarm_plan(&self.catalog, self.picker.active_id(), layout.radius);
        let keep_previews: BTreeSet<String> = preview_ids.into_iter().collect();
        self.images
            .borrow_mut()
            .retain(|k, _| keep_previews.contains(k));
        let keep_backdrops: BTreeSet<String> = backdrop_ids
            .into_iter()
            .map(|id| backdrop_cache_key(&id))
            .collect();
        self.backdrops
            .borrow_mut()
            .retain(|k, _| keep_backdrops.contains(k));
    }

    fn load_visible_assets(
        &self,
        filtered: &[(usize, &NamedPalette)],
        selected: usize,
        layout: &CarouselLayout,
    ) -> Option<(String, Pixels)> {
        let mut previews = self.visible_previews.borrow_mut();
        previews.clear();
        let keep_radius = layout.radius + 1;
        let mut keep_previews = BTreeSet::new();
        let mut ordered = visible_slots(filtered.len(), selected, keep_radius);
        ordered.sort_by_key(|s| s.relative.abs());
        for slot in ordered {
            if let Some((_, palette)) = filtered.get(slot.match_index) {
                keep_previews.insert(palette.id.clone());
                if slot.relative.abs() < layout.radius {
                    let max_side = if slot.relative == 0 {
                        PREVIEW_MAX_SIDE
                    } else {
                        FLANKING_PREVIEW_MAX_SIDE
                    };
                    if let Some(px) = self.queue_preview(palette, layout.expanded_width, max_side) {
                        previews.insert(palette.id.clone(), px);
                    }
                }
            }
        }
        let max_previews = (keep_radius as usize) * 2 + 1;
        self.evict_previews(&keep_previews, max_previews);

        let mut active_backdrop = None;
        let mut keep = BTreeSet::new();
        if !filtered.is_empty() {
            let len = filtered.len();
            let sel = selected.min(len - 1);
            let mut target_indices = vec![sel];
            if len > 1 {
                target_indices.push((sel + 1) % len);
            }
            for (rank, idx) in target_indices.into_iter().enumerate() {
                if let Some((_, palette)) = filtered.get(idx) {
                    keep.insert(backdrop_cache_key(&palette.id));
                    let px = self.queue_backdrop(palette, layout.display_width);
                    if rank == 0
                        && let Some(px) = px
                    {
                        active_backdrop = Some((palette.id.clone(), px));
                    }
                }
            }
        }
        self.evict_backdrops(&keep);
        active_backdrop
    }

    pub(crate) fn dispatch(&mut self, event: ThemePickerEvent, tx: &mut Tx) {
        let prev = std::mem::replace(&mut self.picker, ThemePickerState::new(String::new()));
        let (next, effects) = prev.step(event, &self.catalog);
        self.picker = next;
        for fx in effects {
            apply_token_effect(&mut self.tokens, &self.committed_theme, &self.picker, &fx);
            match fx {
                ThemePickerEffect::Show => {
                    tx.animated();
                    if let Some(timer) = &self.close_timer {
                        timer.cancel();
                    }
                    self.committed_theme = self.bridge.theme();
                    self.tokens = ThemeTokens::from_theme(&self.committed_theme);
                    self.refresh_saved_backgrounds();
                    self.prewarm_assets();
                    self.bridge.set_desktop_click_active(true);
                    if let Some(handle) = self.handle.get() {
                        handle.set_display(DisplayTarget::UnderPointer);
                        handle.place(ScreenEdge::Top, 0.0);
                        handle.fade_in(Duration::from_millis(FADE_OUT_MS));
                        handle.request_keys();
                    }
                }
                ThemePickerEffect::ReleaseInput => {
                    self.bridge.set_desktop_click_active(false);
                    if let Some(handle) = self.handle.get() {
                        handle.release_keys();
                    }
                }
                ThemePickerEffect::BeginFadeOut { token } => {
                    tx.animated();
                    if let Some(handle) = self.handle.get() {
                        handle.fade_out(Duration::from_millis(FADE_OUT_MS));
                    }
                    if let Some(timer) = &self.close_timer {
                        timer.schedule(token);
                    }
                }
                ThemePickerEffect::Hide => {
                    self.trim_caches_on_hide();
                    self.bridge.set_desktop_click_active(false);
                    if let Some(handle) = self.handle.get() {
                        handle.release_keys();
                        handle.hide();
                    }
                    self.platform.trim_memory();
                }
                ThemePickerEffect::PreviewTheme(theme) => {
                    self.bridge.apply_theme(theme, true);
                }
                ThemePickerEffect::RevertPreview => {
                    self.bridge.apply_theme(self.committed_theme.clone(), false);
                }
                ThemePickerEffect::CommitTheme(theme) => {
                    self.committed_theme = theme.clone();
                    self.tokens = ThemeTokens::from_theme(&theme);
                    self.bridge.apply_theme(theme, false);
                    self.prewarm_assets();
                }
                ThemePickerEffect::SyncTargets(palette) => {
                    if let Some(worker) = &self.worker {
                        let _queued = worker.submit_theme(palette);
                    }
                }
                ThemePickerEffect::NextWallpaper(palette) => {
                    if !palette.backgrounds.is_empty() {
                        let cur = self
                            .saved_backgrounds
                            .get(&palette.id)
                            .copied()
                            .unwrap_or(0);
                        let next_idx = (cur + 1) % palette.backgrounds.len();
                        self.saved_backgrounds.insert(palette.id.clone(), next_idx);
                    }
                    if let Some(worker) = &self.worker {
                        let _queued = worker.submit_next_wallpaper(palette);
                    }
                    self.prewarm_assets();
                }
            }
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "resolves HOME defaults once at the OS composition boundary"
)]
fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

/// Attaches the cover-flow `gary-theme` overlay onto the live shell's [`App`].
#[must_use]
pub fn attach_theme_overlay(
    app: &mut App<LiveAppState>,
    bridge: LiveShellBridge,
) -> OverlayHandle<ThemeOverlayState> {
    let home = home_dir();
    let support_dir = bridge.paths().support_dir;
    let dirs = default_theme_dirs(&home, &support_dir);
    let dir_refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    let catalog = load_catalog_from_dirs(&dir_refs);
    let state_file = support_dir.join("theme").join("state.json");
    let saved_bg_stamp = file_stamp(&state_file);
    let persisted = load_theme_state(&state_file);
    let saved_backgrounds = persisted.backgrounds;
    let saved_theme = persisted.theme.clone();
    let initial_id = persisted
        .theme
        .filter(|id| catalog.iter().any(|p| p.id == *id))
        .or_else(|| catalog.first().map(|p| p.id.clone()))
        .unwrap_or_default();

    let handle_slot: Arc<OnceLock<OverlayHandle<ThemeOverlayState>>> = Arc::new(OnceLock::new());
    let platform: Arc<dyn Platform> = bridge.platform();
    let wallpaper_hook: WallpaperHook = {
        let wp_slot = Arc::clone(&handle_slot);
        Arc::new(move |path| {
            // NSWorkspace::setDesktopImageURL requires MainThreadMarker; dispatch via handle.update.
            if let Some(h) = wp_slot.get() {
                let s = path.to_string_lossy().into_owned();
                h.update(move |state, _tx| {
                    if let Err(err) = state.platform.set_wallpaper(&s) {
                        eprintln!("gary-theme: set_wallpaper {s}: {err}");
                    }
                });
            }
        })
    };
    let target_paths =
        ExternalTargetPaths::discover_defaults(&home, &support_dir).with_system_targets();
    let worker = TargetSyncWorker::spawn(target_paths, true, Some(wallpaper_hook)).ok();
    let close_timer = CloseTimer::spawn(Arc::clone(&handle_slot));

    let committed_theme = bridge.theme();
    let tokens = ThemeTokens::from_theme(&committed_theme);
    // Keep the full-screen virtual backdrop directly below Gary's menu bar (`SurfaceLayer::Notch`).
    let level = platform.window_level(SurfaceLayer::Notch).saturating_sub(1);
    let (init_w, init_h) = bridge
        .display_frame_for_pointer()
        .map_or((1512.0, 982.0), |r| {
            (r.size.width as f32, r.size.height as f32)
        });

    let wake_slot = Arc::clone(&handle_slot);
    let image_cache = RefCell::new(ImageCache::new(Arc::new(move || {
        if let Some(h) = wake_slot.get() {
            h.update(|s, tx| {
                s.drain_prewarm_batch();
                if s.picker.is_visible() {
                    tx.instant();
                }
            });
        }
    })));
    let click_slot = Arc::clone(&handle_slot);
    let on_click: CardClickFn = Arc::new(move |id| {
        if let Some(h) = click_slot.get() {
            h.update(move |state, tx| {
                state.dispatch(ThemePickerEvent::Press(Some(id.clone())), tx);
                state.dispatch(ThemePickerEvent::Release { id: Some(id) }, tx);
            });
        }
    });
    let hover_slot = Arc::clone(&handle_slot);
    let on_hover: CardHoverFn = Arc::new(move |id, inside| {
        if let Some(h) = hover_slot.get() {
            h.update(move |state, tx| {
                if inside {
                    state.dispatch(ThemePickerEvent::Hover(Some(id)), tx);
                    tx.instant();
                } else if matches!(
                    &state.picker,
                    ThemePickerState::Open { hovered_id: Some(cur), .. } if cur == &id
                ) {
                    state.dispatch(ThemePickerEvent::Hover(None), tx);
                    tx.instant();
                }
            });
        }
    });
    let dismiss_slot = Arc::clone(&handle_slot);
    let on_dismiss: DismissFn = Arc::new(move || {
        if let Some(h) = dismiss_slot.get() {
            h.update(|state, tx| {
                if state.picker.is_open() {
                    state.dispatch(ThemePickerEvent::Dismiss, tx);
                }
            });
        }
    });

    let mut spec = OverlaySpec::new("gary-theme", (init_w, init_h), theme_view)
        .edge(ScreenEdge::Top)
        .align(Align::Center)
        .margin(0.0)
        .interactive(true)
        .macos_level(level)
        .window_backdrop(WindowBackdrop::None)
        .release_gpu_when_hidden()
        .frame_latency(1)
        .options(OverlayOptions {
            display: DisplayTarget::UnderPointer,
            level: OverlayLevel::AboveOverlays,
            keys: KeyPolicy::OnDemand,
            input: OverlayInput::All,
            prewarm: true,
            ..OverlayOptions::default()
        });
    spec.on_key = Some(on_theme_key);
    spec.on_outside_press = Some(on_theme_outside_press);

    let startup_restore_bg: Option<String> = saved_theme.as_deref().and_then(|active_id| {
        let idx = saved_backgrounds.get(active_id).copied()?;
        let palette = catalog.iter().find(|p| p.id == active_id)?;
        let bg = palette.background_at(idx)?;
        bg.is_file().then(|| bg.to_string_lossy().into_owned())
    });
    let state = ThemeOverlayState {
        picker: ThemePickerState::new(initial_id),
        catalog,
        tokens,
        committed_theme,
        state_file,
        saved_backgrounds,
        saved_bg_stamp,
        bridge: bridge.clone(),
        platform,
        worker,
        close_timer,
        image_cache,
        images: RefCell::new(BTreeMap::new()),
        pending_hi: RefCell::new(BTreeMap::new()),
        prewarm_queue: RefCell::new(Vec::new()),
        prewarm_active_id: RefCell::new(None),
        visible_previews: RefCell::new(BTreeMap::new()),
        failed_previews: RefCell::new(BTreeSet::new()),
        backdrops: RefCell::new(BTreeMap::new()),
        failed_backdrops: RefCell::new(BTreeSet::new()),
        handle: Arc::clone(&handle_slot),
        on_click,
        on_hover,
        on_dismiss,
    };
    let handle = app.overlay(spec, state);
    drop(handle_slot.set(handle.clone()));

    handle.update(move |s, _tx| {
        s.prewarm_assets();
        if let Some(bg) = startup_restore_bg
            && let Err(err) = s.platform.set_wallpaper(&bg)
        {
            eprintln!("gary-theme: startup restore wallpaper {bg}: {err}");
        }
    });
    // Trigger HiddenDrawable::Shrink immediately so idle IOSurface stays 0 MB while panel stays warm.
    handle.hide();

    let action_handle = handle.clone();
    bridge.on_action(move |action| match action {
        TOGGLE_ACTION => {
            action_handle.update(|s, tx| {
                s.dispatch(ThemePickerEvent::Toggle, tx);
            });
        }
        NEXT_WALLPAPER_ACTION => {
            action_handle.update(|s, tx| {
                s.dispatch(ThemePickerEvent::NextWallpaper, tx);
                tx.instant();
            });
        }
        _ => {}
    });

    let click_handle = handle.clone();
    bridge.on_desktop_click(move |x, y| {
        click_handle.update(move |s, tx| {
            if !s.picker.is_open() {
                return;
            }
            let (dw, dh) = s.current_display_size();
            let layout = s.layout(dw, dh);
            let ThemePickerState::Open {
                query, selected, ..
            } = &s.picker
            else {
                return;
            };
            let filtered = filter_catalog(&s.catalog, query);
            let slots = visible_slots(filtered.len(), *selected, layout.radius);
            if hit_test(x as f32, y as f32, &layout, &slots).is_none() {
                s.dispatch(ThemePickerEvent::Dismiss, tx);
            }
        });
    });

    handle
}

fn theme_view(state: &ThemeOverlayState, cx: &mut rune::Cx<ThemeOverlayState>) -> El {
    let (w, h) = cx.window_size();
    let layout = state.layout(w, h);
    let (query, selected) = match &state.picker {
        ThemePickerState::Hidden { .. } => {
            let empty = state.visible_previews.borrow();
            return render_theme_picker_with_filtered(
                &state.picker,
                &state.catalog,
                Some(&[]),
                &state.tokens,
                &layout,
                &empty,
                None,
                Some(&state.on_click),
                Some(&state.on_hover),
                Some(&state.on_dismiss),
            );
        }
        ThemePickerState::Open {
            query, selected, ..
        }
        | ThemePickerState::Closing {
            query, selected, ..
        } => (query.as_str(), *selected),
    };
    let filtered = filter_catalog(&state.catalog, query);
    let backdrop = state.load_visible_assets(&filtered, selected, &layout);
    let backdrop_ref = backdrop.as_ref().map(|(id, px)| (id.as_str(), px));
    let previews = state.visible_previews.borrow();
    render_theme_picker_with_filtered(
        &state.picker,
        &state.catalog,
        Some(&filtered),
        &state.tokens,
        &layout,
        &previews,
        backdrop_ref,
        Some(&state.on_click),
        Some(&state.on_hover),
        Some(&state.on_dismiss),
    )
}

fn on_theme_outside_press(
    state: &mut ThemeOverlayState,
    _button: rune::PointerButton,
    tx: &mut Tx,
) {
    if state.picker.is_open() {
        state.dispatch(ThemePickerEvent::Dismiss, tx);
    }
}

fn on_theme_key(state: &mut ThemeOverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !state.picker.is_open() {
        return false;
    }
    match &ev.key {
        Key::Escape => {
            state.dispatch(ThemePickerEvent::Escape, tx);
            true
        }
        Key::Enter => {
            state.dispatch(ThemePickerEvent::Commit, tx);
            true
        }
        Key::Left => {
            state.dispatch(ThemePickerEvent::Move(-1), tx);
            tx.animated();
            true
        }
        Key::Right => {
            state.dispatch(ThemePickerEvent::Move(1), tx);
            tx.animated();
            true
        }
        Key::Tab => {
            let delta = if ev.mods.shift { -1 } else { 1 };
            state.dispatch(ThemePickerEvent::Move(delta), tx);
            tx.animated();
            true
        }
        Key::Backspace => {
            state.dispatch(ThemePickerEvent::Backspace, tx);
            tx.instant();
            true
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => {
            let cleaned: String = s.chars().filter(|c| !c.is_control()).collect();
            if !cleaned.is_empty() {
                state.dispatch(ThemePickerEvent::InsertText(cleaned), tx);
                tx.instant();
                return true;
            }
            false
        }
        _ => false,
    }
}
