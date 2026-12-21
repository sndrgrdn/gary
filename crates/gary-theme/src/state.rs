//! Explicit state machine for the `gary-theme` interactive picker with type-to-filter.
//!
//! States:
//! - [`ThemePickerState::Hidden`] — picker panel is closed; `active_id` tracks the committed theme.
//! - [`ThemePickerState::Open`] — picker panel is visible at `selected` within `filter_catalog`
//!   with no active preview.
//! - [`ThemePickerState::Previewing`] — picker panel is visible at `selected` within
//!   `filter_catalog` with a live preview broadcast to `garyd` that must be reverted on cancel,
//!   escape, empty match, or when returning to `active_id`.

use gary_config::Theme;
use gary_types::{InvariantViolation, ensure};

use crate::catalog::NamedPalette;

/// Explicit state of the theme picker overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemePickerState {
    /// Picker is closed; `active_id` identifies the currently committed palette.
    Hidden { active_id: String },
    /// Picker is open at `selected` index inside the filtered catalog with no active preview.
    Open {
        active_id: String,
        query: String,
        selected: usize,
    },
    /// Picker is open at `selected` index inside the filtered catalog with an active preview
    /// owned on `garyd`.
    Previewing {
        active_id: String,
        query: String,
        selected: usize,
    },
}

/// Input events driving [`ThemePickerState::step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemePickerEvent {
    /// Opens the picker when hidden, or cancels (reverting any preview) when open.
    Toggle,
    /// Opens the picker if currently hidden.
    Open,
    /// Updates the type-to-filter query, selecting and previewing the top match when present.
    QueryChanged(String),
    /// Moves selection down (wrapping), reverting if landing back on `active_id`.
    ArrowDown,
    /// Moves selection up (wrapping), reverting if landing back on `active_id`.
    ArrowUp,
    /// Pointer-press on filtered row `usize`: previews another row, reverts on `active_id`,
    /// or confirms when clicking the already-selected row.
    Click(usize),
    /// Commits the selected theme and triggers external target sync.
    Confirm,
    /// Clears a non-empty filter query (reverting any preview); otherwise closes and reverts.
    Escape,
    /// Closes the picker immediately and reverts any active preview.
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
    /// Render and atomically sync external app configs (Ghostty, Neovim, Rex, wallpaper, Helium,
    /// macOS appearance).
    SyncExternalTargets(NamedPalette),
}

const RANK_PREFIX: u8 = 0;
const RANK_WORD_PREFIX: u8 = 1;
const RANK_SUBSTRING: u8 = 2;
const RANK_SUBSEQUENCE: u8 = 3;

fn is_word_boundary(s: &str, byte_idx: usize) -> bool {
    if byte_idx == 0 {
        return true;
    }
    s[..byte_idx]
        .chars()
        .next_back()
        .is_none_or(|ch| !ch.is_alphanumeric())
}

fn is_subsequence(haystack: &str, needle: &str) -> bool {
    let mut chars = haystack.chars();
    for want in needle.chars() {
        if !chars.any(|ch| ch == want) {
            return false;
        }
    }
    true
}

fn token_rank(token: &str, name_lower: &str, id_lower: &str, mode: &str) -> Option<u8> {
    if name_lower.starts_with(token) || id_lower.starts_with(token) {
        return Some(RANK_PREFIX);
    }
    if mode.starts_with(token) {
        return Some(RANK_WORD_PREFIX);
    }
    for field in [name_lower, id_lower] {
        if let Some(pos) = field.find(token) {
            return Some(if is_word_boundary(field, pos) {
                RANK_WORD_PREFIX
            } else {
                RANK_SUBSTRING
            });
        }
    }
    if is_subsequence(name_lower, token) || is_subsequence(id_lower, token) {
        return Some(RANK_SUBSEQUENCE);
    }
    None
}

/// Deterministically filters and ranks `catalog` by `query`, returning `(original_index, palette)`.
///
/// Blank queries return all palettes in catalog order. Multi-word queries require every token to
/// match the palette name, id, or mode (`"dark"` / `"light"`).
#[must_use]
pub fn filter_catalog<'a>(
    catalog: &'a [NamedPalette],
    query: &str,
) -> Vec<(usize, &'a NamedPalette)> {
    let tokens: Vec<String> = query
        .split_ascii_whitespace()
        .map(str::to_lowercase)
        .collect();
    if tokens.is_empty() {
        return catalog.iter().enumerate().collect();
    }

    let mut matches: Vec<(u8, u16, usize, &'a NamedPalette)> = Vec::new();
    for (idx, entry) in catalog.iter().enumerate() {
        let name_lower = entry.name.to_lowercase();
        let id_lower = entry.id.to_ascii_lowercase();
        let mode = if entry.is_dark { "dark" } else { "light" };
        let mut worst_rank = 0u8;
        let mut sum_rank = 0u16;
        let mut all_matched = true;
        for token in &tokens {
            if let Some(rank) = token_rank(token, &name_lower, &id_lower, mode) {
                worst_rank = worst_rank.max(rank);
                sum_rank += u16::from(rank);
            } else {
                all_matched = false;
                break;
            }
        }
        if all_matched {
            matches.push((worst_rank, sum_rank, idx, entry));
        }
    }
    matches.sort_by_key(|&(worst, sum, idx, _)| (worst, sum, idx));
    matches
        .into_iter()
        .map(|(_, _, idx, entry)| (idx, entry))
        .collect()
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

    /// Returns the active type-to-filter query string (always empty while hidden).
    #[must_use]
    pub fn query(&self) -> &str {
        match self {
            Self::Hidden { .. } => "",
            Self::Open { query, .. } | Self::Previewing { query, .. } => query,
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

    /// Returns the currently highlighted filtered row index while open or previewing.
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
                        query: String::new(),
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
                ThemePickerEvent::QueryChanged(_)
                | ThemePickerEvent::ArrowDown
                | ThemePickerEvent::ArrowUp
                | ThemePickerEvent::Click(_)
                | ThemePickerEvent::Confirm
                | ThemePickerEvent::Escape
                | ThemePickerEvent::Cancel
                | ThemePickerEvent::Disconnect,
            ) => (Self::Hidden { active_id }, Vec::new()),

            (
                Self::Open {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::Open,
            ) => (
                Self::clamped_open(active_id, query, selected, catalog),
                Vec::new(),
            ),
            (
                Self::Previewing {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::Open,
            ) => Self::clamp_previewing(active_id, query, selected, catalog),

            (Self::Open { active_id, .. }, ThemePickerEvent::QueryChanged(next_query)) => {
                Self::move_selection(active_id, next_query, false, catalog, |_| 0)
            }
            (Self::Previewing { active_id, .. }, ThemePickerEvent::QueryChanged(next_query)) => {
                Self::move_selection(active_id, next_query, true, catalog, |_| 0)
            }

            (
                Self::Open {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::ArrowDown,
            ) => Self::move_selection(active_id, query, false, catalog, |len| {
                Self::step_down(selected, len)
            }),
            (
                Self::Previewing {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::ArrowDown,
            ) => Self::move_selection(active_id, query, true, catalog, |len| {
                Self::step_down(selected, len)
            }),
            (
                Self::Open {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::ArrowUp,
            ) => Self::move_selection(active_id, query, false, catalog, |len| {
                Self::step_up(selected, len)
            }),
            (
                Self::Previewing {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::ArrowUp,
            ) => Self::move_selection(active_id, query, true, catalog, |len| {
                Self::step_up(selected, len)
            }),

            (
                Self::Open {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::Click(idx),
            ) => Self::click_row(active_id, query, selected, false, idx, catalog),
            (
                Self::Previewing {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::Click(idx),
            ) => Self::click_row(active_id, query, selected, true, idx, catalog),

            (
                Self::Open {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::Confirm,
            ) => Self::confirm_index(active_id, query, selected, false, catalog),
            (
                Self::Previewing {
                    active_id,
                    query,
                    selected,
                },
                ThemePickerEvent::Confirm,
            ) => Self::confirm_index(active_id, query, selected, true, catalog),

            (
                Self::Open {
                    active_id, query, ..
                },
                ThemePickerEvent::Escape,
            ) => Self::escape(active_id, query, false, catalog),
            (
                Self::Previewing {
                    active_id, query, ..
                },
                ThemePickerEvent::Escape,
            ) => Self::escape(active_id, query, true, catalog),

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

            (
                Self::Open {
                    query, selected, ..
                },
                ThemePickerEvent::Committed(id),
            ) => (Self::clamped_open(id, query, selected, catalog), Vec::new()),
            (
                Self::Previewing {
                    query, selected, ..
                },
                ThemePickerEvent::Committed(id),
            ) => {
                let filtered = filter_catalog(catalog, &query);
                if filtered.is_empty() {
                    (
                        Self::Open {
                            active_id: id,
                            query,
                            selected: 0,
                        },
                        Vec::new(),
                    )
                } else {
                    let clamped = selected.min(filtered.len() - 1);
                    if filtered
                        .get(clamped)
                        .is_some_and(|(_, entry)| entry.id == id)
                    {
                        (
                            Self::Open {
                                active_id: id,
                                query,
                                selected: clamped,
                            },
                            Vec::new(),
                        )
                    } else {
                        (
                            Self::Previewing {
                                active_id: id,
                                query,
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

    fn escape(
        active_id: String,
        query: String,
        was_previewing: bool,
        catalog: &[NamedPalette],
    ) -> (Self, Vec<ThemePickerEffect>) {
        let next = if query.is_empty() {
            Self::Hidden { active_id }
        } else {
            let selected = catalog
                .iter()
                .position(|entry| entry.id == active_id)
                .unwrap_or(0);
            Self::Open {
                active_id,
                query: String::new(),
                selected,
            }
        };
        (next, Self::revert_if(was_previewing))
    }

    fn clamped_open(
        active_id: String,
        query: String,
        selected: usize,
        catalog: &[NamedPalette],
    ) -> Self {
        let len = filter_catalog(catalog, &query).len();
        let clamped = if len == 0 { 0 } else { selected.min(len - 1) };
        Self::Open {
            active_id,
            query,
            selected: clamped,
        }
    }

    fn clamp_previewing(
        active_id: String,
        query: String,
        selected: usize,
        catalog: &[NamedPalette],
    ) -> (Self, Vec<ThemePickerEffect>) {
        let filtered = filter_catalog(catalog, &query);
        if filtered.is_empty() {
            return (
                Self::Open {
                    active_id,
                    query,
                    selected: 0,
                },
                vec![ThemePickerEffect::SendRevert],
            );
        }
        let clamped = selected.min(filtered.len() - 1);
        if filtered
            .get(clamped)
            .is_some_and(|(_, entry)| entry.id == active_id)
        {
            (
                Self::Open {
                    active_id,
                    query,
                    selected: clamped,
                },
                vec![ThemePickerEffect::SendRevert],
            )
        } else {
            (
                Self::Previewing {
                    active_id,
                    query,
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
        query: String,
        was_previewing: bool,
        catalog: &[NamedPalette],
        next_index: impl FnOnce(usize) -> usize,
    ) -> (Self, Vec<ThemePickerEffect>) {
        let filtered = filter_catalog(catalog, &query);
        if filtered.is_empty() {
            return (
                Self::Open {
                    active_id,
                    query,
                    selected: 0,
                },
                Self::revert_if(was_previewing),
            );
        }
        let idx = next_index(filtered.len());
        let Some((_, entry)) = filtered.get(idx) else {
            return (
                Self::Open {
                    active_id,
                    query,
                    selected: 0,
                },
                Self::revert_if(was_previewing),
            );
        };
        if entry.id == active_id {
            (
                Self::Open {
                    active_id,
                    query,
                    selected: idx,
                },
                Self::revert_if(was_previewing),
            )
        } else {
            (
                Self::Previewing {
                    active_id,
                    query,
                    selected: idx,
                },
                vec![ThemePickerEffect::SendPreview(entry.to_theme())],
            )
        }
    }

    fn click_row(
        active_id: String,
        query: String,
        selected: usize,
        was_previewing: bool,
        idx: usize,
        catalog: &[NamedPalette],
    ) -> (Self, Vec<ThemePickerEffect>) {
        let filtered_len = filter_catalog(catalog, &query).len();
        if filtered_len == 0 {
            return (
                Self::Open {
                    active_id,
                    query,
                    selected: 0,
                },
                Self::revert_if(was_previewing),
            );
        }
        if idx >= filtered_len {
            return if was_previewing {
                Self::clamp_previewing(active_id, query, selected, catalog)
            } else {
                (
                    Self::clamped_open(active_id, query, selected, catalog),
                    Vec::new(),
                )
            };
        }
        if idx == selected {
            return Self::confirm_index(active_id, query, idx, was_previewing, catalog);
        }
        Self::move_selection(active_id, query, was_previewing, catalog, |_| idx)
    }

    fn confirm_index(
        active_id: String,
        query: String,
        selected: usize,
        was_previewing: bool,
        catalog: &[NamedPalette],
    ) -> (Self, Vec<ThemePickerEffect>) {
        let filtered = filter_catalog(catalog, &query);
        match filtered.get(selected) {
            Some((_, chosen)) => (
                Self::Hidden {
                    active_id: chosen.id.clone(),
                },
                vec![
                    ThemePickerEffect::SendCommit(chosen.to_theme()),
                    ThemePickerEffect::SyncExternalTargets((*chosen).clone()),
                ],
            ),
            None => (
                Self::Open {
                    active_id,
                    query,
                    selected: 0,
                },
                Self::revert_if(was_previewing),
            ),
        }
    }

    /// Checks structural invariants of the picker state against `catalog`.
    pub fn check_invariants(&self, catalog: &[NamedPalette]) -> Result<(), InvariantViolation> {
        match self {
            Self::Hidden { .. } => Ok(()),
            Self::Open {
                query, selected, ..
            } => {
                let len = filter_catalog(catalog, query).len();
                if len == 0 {
                    ensure(*selected == 0, "ThemePickerState", || {
                        format!("empty filtered catalog must have selected=0, got {selected}")
                    })
                } else {
                    ensure(*selected < len, "ThemePickerState", || {
                        format!("selected index {selected} out of bounds for filtered len {len}")
                    })
                }
            }
            Self::Previewing {
                active_id,
                query,
                selected,
            } => {
                let filtered = filter_catalog(catalog, query);
                ensure(!filtered.is_empty(), "ThemePickerState", || {
                    "empty filtered catalog cannot be previewing".to_owned()
                })?;
                ensure(*selected < filtered.len(), "ThemePickerState", || {
                    format!(
                        "selected index {selected} out of bounds for filtered len {}",
                        filtered.len()
                    )
                })?;
                let is_active = filtered
                    .get(*selected)
                    .is_some_and(|(_, entry)| entry.id == *active_id);
                ensure(!is_active, "ThemePickerState", || {
                    format!("cannot preview already-active theme {active_id:?}")
                })
            }
        }
    }
}
