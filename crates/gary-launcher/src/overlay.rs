//! Minimal Spotlight-style Tinted Glass Rune overlay wrapping [`LauncherMachine`].

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gary_shell::live::{LiveAppState, LiveShellBridge};
use gary_shell::now_wall;
use gary_types::{
    AwakeMode, InstalledApp, InvariantViolation, Platform, PowerAction, Rect, SurfaceLayer, ensure,
};
use gary_ui::{GlassKind, ThemeTokens, glass_surface_with_kind, hairline};
use rune::{
    Align, App, Cursor, Curve, DisplayTarget, Easing, El, Key, KeyEvent, KeyPolicy, OverlayHandle,
    OverlayInput, OverlayOptions, OverlaySpec, Pixels, ScreenEdge, SurfaceFit, TextEdit, TextStyle,
    Tx, col, el, row, text, text_input,
};

use crate::frecency::FrecencyStore;
use crate::fx::{FxBridge, FxRates};
use crate::search::{AppEntry, BuiltInCommand, LauncherRow};
use crate::state::{LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase};

/// Fixed horizontal width of the Spotlight launcher card in logical points.
pub const LAUNCHER_WIDTH: f32 = 580.0;

const CARD_RADIUS: f32 = 16.0;
const CARD_PX: f32 = 14.0;
const CARD_PY: f32 = 12.0;
const CARD_GAP: f32 = 8.0;
const INPUT_ROW_HEIGHT: f32 = 32.0;
const INPUT_BAR_HEIGHT: f32 = CARD_PY + INPUT_ROW_HEIGHT + CARD_PY;
const HAIRLINE_HEIGHT: f32 = 1.0;
const ROW_HEIGHT: f32 = 40.0;
const ICON_SIZE: f32 = 24.0;
const ICON_SCALE: usize = 2;
const MAX_ICON_CACHE: usize = 128;
const INPUT_KEY: &str = "launcher-query";
const PLACEHOLDER_TEXT: &str = "Search apps, math, conversions, commands...";
const DEFAULT_DISPLAY_HEIGHT: f32 = 900.0;
const MIN_TOP_MARGIN: f32 = 80.0;
const TOP_MARGIN_RATIO: f32 = 0.22;

struct LauncherCore {
    machine: LauncherMachine,
    tokens: ThemeTokens,
    bridge: LiveShellBridge,
    platform: Arc<dyn Platform>,
    frecency_path: PathBuf,
    fx_path: PathBuf,
    fx_bridge: FxBridge,
    icon_cache: BTreeMap<String, Pixels>,
    last_height: f32,
}

impl LauncherCore {
    fn sync_height(&mut self, handle: &OverlayHandle<LauncherOverlayState>) {
        let next_h = card_height(self.row_count());
        if (next_h - self.last_height).abs() > 0.5 {
            self.last_height = next_h;
            handle.resize((LAUNCHER_WIDTH, next_h));
        }
    }

    fn row_count(&self) -> usize {
        match self.machine.phase() {
            LauncherPhase::Hidden => 0,
            LauncherPhase::Open { results, .. } => results.len(),
        }
    }

    fn resolve_app_icon(&mut self, path: &str) -> Option<Pixels> {
        if let Some(pixels) = self.icon_cache.get(path) {
            return Some(pixels.clone());
        }
        let raster = self
            .platform
            .rasterize_app_icon(path, f64::from(ICON_SIZE), ICON_SCALE)?;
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

/// Overlay state owning the launcher [`TextEdit`] and interior-mutable [`LauncherCore`].
pub struct LauncherOverlayState {
    input: TextEdit,
    core: RefCell<LauncherCore>,
    handle: Rc<OnceLock<OverlayHandle<Self>>>,
}

impl LauncherOverlayState {
    /// Checks state-machine and bounded icon-cache invariants.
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
        core.machine.check_invariants()
    }

    /// Toggles the launcher open or closed, refreshing apps/timezone/FX when opening.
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
        if let Some(handle) = self.handle.get() {
            core.sync_height(handle);
        }
    }

    fn dispatch(&mut self, event: LauncherEvent, tx: &mut Tx) {
        self.sync_query_from_input();
        let now_unix = now_unix_secs();
        let effects = self.core.borrow_mut().machine.step(event, now_unix);
        self.apply_effects(effects, tx);
    }

    fn apply_effects(&mut self, effects: Vec<LauncherEffect>, tx: &mut Tx) {
        for effect in effects {
            match effect {
                LauncherEffect::Show => {
                    self.input.replace_text("");
                    self.input.focused = true;
                    if let Some(handle) = self.handle.get() {
                        let (margin, height) = {
                            let mut core = self.core.borrow_mut();
                            let margin =
                                top_margin_for_display(core.bridge.display_frame_for_pointer());
                            let height = card_height(core.row_count());
                            core.last_height = height;
                            (margin, height)
                        };
                        handle.set_display(DisplayTarget::UnderPointer);
                        handle.place(ScreenEdge::Top, margin);
                        handle.resize((LAUNCHER_WIDTH, height));
                        handle.show();
                        handle.request_keys();
                    }
                    tx.focus(INPUT_KEY, false);
                }
                LauncherEffect::Hide => {
                    self.input.replace_text("");
                    self.input.focused = false;
                    self.core.borrow_mut().last_height = INPUT_BAR_HEIGHT;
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
        if let Some(handle) = self.handle.get() {
            self.core.borrow_mut().sync_height(handle);
        }
    }

    fn sync_query_from_input(&self) {
        let mut core = self.core.borrow_mut();
        let needs_sync = match core.machine.phase() {
            LauncherPhase::Hidden => false,
            LauncherPhase::Open { query, .. } => query != &self.input.text,
        };
        if needs_sync {
            let now_unix = now_unix_secs();
            drop(
                core.machine
                    .step(LauncherEvent::SetQuery(self.input.text.clone()), now_unix),
            );
            if let Some(handle) = self.handle.get() {
                core.sync_height(handle);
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

    let handle_slot: Rc<OnceLock<OverlayHandle<LauncherOverlayState>>> = Rc::new(OnceLock::new());
    let mut spec = OverlaySpec::new(
        "gary-launcher",
        (LAUNCHER_WIDTH, INPUT_BAR_HEIGHT),
        launcher_view,
    )
    .edge(ScreenEdge::Top)
    .align(Align::Center)
    .margin(initial_margin)
    .interactive(true)
    .macos_level(level)
    .options(OverlayOptions {
        display: DisplayTarget::UnderPointer,
        keys: KeyPolicy::OnDemand,
        input: OverlayInput::All,
        prewarm: true,
        ..OverlayOptions::default()
    });
    spec.on_key = Some(on_launcher_key);
    spec.on_outside_press = Some(on_launcher_outside_press);

    let state = LauncherOverlayState {
        input: TextEdit::default(),
        core: RefCell::new(LauncherCore {
            machine,
            tokens,
            bridge: bridge.clone(),
            platform,
            frecency_path,
            fx_path,
            fx_bridge: FxBridge::default(),
            icon_cache: BTreeMap::new(),
            last_height: INPUT_BAR_HEIGHT,
        }),
        handle: Rc::clone(&handle_slot),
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
    state.sync_query_from_input();

    let (tokens, rows, selected, confirming) = {
        let core = state.core.borrow();
        let (rows, selected, confirming) = match core.machine.phase() {
            LauncherPhase::Hidden => (Vec::new(), 0, None),
            LauncherPhase::Open {
                results,
                selected,
                confirming,
                ..
            } => (results.clone(), *selected, *confirming),
        };
        (core.tokens, rows, selected, confirming)
    };

    let input_row = row().w_full().h(INPUT_ROW_HEIGHT).items_center().child(
        text_input(&state.input, TextStyle::new(17.0, 400.0))
            .key(INPUT_KEY)
            .label("Launcher search")
            .single_line()
            .grow(1.0)
            .shrink()
            .color(tokens.fg)
            .caret_color(tokens.accent)
            .placeholder(PLACEHOLDER_TEXT, tokens.fg_muted)
            .on_edit(|s: &mut LauncherOverlayState| &mut s.input)
            .on_input_key(on_launcher_key),
    );

    let mut children = Vec::with_capacity(if rows.is_empty() { 1 } else { 2 });
    children.push(input_row);

    if !rows.is_empty() {
        let mut row_els = Vec::with_capacity(rows.len());
        let mut core = state.core.borrow_mut();
        for (idx, item) in rows.iter().enumerate() {
            let is_selected = idx == selected;
            let row_el = render_row(&mut core, item, idx, is_selected, confirming);
            row_els.push(row_el);
        }
        drop(core);

        let results_section = col()
            .w_full()
            .gap(CARD_GAP)
            .child(hairline(&tokens))
            .child(col().w_full().children(row_els));
        children.push(results_section);
    }

    glass_surface_with_kind(
        &tokens,
        GlassKind::Glass,
        LAUNCHER_WIDTH,
        CARD_RADIUS,
        CARD_PX,
        CARD_PY,
        CARD_GAP,
        children,
    )
}

fn render_row(
    core: &mut LauncherCore,
    item: &LauncherRow,
    idx: usize,
    selected: bool,
    confirming: Option<BuiltInCommand>,
) -> El {
    let tokens = core.tokens;
    let hover_anim = Curve::tween_proportional(0.1, Easing::EASE_OUT);
    let hover_fill = if selected {
        tokens.selected_hover
    } else {
        tokens.hover
    };

    let mut r = row()
        .key(format!("launcher-row-{idx}"))
        .w_full()
        .h(ROW_HEIGHT)
        .px(10.0)
        .gap(10.0)
        .radius(8.0)
        .items_center()
        .cursor(Cursor::Pointer)
        .hover(hover_fill)
        .press(tokens.press)
        .hover_motion(hover_anim, hover_anim)
        .on_press(move |s: &mut LauncherOverlayState, tx: &mut Tx| {
            s.dispatch(LauncherEvent::SelectIndex(idx), tx);
        });

    if selected {
        r = r.fill(tokens.selected).focus_selected(true);
    }

    match item {
        LauncherRow::Math(m) => r
            .label(m.display.as_str())
            .child(
                el().size(ICON_SIZE, ICON_SIZE)
                    .shrink_by(0.0)
                    .radius(6.0)
                    .fill(tokens.hover)
                    .center()
                    .child(
                        text("=")
                            .font(TextStyle::new(14.0, 600.0))
                            .color(tokens.accent)
                            .nowrap(),
                    ),
            )
            .child(
                text(m.display.as_str())
                    .grow(1.0)
                    .font(TextStyle::new(16.0, 600.0).features("'tnum' 1"))
                    .color(tokens.fg)
                    .nowrap()
                    .truncate(),
            )
            .child(
                text("Copy")
                    .font(TextStyle::new(11.0, 500.0))
                    .color(tokens.fg_muted)
                    .nowrap()
                    .shrink_by(0.0),
            ),
        LauncherRow::App(app) => {
            let icon = match core.resolve_app_icon(&app.path) {
                Some(pixels) => el()
                    .size(ICON_SIZE, ICON_SIZE)
                    .shrink_by(0.0)
                    .pixels_fit(&pixels, SurfaceFit::Fit),
                None => el()
                    .size(ICON_SIZE, ICON_SIZE)
                    .shrink_by(0.0)
                    .radius(6.0)
                    .fill(tokens.hover),
            };
            r.label(app.name.as_str()).child(icon).child(
                text(app.name.as_str())
                    .grow(1.0)
                    .font(TextStyle::new(14.0, if selected { 500.0 } else { 400.0 }))
                    .color(tokens.fg)
                    .nowrap()
                    .truncate(),
            )
        }
        LauncherRow::Command(cmd) => {
            let is_confirming = confirming == Some(*cmd);
            let title_text = if is_confirming {
                cmd.confirm_prompt()
            } else {
                cmd.title()
            };
            let title_color = if is_confirming {
                tokens.warn
            } else {
                tokens.fg
            };
            let indicator_color = if is_confirming {
                tokens.warn
            } else {
                tokens.fg_muted
            };
            r.label(title_text)
                .child(
                    el().size(ICON_SIZE, ICON_SIZE)
                        .shrink_by(0.0)
                        .radius(6.0)
                        .fill(tokens.hover)
                        .center()
                        .child(el().size(6.0, 6.0).radius(3.0).fill(indicator_color)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .gap(1.0)
                        .child(
                            text(title_text)
                                .font(TextStyle::new(
                                    13.5,
                                    if is_confirming || selected {
                                        600.0
                                    } else {
                                        500.0
                                    },
                                ))
                                .color(title_color)
                                .nowrap()
                                .truncate(),
                        )
                        .child(
                            text(cmd.subtitle())
                                .font(TextStyle::new(11.0, 400.0))
                                .color(tokens.fg_muted)
                                .nowrap()
                                .truncate(),
                        ),
                )
        }
    }
}

fn on_launcher_key(state: &mut LauncherOverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let event = match &ev.key {
        Key::Escape => LauncherEvent::Dismiss,
        Key::Up => LauncherEvent::MoveSelection(-1),
        Key::Down => LauncherEvent::MoveSelection(1),
        Key::Text(s) if ev.mods.ctrl && !ev.mods.cmd && s.eq_ignore_ascii_case("p") => {
            LauncherEvent::MoveSelection(-1)
        }
        Key::Text(s) if ev.mods.ctrl && !ev.mods.cmd && s.eq_ignore_ascii_case("n") => {
            LauncherEvent::MoveSelection(1)
        }
        Key::Enter if ev.mods.cmd => LauncherEvent::RevealSelected,
        Key::Enter => LauncherEvent::Submit,
        _ => return false,
    };
    state.dispatch(event, tx);
    true
}

fn on_launcher_outside_press(
    state: &mut LauncherOverlayState,
    _button: rune::PointerButton,
    tx: &mut Tx,
) {
    state.dispatch(LauncherEvent::Dismiss, tx);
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

fn card_height(row_count: usize) -> f32 {
    if row_count == 0 {
        INPUT_BAR_HEIGHT
    } else {
        INPUT_BAR_HEIGHT + HAIRLINE_HEIGHT + CARD_GAP + (row_count as f32 * ROW_HEIGHT) + CARD_GAP
    }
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
    use tear_pbt::prelude::*;

    use super::{
        HAIRLINE_HEIGHT, INPUT_BAR_HEIGHT, MIN_TOP_MARGIN, ROW_HEIGHT, card_height,
        top_margin_for_display,
    };

    #[tear_pbt::test]
    fn card_height_is_input_only_when_empty_and_expands_monotonically() {
        property(gens::usize_range(0..=8), |_cx, rows| {
            let h = card_height(rows);
            if rows == 0 {
                prop_assert_eq!(h, INPUT_BAR_HEIGHT);
            } else {
                prop_assert!(h > INPUT_BAR_HEIGHT + HAIRLINE_HEIGHT);
                let prev = card_height(rows - 1);
                if rows == 1 {
                    prop_assert!(h - prev >= ROW_HEIGHT);
                } else {
                    prop_assert_eq!(h - prev, ROW_HEIGHT);
                }
            }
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
}
