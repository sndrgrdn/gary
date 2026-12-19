//! Shared zero-animation floating macOS Rune overlay window host for native Gary clients
//! (`gary-launcher`, `gary-theme`).

use std::sync::{Arc, OnceLock, mpsc};

use rune::{
    Align, App, AppHandle, AppSpec, Cx, DisplayTarget, El, Key, KeyEvent, KeyPolicy, OverlayHandle,
    OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, PointerButton, ScreenEdge, Tx,
    WindowBackdrop, el,
};

/// Default macOS floating panel level (above the status bar and standard overlays).
pub const DEFAULT_OVERLAY_LEVEL: isize = 27;

/// Fallback top margin in logical points when centering an [`OverlayAnchor::UpperThird`] panel
/// without explicit display bounds.
pub const DEFAULT_UPPER_THIRD_MARGIN: f32 = 180.0;

/// Fraction of display height used as the top offset for [`OverlayAnchor::UpperThird`].
pub const UPPER_THIRD_TOP_RATIO: f32 = 0.22;

/// Vertical anchor for a horizontally centered floating overlay panel on the active display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OverlayAnchor {
    /// Horizontally centered, positioned in the upper third of the display.
    UpperThird,
    /// Horizontally and vertically centered on the display.
    Center,
    /// Horizontally centered, positioned `margin` logical points from the top edge.
    TopMargin(f32),
}

/// Display-local logical rectangle in points for an overlay panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl OverlayRect {
    /// Converts this rectangle into a [`rune::OverlayPlacement::Rect`].
    #[must_use]
    pub const fn to_rune_placement(self) -> OverlayPlacement {
        OverlayPlacement::Rect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

fn sanitize_dim(v: f32) -> f32 {
    if v.is_finite() { v.max(1.0) } else { 1.0 }
}

fn sanitize_non_neg(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

/// Computes the display-local logical rectangle for an overlay panel of `panel_size` on a display
/// of `display_size` using `anchor`.
///
/// Guarantees:
/// - `width >= 1.0`, `height >= 1.0`, `x >= 0.0`, `y >= 0.0`
/// - Horizontally centered whenever `panel_size.0 <= display_size.0`
/// - Clamped within `display_size` along each axis whenever the panel fits on that axis
#[must_use]
pub fn compute_overlay_rect(
    display_size: (f32, f32),
    panel_size: (f32, f32),
    anchor: OverlayAnchor,
) -> OverlayRect {
    let dw = sanitize_non_neg(display_size.0);
    let dh = sanitize_non_neg(display_size.1);
    let width = sanitize_dim(panel_size.0);
    let height = sanitize_dim(panel_size.1);

    let max_x = (dw - width).max(0.0);
    let max_y = (dh - height).max(0.0);
    let x = (max_x * 0.5).clamp(0.0, max_x);
    let y = match anchor {
        OverlayAnchor::UpperThird => (dh * UPPER_THIRD_TOP_RATIO).clamp(0.0, max_y),
        OverlayAnchor::Center => (max_y * 0.5).clamp(0.0, max_y),
        OverlayAnchor::TopMargin(margin) => sanitize_non_neg(margin).clamp(0.0, max_y),
    };

    OverlayRect {
        x,
        y,
        width,
        height,
    }
}

/// Computes the top-edge margin in logical points for edge-anchored placement.
#[must_use]
pub fn anchor_top_margin(
    anchor: OverlayAnchor,
    display_height: Option<f32>,
    panel_height: f32,
) -> f32 {
    match (anchor, display_height) {
        (OverlayAnchor::TopMargin(margin), Some(dh)) => {
            let max_y = (sanitize_non_neg(dh) - sanitize_dim(panel_height)).max(0.0);
            sanitize_non_neg(margin).clamp(0.0, max_y)
        }
        (OverlayAnchor::TopMargin(margin), None) => sanitize_non_neg(margin),
        (anchor, Some(dh)) => compute_overlay_rect((1.0, dh), (1.0, panel_height), anchor).y,
        (OverlayAnchor::UpperThird | OverlayAnchor::Center, None) => DEFAULT_UPPER_THIRD_MARGIN,
    }
}

/// Normalized keyboard event routed from a focused floating overlay panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKey {
    Up,
    Down,
    Enter,
    Escape,
    Backspace,
    /// Printable character typed without Command or Control modifiers.
    Char(char),
    /// Primary-modifier copy chord (`Cmd+C` on macOS, `Ctrl+C` elsewhere).
    Copy,
}

/// Maps a Rune [`KeyEvent`] into an [`OverlayKey`], returning `None` for unhandled chords or
/// non-printable control characters.
#[must_use]
pub fn map_key_event(ev: &KeyEvent) -> Option<OverlayKey> {
    match &ev.key {
        Key::Up => Some(OverlayKey::Up),
        Key::Down => Some(OverlayKey::Down),
        Key::Enter => Some(OverlayKey::Enter),
        Key::Escape => Some(OverlayKey::Escape),
        Key::Backspace => Some(OverlayKey::Backspace),
        Key::Command(ch) if ch.eq_ignore_ascii_case(&'c') && !ev.mods.shift && !ev.mods.alt => {
            Some(OverlayKey::Copy)
        }
        Key::Text(text)
            if ev.mods.cmd && !ev.mods.shift && !ev.mods.alt && text.eq_ignore_ascii_case("c") =>
        {
            Some(OverlayKey::Copy)
        }
        Key::Text(text) if !ev.mods.cmd && !ev.mods.ctrl => {
            text.chars().find(|c| !c.is_control()).map(OverlayKey::Char)
        }
        _ => None,
    }
}

/// Configuration for a zero-animation transparent borderless floating Rune overlay panel.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlaySpec {
    /// Native panel title / identifier.
    pub name: &'static str,
    /// Logical width in points.
    pub width: f32,
    /// Initial logical height in points.
    pub height: f32,
    /// Maximum logical height in points when content-sized.
    pub max_height: f32,
    /// Vertical anchor on the active display.
    pub anchor: OverlayAnchor,
    /// Target display (defaults to [`DisplayTarget::UnderPointer`]).
    pub display: DisplayTarget,
    /// Optional explicit display logical size `(width, height)` for `OverlayPlacement::Rect`.
    pub display_bounds: Option<(f32, f32)>,
    /// macOS window level (defaults to [`DEFAULT_OVERLAY_LEVEL`]).
    pub macos_level: isize,
    /// Whether focus loss or an outside pointer press dismisses the panel.
    pub dismiss_on_blur: bool,
    /// Whether to prewarm the hidden native surface at startup for zero-latency reveal.
    pub prewarm: bool,
}

impl OverlaySpec {
    /// Creates a new floating overlay specification with zero reveal animation, active-display
    /// targeting, `KeyPolicy::OnDemand`, blur dismissal, and startup prewarming enabled.
    #[must_use]
    pub fn new(name: &'static str, width: f32, height: f32) -> Self {
        let width = sanitize_dim(width);
        let height = sanitize_dim(height);
        Self {
            name,
            width,
            height,
            max_height: height.max(640.0),
            anchor: OverlayAnchor::UpperThird,
            display: DisplayTarget::UnderPointer,
            display_bounds: None,
            macos_level: DEFAULT_OVERLAY_LEVEL,
            dismiss_on_blur: true,
            prewarm: true,
        }
    }

    /// Sets the maximum logical height in points when content-sized.
    #[must_use]
    pub fn max_height(mut self, max_height: f32) -> Self {
        self.max_height = sanitize_dim(max_height).max(self.height);
        self
    }

    /// Sets the vertical anchor on the active display.
    #[must_use]
    pub const fn anchor(mut self, anchor: OverlayAnchor) -> Self {
        self.anchor = anchor;
        self
    }

    /// Sets the target display.
    #[must_use]
    pub fn display(mut self, display: DisplayTarget) -> Self {
        self.display = display;
        self
    }

    /// Sets explicit display logical bounds for `OverlayPlacement::Rect` placement.
    #[must_use]
    pub const fn display_bounds(mut self, bounds: (f32, f32)) -> Self {
        self.display_bounds = Some(bounds);
        self
    }

    /// Sets the macOS floating panel level.
    #[must_use]
    pub const fn macos_level(mut self, level: isize) -> Self {
        self.macos_level = level;
        self
    }

    /// Configures whether focus loss or outside clicks trigger dismissal.
    #[must_use]
    pub const fn dismiss_on_blur(mut self, dismiss: bool) -> Self {
        self.dismiss_on_blur = dismiss;
        self
    }

    /// Configures whether to prewarm the hidden native panel at startup.
    #[must_use]
    pub const fn prewarm(mut self, prewarm: bool) -> Self {
        self.prewarm = prewarm;
        self
    }

    /// Resolves this specification's logical rectangle on a display of `display_size`.
    #[must_use]
    pub fn resolve_rect(&self, display_size: (f32, f32)) -> OverlayRect {
        compute_overlay_rect(display_size, (self.width, self.height), self.anchor)
    }

    /// Builds the underlying [`rune::OverlaySpec`] configured for transparent borderless
    /// floating presentation with zero open/close animation.
    #[must_use]
    pub fn to_rune_spec<T: 'static>(&self, view: fn(&T, &mut Cx<T>) -> El) -> rune::OverlaySpec<T> {
        let width = sanitize_dim(self.width);
        let height = sanitize_dim(self.height);
        let max_height = sanitize_dim(self.max_height).max(height);

        let placement = self
            .display_bounds
            .map(|bounds| self.resolve_rect(bounds).to_rune_placement());
        let top_margin = anchor_top_margin(self.anchor, None, height);

        rune::OverlaySpec::new(self.name, (width, height), view)
            .edge(ScreenEdge::Top)
            .align(Align::Center)
            .margin(top_margin)
            .interactive(true)
            .macos_level(self.macos_level)
            .window_backdrop(WindowBackdrop::None)
            .fit_content_height()
            .min_size((width, 1.0))
            .max_size((width, max_height))
            .options(OverlayOptions {
                display: self.display.clone(),
                placement,
                level: OverlayLevel::AboveOverlays,
                keys: KeyPolicy::OnDemand,
                input: OverlayInput::All,
                prewarm: self.prewarm,
                ..OverlayOptions::default()
            })
    }
}

/// Control signal returned by [`OverlayDelegate`] handlers to the host runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayOutcome {
    /// Keep the overlay app running and synchronize visibility and view content.
    #[default]
    Continue,
    /// Quit the overlay app cleanly.
    Quit,
}

/// Application state and callbacks hosted inside a floating [`OverlayApp`] panel.
pub trait OverlayDelegate: Send + 'static {
    /// Background message type delivered via [`OverlayWake::send`].
    type Message: Send + 'static;

    /// Returns whether the floating panel should currently be visible.
    fn is_visible(&self) -> bool;

    /// Processes one message pushed from a background thread (such as a `garyd` bus reader).
    fn on_message(&mut self, msg: Self::Message) -> OverlayOutcome;

    /// Processes one normalized keyboard event while the panel holds focus.
    fn on_key(&mut self, key: OverlayKey) -> OverlayOutcome;

    /// Processes focus loss or an outside pointer press while visible.
    fn on_blur(&mut self) -> OverlayOutcome;

    /// Renders the current Rune element tree for the panel.
    fn view(&self) -> El;
}

/// Thread-safe background wake bridge for pushing messages into an [`OverlayApp`] and waking
/// the Rune UI thread immediately.
pub struct OverlayWake<M: Send + 'static> {
    tx: mpsc::Sender<M>,
    wake_fn: Arc<dyn Fn() + Send + Sync>,
    quit_fn: Arc<dyn Fn() + Send + Sync>,
}

impl<M: Send + 'static> Clone for OverlayWake<M> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            wake_fn: Arc::clone(&self.wake_fn),
            quit_fn: Arc::clone(&self.quit_fn),
        }
    }
}

impl<M: Send + 'static> OverlayWake<M> {
    /// Enqueues `msg` and wakes the Rune UI thread immediately.
    ///
    /// Returns `false` if the overlay app has already shut down.
    pub fn send(&self, msg: M) -> bool {
        if self.tx.send(msg).is_ok() {
            (self.wake_fn)();
            true
        } else {
            false
        }
    }

    /// Wakes the Rune UI thread without enqueueing a message.
    pub fn wake(&self) {
        (self.wake_fn)();
    }

    /// Requests a clean shutdown of the Rune overlay application.
    pub fn quit(&self) {
        (self.quit_fn)();
    }
}

struct PanelState<D: OverlayDelegate> {
    delegate: D,
    visible: bool,
    dismiss_on_blur: bool,
    overlay_handle: Arc<OnceLock<OverlayHandle<Self>>>,
    quit_fn: Arc<dyn Fn() + Send + Sync>,
}

impl<D: OverlayDelegate> PanelState<D> {
    fn sync(&mut self, outcome: OverlayOutcome) {
        if outcome == OverlayOutcome::Quit {
            if self.visible {
                self.visible = false;
                if let Some(handle) = self.overlay_handle.get() {
                    handle.release_keys();
                    handle.hide();
                }
            }
            (self.quit_fn)();
            return;
        }

        let want_visible = self.delegate.is_visible();
        match (self.visible, want_visible) {
            (false, true) => {
                self.visible = true;
                if let Some(handle) = self.overlay_handle.get() {
                    handle.show();
                    handle.request_keys();
                }
            }
            (true, false) => {
                self.visible = false;
                if let Some(handle) = self.overlay_handle.get() {
                    handle.release_keys();
                    handle.hide();
                }
            }
            (true, true) | (false, false) => {}
        }
    }
}

fn panel_view<D: OverlayDelegate>(state: &PanelState<D>, _cx: &mut Cx<PanelState<D>>) -> El {
    state.delegate.view()
}

fn panel_on_key<D: OverlayDelegate>(
    state: &mut PanelState<D>,
    ev: &KeyEvent,
    _tx: &mut Tx,
) -> bool {
    let Some(key) = map_key_event(ev) else {
        return false;
    };
    let outcome = state.delegate.on_key(key);
    state.sync(outcome);
    true
}

fn panel_on_focus<D: OverlayDelegate>(state: &mut PanelState<D>, focused: bool, _tx: &mut Tx) {
    if !focused && state.visible && state.dismiss_on_blur {
        let outcome = state.delegate.on_blur();
        state.sync(outcome);
    }
}

fn panel_on_outside_press<D: OverlayDelegate>(
    state: &mut PanelState<D>,
    _button: PointerButton,
    _tx: &mut Tx,
) {
    if state.visible && state.dismiss_on_blur {
        let outcome = state.delegate.on_blur();
        state.sync(outcome);
    }
}

struct HostRootState<D: OverlayDelegate> {
    spec: OverlaySpec,
    initial_delegate: Option<D>,
    msg_rx: mpsc::Receiver<D::Message>,
    app_handle: Arc<OnceLock<AppHandle<Self>>>,
    overlay: Option<OverlayHandle<PanelState<D>>>,
}

fn host_root_view<D: OverlayDelegate>(
    _state: &HostRootState<D>,
    _cx: &mut Cx<HostRootState<D>>,
) -> El {
    el()
}

fn host_root_poll<D: OverlayDelegate>(
    state: &mut HostRootState<D>,
    _dt: f64,
    _tx: &mut Tx,
) -> bool {
    if state.overlay.is_none()
        && let Some(app_h) = state.app_handle.get().cloned()
        && let Some(delegate) = state.initial_delegate.take()
    {
        let start_visible = delegate.is_visible();
        let spec = state.spec.clone();
        let dismiss_on_blur = spec.dismiss_on_blur;
        let overlay_slot: Arc<OnceLock<OverlayHandle<PanelState<D>>>> = Arc::new(OnceLock::new());
        let overlay_slot_for_panel = Arc::clone(&overlay_slot);
        let quit_handle = app_h.clone();
        let quit_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            quit_handle.quit();
        });

        let handle = app_h.overlay(move || {
            let mut rune_spec = spec.to_rune_spec::<PanelState<D>>(panel_view::<D>);
            rune_spec.on_key = Some(panel_on_key::<D>);
            if dismiss_on_blur {
                rune_spec = rune_spec.on_focus(panel_on_focus::<D>);
                rune_spec.on_outside_press = Some(panel_on_outside_press::<D>);
            }
            (
                rune_spec,
                PanelState {
                    delegate,
                    visible: start_visible,
                    dismiss_on_blur,
                    overlay_handle: overlay_slot_for_panel,
                    quit_fn,
                },
            )
        });
        drop(overlay_slot.set(handle.clone()));

        if start_visible {
            handle.show();
            handle.request_keys();
        }
        state.overlay = Some(handle);
    }

    let mut batch = Vec::new();
    while let Ok(msg) = state.msg_rx.try_recv() {
        batch.push(msg);
    }

    if !batch.is_empty()
        && let Some(overlay) = &state.overlay
    {
        overlay.update(move |panel, _tx| {
            let mut outcome = OverlayOutcome::Continue;
            for msg in batch {
                outcome = panel.delegate.on_message(msg);
                if outcome == OverlayOutcome::Quit {
                    break;
                }
            }
            panel.sync(outcome);
        });
    }

    false
}

/// Reusable resident floating overlay application host built on `rune::App::windowless()`.
pub struct OverlayApp<D: OverlayDelegate> {
    spec: OverlaySpec,
    delegate: D,
}

impl<D: OverlayDelegate> OverlayApp<D> {
    /// Creates a new overlay application from `spec` and `delegate`.
    #[must_use]
    pub const fn new(spec: OverlaySpec, delegate: D) -> Self {
        Self { spec, delegate }
    }

    /// Returns the configured [`OverlaySpec`].
    #[must_use]
    pub const fn spec(&self) -> &OverlaySpec {
        &self.spec
    }

    /// Returns a reference to the hosted delegate.
    #[must_use]
    pub const fn delegate(&self) -> &D {
        &self.delegate
    }

    /// Runs the resident accessory Rune event loop, invoking `setup_background` with an
    /// [`OverlayWake`] handle before entering the native event loop.
    pub fn run_with<F>(self, setup_background: F)
    where
        F: FnOnce(OverlayWake<D::Message>),
    {
        let (msg_tx, msg_rx) = mpsc::channel::<D::Message>();
        let app_handle_once: Arc<OnceLock<AppHandle<HostRootState<D>>>> = Arc::new(OnceLock::new());

        let mut root_spec = AppSpec::without_init(self.spec.name, (1.0, 1.0), host_root_view::<D>);
        root_spec.poll = Some(host_root_poll::<D>);

        let spec = self.spec;
        let delegate = self.delegate;
        let handle_for_init = Arc::clone(&app_handle_once);

        let app = App::new_with(root_spec, move || HostRootState {
            spec,
            initial_delegate: Some(delegate),
            msg_rx,
            app_handle: handle_for_init,
            overlay: None,
        })
        .windowless()
        .keep_running();

        let handle = app.handle();
        drop(app_handle_once.set(handle.clone()));

        let wake_h = handle.clone();
        let quit_h = handle.clone();
        let wake = OverlayWake {
            tx: msg_tx,
            wake_fn: Arc::new(move || wake_h.wake()),
            quit_fn: Arc::new(move || quit_h.quit()),
        };

        setup_background(wake);
        handle.wake();
        app.run();
    }
}

#[cfg(test)]
mod tests {
    use rune::{Key, KeyEvent, KeyPolicy, Mods, OverlayInput, OverlayPlacement};

    use super::*;

    fn key_ev(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    #[test]
    fn key_mapping_routes_navigation_editing_and_copy() {
        assert_eq!(
            map_key_event(&key_ev(Key::Up, Mods::NONE)),
            Some(OverlayKey::Up)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Down, Mods::NONE)),
            Some(OverlayKey::Down)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Enter, Mods::NONE)),
            Some(OverlayKey::Enter)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Escape, Mods::NONE)),
            Some(OverlayKey::Escape)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Backspace, Mods::NONE)),
            Some(OverlayKey::Backspace)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Text("a".to_owned()), Mods::NONE)),
            Some(OverlayKey::Char('a'))
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Text(" ".to_owned()), Mods::NONE)),
            Some(OverlayKey::Char(' '))
        );
        assert_eq!(
            map_key_event(&key_ev(
                Key::Text("é".to_owned()),
                Mods {
                    alt: true,
                    ..Mods::NONE
                }
            )),
            Some(OverlayKey::Char('é'))
        );

        let cmd_mods = Mods {
            cmd: true,
            ..Mods::NONE
        };
        assert_eq!(
            map_key_event(&key_ev(Key::Command('c'), cmd_mods)),
            Some(OverlayKey::Copy)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Text("c".to_owned()), cmd_mods)),
            Some(OverlayKey::Copy)
        );
    }

    #[test]
    fn key_mapping_ignores_unhandled_chords_and_control_chars() {
        let cmd_mods = Mods {
            cmd: true,
            ..Mods::NONE
        };
        let ctrl_mods = Mods {
            ctrl: true,
            ..Mods::NONE
        };
        let cmd_shift_mods = Mods {
            cmd: true,
            shift: true,
            ..Mods::NONE
        };

        assert_eq!(map_key_event(&key_ev(Key::Command('v'), cmd_mods)), None);
        assert_eq!(
            map_key_event(&key_ev(Key::Command('c'), cmd_shift_mods)),
            None
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Text("c".to_owned()), ctrl_mods)),
            None
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Text("\n".to_owned()), Mods::NONE)),
            None
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Text(String::new()), Mods::NONE)),
            None
        );
        assert_eq!(map_key_event(&key_ev(Key::Tab, Mods::NONE)), None);
    }

    #[test]
    fn overlay_rect_centers_horizontally_and_anchors_upper_third() {
        let rect = compute_overlay_rect((1440.0, 900.0), (560.0, 360.0), OverlayAnchor::UpperThird);
        assert!((rect.x - 440.0).abs() < 1e-3);
        assert!((rect.y - 198.0).abs() < 1e-3);
        assert!((rect.width - 560.0).abs() < 1e-3);
        assert!((rect.height - 360.0).abs() < 1e-3);
        assert!(rect.x + rect.width <= 1440.0 + 1e-3);
        assert!(rect.y + rect.height <= 900.0 + 1e-3);
        assert!(rect.y <= (900.0 - 360.0) * 0.5 + 1e-3);
    }

    #[test]
    fn overlay_rect_centers_both_axes_and_clamps_oversized_panels() {
        let centered =
            compute_overlay_rect((1920.0, 1080.0), (360.0, 400.0), OverlayAnchor::Center);
        assert!((centered.x - 780.0).abs() < 1e-3);
        assert!((centered.y - 340.0).abs() < 1e-3);

        let clamped =
            compute_overlay_rect((400.0, 300.0), (560.0, 480.0), OverlayAnchor::UpperThird);
        assert_eq!(clamped.x, 0.0);
        assert_eq!(clamped.y, 0.0);
        assert_eq!(clamped.width, 560.0);
        assert_eq!(clamped.height, 480.0);

        let top_clamped = compute_overlay_rect(
            (1000.0, 500.0),
            (360.0, 400.0),
            OverlayAnchor::TopMargin(999.0),
        );
        assert!((top_clamped.x - 320.0).abs() < 1e-3);
        assert!((top_clamped.y - 100.0).abs() < 1e-3);
    }

    #[test]
    fn overlay_rect_sanitizes_non_finite_and_non_positive_inputs() {
        let rect = compute_overlay_rect(
            (f32::NAN, f32::INFINITY),
            (-10.0, 0.0),
            OverlayAnchor::TopMargin(f32::NEG_INFINITY),
        );
        assert_eq!(rect.x, 0.0);
        assert_eq!(rect.y, 0.0);
        assert_eq!(rect.width, 1.0);
        assert_eq!(rect.height, 1.0);
    }

    #[test]
    fn overlay_spec_builds_zero_animation_focusable_floating_panel() {
        fn dummy_view(_: &(), _: &mut Cx<()>) -> El {
            el()
        }

        let spec = OverlaySpec::new("test-overlay", 560.0, 360.0)
            .max_height(600.0)
            .display_bounds((1440.0, 900.0));
        let rune_spec = spec.to_rune_spec::<()>(dummy_view);

        assert_eq!(rune_spec.name, "test-overlay");
        assert_eq!(rune_spec.size, (560.0, 360.0));
        assert!(rune_spec.interactive);
        assert!(!rune_spec.animate_reveal);
        assert_eq!(rune_spec.macos_level, Some(DEFAULT_OVERLAY_LEVEL));
        assert_eq!(rune_spec.options.display, DisplayTarget::UnderPointer);
        assert_eq!(rune_spec.options.keys, KeyPolicy::OnDemand);
        assert_eq!(rune_spec.options.input, OverlayInput::All);
        assert!(rune_spec.options.prewarm);
        assert_eq!(
            rune_spec.options.placement,
            Some(OverlayPlacement::Rect {
                x: 440.0,
                y: 198.0,
                width: 560.0,
                height: 360.0,
            })
        );
    }
}
