//! Explicit state machine for the `gary-theme` interactive picker.
//!
//! States:
//! - [`ThemePickerState::Hidden`] — picker panel is closed; `active_id` tracks the committed theme.
//! - [`ThemePickerState::Open`] — picker panel is visible at `selected` with no active preview.
//! - [`ThemePickerState::Previewing`] — picker panel is visible at `selected` with a live preview
//!   broadcast to `garyd` that must be reverted on cancel or when returning to `active_id`.

use gary_config::Theme;
use gary_types::{InvariantViolation, ensure};

use crate::catalog::NamedPalette;

/// Explicit state of the theme picker overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemePickerState {
    /// Picker is closed; `active_id` identifies the currently committed palette.
    Hidden { active_id: String },
    /// Picker is open at `selected` index with no un-reverted preview broadcast.
    Open { active_id: String, selected: usize },
    /// Picker is open at `selected` index with an active preview owned on `garyd`.
    Previewing { active_id: String, selected: usize },
}

/// Input events driving [`ThemePickerState::step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemePickerEvent {
    /// Opens the picker when hidden, or cancels (reverting any preview) when open.
    Toggle,
    /// Opens the picker if currently hidden.
    Open,
    /// Moves selection down (wrapping), reverting if landing back on `active_id`.
    ArrowDown,
    /// Moves selection up (wrapping), reverting if landing back on `active_id`.
    ArrowUp,
    /// Pointer-press on catalog row `usize`: previews another row, reverts on `active_id`,
    /// or confirms when clicking the already-selected row.
    Click(usize),
    /// Commits the selected theme and triggers external target sync.
    Confirm,
    /// Closes the picker and reverts any active preview.
    Cancel,
    /// Records that `garyd` committed the palette with the given identifier.
    Committed(String),
    /// Closes the picker locally without sending a revert after `garyd` disconnects.
    Disconnect,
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
            Self::Hidden { active_id }
            | Self::Open { active_id, .. }
            | Self::Previewing { active_id, .. } => active_id,
        }
    }

    /// Returns `true` when the picker overlay should be visible.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. } | Self::Previewing { .. })
    }

    /// Returns `true` when a live preview is currently active.
    #[must_use]
    pub const fn is_previewing(&self) -> bool {
        matches!(self, Self::Previewing { .. })
    }

    /// Returns the currently highlighted catalog row index while open or previewing.
    #[must_use]
    pub const fn selected_index(&self) -> Option<usize> {
        match self {
            Self::Hidden { .. } => None,
            Self::Open { selected, .. } | Self::Previewing { selected, .. } => Some(*selected),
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
                    },
                    Vec::new(),
                )
            }
            (Self::Hidden { .. }, ThemePickerEvent::Committed(id)) => {
                (Self::Hidden { active_id: id }, Vec::new())
            }
            (
                Self::Hidden { active_id },
                ThemePickerEvent::ArrowDown
                | ThemePickerEvent::ArrowUp
                | ThemePickerEvent::Click(_)
                | ThemePickerEvent::Confirm
                | ThemePickerEvent::Cancel
                | ThemePickerEvent::Disconnect,
            ) => (Self::Hidden { active_id }, Vec::new()),

            (
                Self::Open {
                    active_id,
                    selected,
                },
                ThemePickerEvent::Open,
            ) => (Self::clamped_open(active_id, selected, catalog), Vec::new()),
            (
                Self::Previewing {
                    active_id,
                    selected,
                },
                ThemePickerEvent::Open,
            ) => Self::clamp_previewing(active_id, selected, catalog),

            (
                Self::Open {
                    active_id,
                    selected,
                },
                ThemePickerEvent::ArrowDown,
            ) => Self::move_selection(active_id, false, catalog, |len| {
                Self::step_down(selected, len)
            }),
            (
                Self::Previewing {
                    active_id,
                    selected,
                },
                ThemePickerEvent::ArrowDown,
            ) => Self::move_selection(active_id, true, catalog, |len| {
                Self::step_down(selected, len)
            }),
            (
                Self::Open {
                    active_id,
                    selected,
                },
                ThemePickerEvent::ArrowUp,
            ) => Self::move_selection(active_id, false, catalog, |len| {
                Self::step_up(selected, len)
            }),
            (
                Self::Previewing {
                    active_id,
                    selected,
                },
                ThemePickerEvent::ArrowUp,
            ) => Self::move_selection(active_id, true, catalog, |len| Self::step_up(selected, len)),

            (
                Self::Open {
                    active_id,
                    selected,
                },
                ThemePickerEvent::Click(idx),
            ) => Self::click_row(active_id, selected, false, idx, catalog),
            (
                Self::Previewing {
                    active_id,
                    selected,
                },
                ThemePickerEvent::Click(idx),
            ) => Self::click_row(active_id, selected, true, idx, catalog),

            (
                Self::Open {
                    active_id,
                    selected,
                },
                ThemePickerEvent::Confirm,
            ) => Self::confirm_index(active_id, selected, false, catalog),
            (
                Self::Previewing {
                    active_id,
                    selected,
                },
                ThemePickerEvent::Confirm,
            ) => Self::confirm_index(active_id, selected, true, catalog),

            (
                Self::Open { active_id, .. },
                ThemePickerEvent::Cancel | ThemePickerEvent::Toggle | ThemePickerEvent::Disconnect,
            ) => (Self::Hidden { active_id }, Vec::new()),
            (
                Self::Previewing { active_id, .. },
                ThemePickerEvent::Cancel | ThemePickerEvent::Toggle,
            ) => (
                Self::Hidden { active_id },
                vec![ThemePickerEffect::SendRevert],
            ),
            (Self::Previewing { active_id, .. }, ThemePickerEvent::Disconnect) => {
                (Self::Hidden { active_id }, Vec::new())
            }

            (Self::Open { selected, .. }, ThemePickerEvent::Committed(id)) => {
                (Self::clamped_open(id, selected, catalog), Vec::new())
            }
            (Self::Previewing { selected, .. }, ThemePickerEvent::Committed(id)) => {
                if catalog.is_empty() {
                    (
                        Self::Open {
                            active_id: id,
                            selected: 0,
                        },
                        Vec::new(),
                    )
                } else {
                    let clamped = selected.min(catalog.len() - 1);
                    if catalog.get(clamped).is_some_and(|entry| entry.id == id) {
                        (
                            Self::Open {
                                active_id: id,
                                selected: clamped,
                            },
                            Vec::new(),
                        )
                    } else {
                        (
                            Self::Previewing {
                                active_id: id,
                                selected: clamped,
                            },
                            Vec::new(),
                        )
                    }
                }
            }
        };
        *self = next;
        effects
    }

    const fn step_down(selected: usize, len: usize) -> usize {
        if selected >= len {
            0
        } else {
            (selected + 1) % len
        }
    }

    const fn step_up(selected: usize, len: usize) -> usize {
        if selected == 0 || selected >= len {
            len - 1
        } else {
            selected - 1
        }
    }

    fn clamped_open(active_id: String, selected: usize, catalog: &[NamedPalette]) -> Self {
        let clamped = if catalog.is_empty() {
            0
        } else {
            selected.min(catalog.len() - 1)
        };
        Self::Open {
            active_id,
            selected: clamped,
        }
    }

    fn clamp_previewing(
        active_id: String,
        selected: usize,
        catalog: &[NamedPalette],
    ) -> (Self, Vec<ThemePickerEffect>) {
        if catalog.is_empty() {
            return (
                Self::Open {
                    active_id,
                    selected: 0,
                },
                vec![ThemePickerEffect::SendRevert],
            );
        }
        let clamped = selected.min(catalog.len() - 1);
        if catalog
            .get(clamped)
            .is_some_and(|entry| entry.id == active_id)
        {
            (
                Self::Open {
                    active_id,
                    selected: clamped,
                },
                vec![ThemePickerEffect::SendRevert],
            )
        } else {
            (
                Self::Previewing {
                    active_id,
                    selected: clamped,
                },
                Vec::new(),
            )
        }
    }

    fn revert_if(was_previewing: bool) -> Vec<ThemePickerEffect> {
        if was_previewing {
            vec![ThemePickerEffect::SendRevert]
        } else {
            Vec::new()
        }
    }

    fn move_selection(
        active_id: String,
        was_previewing: bool,
        catalog: &[NamedPalette],
        next_index: impl FnOnce(usize) -> usize,
    ) -> (Self, Vec<ThemePickerEffect>) {
        if catalog.is_empty() {
            return (
                Self::Open {
                    active_id,
                    selected: 0,
                },
                Self::revert_if(was_previewing),
            );
        }
        let idx = next_index(catalog.len());
        let Some(entry) = catalog.get(idx) else {
            return (
                Self::Open {
                    active_id,
                    selected: 0,
                },
                Self::revert_if(was_previewing),
            );
        };
        if entry.id == active_id {
            (
                Self::Open {
                    active_id,
                    selected: idx,
                },
                Self::revert_if(was_previewing),
            )
        } else {
            (
                Self::Previewing {
                    active_id,
                    selected: idx,
                },
                vec![ThemePickerEffect::SendPreview(entry.to_theme())],
            )
        }
    }

    fn click_row(
        active_id: String,
        selected: usize,
        was_previewing: bool,
        idx: usize,
        catalog: &[NamedPalette],
    ) -> (Self, Vec<ThemePickerEffect>) {
        if catalog.is_empty() {
            return (
                Self::Open {
                    active_id,
                    selected: 0,
                },
                Self::revert_if(was_previewing),
            );
        }
        if idx >= catalog.len() {
            return if was_previewing {
                Self::clamp_previewing(active_id, selected, catalog)
            } else {
                (Self::clamped_open(active_id, selected, catalog), Vec::new())
            };
        }
        if idx == selected {
            return Self::confirm_index(active_id, idx, was_previewing, catalog);
        }
        Self::move_selection(active_id, was_previewing, catalog, |_| idx)
    }

    fn confirm_index(
        active_id: String,
        selected: usize,
        was_previewing: bool,
        catalog: &[NamedPalette],
    ) -> (Self, Vec<ThemePickerEffect>) {
        match catalog.get(selected) {
            Some(chosen) => (
                Self::Hidden {
                    active_id: chosen.id.clone(),
                },
                vec![
                    ThemePickerEffect::SendCommit(chosen.to_theme()),
                    ThemePickerEffect::SyncExternalTargets(chosen.clone()),
                ],
            ),
            None => (Self::Hidden { active_id }, Self::revert_if(was_previewing)),
        }
    }

    /// Checks structural invariants of the picker state against `catalog`.
    pub fn check_invariants(&self, catalog: &[NamedPalette]) -> Result<(), InvariantViolation> {
        match self {
            Self::Hidden { .. } => Ok(()),
            Self::Open { selected, .. } => {
                if catalog.is_empty() {
                    ensure(*selected == 0, "ThemePickerState", || {
                        format!("empty catalog must have selected=0, got {selected}")
                    })
                } else {
                    ensure(*selected < catalog.len(), "ThemePickerState", || {
                        format!(
                            "selected index {selected} out of bounds for catalog len {}",
                            catalog.len()
                        )
                    })
                }
            }
            Self::Previewing {
                active_id,
                selected,
            } => {
                ensure(!catalog.is_empty(), "ThemePickerState", || {
                    "empty catalog cannot be previewing".to_owned()
                })?;
                ensure(*selected < catalog.len(), "ThemePickerState", || {
                    format!(
                        "selected index {selected} out of bounds for catalog len {}",
                        catalog.len()
                    )
                })?;
                let is_active = catalog
                    .get(*selected)
                    .is_some_and(|entry| entry.id == *active_id);
                ensure(!is_active, "ThemePickerState", || {
                    format!("cannot preview already-active theme {active_id:?}")
                })
            }
        }
    }
}
