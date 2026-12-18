//! M3 `BarController` (builtin bar + clear-bar WCAG AAA contrast) and M4 `MenuBarReveal`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gary_types::{BarBackground, DisplayId, InvariantViolation, Rgba, SurfaceLayer, ensure};

use crate::effect::Effect;
use crate::timer::{TimerCommand, TimerId, TimerKind, Token, Tokens};

const AAA_CONTRAST_TARGET: f64 = 7.0;
const REVEAL_POLL_INTERVAL: Duration = Duration::from_millis(100);
const LEVEL_BELOW_MENUBAR: isize = 23;

/// M3: Builtin 5-section bar enablement and clear-bar AAA contrast resampling.
#[derive(Debug, Clone, PartialEq)]
pub struct BarController {
    enabled: bool,
    background: BarBackground,
    theme_fg: Rgba,
    displays: BTreeSet<DisplayId>,
    contrast_fg: BTreeMap<DisplayId, Rgba>,
    resample_timers: BTreeMap<DisplayId, Token>,
}

impl BarController {
    #[must_use]
    pub fn new(background: BarBackground, theme_fg: Rgba) -> Self {
        Self {
            enabled: true,
            background,
            theme_fg,
            displays: BTreeSet::new(),
            contrast_fg: BTreeMap::new(),
            resample_timers: BTreeMap::new(),
        }
    }

    /// Synchronizes builtin bar enablement, display list, and background mode without leaking timers.
    pub fn sync(
        &mut self,
        custom_bar_running: bool,
        background: BarBackground,
        theme_fg: Rgba,
        displays: Vec<DisplayId>,
        tokens: &mut Tokens,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.enabled = !custom_bar_running;
        self.background = background;
        self.theme_fg = theme_fg;
        let display_set: BTreeSet<DisplayId> = displays.iter().cloned().collect();
        self.displays = display_set.clone();

        let cleared_contrast: Vec<DisplayId> = self
            .contrast_fg
            .keys()
            .filter(|d| !display_set.contains(*d) || !self.needs_contrast())
            .cloned()
            .collect();
        for d in cleared_contrast {
            self.contrast_fg.remove(&d);
            effects.push(Effect::SetBarContrastForeground {
                display: d,
                color: None,
            });
        }

        let stale_timers: Vec<(DisplayId, Token)> = self
            .resample_timers
            .iter()
            .filter(|(d, _)| !display_set.contains(*d) || !self.needs_contrast())
            .map(|(d, t)| (d.clone(), *t))
            .collect();
        for (d, tok) in stale_timers {
            self.resample_timers.remove(&d);
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::BarContrastResample(d),
                token: tok,
            })));
        }

        effects.push(Effect::SyncBuiltinBar {
            enabled: self.enabled,
            displays: self.displays.iter().cloned().collect(),
            background: self.background,
        });

        if self.needs_contrast() {
            let targets: Vec<DisplayId> = self.displays.iter().cloned().collect();
            for d in targets {
                effects.push(Effect::SampleWallpaperBand { display: d.clone() });
                self.arm_resample_timer(d, Duration::from_secs(1), tokens, &mut effects);
            }
        }
        effects
    }

    /// Schedules wallpaper band resampling when the macOS wallpaper changes.
    pub fn on_wallpaper_changed(&mut self, tokens: &mut Tokens) -> Vec<Effect> {
        if !self.needs_contrast() {
            return Vec::new();
        }
        let mut effects = Vec::new();
        let targets: Vec<DisplayId> = self.displays.iter().cloned().collect();
        for d in targets {
            self.arm_resample_timer(d, Duration::from_millis(500), tokens, &mut effects);
        }
        effects
    }

    /// Handles a contrast resample timer firing (stale tokens ignored).
    pub fn on_resample_timer(&mut self, display: &DisplayId, token: Token) -> Vec<Effect> {
        if !self.needs_contrast() {
            return Vec::new();
        }
        if self.resample_timers.get(display) == Some(&token) {
            self.resample_timers.remove(display);
            vec![Effect::SampleWallpaperBand {
                display: display.clone(),
            }]
        } else {
            Vec::new()
        }
    }

    /// Computes WCAG AAA 7:1 contrast foreground color for a sampled wallpaper strip.
    pub fn on_wallpaper_sampled(&mut self, display: &DisplayId, average: Rgba) -> Vec<Effect> {
        if !self.needs_contrast() || !self.displays.contains(display) {
            return Vec::new();
        }
        let adjusted = self
            .theme_fg
            .ensure_contrast(average.with_alpha(1.0), AAA_CONTRAST_TARGET);
        self.contrast_fg.insert(display.clone(), adjusted);
        vec![Effect::SetBarContrastForeground {
            display: display.clone(),
            color: Some(adjusted),
        }]
    }

    /// Cancels all armed resample timers on shutdown.
    pub fn shutdown(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        for (d, tok) in std::mem::take(&mut self.resample_timers) {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::BarContrastResample(d),
                token: tok,
            })));
        }
        for d in std::mem::take(&mut self.contrast_fg).into_keys() {
            effects.push(Effect::SetBarContrastForeground {
                display: d,
                color: None,
            });
        }
        effects
    }

    fn arm_resample_timer(
        &mut self,
        display: DisplayId,
        after: Duration,
        tokens: &mut Tokens,
        effects: &mut Vec<Effect>,
    ) {
        if let Some(prev) = self.resample_timers.remove(&display) {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::BarContrastResample(display.clone()),
                token: prev,
            })));
        }
        let tok = tokens.issue();
        self.resample_timers.insert(display.clone(), tok);
        effects.push(Effect::Timer(TimerCommand::Arm {
            id: TimerId {
                kind: TimerKind::BarContrastResample(display),
                token: tok,
            },
            after,
        }));
    }

    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    const fn needs_contrast(&self) -> bool {
        self.enabled && matches!(self.background, BarBackground::None)
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if !self.needs_contrast() {
            ensure(self.contrast_fg.is_empty(), "BarController", || {
                "contrast_fg retained when clear-bar contrast is inactive".into()
            })?;
            ensure(self.resample_timers.is_empty(), "BarController", || {
                "resample_timers retained when clear-bar contrast is inactive".into()
            })?;
        }
        for d in self.contrast_fg.keys() {
            ensure(self.displays.contains(d), "BarController", || {
                format!("contrast_fg for unknown display {d}")
            })?;
        }
        for d in self.resample_timers.keys() {
            ensure(self.displays.contains(d), "BarController", || {
                format!("resample_timer for unknown display {d}")
            })?;
        }
        Ok(())
    }
}

/// Per-display reveal phase for M4 [`MenuBarReveal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealPhase {
    Aside { native_was_shown: bool },
}

/// M4: Drops Gary's bar overlay from level 26 to 23 when hovering the top edge to reveal macOS menu bar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MenuBarReveal {
    aside: BTreeMap<DisplayId, RevealPhase>,
    poll_timer: Option<Token>,
}

impl MenuBarReveal {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Moves a display's bar aside when allowed by config and system menu-bar claims.
    pub fn on_top_edge_entered(
        &mut self,
        display: DisplayId,
        native_was_shown: bool,
        reveal_enabled: bool,
        menu_bar_hidden_by_claim: bool,
        tokens: &mut Tokens,
    ) -> Vec<Effect> {
        if !reveal_enabled || menu_bar_hidden_by_claim {
            return Vec::new();
        }
        let mut effects = Vec::new();
        self.aside
            .insert(display.clone(), RevealPhase::Aside { native_was_shown });
        effects.push(Effect::SetBarOverlayReveal {
            display,
            level: LEVEL_BELOW_MENUBAR,
            opacity: 0.0,
        });
        self.ensure_poll_timer(&mut effects, tokens);
        effects
    }

    /// Restores a display's bar to level 26 once the pointer leaves the top band and native menu bar closes.
    pub fn on_sample(
        &mut self,
        display: &DisplayId,
        pointer_in_band: bool,
        native_revealed: bool,
    ) -> Vec<Effect> {
        let Some(&RevealPhase::Aside { native_was_shown }) = self.aside.get(display) else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        if !pointer_in_band && (native_was_shown || !native_revealed) {
            self.aside.remove(display);
            effects.push(Effect::SetBarOverlayReveal {
                display: display.clone(),
                level: SurfaceLayer::Notch.macos_level(),
                opacity: 1.0,
            });
            self.cancel_poll_if_empty(&mut effects);
        }
        effects
    }

    /// Drops any disconnected display from `aside` and stops polling if none remain.
    pub fn retain_displays(&mut self, valid: &BTreeSet<DisplayId>) -> Vec<Effect> {
        let mut effects = Vec::new();
        let vanished: Vec<DisplayId> = self
            .aside
            .keys()
            .filter(|d| !valid.contains(*d))
            .cloned()
            .collect();
        for display in vanished {
            self.aside.remove(&display);
            effects.push(Effect::SetBarOverlayReveal {
                display,
                level: SurfaceLayer::Notch.macos_level(),
                opacity: 1.0,
            });
        }
        self.cancel_poll_if_empty(&mut effects);
        effects
    }

    /// Restores all displays immediately when reveal is disabled or menu-bar hide claim becomes active.
    pub fn restore_all(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let keys: Vec<DisplayId> = self.aside.keys().cloned().collect();
        self.aside.clear();
        for display in keys {
            effects.push(Effect::SetBarOverlayReveal {
                display,
                level: SurfaceLayer::Notch.macos_level(),
                opacity: 1.0,
            });
        }
        self.cancel_poll_if_empty(&mut effects);
        effects
    }

    /// Re-arms the 100ms poll timer while any display remains aside.
    pub fn on_poll_timer(&mut self, token: Token, tokens: &mut Tokens) -> Vec<Effect> {
        if self.poll_timer != Some(token) {
            return Vec::new();
        }
        self.poll_timer = None;
        let mut effects = Vec::new();
        if !self.aside.is_empty() {
            self.ensure_poll_timer(&mut effects, tokens);
        }
        effects
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.aside.is_empty()
    }

    #[must_use]
    pub fn aside_displays(&self) -> &BTreeMap<DisplayId, RevealPhase> {
        &self.aside
    }

    fn ensure_poll_timer(&mut self, effects: &mut Vec<Effect>, tokens: &mut Tokens) {
        if self.poll_timer.is_none() && !self.aside.is_empty() {
            let token = tokens.issue();
            self.poll_timer = Some(token);
            effects.push(Effect::Timer(TimerCommand::Arm {
                id: TimerId {
                    kind: TimerKind::MenuBarRevealPoll,
                    token,
                },
                after: REVEAL_POLL_INTERVAL,
            }));
        }
    }

    fn cancel_poll_if_empty(&mut self, effects: &mut Vec<Effect>) {
        if self.aside.is_empty()
            && let Some(token) = self.poll_timer.take()
        {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::MenuBarRevealPoll,
                token,
            })));
        }
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.poll_timer.is_some() == !self.aside.is_empty(),
            "MenuBarReveal",
            || "poll_timer presence disagrees with aside displays".into(),
        )
    }
}
