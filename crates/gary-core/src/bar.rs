//! M3 `BarController` (builtin bar + clear-bar WCAG AAA contrast) and M4 `MenuBarReveal`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gary_types::{BarBackground, DisplayId, InvariantViolation, Rgba, ensure};

use crate::effect::Effect;
use crate::timer::{TimerCommand, TimerId, TimerKind, Token, Tokens};

const AAA_CONTRAST_TARGET: f64 = 7.0;

/// M3: Builtin 5-section bar enablement and clear-bar AAA contrast resampling.
#[derive(Debug, Clone, PartialEq)]
pub struct BarController {
    enabled: bool,
    background: BarBackground,
    theme_fg: Rgba,
    height: f64,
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
            height: gary_config::BarTheme::default().height,
            displays: BTreeSet::new(),
            contrast_fg: BTreeMap::new(),
            resample_timers: BTreeMap::new(),
        }
    }

    /// Synchronizes builtin bar enablement, display list, background mode, and height without
    /// leaking timers.
    #[expect(
        clippy::too_many_arguments,
        reason = "bar sync keeps all bar parameters explicit without a one-off wrapper struct"
    )]
    pub fn sync(
        &mut self,
        custom_bar_running: bool,
        background: BarBackground,
        theme_fg: Rgba,
        height: f64,
        displays: Vec<DisplayId>,
        tokens: &mut Tokens,
        effects: &mut Vec<Effect>,
    ) {
        let enabled = !custom_bar_running;
        let display_set: BTreeSet<DisplayId> = displays.into_iter().collect();
        if self.enabled == enabled
            && self.background == background
            && self.theme_fg == theme_fg
            && self.height.to_bits() == height.to_bits()
            && self.displays == display_set
        {
            return;
        }
        self.enabled = enabled;
        self.background = background;
        self.theme_fg = theme_fg;
        self.height = height;
        self.displays = display_set;

        let cleared_contrast: Vec<DisplayId> = self
            .contrast_fg
            .keys()
            .filter(|d| !self.displays.contains(*d) || !self.needs_contrast())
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
            .filter(|(d, _)| !self.displays.contains(*d) || !self.needs_contrast())
            .map(|(d, t)| (d.clone(), *t))
            .collect();
        for (d, tok) in stale_timers {
            self.resample_timers.remove(&d);
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::WallpaperResample(d),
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
                self.arm_resample_timer(d, Duration::from_secs(1), tokens, effects);
            }
        }
    }

    pub fn on_wallpaper_changed(&mut self, tokens: &mut Tokens, effects: &mut Vec<Effect>) {
        if !self.needs_contrast() {
            return;
        }
        let targets: Vec<DisplayId> = self.displays.iter().cloned().collect();
        for d in targets {
            self.arm_resample_timer(d, Duration::from_millis(500), tokens, effects);
        }
    }

    pub fn on_resample_timer(
        &mut self,
        display: &DisplayId,
        token: Token,
        effects: &mut Vec<Effect>,
    ) {
        if !self.needs_contrast() {
            return;
        }
        if self.resample_timers.get(display) == Some(&token) {
            self.resample_timers.remove(display);
            effects.push(Effect::SampleWallpaperBand {
                display: display.clone(),
            });
        }
    }

    pub fn on_wallpaper_sampled(
        &mut self,
        display: &DisplayId,
        average: Rgba,
        effects: &mut Vec<Effect>,
    ) {
        if !self.needs_contrast() || !self.displays.contains(display) {
            return;
        }
        let adjusted = self
            .theme_fg
            .ensure_contrast(average.with_alpha(1.0), AAA_CONTRAST_TARGET);
        self.contrast_fg.insert(display.clone(), adjusted);
        effects.push(Effect::SetBarContrastForeground {
            display: display.clone(),
            color: Some(adjusted),
        });
    }

    pub fn shutdown(&mut self, effects: &mut Vec<Effect>) {
        for (d, tok) in std::mem::take(&mut self.resample_timers) {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::WallpaperResample(d),
                token: tok,
            })));
        }
        for d in std::mem::take(&mut self.contrast_fg).into_keys() {
            effects.push(Effect::SetBarContrastForeground {
                display: d,
                color: None,
            });
        }
    }

    fn arm_resample_timer(
        &mut self,
        display: DisplayId,
        after: Duration,
        tokens: &mut Tokens,
        effects: &mut Vec<Effect>,
    ) {
        let Some(tok) = tokens.issue() else {
            return;
        };
        if let Some(prev) = self.resample_timers.remove(&display) {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::WallpaperResample(display.clone()),
                token: prev,
            })));
        }
        self.resample_timers.insert(display.clone(), tok);
        effects.push(Effect::Timer(TimerCommand::Arm {
            id: TimerId {
                kind: TimerKind::WallpaperResample(display),
                token: tok,
            },
            after,
        }));
    }

    /// Returns the configured logical height of the builtin bar in points.
    #[must_use]
    pub const fn height(&self) -> f64 {
        self.height
    }

    #[must_use]
    pub fn displays(&self) -> &BTreeSet<DisplayId> {
        &self.displays
    }

    /// Returns the computed WCAG AAA contrast foreground color for a clear bar on `display`.
    #[must_use]
    pub fn contrast_fg(&self, display: &DisplayId) -> Option<Rgba> {
        self.contrast_fg.get(display).copied()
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

/// M4: Moves Gary's bar overlay aside when hovering the top edge to reveal the native menu bar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MenuBarReveal {
    aside: BTreeMap<DisplayId, RevealPhase>,
}

impl MenuBarReveal {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_top_edge_entered(
        &mut self,
        display: DisplayId,
        native_was_shown: bool,
        reveal_enabled: bool,
        menu_bar_hidden_by_claim: bool,
        effects: &mut Vec<Effect>,
    ) {
        if !reveal_enabled || menu_bar_hidden_by_claim {
            return;
        }
        self.aside
            .insert(display.clone(), RevealPhase::Aside { native_was_shown });
        effects.push(Effect::SetBarOverlayReveal {
            display,
            aside: true,
        });
    }

    pub fn on_sample(
        &mut self,
        display: &DisplayId,
        pointer_in_band: bool,
        native_revealed: bool,
        effects: &mut Vec<Effect>,
    ) {
        let Some(&RevealPhase::Aside { native_was_shown }) = self.aside.get(display) else {
            return;
        };
        if !pointer_in_band && (native_was_shown || !native_revealed) {
            self.aside.remove(display);
            effects.push(Effect::SetBarOverlayReveal {
                display: display.clone(),
                aside: false,
            });
        }
    }

    pub fn retain_displays(&mut self, valid: &BTreeSet<DisplayId>, effects: &mut Vec<Effect>) {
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
                aside: false,
            });
        }
    }

    pub fn restore_all(&mut self, effects: &mut Vec<Effect>) {
        let keys: Vec<DisplayId> = self.aside.keys().cloned().collect();
        self.aside.clear();
        for display in keys {
            effects.push(Effect::SetBarOverlayReveal {
                display,
                aside: false,
            });
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.aside.is_empty()
    }

    #[must_use]
    pub fn aside_displays(&self) -> &BTreeMap<DisplayId, RevealPhase> {
        &self.aside
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        Ok(())
    }
}
