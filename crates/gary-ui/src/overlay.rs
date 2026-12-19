//! Shared zero-animation floating macOS Rune overlay window host for native Gary clients
//! (`gary-launcher`, `gary-theme`).

use std::sync::{Arc, OnceLock, mpsc};

#[cfg(test)]
use gary_types::{InvariantViolation, ensure};
use rune::{
    Align, App, AppSpec, Cx, DisplayTarget, El, Key, KeyEvent, KeyPolicy, OverlayHandle,
    OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, ScreenEdge, Tx, WindowBackdrop,
    el,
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
    Escape,
    Backspace,
    /// Word-delete chord (`Option+Backspace` on macOS).
    BackspaceWord,
    /// Line-delete chord (`Cmd+Backspace` on macOS).
    BackspaceLine,
    Delete,
    /// Single printable character typed without Command or Control modifiers.
    Char(char),
    /// Multi-character text insertion (such as IME commit or paste text).
    Text(String),
    /// Primary-modifier select-all chord (`Cmd+A`).
    SelectAll,
    /// Primary-modifier copy chord (`Cmd+C`).
    Copy,
    /// Primary-modifier cut chord (`Cmd+X`).
    Cut,
    /// Primary-modifier paste chord (`Cmd+V`).
    Paste,
}

fn map_command_char(ch: char) -> Option<OverlayKey> {
    match ch.to_ascii_lowercase() {
        'a' => Some(OverlayKey::SelectAll),
        'c' => Some(OverlayKey::Copy),
        'x' => Some(OverlayKey::Cut),
        'v' => Some(OverlayKey::Paste),
        _ => None,
    }
}

/// Maps a Rune [`KeyEvent`] into an [`OverlayKey`], returning `None` for unhandled chords or
/// non-printable control characters.
#[must_use]
pub fn map_key_event(ev: &KeyEvent) -> Option<OverlayKey> {
    match &ev.key {
        Key::Up => Some(OverlayKey::Up),
        Key::Down => Some(OverlayKey::Down),
        Key::Left if ev.mods.cmd => Some(OverlayKey::Home),
        Key::Right if ev.mods.cmd => Some(OverlayKey::End),
        Key::Left => Some(OverlayKey::Left),
        Key::Right => Some(OverlayKey::Right),
        Key::Home => Some(OverlayKey::Home),
        Key::End => Some(OverlayKey::End),
        Key::Enter => Some(OverlayKey::Enter),
        Key::Escape => Some(OverlayKey::Escape),
        Key::Backspace if ev.mods.cmd => Some(OverlayKey::BackspaceLine),
        Key::Backspace if ev.mods.alt => Some(OverlayKey::BackspaceWord),
        Key::Backspace => Some(OverlayKey::Backspace),
        Key::Delete => Some(OverlayKey::Delete),
        Key::Command(ch) if !ev.mods.shift && !ev.mods.alt => map_command_char(*ch),
        Key::Text(text) if ev.mods.cmd && !ev.mods.shift && !ev.mods.alt => {
            let mut chars = text.chars();
            let ch = chars.next()?;
            if chars.next().is_none() {
                map_command_char(ch)
            } else {
                None
            }
        }
        Key::Text(text) if !ev.mods.cmd && !ev.mods.ctrl => {
            let cleaned: String = text.chars().filter(|c| !c.is_control()).collect();
            let mut chars = cleaned.chars();
            let first = chars.next()?;
            if chars.next().is_none() {
                Some(OverlayKey::Char(first))
            } else {
                Some(OverlayKey::Text(cleaned))
            }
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
    /// Whether focus loss dismisses the panel.
    pub dismiss_on_blur: bool,
    /// Whether to prewarm the hidden native surface at startup for zero-latency reveal.
    pub prewarm: bool,
}

impl OverlaySpec {
    /// Creates a new floating overlay specification with zero reveal animation, active-display
    /// targeting, `KeyPolicy::OnDemand`, blur dismissal, and startup prewarming disabled.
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
            prewarm: false,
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

    /// Configures whether focus loss triggers dismissal.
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
    /// floating presentation with zero open/close animation and GPU release while hidden.
    #[must_use]
    pub fn to_rune_spec<T: 'static>(&self, view: fn(&T, &mut Cx<T>) -> El) -> rune::OverlaySpec<T> {
        let width = sanitize_dim(self.width);
        let height = sanitize_dim(self.height);
        let max_height = sanitize_dim(self.max_height).max(height);

        let placement = self
            .display_bounds
            .map(|bounds| self.resolve_rect(bounds).to_rune_placement());
        let top_margin =
            anchor_top_margin(self.anchor, self.display_bounds.map(|(_, h)| h), height);

        rune::OverlaySpec::new(self.name, (width, height), view)
            .edge(ScreenEdge::Top)
            .align(Align::Center)
            .margin(top_margin)
            .interactive(true)
            .macos_level(self.macos_level)
            .window_backdrop(WindowBackdrop::None)
            .release_gpu_when_hidden()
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

    /// Processes focus loss while visible.
    fn on_blur(&mut self) -> OverlayOutcome;

    /// Renders the current Rune element tree for the panel.
    fn view(&self) -> El;

    /// Optional element key to scroll into view after a keyboard event while visible.
    fn scroll_into_view_key(&self) -> Option<String> {
        None
    }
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

/// Explicit visibility and focus state for a hosted floating panel.
///
/// Focus is only representable while [`PanelVisibility::Shown`], preventing spurious
/// `Focus(false)` events before initial focus from dismissing a newly opened panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelVisibility {
    Hidden,
    Shown { focused: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelRunState {
    Running(PanelVisibility),
    Quitting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PanelEvent<M> {
    Message(M),
    Key(OverlayKey),
    Focus(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelEffect {
    Show,
    Hide,
    Quit,
}

struct PanelController<D: OverlayDelegate> {
    delegate: D,
    state: PanelRunState,
    dismiss_on_blur: bool,
}

impl<D: OverlayDelegate> PanelController<D> {
    fn new(delegate: D, dismiss_on_blur: bool) -> Self {
        let visibility = if delegate.is_visible() {
            PanelVisibility::Shown { focused: false }
        } else {
            PanelVisibility::Hidden
        };
        Self {
            delegate,
            state: PanelRunState::Running(visibility),
            dismiss_on_blur,
        }
    }

    #[cfg(test)]
    fn visibility(&self) -> PanelVisibility {
        match self.state {
            PanelRunState::Running(visibility) => visibility,
            PanelRunState::Quitting => PanelVisibility::Hidden,
        }
    }

    #[cfg(test)]
    fn check_invariants(&self) -> Result<(), InvariantViolation> {
        match self.state {
            PanelRunState::Quitting => Ok(()),
            PanelRunState::Running(visibility) => {
                let shown = matches!(visibility, PanelVisibility::Shown { .. });
                let delegate_visible = self.delegate.is_visible();
                ensure(shown == delegate_visible, "PanelController", || {
                    format!(
                        "controller visibility {visibility:?} diverges from delegate.is_visible() == {delegate_visible}"
                    )
                })
            }
        }
    }

    fn sync_visibility(
        &mut self,
        current: PanelVisibility,
        outcome: OverlayOutcome,
    ) -> Vec<PanelEffect> {
        match outcome {
            OverlayOutcome::Quit => {
                self.state = PanelRunState::Quitting;
                match current {
                    PanelVisibility::Shown { .. } => vec![PanelEffect::Hide, PanelEffect::Quit],
                    PanelVisibility::Hidden => vec![PanelEffect::Quit],
                }
            }
            OverlayOutcome::Continue => {
                let want_visible = self.delegate.is_visible();
                match (current, want_visible) {
                    (PanelVisibility::Hidden, true) => {
                        self.state =
                            PanelRunState::Running(PanelVisibility::Shown { focused: false });
                        vec![PanelEffect::Show]
                    }
                    (PanelVisibility::Shown { .. }, false) => {
                        self.state = PanelRunState::Running(PanelVisibility::Hidden);
                        vec![PanelEffect::Hide]
                    }
                    (PanelVisibility::Hidden, false) | (PanelVisibility::Shown { .. }, true) => {
                        self.state = PanelRunState::Running(current);
                        Vec::new()
                    }
                }
            }
        }
    }

    const fn is_shown(&self) -> bool {
        matches!(
            self.state,
            PanelRunState::Running(PanelVisibility::Shown { .. })
        )
    }

    fn step(&mut self, event: PanelEvent<D::Message>) -> Vec<PanelEffect> {
        let PanelRunState::Running(current) = self.state else {
            return Vec::new();
        };
        match event {
            PanelEvent::Message(msg) => {
                let outcome = self.delegate.on_message(msg);
                self.sync_visibility(current, outcome)
            }
            PanelEvent::Key(key) => match current {
                PanelVisibility::Shown { .. } => {
                    let outcome = self.delegate.on_key(key);
                    self.sync_visibility(current, outcome)
                }
                PanelVisibility::Hidden => Vec::new(),
            },
            PanelEvent::Focus(focused) => match (current, focused) {
                (PanelVisibility::Shown { .. }, true) => {
                    self.state = PanelRunState::Running(PanelVisibility::Shown { focused: true });
                    Vec::new()
                }
                (PanelVisibility::Shown { focused: true }, false) => {
                    let next = PanelVisibility::Shown { focused: false };
                    self.state = PanelRunState::Running(next);
                    if self.dismiss_on_blur {
                        let outcome = self.delegate.on_blur();
                        self.sync_visibility(next, outcome)
                    } else {
                        Vec::new()
                    }
                }
                (PanelVisibility::Shown { focused: false }, false)
                | (PanelVisibility::Hidden, _) => Vec::new(),
            },
        }
    }
}

struct PanelHost<D: OverlayDelegate> {
    controller: PanelController<D>,
    overlay_handle: Arc<OnceLock<OverlayHandle<Self>>>,
    quit_fn: Arc<dyn Fn() + Send + Sync>,
}

impl<D: OverlayDelegate> PanelHost<D> {
    fn dispatch(&mut self, event: PanelEvent<D::Message>) -> bool {
        let effects = self.controller.step(event);
        let mut quit = false;
        for effect in effects {
            match effect {
                PanelEffect::Show => {
                    if let Some(handle) = self.overlay_handle.get() {
                        handle.show();
                        handle.request_keys();
                    }
                }
                PanelEffect::Hide => {
                    if let Some(handle) = self.overlay_handle.get() {
                        handle.release_keys();
                        handle.hide();
                    }
                }
                PanelEffect::Quit => {
                    quit = true;
                    (self.quit_fn)();
                }
            }
        }
        quit
    }
}

fn panel_view<D: OverlayDelegate>(state: &PanelHost<D>, _cx: &mut Cx<PanelHost<D>>) -> El {
    state.controller.delegate.view()
}

fn panel_on_key<D: OverlayDelegate>(state: &mut PanelHost<D>, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !state.controller.is_shown() {
        return false;
    }
    let Some(key) = map_key_event(ev) else {
        return false;
    };
    state.dispatch(PanelEvent::Key(key));
    if state.controller.is_shown()
        && let Some(scroll_key) = state.controller.delegate.scroll_into_view_key()
    {
        tx.scroll_into_view(scroll_key);
    }
    true
}

fn panel_on_focus<D: OverlayDelegate>(state: &mut PanelHost<D>, focused: bool, _tx: &mut Tx) {
    state.dispatch(PanelEvent::Focus(focused));
}

fn host_root_view(_state: &(), _cx: &mut Cx<()>) -> El {
    el()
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

    /// Attaches this overlay panel onto an existing [`rune::App`] so multiple overlays share one
    /// Metal GPU device and event loop.
    ///
    /// Invokes `setup_background` with an [`OverlayWake`] handle whose quit callback delegates to
    /// `on_quit`.
    pub fn attach_to_app<Root: 'static, F>(
        self,
        app: &mut App<Root>,
        on_quit: Arc<dyn Fn() + Send + Sync>,
        setup_background: F,
    ) where
        F: FnOnce(OverlayWake<D::Message>),
    {
        let (msg_tx, msg_rx) = mpsc::channel::<D::Message>();
        let start_visible = self.delegate.is_visible();
        let dismiss_on_blur = self.spec.dismiss_on_blur;
        let overlay_slot: Arc<OnceLock<OverlayHandle<PanelHost<D>>>> = Arc::new(OnceLock::new());

        let mut rune_spec = self.spec.to_rune_spec::<PanelHost<D>>(panel_view::<D>);
        rune_spec.on_key = Some(panel_on_key::<D>);
        if dismiss_on_blur {
            rune_spec = rune_spec.on_focus(panel_on_focus::<D>);
        }

        let overlay_handle = app.overlay(
            rune_spec,
            PanelHost {
                controller: PanelController::new(self.delegate, dismiss_on_blur),
                overlay_handle: Arc::clone(&overlay_slot),
                quit_fn: Arc::clone(&on_quit),
            },
        );
        drop(overlay_slot.set(overlay_handle.clone()));

        if start_visible {
            overlay_handle.show();
            overlay_handle.request_keys();
        }

        let msg_rx = Arc::new(std::sync::Mutex::new(msg_rx));
        let overlay_for_wake = overlay_handle.clone();
        let rx_for_wake = Arc::clone(&msg_rx);
        let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let rx = Arc::clone(&rx_for_wake);
            overlay_for_wake.update_urgent(move |panel, _tx| {
                let mut batch = Vec::new();
                if let Ok(guard) = rx.lock() {
                    while let Ok(msg) = guard.try_recv() {
                        batch.push(msg);
                    }
                }
                for msg in batch {
                    if panel.dispatch(PanelEvent::Message(msg)) {
                        break;
                    }
                }
            });
        });

        let wake = OverlayWake {
            tx: msg_tx,
            wake_fn,
            quit_fn: on_quit,
        };

        setup_background(wake);
    }

    /// Runs the resident accessory Rune event loop, invoking `setup_background` with an
    /// [`OverlayWake`] handle before entering the native event loop.
    pub fn run_with<F>(self, setup_background: F)
    where
        F: FnOnce(OverlayWake<D::Message>),
    {
        let root_spec = AppSpec::without_init(self.spec.name, (1.0, 1.0), host_root_view);

        let mut app = App::new_with(root_spec, || ())
            .accessory()
            .windowless()
            .keep_running();

        let quit_handle = app.handle();
        let quit_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            quit_handle.quit();
        });

        self.attach_to_app(&mut app, quit_fn, setup_background);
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

        let alt_mods = Mods {
            alt: true,
            ..Mods::NONE
        };

        assert_eq!(
            map_key_event(&key_ev(Key::Command('a'), cmd_mods)),
            Some(OverlayKey::SelectAll)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Command('x'), cmd_mods)),
            Some(OverlayKey::Cut)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Command('v'), cmd_mods)),
            Some(OverlayKey::Paste)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Backspace, alt_mods)),
            Some(OverlayKey::BackspaceWord)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Backspace, cmd_mods)),
            Some(OverlayKey::BackspaceLine)
        );
        assert_eq!(
            map_key_event(&key_ev(Key::Text("hello".to_owned()), Mods::NONE)),
            Some(OverlayKey::Text("hello".to_owned()))
        );
        assert_eq!(map_key_event(&key_ev(Key::Command('q'), cmd_mods)), None);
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
        assert!(!spec.prewarm);
        let rune_spec = spec.to_rune_spec::<()>(dummy_view);

        assert_eq!(rune_spec.name, "test-overlay");
        assert_eq!(rune_spec.size, (560.0, 360.0));
        assert!(rune_spec.interactive);
        assert!(!rune_spec.animate_reveal);
        assert_eq!(rune_spec.macos_level, Some(DEFAULT_OVERLAY_LEVEL));
        assert_eq!(rune_spec.options.display, DisplayTarget::UnderPointer);
        assert_eq!(rune_spec.options.keys, KeyPolicy::OnDemand);
        assert_eq!(rune_spec.options.input, OverlayInput::All);
        assert!(!rune_spec.options.prewarm);
        assert_eq!(rune_spec.release_after, Some(std::time::Duration::ZERO));
        assert!((rune_spec.margin - 198.0).abs() < 1e-3);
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

    #[test]
    fn overlay_spec_margin_uses_display_bounds_height_per_anchor() {
        fn dummy_view(_: &(), _: &mut Cx<()>) -> El {
            el()
        }

        let centered = OverlaySpec::new("centered", 560.0, 360.0)
            .anchor(OverlayAnchor::Center)
            .display_bounds((1440.0, 900.0))
            .to_rune_spec::<()>(dummy_view);
        assert!((centered.margin - 270.0).abs() < 1e-3);

        let clamped_top = OverlaySpec::new("top", 560.0, 360.0)
            .anchor(OverlayAnchor::TopMargin(999.0))
            .display_bounds((1440.0, 900.0))
            .to_rune_spec::<()>(dummy_view);
        assert!((clamped_top.margin - 540.0).abs() < 1e-3);

        let fallback = OverlaySpec::new("fallback", 560.0, 360.0).to_rune_spec::<()>(dummy_view);
        assert_eq!(fallback.margin, DEFAULT_UPPER_THIRD_MARGIN);
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum FakeMsg {
        Show,
        Hide,
        QuitWithoutHiding,
    }

    struct FakeDelegate {
        visible: bool,
        blur_dismisses: bool,
        blur_calls: usize,
        message_calls: usize,
        key_calls: usize,
    }

    impl FakeDelegate {
        fn new(visible: bool) -> Self {
            Self {
                visible,
                blur_dismisses: true,
                blur_calls: 0,
                message_calls: 0,
                key_calls: 0,
            }
        }
    }

    impl OverlayDelegate for FakeDelegate {
        type Message = FakeMsg;

        fn is_visible(&self) -> bool {
            self.visible
        }

        fn on_message(&mut self, msg: Self::Message) -> OverlayOutcome {
            self.message_calls += 1;
            match msg {
                FakeMsg::Show => {
                    self.visible = true;
                    OverlayOutcome::Continue
                }
                FakeMsg::Hide => {
                    self.visible = false;
                    OverlayOutcome::Continue
                }
                FakeMsg::QuitWithoutHiding => OverlayOutcome::Quit,
            }
        }

        fn on_key(&mut self, key: OverlayKey) -> OverlayOutcome {
            self.key_calls += 1;
            if key == OverlayKey::Escape {
                self.visible = false;
            }
            OverlayOutcome::Continue
        }

        fn on_blur(&mut self) -> OverlayOutcome {
            self.blur_calls += 1;
            if self.blur_dismisses {
                self.visible = false;
            }
            OverlayOutcome::Continue
        }

        fn view(&self) -> El {
            el()
        }
    }

    #[test]
    fn panel_controller_shown_focused_blur_dismisses() {
        let mut ctrl = PanelController::new(FakeDelegate::new(false), true);
        assert_eq!(ctrl.visibility(), PanelVisibility::Hidden);
        assert!(ctrl.check_invariants().is_ok());

        assert_eq!(
            ctrl.step(PanelEvent::Message(FakeMsg::Show)),
            vec![PanelEffect::Show]
        );
        assert_eq!(ctrl.visibility(), PanelVisibility::Shown { focused: false });
        assert!(ctrl.check_invariants().is_ok());

        assert!(ctrl.step(PanelEvent::Focus(true)).is_empty());
        assert_eq!(ctrl.visibility(), PanelVisibility::Shown { focused: true });
        assert!(ctrl.check_invariants().is_ok());

        assert_eq!(ctrl.step(PanelEvent::Focus(false)), vec![PanelEffect::Hide]);
        assert_eq!(ctrl.visibility(), PanelVisibility::Hidden);
        assert_eq!(ctrl.delegate.blur_calls, 1);
        assert!(ctrl.check_invariants().is_ok());
    }

    #[test]
    fn panel_controller_ignores_blur_before_initial_focus() {
        let mut ctrl = PanelController::new(FakeDelegate::new(false), true);
        assert_eq!(
            ctrl.step(PanelEvent::Message(FakeMsg::Show)),
            vec![PanelEffect::Show]
        );
        assert!(ctrl.step(PanelEvent::Focus(false)).is_empty());
        assert_eq!(ctrl.visibility(), PanelVisibility::Shown { focused: false });
        assert_eq!(ctrl.delegate.blur_calls, 0);
        assert!(ctrl.check_invariants().is_ok());

        assert!(ctrl.step(PanelEvent::Focus(true)).is_empty());
        assert_eq!(ctrl.step(PanelEvent::Focus(false)), vec![PanelEffect::Hide]);
        assert_eq!(ctrl.delegate.blur_calls, 1);
        assert!(ctrl.check_invariants().is_ok());
    }

    #[test]
    fn panel_controller_respects_dismiss_on_blur_disabled() {
        let mut ctrl = PanelController::new(FakeDelegate::new(true), false);
        assert_eq!(ctrl.visibility(), PanelVisibility::Shown { focused: false });
        assert!(ctrl.step(PanelEvent::Focus(true)).is_empty());
        assert_eq!(ctrl.visibility(), PanelVisibility::Shown { focused: true });

        assert!(ctrl.step(PanelEvent::Focus(false)).is_empty());
        assert_eq!(ctrl.visibility(), PanelVisibility::Shown { focused: false });
        assert_eq!(ctrl.delegate.blur_calls, 0);
        assert!(ctrl.check_invariants().is_ok());

        assert!(ctrl.step(PanelEvent::Focus(true)).is_empty());
        assert_eq!(ctrl.visibility(), PanelVisibility::Shown { focused: true });
        assert!(ctrl.check_invariants().is_ok());
    }

    #[test]
    fn panel_controller_blur_keeping_visible_clears_focus_state() {
        let mut delegate = FakeDelegate::new(true);
        delegate.blur_dismisses = false;
        let mut ctrl = PanelController::new(delegate, true);

        assert!(ctrl.step(PanelEvent::Focus(true)).is_empty());
        assert!(ctrl.step(PanelEvent::Focus(false)).is_empty());
        assert_eq!(ctrl.visibility(), PanelVisibility::Shown { focused: false });
        assert_eq!(ctrl.delegate.blur_calls, 1);
        assert!(ctrl.check_invariants().is_ok());
    }

    #[test]
    fn panel_controller_rapid_show_hide_show_preserves_every_effect() {
        let mut ctrl = PanelController::new(FakeDelegate::new(false), true);
        let mut recorded = Vec::new();
        for msg in [FakeMsg::Show, FakeMsg::Hide, FakeMsg::Show] {
            recorded.extend(ctrl.step(PanelEvent::Message(msg)));
            assert!(ctrl.check_invariants().is_ok());
        }
        assert_eq!(
            recorded,
            vec![PanelEffect::Show, PanelEffect::Hide, PanelEffect::Show]
        );
        assert_eq!(ctrl.visibility(), PanelVisibility::Shown { focused: false });
    }

    #[test]
    fn panel_controller_quit_while_shown_hides_then_quits_and_ignores_late_events() {
        let mut ctrl = PanelController::new(FakeDelegate::new(true), true);
        assert_eq!(
            ctrl.step(PanelEvent::Message(FakeMsg::QuitWithoutHiding)),
            vec![PanelEffect::Hide, PanelEffect::Quit]
        );
        assert_eq!(ctrl.visibility(), PanelVisibility::Hidden);
        assert!(ctrl.check_invariants().is_ok());

        assert!(ctrl.step(PanelEvent::Message(FakeMsg::Show)).is_empty());
        assert!(ctrl.step(PanelEvent::Key(OverlayKey::Escape)).is_empty());
        assert!(ctrl.step(PanelEvent::Focus(true)).is_empty());
        assert_eq!(ctrl.delegate.message_calls, 1);
        assert_eq!(ctrl.delegate.key_calls, 0);
        assert!(ctrl.check_invariants().is_ok());
    }

    #[test]
    fn panel_controller_quit_while_hidden_quits_without_hide() {
        let mut ctrl = PanelController::new(FakeDelegate::new(false), true);
        assert_eq!(
            ctrl.step(PanelEvent::Message(FakeMsg::QuitWithoutHiding)),
            vec![PanelEffect::Quit]
        );
        assert_eq!(ctrl.visibility(), PanelVisibility::Hidden);
        assert!(ctrl.check_invariants().is_ok());
        assert!(ctrl.step(PanelEvent::Message(FakeMsg::Show)).is_empty());
        assert_eq!(ctrl.delegate.message_calls, 1);
    }

    #[test]
    fn panel_controller_keys_dismiss_when_shown_and_ignore_when_hidden() {
        let mut ctrl = PanelController::new(FakeDelegate::new(false), true);
        assert!(ctrl.step(PanelEvent::Key(OverlayKey::Escape)).is_empty());
        assert_eq!(ctrl.delegate.key_calls, 0);
        assert!(!ctrl.is_shown());

        assert_eq!(
            ctrl.step(PanelEvent::Message(FakeMsg::Show)),
            vec![PanelEffect::Show]
        );
        assert!(ctrl.is_shown());
        assert!(ctrl.step(PanelEvent::Focus(true)).is_empty());

        assert_eq!(
            ctrl.step(PanelEvent::Key(OverlayKey::Escape)),
            vec![PanelEffect::Hide]
        );
        assert_eq!(ctrl.delegate.key_calls, 1);
        assert_eq!(ctrl.visibility(), PanelVisibility::Hidden);
        assert!(!ctrl.is_shown());
        assert!(ctrl.check_invariants().is_ok());
    }

    #[test]
    fn panel_controller_check_invariants_rejects_visibility_divergence() {
        let mut ctrl = PanelController::new(FakeDelegate::new(false), true);
        ctrl.delegate.visible = true;
        assert!(ctrl.check_invariants().is_err());
    }
}
