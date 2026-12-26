//! M3 `BarController` (builtin bar) and M4 `MenuBarReveal`.

use std::collections::{BTreeMap, BTreeSet};

use gary_types::{BarBackground, DisplayId, InvariantViolation, ensure};

use crate::effect::Effect;

/// M3: Builtin 5-section bar display and height synchronization.
#[derive(Debug, Clone, PartialEq)]
pub struct BarController {
    background: BarBackground,
    height: f64,
    displays: BTreeSet<DisplayId>,
}

impl BarController {
    #[must_use]
    pub fn new(background: BarBackground) -> Self {
        Self {
            background,
            height: gary_config::BarTheme::default().height,
            displays: BTreeSet::new(),
        }
    }

    /// Synchronizes builtin bar display list, background mode, and height.
    pub fn sync(
        &mut self,
        background: BarBackground,
        height: f64,
        displays: Vec<DisplayId>,
        effects: &mut Vec<Effect>,
    ) {
        let display_set: BTreeSet<DisplayId> = displays.into_iter().collect();
        if self.background == background
            && self.height.to_bits() == height.to_bits()
            && self.displays == display_set
        {
            return;
        }
        self.background = background;
        self.height = height;
        self.displays = display_set;

        effects.push(Effect::SyncBuiltinBar {
            enabled: true,
            displays: self.displays.iter().cloned().collect(),
            background: self.background,
        });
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

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.height.is_finite() && self.height > 0.0,
            "BarController",
            || format!("bar height {} must be finite and positive", self.height),
        )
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
