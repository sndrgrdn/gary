//! Live Rune overlay host wiring the cover-flow theme switcher into `gary-shell`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread::{self, JoinHandle};

use gary_shell::live::{LiveAppState, LiveShellBridge};
use gary_types::{Platform, SurfaceLayer};
use gary_ui::ThemeTokens;
use rune::{
    Align, App, DisplayTarget, El, Image, ImageCache, ImageLimits, Key, KeyEvent, KeyPolicy,
    OverlayHandle, OverlayInput, OverlayLevel, OverlayOptions, OverlaySpec, Pixels, ScreenEdge, Tx,
    WindowBackdrop,
};

use crate::catalog::{NamedPalette, default_theme_dirs, load_catalog_from_dirs, load_theme_state};
use crate::layout::{CarouselLayout, compute_layout, hit_test, visible_slots};
use crate::state::{ThemePickerEffect, ThemePickerEvent, ThemePickerState, filter_catalog};
use crate::targets::{ExternalTargetPaths, TargetSyncWorker, WallpaperHook};
use crate::view::{CardClickFn, CardHoverFn, render_theme_picker_interactive};

/// Action emitted by `gary.menu` and `gary-launcher` to open/close the theme switcher.
pub const TOGGLE_ACTION: &str = "gary-theme:toggle";
/// Action emitted by `gary.menu` and `gary-launcher` to advance the active theme's wallpaper.
pub const NEXT_WALLPAPER_ACTION: &str = "gary-theme:next-wallpaper";

pub const PREVIEW_MAX_SIDE: u32 = 1536;
const PREVIEW_MAX_PIXELS: u64 = (PREVIEW_MAX_SIDE as u64) * (PREVIEW_MAX_SIDE as u64);
const PREVIEW_MAX_ALLOC_BYTES: u64 = 16 * 1024 * 1024;
const PREVIEW_MAX_SOURCE_SIDE: u32 = 4096;
const PREVIEW_MAX_SOURCE_PIXELS: u64 = 4096 * 4096;
const PREVIEW_MAX_SOURCE_ALLOC_BYTES: u64 = 64 * 1024 * 1024;
const PREVIEW_SCALE: f32 = 2.0;

/// Decode limits for cover-flow theme previews (retina sources downscaled to `<= 1536px`).
#[must_use]
pub const fn theme_preview_limits() -> ImageLimits {
    ImageLimits::new()
        .with_max_side(PREVIEW_MAX_SIDE)
        .with_max_pixels(PREVIEW_MAX_PIXELS)
        .with_max_alloc(PREVIEW_MAX_ALLOC_BYTES)
        .with_max_source_side(PREVIEW_MAX_SOURCE_SIDE)
        .with_max_source_pixels(PREVIEW_MAX_SOURCE_PIXELS)
        .with_max_source_alloc(PREVIEW_MAX_SOURCE_ALLOC_BYTES)
        .with_first_frame_only(true)
}

struct PreviewRequest {
    id: String,
    path: PathBuf,
    target_width: f32,
}

struct PreviewLoader {
    tx: Option<mpsc::Sender<PreviewRequest>>,
    thread: Option<JoinHandle<()>>,
}

impl PreviewLoader {
    fn spawn(handle_slot: Arc<OnceLock<OverlayHandle<ThemeOverlayState>>>) -> Option<Self> {
        let (tx, rx) = mpsc::channel::<PreviewRequest>();
        let thread = thread::Builder::new()
            .name("gary-theme-previews".to_owned())
            .spawn(move || {
                while let Ok(req) = rx.recv() {
                    let bytes = std::fs::read(&req.path).ok();
                    let Some(handle) = handle_slot.get() else {
                        continue;
                    };
                    let limits = theme_preview_limits();
                    handle.update(move |state, tx| {
                        state.loading_previews.borrow_mut().remove(&req.id);
                        if let Some(bytes) = bytes {
                            let loaded = state.image_cache.borrow_mut().load_scaled_with_limits(
                                bytes,
                                req.target_width,
                                PREVIEW_SCALE,
                                limits,
                            );
                            state.images.borrow_mut().insert(req.id, loaded);
                            tx.instant();
                        } else {
                            state.failed_previews.borrow_mut().insert(req.id);
                        }
                    });
                }
            })
            .ok()?;
        Some(Self {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    fn request(&self, req: PreviewRequest) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(req).is_ok())
    }
}

impl Drop for PreviewLoader {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

/// Live overlay state backing the attached `gary-theme` Rune window.
pub struct ThemeOverlayState {
    picker: ThemePickerState,
    catalog: Vec<NamedPalette>,
    tokens: ThemeTokens,
    committed_theme: gary_config::Theme,
    bridge: LiveShellBridge,
    platform: Arc<dyn Platform>,
    worker: Option<TargetSyncWorker>,
    preview_loader: Option<PreviewLoader>,
    image_cache: RefCell<ImageCache>,
    images: RefCell<BTreeMap<String, Image>>,
    loading_previews: RefCell<BTreeSet<String>>,
    failed_previews: RefCell<BTreeSet<String>>,
    handle: Arc<OnceLock<OverlayHandle<Self>>>,
    on_click: CardClickFn,
    on_hover: CardHoverFn,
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

    fn load_visible_previews(&self) -> BTreeMap<String, Pixels> {
        let mut out = BTreeMap::new();
        let ThemePickerState::Open {
            query, selected, ..
        } = &self.picker
        else {
            return out;
        };
        let filtered = filter_catalog(&self.catalog, query);
        let (dw, dh) = self.current_display_size();
        let layout = self.layout(dw, dh);
        let slots = visible_slots(filtered.len(), *selected, layout.radius);
        // Queue nearest-to-selected first on the background reader thread (never read on UI thread).
        let mut ordered = slots;
        ordered.sort_by_key(|s| s.relative.abs());
        for slot in ordered {
            let Some((_, palette)) = filtered.get(slot.match_index) else {
                continue;
            };
            let existing = self.images.borrow().get(&palette.id).cloned();
            if let Some(img) = existing {
                if let Some(err) = img.error() {
                    self.images.borrow_mut().remove(&palette.id);
                    if self.failed_previews.borrow_mut().insert(palette.id.clone()) {
                        eprintln!(
                            "gary-theme: preview decode failed for {}: {err:?}",
                            palette.id
                        );
                    }
                    continue;
                }
                let px = img.pixels();
                let (w, h) = px.size();
                if w > 0 && h > 0 {
                    out.insert(palette.id.clone(), px.clone());
                }
                continue;
            }
            if let Some(path) = palette.preview.as_deref()
                && !self.failed_previews.borrow().contains(&palette.id)
                && !self.loading_previews.borrow().contains(&palette.id)
                && let Some(loader) = &self.preview_loader
            {
                self.loading_previews
                    .borrow_mut()
                    .insert(palette.id.clone());
                let queued = loader.request(PreviewRequest {
                    id: palette.id.clone(),
                    path: path.to_path_buf(),
                    target_width: layout.expanded_width,
                });
                if !queued {
                    self.loading_previews.borrow_mut().remove(&palette.id);
                    self.failed_previews.borrow_mut().insert(palette.id.clone());
                }
            }
        }
        out
    }

    fn dispatch(&mut self, event: ThemePickerEvent, _tx: &mut Tx) {
        let prev = std::mem::replace(&mut self.picker, ThemePickerState::new(String::new()));
        let (next, effects) = prev.step(event, &self.catalog);
        self.picker = next;
        for fx in effects {
            match fx {
                ThemePickerEffect::Show => {
                    self.committed_theme = self.bridge.theme();
                    self.bridge.set_desktop_click_active(true);
                    if let Some(handle) = self.handle.get() {
                        handle.set_display(DisplayTarget::UnderPointer);
                        handle.place(ScreenEdge::Top, 0.0);
                        handle.show();
                        handle.request_keys();
                    }
                }
                ThemePickerEffect::Hide => {
                    self.bridge.set_desktop_click_active(false);
                    if let Some(handle) = self.handle.get() {
                        handle.release_keys();
                        handle.hide();
                    }
                }
                ThemePickerEffect::PreviewTheme(theme) => {
                    self.tokens = ThemeTokens::from_theme(&theme);
                    self.bridge.apply_theme(theme, true);
                }
                ThemePickerEffect::RevertPreview => {
                    let restore = self.committed_theme.clone();
                    self.tokens = ThemeTokens::from_theme(&restore);
                    self.bridge.apply_theme(restore, false);
                }
                ThemePickerEffect::CommitTheme(theme) => {
                    self.committed_theme = theme.clone();
                    self.tokens = ThemeTokens::from_theme(&theme);
                    self.bridge.apply_theme(theme, false);
                }
                ThemePickerEffect::SyncTargets(palette) => {
                    if let Some(worker) = &self.worker {
                        let _queued = worker.submit_theme(palette);
                    }
                }
                ThemePickerEffect::NextWallpaper(palette) => {
                    if let Some(worker) = &self.worker {
                        let _queued = worker.submit_next_wallpaper(palette);
                    }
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
    let persisted = load_theme_state(&state_file);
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
    let preview_loader = PreviewLoader::spawn(Arc::clone(&handle_slot));

    let committed_theme = bridge.theme();
    let tokens = ThemeTokens::from_theme(&committed_theme);
    let level = platform.window_level(SurfaceLayer::Notch).saturating_add(2);
    let (init_w, init_h) = bridge
        .display_frame_for_pointer()
        .map_or((1512.0, 982.0), |r| {
            (r.size.width as f32, r.size.height as f32)
        });

    let wake_slot = Arc::clone(&handle_slot);
    let image_cache = RefCell::new(ImageCache::new(Arc::new(move || {
        if let Some(h) = wake_slot.get() {
            h.update(|_, tx| tx.instant());
        }
    })));
    let click_slot = Arc::clone(&handle_slot);
    let on_click: CardClickFn = Arc::new(move |id| {
        if let Some(h) = click_slot.get() {
            h.update(move |state, tx| {
                state.dispatch(ThemePickerEvent::Press(Some(id.clone())), tx);
                state.dispatch(ThemePickerEvent::Release { id: Some(id) }, tx);
                tx.instant();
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

    let mut spec = OverlaySpec::new("gary-theme", (init_w, init_h), theme_view)
        .edge(ScreenEdge::Top)
        .align(Align::Center)
        .margin(0.0)
        .interactive(true)
        .macos_level(level)
        .window_backdrop(WindowBackdrop::None)
        .release_gpu_when_hidden()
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

    let state = ThemeOverlayState {
        picker: ThemePickerState::new(initial_id),
        catalog,
        tokens,
        committed_theme,
        bridge: bridge.clone(),
        platform,
        worker,
        preview_loader,
        image_cache,
        images: RefCell::new(BTreeMap::new()),
        loading_previews: RefCell::new(BTreeSet::new()),
        failed_previews: RefCell::new(BTreeSet::new()),
        handle: Arc::clone(&handle_slot),
        on_click,
        on_hover,
    };
    let handle = app.overlay(spec, state);
    drop(handle_slot.set(handle.clone()));

    let action_handle = handle.clone();
    bridge.on_action(move |action| match action {
        TOGGLE_ACTION => {
            action_handle.update(|s, tx| {
                s.dispatch(ThemePickerEvent::Toggle, tx);
                tx.instant();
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
                tx.instant();
            }
        });
    });

    handle
}

fn theme_view(state: &ThemeOverlayState, cx: &mut rune::Cx<ThemeOverlayState>) -> El {
    let (w, h) = cx.window_size();
    let layout = state.layout(w, h);
    let previews = state.load_visible_previews();
    render_theme_picker_interactive(
        &state.picker,
        &state.catalog,
        &state.tokens,
        &layout,
        &previews,
        Some(&state.on_click),
        Some(&state.on_hover),
    )
}

fn on_theme_outside_press(
    state: &mut ThemeOverlayState,
    _button: rune::PointerButton,
    tx: &mut Tx,
) {
    if state.picker.is_open() {
        state.dispatch(ThemePickerEvent::Dismiss, tx);
        tx.instant();
    }
}

fn on_theme_key(state: &mut ThemeOverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !state.picker.is_open() {
        return false;
    }
    match &ev.key {
        Key::Escape => {
            state.dispatch(ThemePickerEvent::Escape, tx);
            tx.instant();
            true
        }
        Key::Enter => {
            state.dispatch(ThemePickerEvent::Commit, tx);
            tx.instant();
            true
        }
        Key::Left => {
            state.dispatch(ThemePickerEvent::Move(-1), tx);
            tx.instant();
            true
        }
        Key::Right => {
            state.dispatch(ThemePickerEvent::Move(1), tx);
            tx.instant();
            true
        }
        Key::Tab => {
            let delta = if ev.mods.shift { -1 } else { 1 };
            state.dispatch(ThemePickerEvent::Move(delta), tx);
            tx.instant();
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
