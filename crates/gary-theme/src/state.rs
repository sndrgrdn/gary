//! Explicit state machine for the `gary-theme` interactive picker.
//!
//! States:
//! - [`ThemePickerState::Hidden`] — picker panel is closed; `active_id` tracks the committed theme.
//! - [`ThemePickerState::Open`] — picker panel is visible at `selected` index; `previewing` tracks
//!   whether a live preview has been broadcast to `garyd` and must be reverted on cancel.

use gary_config::Theme;
use gary_types::{InvariantViolation, ensure};

use crate::catalog::NamedPalette;

/// Explicit state of the theme picker overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemePickerState {
    /// Picker is closed; `active_id` identifies the currently committed palette.
    Hidden { active_id: String },
    /// Picker is open at `selected` index inside the catalog.
    Open {
        active_id: String,
        selected: usize,
        previewing: bool,
    },
}

/// Input events driving [`ThemePickerState::step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemePickerEvent {
    /// Opens the picker when hidden, or cancels (reverting any preview) when open.
    Toggle,
    /// Opens the picker if currently hidden.
    Open,
    /// Moves selection down (wrapping) and broadcasts an immediate live preview.
    ArrowDown,
    /// Moves selection up (wrapping) and broadcasts an immediate live preview.
    ArrowUp,
    /// Commits the selected theme and triggers external target sync.
    Confirm,
    /// Closes the picker and reverts any active preview.
    Cancel,
}

/// Data-only side effects returned by [`ThemePickerState::step`].
#[derive(Debug, Clone, PartialEq)]
pub enum ThemePickerEffect {
    /// Broadcast a transient live theme preview over `garyd` (zero disk writes).
    SendPreview(Theme),
    /// Commit the selected theme persistently over `garyd`.
    SendCommit(Theme),
    /// Revert an active preview owned by this client on `garyd`.
    SendRevert,
    /// Render and atomically sync external app configs (Ghostty, Neovim, macOS appearance).
    SyncExternalTargets(NamedPalette),
}

impl ThemePickerState {
    /// Creates a new picker in the [`ThemePickerState::Hidden`] state.
    #[must_use]
    pub fn new(active_id: impl Into<String>) -> Self {
        Self::Hidden {
            active_id: active_id.into(),
        }
    }

    /// Returns the currently committed palette identifier.
    #[must_use]
    pub fn active_id(&self) -> &str {
        match self {
            Self::Hidden { active_id } | Self::Open { active_id, .. } => active_id,
        }
    }

    /// Total transition function over `(state, event)`.
    #[must_use]
    pub fn step(
        &mut self,
        event: ThemePickerEvent,
        catalog: &[NamedPalette],
    ) -> Vec<ThemePickerEffect> {
        let current = std::mem::replace(
            self,
            Self::Hidden {
                active_id: String::new(),
            },
        );
        let (next, effects) = match (current, event) {
            (Self::Hidden { active_id }, ThemePickerEvent::Toggle | ThemePickerEvent::Open) => {
                let selected = catalog
                    .iter()
                    .position(|entry| entry.id == active_id)
                    .unwrap_or(0);
                (
                    Self::Open {
                        active_id,
                        selected,
                        previewing: false,
                    },
                    Vec::new(),
                )
            }
            (
                Self::Hidden { active_id },
                ThemePickerEvent::ArrowDown
                | ThemePickerEvent::ArrowUp
                | ThemePickerEvent::Confirm
                | ThemePickerEvent::Cancel,
            ) => (Self::Hidden { active_id }, Vec::new()),

            (
                Self::Open {
                    active_id,
                    selected,
                    previewing,
                },
                ThemePickerEvent::Open,
            ) => {
                if catalog.is_empty() {
                    (
                        Self::Open {
                            active_id,
                            selected: 0,
                            previewing: false,
                        },
                        Self::revert_if(previewing),
                    )
                } else {
                    (
                        Self::Open {
                            active_id,
                            selected: selected.min(catalog.len() - 1),
                            previewing,
                        },
                        Vec::new(),
                    )
                }
            }
            (
                Self::Open {
                    active_id,
                    selected,
                    previewing,
                },
                ThemePickerEvent::ArrowDown,
            ) => Self::step_preview(active_id, previewing, catalog, |len| {
                if selected >= len {
                    0
                } else {
                    (selected + 1) % len
                }
            }),
            (
                Self::Open {
                    active_id,
                    selected,
                    previewing,
                },
                ThemePickerEvent::ArrowUp,
            ) => Self::step_preview(active_id, previewing, catalog, |len| {
                if selected == 0 || selected >= len {
                    len - 1
                } else {
                    selected - 1
                }
            }),
            (
                Self::Open {
                    active_id,
                    selected,
                    previewing,
                },
                ThemePickerEvent::Confirm,
            ) => match catalog.get(selected) {
                Some(chosen) => (
                    Self::Hidden {
                        active_id: chosen.id.clone(),
                    },
                    vec![
                        ThemePickerEffect::SendCommit(chosen.to_theme()),
                        ThemePickerEffect::SyncExternalTargets(chosen.clone()),
                    ],
                ),
                None => (Self::Hidden { active_id }, Self::revert_if(previewing)),
            },
            (
                Self::Open {
                    active_id,
                    selected: _,
                    previewing,
                },
                ThemePickerEvent::Cancel | ThemePickerEvent::Toggle,
            ) => (Self::Hidden { active_id }, Self::revert_if(previewing)),
        };
        *self = next;
        effects
    }

    fn revert_if(previewing: bool) -> Vec<ThemePickerEffect> {
        if previewing {
            vec![ThemePickerEffect::SendRevert]
        } else {
            Vec::new()
        }
    }

    fn step_preview(
        active_id: String,
        previewing: bool,
        catalog: &[NamedPalette],
        next_index: impl FnOnce(usize) -> usize,
    ) -> (Self, Vec<ThemePickerEffect>) {
        if catalog.is_empty() {
            return (
                Self::Open {
                    active_id,
                    selected: 0,
                    previewing: false,
                },
                Self::revert_if(previewing),
            );
        }
        let idx = next_index(catalog.len());
        let fx = catalog
            .get(idx)
            .map(|entry| ThemePickerEffect::SendPreview(entry.to_theme()))
            .into_iter()
            .collect();
        (
            Self::Open {
                active_id,
                selected: idx,
                previewing: true,
            },
            fx,
        )
    }

    /// Checks structural invariants of the picker state against `catalog`.
    pub fn check_invariants(&self, catalog: &[NamedPalette]) -> Result<(), InvariantViolation> {
        match self {
            Self::Hidden { .. } => Ok(()),
            Self::Open {
                selected,
                previewing,
                ..
            } => {
                if catalog.is_empty() {
                    ensure(*selected == 0, "ThemePickerState", || {
                        format!("empty catalog must have selected=0, got {selected}")
                    })?;
                    ensure(!previewing, "ThemePickerState", || {
                        "empty catalog cannot be previewing".to_owned()
                    })?;
                } else {
                    ensure(*selected < catalog.len(), "ThemePickerState", || {
                        format!(
                            "selected index {selected} out of bounds for catalog len {}",
                            catalog.len()
                        )
                    })?;
                }
                Ok(())
            }
        }
    }
}
