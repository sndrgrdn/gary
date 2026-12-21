//! Floating Rune overlay host wrapping [`LauncherMachine`] with zero-race content sizing.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use gary_shell::live::{LiveAppState, LiveShellBridge};
use gary_shell::now_wall;
use gary_types::{
    AwakeMode, InstalledApp, InvariantViolation, Platform, PowerAction, Rect, SurfaceLayer, ensure,
};
use gary_ui::ThemeTokens;
use rune::{
    Align, App, DisplayTarget, El, Key, KeyEvent, KeyPolicy, OverlayHandle, OverlayInput,
    OverlayLevel, OverlayOptions, OverlaySpec, Pixels, ScreenEdge, Tx, WindowBackdrop,
};

use crate::frecency::FrecencyStore;
use crate::fx::{FxBridge, FxRates};
use crate::search::{AppEntry, BuiltInCommand, LauncherRow};
use crate::state::{LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase};
use crate::view::{ActivateRowFn, LAUNCHER_WIDTH, SEARCH_BAR_HEIGHT, render_launcher_interactive};

const LAUNCHER_MAX_HEIGHT: f32 = 520.0;
const ICON_SIZE: f64 = 18.0;
const ICON_SCALE: usize = 2;
const MAX_ICON_CACHE: usize = 128;
const MAX_PASTE_CHARS: usize = 512;
const DEFAULT_DISPLAY_HEIGHT: f32 = 900.0;
const MIN_TOP_MARGIN: f32 = 80.0;
const TOP_MARGIN_RATIO: f32 = 0.22;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelFocus {
    Hidden,
    Waiting,
    Focused,
}

struct LauncherCore {
    machine: LauncherMachine,
    focus: PanelFocus,
    tokens: ThemeTokens,
    bridge: LiveShellBridge,
    platform: Arc<dyn Platform>,
    frecency_path: PathBuf,
    fx_path: PathBuf,
    fx_bridge: FxBridge,
    icon_cache: BTreeMap<String, Pixels>,
}

impl LauncherCore {
    fn resolve_visible_icons(&mut self) -> BTreeMap<String, Pixels> {
        let paths: Vec<String> = match self.machine.phase() {
            LauncherPhase::Hidden => return BTreeMap::new(),
            LauncherPhase::Open { results, .. } => results
                .iter()
                .filter_map(|row| match row {
                    LauncherRow::App(app) => Some(app.path.clone()),
                    LauncherRow::Math(_) | LauncherRow::Command(_) => None,
                })
                .collect(),
        };
        let mut out = BTreeMap::new();
        for path in paths {
            if let Some(pixels) = self.resolve_app_icon(&path) {
                out.insert(path, pixels);
            }
        }
        out
    }

    fn resolve_app_icon(&mut self, path: &str) -> Option<Pixels> {
        if let Some(pixels) = self.icon_cache.get(path) {
            return Some(pixels.clone());
        }
        let raster = self
            .platform
            .rasterize_app_icon(path, ICON_SIZE, ICON_SCALE)?;
        let pixels = Pixels::from_rgba(raster.width, raster.height, raster.rgba);
        while self.icon_cache.len() >= MAX_ICON_CACHE {
            drop(self.icon_cache.pop_first());
        }
        self.icon_cache.insert(path.to_owned(), pixels.clone());
        Some(pixels)
    }

    fn refresh_context_on_open(&mut self, now_unix: u64) {
        let apps = installed_to_entries(self.platform.installed_apps());
        drop(self.machine.step(LauncherEvent::SetApps(apps), now_unix));
        let offset = self.platform.local_utc_offset_secs();
        drop(
            self.machine
                .step(LauncherEvent::SetUtcOffset(offset), now_unix),
        );
    }

    fn start_fx_refresh(&mut self, now_unix: u64, handle: &OverlayHandle<LauncherOverlayState>) {
        let fx_handle = handle.clone();
        self.fx_bridge = FxBridge::refresh_if_stale(self.fx_path.clone(), now_unix, move |rates| {
            fx_handle.update(move |s, tx| {
                s.apply_fx_rates(rates);
                tx.instant();
            });
        });
    }
}

/// Overlay state owning the interior-mutable [`LauncherCore`] and overlay handle slot.
pub struct LauncherOverlayState {
    core: RefCell<LauncherCore>,
    handle: Arc<OnceLock<OverlayHandle<Self>>>,
    on_activate: ActivateRowFn,
}

impl LauncherOverlayState {
    /// Checks state-machine, focus-phase, and bounded icon-cache invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let core = self.core.borrow();
        ensure(
            core.icon_cache.len() <= MAX_ICON_CACHE,
            "LauncherOverlayState",
            || {
                format!(
                    "icon_cache length {} exceeds {MAX_ICON_CACHE}",
                    core.icon_cache.len()
                )
            },
        )?;
        let focus_matches = (core.focus == PanelFocus::Hidden) == !core.machine.is_open();
        ensure(focus_matches, "LauncherOverlayState", || {
            format!(
                "focus {:?} diverges from machine.is_open() == {}",
                core.focus,
                core.machine.is_open()
            )
        })?;
        core.machine.check_invariants()
    }

    /// Toggles the launcher open or closed, refreshing apps, timezone, and FX when opening.
    pub fn toggle(&mut self, tx: &mut Tx) {
        let now_unix = now_unix_secs();
        let (opened, effects) = {
            let mut core = self.core.borrow_mut();
            let was_open = core.machine.is_open();
            if !was_open {
                core.refresh_context_on_open(now_unix);
            }
            let effects = core.machine.step(LauncherEvent::Toggle, now_unix);
            (!was_open && core.machine.is_open(), effects)
        };
        if opened {
            let handle = self.handle.get().cloned();
            if let Some(handle) = handle {
                self.core.borrow_mut().start_fx_refresh(now_unix, &handle);
            }
        }
        self.apply_effects(effects, tx);
    }

    /// Updates the Tinted Glass palette tokens derived from a live theme change.
    pub fn set_tokens(&mut self, tokens: ThemeTokens) {
        self.core.borrow_mut().tokens = tokens;
    }

    fn apply_fx_rates(&mut self, rates: FxRates) {
        let now_unix = now_unix_secs();
        let mut core = self.core.borrow_mut();
        drop(
            core.machine
                .step(LauncherEvent::SetFxRates(rates), now_unix),
        );
    }

    fn dispatch(&mut self, event: LauncherEvent, tx: &mut Tx) {
        let is_nav = matches!(event, LauncherEvent::MoveSelection(_));
        let now_unix = now_unix_secs();
        let (effects, scroll_key) = {
            let mut core = self.core.borrow_mut();
            let effects = core.machine.step(event, now_unix);
            let scroll_key = is_nav.then(|| core.machine.selected_row_key()).flatten();
            (effects, scroll_key)
        };
        self.apply_effects(effects, tx);
        if let Some(key) = scroll_key {
            tx.scroll_into_view(key);
        }
    }

    fn paste_from_clipboard(&mut self, tx: &mut Tx) {
        let raw = self.core.borrow().platform.read_clipboard_text();
        let Some(raw) = raw else {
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
                    let margin = {
                        let mut core = self.core.borrow_mut();
                        core.focus = PanelFocus::Waiting;
                        top_margin_for_display(core.bridge.display_frame_for_pointer())
                    };
                    if let Some(handle) = self.handle.get() {
                        handle.set_display(DisplayTarget::UnderPointer);
                        handle.place(ScreenEdge::Top, margin);
                        handle.show();
                        handle.request_keys();
                    }
                }
                LauncherEffect::Hide => {
                    self.core.borrow_mut().focus = PanelFocus::Hidden;
                    if let Some(handle) = self.handle.get() {
                        handle.release_keys();
                        handle.hide();
                    }
                }
                LauncherEffect::CopyClipboard(text) => {
                    let _ok = self.core.borrow().platform.write_clipboard_text(&text);
                }
                LauncherEffect::LaunchApp { path, .. } => {
                    if let Err(err) = self.core.borrow().platform.activate_app(&path) {
                        eprintln!("gary-launcher: launch {path}: {err}");
                    }
                }
                LauncherEffect::RevealInFinder(path) => {
                    if let Err(err) = self.core.borrow().platform.reveal_in_finder(&path) {
                        eprintln!("gary-launcher: reveal {path}: {err}");
                    }
                }
                LauncherEffect::RunCommand(cmd) => {
                    let (platform, bridge) = {
                        let core = self.core.borrow();
                        (Arc::clone(&core.platform), core.bridge.clone())
                    };
                    run_command(cmd, platform.as_ref(), &bridge);
                }
                LauncherEffect::SaveFrecency => {
                    let core = self.core.borrow();
                    if let Err(err) = core.machine.frecency().save(&core.frecency_path) {
                        eprintln!("gary-launcher: save frecency: {err}");
                    }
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
    let fx_path = paths.support_dir.join("launcher-fx.json");
    let platform = bridge.platform();
    let tokens = ThemeTokens::from_theme(&bridge.theme());
    let level = platform.window_level(SurfaceLayer::Notch).saturating_add(1);
    let initial_margin = top_margin_for_display(bridge.display_frame_for_pointer());

    let frecency = FrecencyStore::load(&frecency_path);
    let mut machine = LauncherMachine::new(Vec::new(), frecency);
    let cached_fx = FxRates::load(&fx_path);
    let now_unix = now_unix_secs();
    drop(machine.step(LauncherEvent::SetFxRates(cached_fx), now_unix));
    drop(machine.step(
        LauncherEvent::SetUtcOffset(platform.local_utc_offset_secs()),
        now_unix,
    ));

    let handle_slot: Arc<OnceLock<OverlayHandle<LauncherOverlayState>>> = Arc::new(OnceLock::new());
    let activate_slot = Arc::clone(&handle_slot);
    let on_activate: ActivateRowFn = Arc::new(move |idx| {
        if let Some(handle) = activate_slot.get() {
            handle.update(move |state, tx| {
                state.dispatch(LauncherEvent::SelectIndex(idx), tx);
                tx.instant();
            });
        }
    });

    let mut spec = OverlaySpec::new(
        "gary-launcher",
        (LAUNCHER_WIDTH, SEARCH_BAR_HEIGHT),
        launcher_view,
    )
    .edge(ScreenEdge::Top)
    .align(Align::Center)
    .margin(initial_margin)
    .interactive(true)
    .macos_level(level)
    .window_backdrop(WindowBackdrop::None)
    .release_gpu_when_hidden()
    .fit_content_height()
    .min_size((LAUNCHER_WIDTH, 1.0))
    .max_size((LAUNCHER_WIDTH, LAUNCHER_MAX_HEIGHT))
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
        core: RefCell::new(LauncherCore {
            machine,
            focus: PanelFocus::Hidden,
            tokens,
            bridge: bridge.clone(),
            platform,
            frecency_path,
            fx_path,
            fx_bridge: FxBridge::default(),
            icon_cache: BTreeMap::new(),
        }),
        handle: Arc::clone(&handle_slot),
        on_activate,
    };
    let handle = app.overlay(spec, state);
    drop(handle_slot.set(handle.clone()));

    let action_handle = handle.clone();
    bridge.on_action(move |action| {
        if action == "gary-launcher:toggle" {
            action_handle.update(|state, tx| {
                state.toggle(tx);
                tx.instant();
            });
        }
    });

    let theme_handle = handle.clone();
    bridge.on_theme(move |theme| {
        let next_tokens = ThemeTokens::from_theme(theme);
        theme_handle.update(move |state, tx| {
            state.set_tokens(next_tokens);
            tx.instant();
        });
    });

    handle
}

fn launcher_view(state: &LauncherOverlayState, _cx: &mut rune::Cx<LauncherOverlayState>) -> El {
    let mut core = state.core.borrow_mut();
    let icons = core.resolve_visible_icons();
    render_launcher_interactive(
        core.machine.phase(),
        &core.tokens,
        &icons,
        Some(&state.on_activate),
    )
}

#[derive(Debug, PartialEq)]
enum KeyAction {
    Dispatch(LauncherEvent),
    Paste,
}

fn map_command_char(ch: char) -> Option<KeyAction> {
    match ch.to_ascii_lowercase() {
        'a' => Some(KeyAction::Dispatch(LauncherEvent::SelectAll)),
        'c' => Some(KeyAction::Dispatch(LauncherEvent::CopySelected)),
        'v' => Some(KeyAction::Paste),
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
        Key::Command(ch) if !ev.mods.shift && !ev.mods.alt => map_command_char(*ch),
        Key::Text(s) if ev.mods.cmd && !ev.mods.shift && !ev.mods.alt => {
            let mut chars = s.chars();
            let ch = chars.next()?;
            chars.next().is_none().then(|| map_command_char(ch))?
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl => {
            let cleaned: String = s.chars().filter(|ch| !ch.is_control()).collect();
            (!cleaned.is_empty()).then_some(KeyAction::Dispatch(LauncherEvent::InsertText(cleaned)))
        }
        _ => None,
    }
}

fn on_launcher_key(state: &mut LauncherOverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !state.core.borrow().machine.is_open() {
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
    let should_dismiss = {
        let mut core = state.core.borrow_mut();
        let (next, dismiss) = step_panel_focus(core.focus, focused);
        core.focus = next;
        dismiss
    };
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
        .take(MAX_PASTE_CHARS)
        .collect()
}

fn run_command(cmd: BuiltInCommand, platform: &dyn Platform, bridge: &LiveShellBridge) {
    let power = match cmd {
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
        BuiltInCommand::ReloadGary => {
            bridge.reload_config();
            None
        }
        BuiltInCommand::QuitGary => {
            bridge.quit();
            None
        }
    };
    if let Some(action) = power
        && let Err(err) = platform.power_action(action)
    {
        eprintln!("gary-launcher: power action {action:?}: {err}");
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

fn now_unix_secs() -> u64 {
    u64::try_from((now_wall().as_micros() / 1_000_000).max(0)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use gary_types::Rect;
    use rune::{Key, KeyEvent, Mods};
    use tear_pbt::prelude::*;

    use super::{
        KeyAction, MAX_PASTE_CHARS, MIN_TOP_MARGIN, PanelFocus, map_key_action,
        sanitize_paste_text, step_panel_focus, top_margin_for_display,
    };
    use crate::state::LauncherEvent;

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
            prop_assert!(cleaned.chars().count() <= MAX_PASTE_CHARS);
            prop_assert!(cleaned.chars().all(|ch| !ch.is_control()));
            prop_assert_eq!(cleaned.chars().count(), count.min(MAX_PASTE_CHARS));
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
        })
        .check();
    }
}
