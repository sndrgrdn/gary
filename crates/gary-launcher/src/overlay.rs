//! Floating Rune overlay host wrapping [`LauncherMachine`] with zero-race content sizing.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, mpsc};

use gary_shell::live::{LiveAppState, LiveShellBridge};
use gary_shell::now_wall;
use gary_types::{
    AwakeMode, InstalledApp, InvariantViolation, Permission, Platform, PowerAction, Rect,
    SurfaceLayer, ensure,
};
use gary_ui::ThemeTokens;
use rune::{
    Align, App, DisplayTarget, El, Key, KeyEvent, KeyPolicy, OverlayHandle, OverlayInput,
    OverlayLevel, OverlayOptions, OverlaySpec, Pixels, ScreenEdge, Tx, WindowBackdrop,
};

use crate::calc_history::CalcHistoryStore;
use crate::emoji::EmojiPrefsStore;
use crate::frecency::FrecencyStore;
use crate::fx::{FX_STALE_SECS, FxBridge, FxRates};
use crate::prefs::LauncherPrefsStore;
use crate::search::{AppEntry, BuiltInCommand, LauncherRow};
use crate::state::{
    LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase, MAX_QUERY_CHARS,
};
use crate::view::{
    ActivateRowFn, LAUNCHER_SHADOW_PAD, LAUNCHER_WIDTH, SEARCH_BAR_HEIGHT,
    render_launcher_full_padded,
};

const LAUNCHER_MAX_HEIGHT: f32 = 520.0;
const OVERLAY_WIDTH: f32 = LAUNCHER_WIDTH + LAUNCHER_SHADOW_PAD * 2.0;
const OVERLAY_MAX_HEIGHT: f32 = LAUNCHER_MAX_HEIGHT + LAUNCHER_SHADOW_PAD * 2.0;
const ICON_SIZE: f64 = 18.0;
const ICON_SCALE: usize = 2;
const MAX_ICON_CACHE: usize = 128;
const DEFAULT_DISPLAY_HEIGHT: f32 = 900.0;
const MIN_TOP_MARGIN: f32 = 80.0;
const TOP_MARGIN_RATIO: f32 = 0.22;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelFocus {
    Hidden,
    Waiting,
    Focused,
}

/// Overlay state owning the launcher state machine, platform handles, and interior-mutable icon cache.
pub struct LauncherOverlayState {
    machine: LauncherMachine,
    focus: PanelFocus,
    shown_origin: Option<(f64, f64)>,
    rendered_height: Cell<f32>,
    tokens: ThemeTokens,
    bridge: LiveShellBridge,
    platform: Arc<dyn Platform>,
    frecency_path: PathBuf,
    prefs_path: PathBuf,
    emoji_prefs_path: PathBuf,
    calc_history_path: PathBuf,
    fx_path: PathBuf,
    calendar_updated_unix: u64,
    fx_bridge: FxBridge,
    fx_has_rates: bool,
    fx_updated_unix: u64,
    icon_cache: RefCell<BTreeMap<String, Pixels>>,
    pending_icons: RefCell<BTreeSet<String>>,
    failed_icons: RefCell<BTreeSet<String>>,
    icon_tx: mpsc::Sender<String>,
    handle: Arc<OnceLock<OverlayHandle<Self>>>,
    on_activate: ActivateRowFn,
}

impl LauncherOverlayState {
    fn queue_icon_paths(&self, paths: impl IntoIterator<Item = String>) {
        let cache = self.icon_cache.borrow();
        let mut pending = self.pending_icons.borrow_mut();
        let failed = self.failed_icons.borrow();
        for path in paths {
            if cache.contains_key(&path) || pending.contains(&path) || failed.contains(&path) {
                continue;
            }
            if self.icon_tx.send(path.clone()).is_ok() {
                pending.insert(path);
            }
        }
    }

    fn queue_missing_icons(&self) {
        let LauncherPhase::Open { results, .. } = self.machine.phase() else {
            return;
        };
        let paths = results.iter().filter_map(|row| match row {
            LauncherRow::App(app) => Some(app.path.clone()),
            LauncherRow::Math(_) | LauncherRow::Meeting(_) | LauncherRow::Command(_) => None,
        });
        self.queue_icon_paths(paths);
    }

    fn store_rasterized_icon(&self, path: String, pixels: Option<Pixels>) {
        self.pending_icons.borrow_mut().remove(&path);
        match pixels {
            Some(px) => {
                let mut cache = self.icon_cache.borrow_mut();
                while cache.len() >= MAX_ICON_CACHE {
                    drop(cache.pop_first());
                }
                cache.insert(path, px);
            }
            None => {
                self.failed_icons.borrow_mut().insert(path);
            }
        }
    }

    fn refresh_context_on_open(&mut self, now_unix: u64) {
        let apps = installed_to_entries(self.platform.installed_apps());
        drop(self.machine.step(LauncherEvent::SetApps(apps), now_unix));
        let offset = self.platform.local_utc_offset_secs();
        drop(
            self.machine
                .step(LauncherEvent::SetUtcOffset(offset), now_unix),
        );
        if now_unix.saturating_sub(self.calendar_updated_unix) > 60 {
            self.start_calendar_refresh(now_unix);
        }
    }

    fn start_calendar_refresh(&mut self, now_unix: u64) {
        self.calendar_updated_unix = now_unix;
        let Some(handle) = self.handle.get().cloned() else {
            return;
        };
        let platform = Arc::clone(&self.platform);
        spawn_background("gary-launcher-cal", move || {
            let snap = platform.calendar_snapshot();
            handle.update(move |state, tx| {
                let now = now_unix_secs();
                drop(state.machine.step(LauncherEvent::SetCalendar(snap), now));
                if state.machine.is_open() {
                    tx.instant();
                }
            });
        });
    }

    fn start_fx_refresh(&mut self, now_unix: u64, handle: &OverlayHandle<Self>) {
        let is_stale =
            !self.fx_has_rates || now_unix.saturating_sub(self.fx_updated_unix) > FX_STALE_SECS;
        let fx_handle = handle.clone();
        self.fx_bridge
            .refresh_if_needed(self.fx_path.clone(), is_stale, now_unix, move |rates| {
                fx_handle.update(move |s, tx| {
                    s.apply_fx_rates(rates);
                    tx.instant();
                });
            });
    }

    /// Checks state-machine, focus-phase, and bounded icon-cache invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let cache = self.icon_cache.try_borrow().map_err(|_| {
            InvariantViolation::new("LauncherOverlayState", "icon_cache is currently borrowed")
        })?;
        ensure(
            cache.len() <= MAX_ICON_CACHE,
            "LauncherOverlayState",
            || format!("icon_cache length {} exceeds {MAX_ICON_CACHE}", cache.len()),
        )?;
        drop(cache);
        let focus_matches = (self.focus == PanelFocus::Hidden) == !self.machine.is_open();
        ensure(focus_matches, "LauncherOverlayState", || {
            format!(
                "focus {:?} diverges from machine.is_open() == {}",
                self.focus,
                self.machine.is_open()
            )
        })?;
        ensure(
            self.machine.is_open() || self.shown_origin.is_none(),
            "LauncherOverlayState",
            || "shown_origin must be cleared while hidden".to_owned(),
        )?;
        let height = self.rendered_height.get();
        ensure(
            height.is_finite() && height >= SEARCH_BAR_HEIGHT,
            "LauncherOverlayState",
            || format!("rendered_height {height} is below {SEARCH_BAR_HEIGHT}"),
        )?;
        self.machine.check_invariants()
    }

    /// Toggles the launcher open or closed, refreshing apps, timezone, and FX when opening.
    pub fn toggle(&mut self, tx: &mut Tx) {
        let now_unix = now_unix_secs();
        let was_open = self.machine.is_open();
        if !was_open {
            self.refresh_context_on_open(now_unix);
        }
        let effects = self.machine.step(LauncherEvent::Toggle, now_unix);
        if !was_open && self.machine.is_open() {
            let handle = self.handle.get().cloned();
            if let Some(handle) = handle {
                self.start_fx_refresh(now_unix, &handle);
            }
        }
        self.apply_effects(effects, tx);
        tx.instant();
    }

    /// Updates the Tinted Glass palette tokens derived from a live theme change.
    pub fn set_tokens(&mut self, tokens: ThemeTokens) {
        self.tokens = tokens;
    }

    fn apply_fx_rates(&mut self, rates: FxRates) {
        self.fx_has_rates = !rates.rates.is_empty();
        self.fx_updated_unix = rates.updated_unix;
        let now_unix = now_unix_secs();
        drop(
            self.machine
                .step(LauncherEvent::SetFxRates(rates), now_unix),
        );
    }

    fn dispatch(&mut self, event: LauncherEvent, tx: &mut Tx) {
        let is_nav = matches!(event, LauncherEvent::MoveSelection(_));
        let now_unix = now_unix_secs();
        let effects = self.machine.step(event, now_unix);
        let scroll_key = is_nav.then(|| self.machine.selected_row_key()).flatten();
        self.apply_effects(effects, tx);
        if let Some(key) = scroll_key {
            tx.scroll_into_view(key);
        }
        tx.instant();
    }

    fn paste_from_clipboard(&mut self, tx: &mut Tx) {
        let Some(raw) = self.platform.read_clipboard_text() else {
            return;
        };
        let cleaned = sanitize_paste_text(&raw);
        if !cleaned.is_empty() {
            self.dispatch(LauncherEvent::InsertText(cleaned), tx);
        }
    }

    fn apply_effects(&mut self, effects: Vec<LauncherEffect>, _tx: &mut Tx) {
        for effect in effects {
            match effect {
                LauncherEffect::Show => {
                    self.focus = PanelFocus::Waiting;
                    let display = self.bridge.display_frame_for_pointer();
                    let margin = top_margin_for_display(display);
                    self.shown_origin = origin_for_display(display, margin);
                    self.bridge.set_desktop_click_active(true);
                    if let Some(handle) = self.handle.get() {
                        handle.set_display(DisplayTarget::UnderPointer);
                        handle.place(ScreenEdge::Top, (margin - LAUNCHER_SHADOW_PAD).max(0.0));
                        handle.show();
                        handle.request_keys();
                    }
                }
                LauncherEffect::Hide => {
                    self.focus = PanelFocus::Hidden;
                    self.shown_origin = None;
                    self.bridge.set_desktop_click_active(false);
                    if let Some(handle) = self.handle.get() {
                        handle.release_keys();
                        handle.hide();
                    }
                }
                LauncherEffect::CopyClipboard(text) => {
                    let _ok = self.platform.write_clipboard_text(&text);
                }
                LauncherEffect::PasteText(text) => {
                    let platform = Arc::clone(&self.platform);
                    spawn_background("gary-launcher-paste", move || {
                        let _ok = platform.paste_text(&text);
                    });
                }
                LauncherEffect::OpenUrl(url) => {
                    let platform = Arc::clone(&self.platform);
                    spawn_background("gary-launcher-url", move || {
                        if let Err(err) = platform.open_url(&url) {
                            eprintln!("gary-launcher: open_url {url}: {err}");
                        }
                    });
                }
                LauncherEffect::RequestCalendarAccess => {
                    let platform = Arc::clone(&self.platform);
                    let handle = self.handle.get().cloned();
                    spawn_background("gary-launcher-cal-auth", move || {
                        let _state = platform.permissions().request(Permission::Calendars);
                        let snap = platform.calendar_snapshot();
                        if let Some(handle) = handle {
                            handle.update(move |state, tx| {
                                let now = now_unix_secs();
                                drop(state.machine.step(LauncherEvent::SetCalendar(snap), now));
                                if state.machine.is_open() {
                                    tx.instant();
                                }
                            });
                        }
                    });
                }
                LauncherEffect::LaunchApp { path, .. } => {
                    let platform = Arc::clone(&self.platform);
                    spawn_background("gary-launcher-exec", move || {
                        if let Err(err) = platform.activate_app(&path) {
                            eprintln!("gary-launcher: launch {path}: {err}");
                        }
                    });
                }
                LauncherEffect::RevealInFinder(path) => {
                    let platform = Arc::clone(&self.platform);
                    spawn_background("gary-launcher-exec", move || {
                        if let Err(err) = platform.reveal_in_finder(&path) {
                            eprintln!("gary-launcher: reveal {path}: {err}");
                        }
                    });
                }
                LauncherEffect::RunCommand(cmd) => {
                    run_command(cmd, &self.platform, &self.bridge);
                }
                LauncherEffect::SaveFrecency => {
                    let store = self.machine.frecency().clone();
                    spawn_save_bg(
                        "gary-launcher-save",
                        "frecency",
                        &self.frecency_path,
                        move |p| store.save(p),
                    );
                }
                LauncherEffect::SavePrefs => {
                    let store = self.machine.prefs().clone();
                    spawn_save_bg(
                        "gary-launcher-save-prefs",
                        "prefs",
                        &self.prefs_path,
                        move |p| store.save(p),
                    );
                }
                LauncherEffect::SaveEmojiPrefs => {
                    let store = self.machine.emoji_prefs().clone();
                    spawn_save_bg(
                        "gary-launcher-save-emoji",
                        "emoji prefs",
                        &self.emoji_prefs_path,
                        move |p| store.save(p),
                    );
                }
                LauncherEffect::SaveCalcHistory => {
                    let store = self.machine.calc_history().clone();
                    spawn_save_bg(
                        "gary-launcher-save-hist",
                        "calc history",
                        &self.calc_history_path,
                        move |p| store.save(p),
                    );
                }
            }
        }
    }
}

/// Attaches the Spotlight Tinted Glass launcher overlay to the live shell's [`App`] and wires
/// daemon `"gary-launcher:toggle"` actions and live theme updates.
#[must_use]
pub fn attach_launcher_overlay(
    app: &mut App<LiveAppState>,
    bridge: LiveShellBridge,
) -> OverlayHandle<LauncherOverlayState> {
    let paths = bridge.paths();
    let frecency_path = paths.support_dir.join("launcher-frecency.json");
    let prefs_path = paths.config_dir.join("launcher.json");
    let emoji_prefs_path = paths.config_dir.join("emoji.json");
    let calc_history_path = paths.config_dir.join("calc-history.json");
    let fx_path = paths.support_dir.join("launcher-fx.json");
    let platform = bridge.platform();
    let tokens = ThemeTokens::from_theme(&bridge.theme());
    let level = platform.window_level(SurfaceLayer::Notch).saturating_add(1);
    let initial_margin = top_margin_for_display(bridge.display_frame_for_pointer());

    let frecency = FrecencyStore::load(&frecency_path);
    let now_unix = now_unix_secs();
    let prewarm_paths: Vec<String> = frecency
        .top_keys(now_unix, 16)
        .into_iter()
        .filter(|p| p.ends_with(".app"))
        .collect();
    let mut machine = LauncherMachine::new(Vec::new(), frecency);
    drop(machine.step(
        LauncherEvent::SetPrefs(LauncherPrefsStore::load(&prefs_path)),
        now_unix,
    ));
    drop(machine.step(
        LauncherEvent::SetEmojiPrefs(EmojiPrefsStore::load(&emoji_prefs_path)),
        now_unix,
    ));
    drop(machine.step(
        LauncherEvent::SetCalcHistory(CalcHistoryStore::load(&calc_history_path, now_unix)),
        now_unix,
    ));
    let cached_fx = FxRates::load(&fx_path);
    let fx_has_rates = !cached_fx.rates.is_empty();
    let fx_updated_unix = cached_fx.updated_unix;
    drop(machine.step(LauncherEvent::SetFxRates(cached_fx), now_unix));
    drop(machine.step(
        LauncherEvent::SetUtcOffset(platform.local_utc_offset_secs()),
        now_unix,
    ));

    let handle_slot: Arc<OnceLock<OverlayHandle<LauncherOverlayState>>> = Arc::new(OnceLock::new());
    let (icon_tx, icon_rx) = mpsc::channel::<String>();
    let icon_platform = Arc::clone(&platform);
    let icon_handle_slot = Arc::clone(&handle_slot);
    spawn_background("gary-launcher-icons", move || {
        while let Ok(path) = icon_rx.recv() {
            let pixels = icon_platform
                .rasterize_app_icon(&path, ICON_SIZE, ICON_SCALE)
                .map(|r| Pixels::from_rgba(r.width, r.height, r.rgba));
            if let Some(handle) = icon_handle_slot.get() {
                handle.update(move |state, tx| {
                    state.store_rasterized_icon(path, pixels);
                    if state.machine.is_open() {
                        tx.instant();
                    }
                });
            }
        }
    });
    let activate_slot = Arc::clone(&handle_slot);
    let on_activate: ActivateRowFn = Arc::new(move |idx| {
        if let Some(handle) = activate_slot.get() {
            handle.update(move |state, tx| {
                state.dispatch(LauncherEvent::SelectIndex(idx), tx);
            });
        }
    });

    let mut spec = OverlaySpec::new(
        "gary-launcher",
        (OVERLAY_WIDTH, SEARCH_BAR_HEIGHT + LAUNCHER_SHADOW_PAD * 2.0),
        launcher_view,
    )
    .edge(ScreenEdge::Top)
    .align(Align::Center)
    .margin((initial_margin - LAUNCHER_SHADOW_PAD).max(0.0))
    .interactive(true)
    .macos_level(level)
    .window_backdrop(WindowBackdrop::None)
    .release_gpu_when_hidden()
    .fit_content_height()
    .min_size((OVERLAY_WIDTH, 1.0))
    .max_size((OVERLAY_WIDTH, OVERLAY_MAX_HEIGHT))
    .options(OverlayOptions {
        display: DisplayTarget::UnderPointer,
        level: OverlayLevel::AboveOverlays,
        keys: KeyPolicy::OnDemand,
        input: OverlayInput::All,
        prewarm: true,
        ..OverlayOptions::default()
    });
    spec.on_key = Some(on_launcher_key);
    spec.on_outside_press = Some(on_launcher_outside_press);
    spec = spec.on_focus(on_launcher_focus);

    let state = LauncherOverlayState {
        machine,
        focus: PanelFocus::Hidden,
        shown_origin: None,
        rendered_height: Cell::new(SEARCH_BAR_HEIGHT),
        tokens,
        bridge: bridge.clone(),
        platform,
        frecency_path,
        prefs_path,
        emoji_prefs_path,
        calc_history_path,
        fx_path,
        calendar_updated_unix: 0,
        fx_bridge: FxBridge::default(),
        fx_has_rates,
        fx_updated_unix,
        icon_cache: RefCell::new(BTreeMap::new()),
        pending_icons: RefCell::new(BTreeSet::new()),
        failed_icons: RefCell::new(BTreeSet::new()),
        icon_tx,
        handle: Arc::clone(&handle_slot),
        on_activate,
    };
    let handle = app.overlay(spec, state);
    drop(handle_slot.set(handle.clone()));
    if !prewarm_paths.is_empty() {
        handle.update(move |state, _tx| {
            state.queue_icon_paths(prewarm_paths);
        });
    }

    let action_handle = handle.clone();
    bridge.on_action(move |action| match action {
        "gary-launcher:toggle" => {
            action_handle.update(|state, tx| {
                state.toggle(tx);
            });
        }
        "gary-launcher:emoji" => {
            action_handle.update(|state, tx| {
                state.dispatch(LauncherEvent::OpenEmojiDirect, tx);
            });
        }
        "gary-launcher:schedule" => {
            action_handle.update(|state, tx| {
                let now = now_unix_secs();
                state.start_calendar_refresh(now);
                state.dispatch(LauncherEvent::OpenScheduleDirect, tx);
            });
        }
        _ => {}
    });

    let theme_handle = handle.clone();
    bridge.on_theme(move |theme| {
        let next_tokens = ThemeTokens::from_theme(theme);
        theme_handle.update(move |state, tx| {
            state.set_tokens(next_tokens);
            if state.machine.is_open() {
                tx.instant();
            }
        });
    });

    let click_handle = handle.clone();
    bridge.on_desktop_click(move |x, y| {
        click_handle.update(move |state, tx| {
            if !state.machine.is_open() {
                return;
            }
            if let Some(origin) = state.shown_origin
                && !point_in_launcher_rect(
                    origin,
                    LAUNCHER_WIDTH,
                    state.rendered_height.get(),
                    x,
                    y,
                )
            {
                state.dispatch(LauncherEvent::Dismiss, tx);
            }
        });
    });

    handle
}

fn launcher_view(state: &LauncherOverlayState, cx: &mut rune::Cx<LauncherOverlayState>) -> El {
    state
        .rendered_height
        .set((cx.window_size().1 - LAUNCHER_SHADOW_PAD * 2.0).max(SEARCH_BAR_HEIGHT));
    state.queue_missing_icons();
    let icons = state.icon_cache.borrow();
    render_launcher_full_padded(
        state.machine.phase(),
        state.machine.sub_view(),
        state.machine.prefs(),
        state.machine.emoji_prefs(),
        state.machine.calc_history(),
        state.machine.calendar(),
        now_unix_secs(),
        state.machine.utc_offset_secs(),
        &state.tokens,
        &icons,
        Some(&state.on_activate),
    )
}

#[derive(Debug, PartialEq)]
enum KeyAction {
    Dispatch(LauncherEvent),
    Paste,
}

fn map_command_char(ch: char, shift: bool) -> Option<KeyAction> {
    match (ch.to_ascii_lowercase(), shift) {
        ('a', false) => Some(KeyAction::Dispatch(LauncherEvent::SelectAll)),
        ('c', false) => Some(KeyAction::Dispatch(LauncherEvent::CopySelected)),
        ('c', true) => Some(KeyAction::Dispatch(LauncherEvent::CopyFullMath)),
        ('v', false) => Some(KeyAction::Paste),
        ('f', true) => Some(KeyAction::Dispatch(LauncherEvent::ToggleFavorite)),
        ('p', true) => Some(KeyAction::Dispatch(LauncherEvent::TogglePinEmoji)),
        ('t', false) => Some(KeyAction::Dispatch(LauncherEvent::CycleSkinTone)),
        ('d', false) => Some(KeyAction::Dispatch(LauncherEvent::DeleteHistoryEntry)),
        _ => None,
    }
}

fn map_key_action(ev: &KeyEvent) -> Option<KeyAction> {
    match &ev.key {
        Key::Escape => Some(KeyAction::Dispatch(LauncherEvent::Dismiss)),
        Key::Up => Some(KeyAction::Dispatch(LauncherEvent::MoveSelection(-1))),
        Key::Down => Some(KeyAction::Dispatch(LauncherEvent::MoveSelection(1))),
        Key::Text(s) if ev.mods.ctrl && !ev.mods.cmd && s.eq_ignore_ascii_case("p") => {
            Some(KeyAction::Dispatch(LauncherEvent::MoveSelection(-1)))
        }
        Key::Text(s) if ev.mods.ctrl && !ev.mods.cmd && s.eq_ignore_ascii_case("n") => {
            Some(KeyAction::Dispatch(LauncherEvent::MoveSelection(1)))
        }
        Key::Enter if ev.mods.cmd => Some(KeyAction::Dispatch(LauncherEvent::RevealSelected)),
        Key::Enter => Some(KeyAction::Dispatch(LauncherEvent::Submit)),
        Key::Backspace if ev.mods.cmd => Some(KeyAction::Dispatch(LauncherEvent::ClearQuery)),
        Key::Backspace if ev.mods.alt => {
            Some(KeyAction::Dispatch(LauncherEvent::DeleteWordBackward))
        }
        Key::Backspace => Some(KeyAction::Dispatch(LauncherEvent::Backspace)),
        Key::Delete => Some(KeyAction::Dispatch(LauncherEvent::DeleteForward)),
        Key::Left if ev.mods.cmd => Some(KeyAction::Dispatch(LauncherEvent::MoveCaretHome)),
        Key::Right if ev.mods.cmd => Some(KeyAction::Dispatch(LauncherEvent::MoveCaretEnd)),
        Key::Left => Some(KeyAction::Dispatch(LauncherEvent::MoveCaretLeft)),
        Key::Right => Some(KeyAction::Dispatch(LauncherEvent::MoveCaretRight)),
        Key::Home => Some(KeyAction::Dispatch(LauncherEvent::MoveCaretHome)),
        Key::End => Some(KeyAction::Dispatch(LauncherEvent::MoveCaretEnd)),
        Key::Command(ch) if !ev.mods.alt && !ev.mods.ctrl => map_command_char(*ch, ev.mods.shift),
        Key::Text(s) if ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl => {
            let mut chars = s.chars();
            let ch = chars.next()?;
            chars
                .next()
                .is_none()
                .then(|| map_command_char(ch, ev.mods.shift))?
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl => {
            let cleaned: String = s.chars().filter(|ch| !ch.is_control()).collect();
            (!cleaned.is_empty()).then_some(KeyAction::Dispatch(LauncherEvent::InsertText(cleaned)))
        }
        _ => None,
    }
}

fn on_launcher_key(state: &mut LauncherOverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !state.machine.is_open() {
        return false;
    }
    let Some(action) = map_key_action(ev) else {
        return false;
    };
    match action {
        KeyAction::Dispatch(event) => state.dispatch(event, tx),
        KeyAction::Paste => state.paste_from_clipboard(tx),
    }
    true
}

fn step_panel_focus(focus: PanelFocus, focused: bool) -> (PanelFocus, bool) {
    match (focus, focused) {
        (PanelFocus::Waiting, true) => (PanelFocus::Focused, false),
        (PanelFocus::Focused, false) => (PanelFocus::Focused, true),
        (PanelFocus::Waiting, false) | (PanelFocus::Focused, true) | (PanelFocus::Hidden, _) => {
            (focus, false)
        }
    }
}

fn on_launcher_focus(state: &mut LauncherOverlayState, focused: bool, tx: &mut Tx) {
    let (next, should_dismiss) = step_panel_focus(state.focus, focused);
    state.focus = next;
    if should_dismiss {
        state.dispatch(LauncherEvent::Dismiss, tx);
    }
}

fn on_launcher_outside_press(
    state: &mut LauncherOverlayState,
    _button: rune::PointerButton,
    tx: &mut Tx,
) {
    state.dispatch(LauncherEvent::Dismiss, tx);
}

fn sanitize_paste_text(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_QUERY_CHARS)
        .collect()
}

fn spawn_background(name: &str, job: impl FnOnce() + Send + 'static) {
    if let Err(err) = std::thread::Builder::new().name(name.to_owned()).spawn(job) {
        eprintln!("gary-launcher: spawn {name}: {err}");
    }
}

fn spawn_save_bg(
    thread_name: &'static str,
    label: &'static str,
    path: &std::path::Path,
    save: impl FnOnce(&std::path::Path) -> Result<(), String> + Send + 'static,
) {
    let path = path.to_path_buf();
    spawn_background(thread_name, move || {
        if let Err(err) = save(&path) {
            eprintln!("gary-launcher: save {label}: {err}");
        }
    });
}

fn run_command(cmd: BuiltInCommand, platform: &Arc<dyn Platform>, bridge: &LiveShellBridge) {
    let power = match cmd {
        BuiltInCommand::EmojiPicker
        | BuiltInCommand::MySchedule
        | BuiltInCommand::JoinNextMeeting
        | BuiltInCommand::CalculatorHistory => None,
        BuiltInCommand::Camera => {
            bridge.emit_action("gary-camera:toggle");
            None
        }
        BuiltInCommand::LockScreen => Some(PowerAction::Lock),
        BuiltInCommand::Sleep => Some(PowerAction::Sleep),
        BuiltInCommand::Restart => Some(PowerAction::Restart),
        BuiltInCommand::ShutDown => Some(PowerAction::ShutDown),
        BuiltInCommand::StayAwakeOff => {
            bridge.set_stay_awake(AwakeMode::Off);
            None
        }
        BuiltInCommand::StayAwakeSystem => {
            bridge.set_stay_awake(AwakeMode::System);
            None
        }
        BuiltInCommand::StayAwakeDisplay => {
            bridge.set_stay_awake(AwakeMode::Display);
            None
        }
        BuiltInCommand::SwitchTheme => {
            bridge.emit_action("gary-theme:toggle");
            None
        }
        BuiltInCommand::NextWallpaper => {
            bridge.emit_action("gary-theme:next-wallpaper");
            None
        }
        BuiltInCommand::Equalizer => {
            bridge.emit_action("gary-equalizer:toggle");
            None
        }
        BuiltInCommand::ReloadGary => {
            bridge.reload_config();
            None
        }
        BuiltInCommand::QuitGary => {
            bridge.quit();
            None
        }
    };
    if let Some(action) = power {
        let platform = Arc::clone(platform);
        spawn_background("gary-launcher-exec", move || {
            if let Err(err) = platform.power_action(action) {
                eprintln!("gary-launcher: power action {action:?}: {err}");
            }
        });
    }
}

fn installed_to_entries(apps: Vec<InstalledApp>) -> Vec<AppEntry> {
    apps.into_iter()
        .map(|app| AppEntry {
            name: app.name,
            path: app.path,
            bundle_id: app.bundle_id,
        })
        .collect()
}

fn top_margin_for_display(display: Option<Rect>) -> f32 {
    let display_h = display.map_or(DEFAULT_DISPLAY_HEIGHT, |r| r.size.height as f32);
    (display_h * TOP_MARGIN_RATIO).round().max(MIN_TOP_MARGIN)
}

fn origin_for_display(display: Option<Rect>, margin: f32) -> Option<(f64, f64)> {
    let display = display?;
    let x = display.origin.x + ((display.size.width - f64::from(LAUNCHER_WIDTH)) * 0.5).max(0.0);
    let y = display.origin.y + f64::from(margin);
    Some((x, y))
}

fn point_in_launcher_rect(origin: (f64, f64), width: f32, height: f32, x: f64, y: f64) -> bool {
    let (ox, oy) = origin;
    x >= ox && x <= ox + f64::from(width) && y >= oy && y <= oy + f64::from(height)
}

fn now_unix_secs() -> u64 {
    u64::try_from((now_wall().as_micros() / 1_000_000).max(0)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use gary_types::Rect;
    use rune::{Key, KeyEvent, Mods};
    use tear_pbt::prelude::*;

    use super::{
        KeyAction, MIN_TOP_MARGIN, PanelFocus, map_key_action, point_in_launcher_rect,
        sanitize_paste_text, step_panel_focus, top_margin_for_display,
    };
    use crate::state::{LauncherEvent, MAX_QUERY_CHARS};

    fn key_event(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    fn no_mods() -> Mods {
        Mods::default()
    }

    fn cmd_mods() -> Mods {
        Mods {
            cmd: true,
            ..Mods::default()
        }
    }

    fn ctrl_mods() -> Mods {
        Mods {
            ctrl: true,
            ..Mods::default()
        }
    }

    fn alt_mods() -> Mods {
        Mods {
            alt: true,
            ..Mods::default()
        }
    }

    #[tear_pbt::test]
    fn sanitize_paste_strips_control_chars_and_bounds_length() {
        property(gens::usize_range(0..=700), |_cx, count| {
            let mut raw = String::new();
            for i in 0..count {
                if i % 5 == 0 {
                    raw.push('\n');
                }
                if i % 7 == 0 {
                    raw.push('\r');
                }
                raw.push(if i % 11 == 0 { 'é' } else { 'a' });
            }
            let cleaned = sanitize_paste_text(&raw);
            prop_assert!(cleaned.chars().count() <= MAX_QUERY_CHARS);
            prop_assert!(cleaned.chars().all(|ch| !ch.is_control()));
            prop_assert_eq!(cleaned.chars().count(), count.min(MAX_QUERY_CHARS));
        })
        .check();
    }

    #[tear_pbt::test]
    fn top_margin_respects_floor_and_ratio_across_displays() {
        property(
            gens::i32_range(100..=4000).map(f64::from),
            |_cx, display_h| {
                let margin = top_margin_for_display(Some(Rect::new(0.0, 0.0, 1440.0, display_h)));
                prop_assert!(margin >= MIN_TOP_MARGIN);
                prop_assert_eq!(margin.fract(), 0.0);
                let expected = (display_h as f32 * 0.22).round().max(MIN_TOP_MARGIN);
                prop_assert_eq!(margin, expected);
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn panel_focus_guards_initial_blur_and_dismisses_only_after_focus() {
        property(gens::constant(()), |_cx, ()| {
            prop_assert_eq!(
                step_panel_focus(PanelFocus::Waiting, false),
                (PanelFocus::Waiting, false)
            );
            let (after_gain, dismiss_on_gain) = step_panel_focus(PanelFocus::Waiting, true);
            prop_assert_eq!(after_gain, PanelFocus::Focused);
            prop_assert!(!dismiss_on_gain);

            prop_assert_eq!(
                step_panel_focus(after_gain, true),
                (PanelFocus::Focused, false)
            );
            prop_assert_eq!(
                step_panel_focus(after_gain, false),
                (PanelFocus::Focused, true)
            );

            prop_assert_eq!(
                step_panel_focus(PanelFocus::Hidden, false),
                (PanelFocus::Hidden, false)
            );
            prop_assert_eq!(
                step_panel_focus(PanelFocus::Hidden, true),
                (PanelFocus::Hidden, false)
            );
        })
        .check();
    }

    #[tear_pbt::test]
    fn map_key_action_covers_all_launcher_keys_and_chords() {
        property(gens::constant(()), |_cx, ()| {
            let cases = [
                (
                    key_event(Key::Escape, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::Dismiss)),
                ),
                (
                    key_event(Key::Up, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveSelection(-1))),
                ),
                (
                    key_event(Key::Down, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveSelection(1))),
                ),
                (
                    key_event(Key::Text("n".to_owned()), ctrl_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveSelection(1))),
                ),
                (
                    key_event(Key::Text("P".to_owned()), ctrl_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveSelection(-1))),
                ),
                (
                    key_event(Key::Enter, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::Submit)),
                ),
                (
                    key_event(Key::Enter, cmd_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::RevealSelected)),
                ),
                (
                    key_event(Key::Backspace, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::Backspace)),
                ),
                (
                    key_event(Key::Backspace, alt_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::DeleteWordBackward)),
                ),
                (
                    key_event(Key::Backspace, cmd_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::ClearQuery)),
                ),
                (
                    key_event(Key::Delete, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::DeleteForward)),
                ),
                (
                    key_event(Key::Left, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveCaretLeft)),
                ),
                (
                    key_event(Key::Right, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveCaretRight)),
                ),
                (
                    key_event(Key::Home, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveCaretHome)),
                ),
                (
                    key_event(Key::End, no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveCaretEnd)),
                ),
                (
                    key_event(Key::Left, cmd_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveCaretHome)),
                ),
                (
                    key_event(Key::Right, cmd_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::MoveCaretEnd)),
                ),
                (
                    key_event(Key::Command('a'), cmd_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::SelectAll)),
                ),
                (
                    key_event(Key::Command('c'), cmd_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::CopySelected)),
                ),
                (
                    key_event(Key::Command('v'), cmd_mods()),
                    Some(KeyAction::Paste),
                ),
                (
                    key_event(Key::Text("a".to_owned()), cmd_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::SelectAll)),
                ),
                (
                    key_event(Key::Text("C".to_owned()), cmd_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::CopySelected)),
                ),
                (
                    key_event(Key::Text("v".to_owned()), cmd_mods()),
                    Some(KeyAction::Paste),
                ),
                (
                    key_event(Key::Text("café".to_owned()), no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::InsertText(
                        "café".to_owned(),
                    ))),
                ),
                (
                    key_event(Key::Text(" ".to_owned()), no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::InsertText(
                        " ".to_owned(),
                    ))),
                ),
                (
                    key_event(Key::Text("a\nb".to_owned()), no_mods()),
                    Some(KeyAction::Dispatch(LauncherEvent::InsertText(
                        "ab".to_owned(),
                    ))),
                ),
                (key_event(Key::Text("\n".to_owned()), no_mods()), None),
                (key_event(Key::Text("x".to_owned()), ctrl_mods()), None),
                (key_event(Key::Command('x'), cmd_mods()), None),
                (
                    key_event(
                        Key::Command('a'),
                        Mods {
                            cmd: true,
                            shift: true,
                            ..Mods::default()
                        },
                    ),
                    None,
                ),
            ];
            for (ev, want) in cases {
                prop_assert_eq!(map_key_action(&ev), want);
            }
            let cmd_ctrl = Mods {
                cmd: true,
                ctrl: true,
                ..Mods::default()
            };
            for ch in ['a', 'c', 'v'] {
                prop_assert_eq!(map_key_action(&key_event(Key::Command(ch), cmd_ctrl)), None);
                prop_assert_eq!(
                    map_key_action(&key_event(Key::Text(ch.to_string()), cmd_ctrl)),
                    None
                );
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn point_in_launcher_rect_handles_interior_edges_outside_and_display_origin() {
        property(
            gens::tuple((
                gens::i32_range(-3000..=3000).map(f64::from),
                gens::i32_range(-2000..=2000).map(f64::from),
                gens::i32_range(52..=520).map(|h| h as f32),
            )),
            |_cx, (ox, oy, height)| {
                let width = 560.0_f32;
                let right = ox + f64::from(width);
                let bottom = oy + f64::from(height);
                let mid_x = ox + f64::from(width) * 0.5;
                let mid_y = oy + f64::from(height) * 0.5;

                prop_assert!(point_in_launcher_rect(
                    (ox, oy),
                    width,
                    height,
                    mid_x,
                    mid_y
                ));
                prop_assert!(point_in_launcher_rect((ox, oy), width, height, ox, oy));
                prop_assert!(point_in_launcher_rect(
                    (ox, oy),
                    width,
                    height,
                    right,
                    bottom
                ));
                prop_assert!(point_in_launcher_rect((ox, oy), width, height, right, oy));
                prop_assert!(point_in_launcher_rect((ox, oy), width, height, ox, bottom));

                prop_assert!(!point_in_launcher_rect(
                    (ox, oy),
                    width,
                    height,
                    ox - 0.5,
                    mid_y
                ));
                prop_assert!(!point_in_launcher_rect(
                    (ox, oy),
                    width,
                    height,
                    right + 0.5,
                    mid_y
                ));
                prop_assert!(!point_in_launcher_rect(
                    (ox, oy),
                    width,
                    height,
                    mid_x,
                    oy - 0.5
                ));
                prop_assert!(!point_in_launcher_rect(
                    (ox, oy),
                    width,
                    height,
                    mid_x,
                    bottom + 0.5
                ));
            },
        )
        .check();
    }
}
