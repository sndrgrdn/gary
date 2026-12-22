//! Pure explicit state machine driving the cover-flow Gary theme picker.

use gary_config::Theme;
use gary_types::{InvariantViolation, ensure};

use crate::catalog::NamedPalette;

/// Explicit state of the cover-flow theme switcher.
#[derive(Clone, Debug, PartialEq)]
pub enum ThemePickerState {
    Hidden {
        active_id: String,
        next_close_token: u64,
    },
    Open {
        active_id: String,
        query: String,
        selected: usize,
        hovered_id: Option<String>,
        pressed_id: Option<String>,
        preview_active: bool,
        next_close_token: u64,
    },
    Closing {
        active_id: String,
        close_token: u64,
        next_close_token: u64,
        query: String,
        selected: usize,
    },
}

/// Events driving [`ThemePickerState::step`].
#[derive(Clone, Debug, PartialEq)]
pub enum ThemePickerEvent {
    Toggle,
    Open,
    Dismiss,
    Move(i32),
    SelectIndex(usize),
    SelectId(String),
    Hover(Option<String>),
    Press(Option<String>),
    Release { id: Option<String> },
    InsertText(String),
    Backspace,
    SetQuery(String),
    Escape,
    Commit,
    CloseFinished { token: u64 },
    NextWallpaper,
    SetActiveId(String),
    Disconnect,
}

/// Data-only effects emitted by [`ThemePickerState::step`].
#[derive(Clone, Debug, PartialEq)]
pub enum ThemePickerEffect {
    Show,
    ReleaseInput,
    BeginFadeOut { token: u64 },
    Hide,
    PreviewTheme(Theme),
    RevertPreview,
    CommitTheme(Theme),
    SyncTargets(NamedPalette),
    NextWallpaper(NamedPalette),
}

struct OpenCtx {
    active_id: String,
    query: String,
    selected: usize,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    preview_active: bool,
    next_close_token: u64,
}

impl OpenCtx {
    fn into_state(self) -> ThemePickerState {
        ThemePickerState::Open {
            active_id: self.active_id,
            query: self.query,
            selected: self.selected,
            hovered_id: self.hovered_id,
            pressed_id: self.pressed_id,
            preview_active: self.preview_active,
            next_close_token: self.next_close_token,
        }
    }

    fn select_filtered(
        mut self,
        idx: usize,
        filtered: &[(usize, &NamedPalette)],
    ) -> (ThemePickerState, Vec<ThemePickerEffect>) {
        let was_previewing = self.preview_active;
        let Some((_, entry)) = filtered.get(idx) else {
            self.selected = 0;
            self.preview_active = false;
            return (self.into_state(), revert_if(was_previewing));
        };
        self.selected = idx;
        if entry.id == self.active_id {
            self.preview_active = false;
            (self.into_state(), revert_if(was_previewing))
        } else {
            self.preview_active = true;
            (
                self.into_state(),
                vec![ThemePickerEffect::PreviewTheme(entry.to_theme())],
            )
        }
    }

    fn apply_query(
        mut self,
        next_query: String,
        catalog: &[NamedPalette],
    ) -> (ThemePickerState, Vec<ThemePickerEffect>) {
        let prev_id = filter_catalog(catalog, &self.query)
            .get(self.selected)
            .map(|(_, p)| p.id.clone());
        self.query = next_query;
        let filtered = filter_catalog(catalog, &self.query);
        if filtered.is_empty() {
            let was_previewing = self.preview_active;
            self.selected = 0;
            self.preview_active = false;
            return (self.into_state(), revert_if(was_previewing));
        }
        let next_idx = prev_id
            .as_deref()
            .and_then(|id| filtered.iter().position(|(_, p)| p.id == id))
            .unwrap_or(0);
        self.select_filtered(next_idx, &filtered)
    }

    fn dismiss(self, revert: bool, immediate: bool) -> (ThemePickerState, Vec<ThemePickerEffect>) {
        let mut fx = vec![ThemePickerEffect::ReleaseInput];
        if revert && self.preview_active {
            fx.push(ThemePickerEffect::RevertPreview);
        }
        if immediate {
            fx.push(ThemePickerEffect::Hide);
            return (
                ThemePickerState::Hidden {
                    active_id: self.active_id,
                    next_close_token: self.next_close_token,
                },
                fx,
            );
        }
        let token = self.next_close_token;
        fx.push(ThemePickerEffect::BeginFadeOut { token });
        (
            ThemePickerState::Closing {
                active_id: self.active_id,
                close_token: token,
                next_close_token: token.saturating_add(1),
                query: self.query,
                selected: self.selected,
            },
            fx,
        )
    }

    fn commit(self, catalog: &[NamedPalette]) -> (ThemePickerState, Vec<ThemePickerEffect>) {
        let filtered = filter_catalog(catalog, &self.query);
        let Some((_, chosen)) = filtered.get(self.selected) else {
            return (self.into_state(), Vec::new());
        };
        let token = self.next_close_token;
        (
            ThemePickerState::Closing {
                active_id: chosen.id.clone(),
                close_token: token,
                next_close_token: token.saturating_add(1),
                query: self.query,
                selected: self.selected,
            },
            vec![
                ThemePickerEffect::ReleaseInput,
                ThemePickerEffect::BeginFadeOut { token },
                ThemePickerEffect::CommitTheme(chosen.to_theme()),
                ThemePickerEffect::SyncTargets((*chosen).clone()),
            ],
        )
    }
}

/// Deterministically filters `catalog` by case-insensitive substring against id, name, or mode.
#[must_use]
pub fn filter_catalog<'a>(
    catalog: &'a [NamedPalette],
    query: &str,
) -> Vec<(usize, &'a NamedPalette)> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return catalog.iter().enumerate().collect();
    }
    catalog
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            needle.split_whitespace().all(|tok| {
                p.id.to_ascii_lowercase().contains(tok)
                    || p.name.to_ascii_lowercase().contains(tok)
                    || p.mode.as_str().contains(tok)
            })
        })
        .collect()
}

fn revert_if(preview_active: bool) -> Vec<ThemePickerEffect> {
    if preview_active {
        vec![ThemePickerEffect::RevertPreview]
    } else {
        Vec::new()
    }
}

impl ThemePickerState {
    /// Creates a hidden picker remembering `active_id`.
    #[must_use]
    pub const fn new(active_id: String) -> Self {
        Self::Hidden {
            active_id,
            next_close_token: 1,
        }
    }

    /// Returns `true` when the picker overlay is interactively open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }

    /// Returns `true` while the picker is open or fading out.
    #[must_use]
    pub const fn is_visible(&self) -> bool {
        matches!(self, Self::Open { .. } | Self::Closing { .. })
    }

    /// Returns the committed active theme identifier.
    #[must_use]
    pub fn active_id(&self) -> &str {
        match self {
            Self::Hidden { active_id, .. }
            | Self::Open { active_id, .. }
            | Self::Closing { active_id, .. } => active_id.as_str(),
        }
    }

    /// Returns the currently selected palette while open or closing, if non-empty.
    #[must_use]
    pub fn selected_palette<'a>(&self, catalog: &'a [NamedPalette]) -> Option<&'a NamedPalette> {
        let (query, selected) = match self {
            Self::Hidden { .. } => return None,
            Self::Open {
                query, selected, ..
            }
            | Self::Closing {
                query, selected, ..
            } => (query, *selected),
        };
        filter_catalog(catalog, query)
            .get(selected)
            .map(|(_, p)| *p)
    }

    /// Total, exhaustive transition returning the next state and data-only effects.
    #[must_use]
    pub fn step(
        self,
        event: ThemePickerEvent,
        catalog: &[NamedPalette],
    ) -> (Self, Vec<ThemePickerEffect>) {
        if let ThemePickerEvent::NextWallpaper = event {
            let fx = catalog
                .iter()
                .find(|p| p.id == self.active_id())
                .cloned()
                .into_iter()
                .map(ThemePickerEffect::NextWallpaper)
                .collect();
            return (self, fx);
        }
        if let ThemePickerEvent::SetActiveId(next_id) = event {
            let next = match self {
                Self::Hidden {
                    next_close_token, ..
                } => Self::Hidden {
                    active_id: next_id,
                    next_close_token,
                },
                Self::Open {
                    query,
                    selected,
                    hovered_id,
                    pressed_id,
                    preview_active,
                    next_close_token,
                    ..
                } => Self::Open {
                    active_id: next_id,
                    query,
                    selected,
                    hovered_id,
                    pressed_id,
                    preview_active,
                    next_close_token,
                },
                Self::Closing {
                    close_token,
                    next_close_token,
                    query,
                    selected,
                    ..
                } => Self::Closing {
                    active_id: next_id,
                    close_token,
                    next_close_token,
                    query,
                    selected,
                },
            };
            return (next, Vec::new());
        }

        let ctx = match self {
            Self::Hidden {
                active_id,
                next_close_token,
            } => {
                return match event {
                    ThemePickerEvent::Toggle | ThemePickerEvent::Open => {
                        let selected = catalog.iter().position(|p| p.id == active_id).unwrap_or(0);
                        (
                            Self::Open {
                                active_id,
                                query: String::new(),
                                selected,
                                hovered_id: None,
                                pressed_id: None,
                                preview_active: false,
                                next_close_token,
                            },
                            vec![ThemePickerEffect::Show],
                        )
                    }
                    ThemePickerEvent::Dismiss
                    | ThemePickerEvent::Move(_)
                    | ThemePickerEvent::SelectIndex(_)
                    | ThemePickerEvent::SelectId(_)
                    | ThemePickerEvent::Hover(_)
                    | ThemePickerEvent::Press(_)
                    | ThemePickerEvent::Release { .. }
                    | ThemePickerEvent::InsertText(_)
                    | ThemePickerEvent::Backspace
                    | ThemePickerEvent::SetQuery(_)
                    | ThemePickerEvent::Escape
                    | ThemePickerEvent::Commit
                    | ThemePickerEvent::CloseFinished { .. }
                    | ThemePickerEvent::NextWallpaper
                    | ThemePickerEvent::SetActiveId(_)
                    | ThemePickerEvent::Disconnect => (
                        Self::Hidden {
                            active_id,
                            next_close_token,
                        },
                        Vec::new(),
                    ),
                };
            }
            Self::Closing {
                active_id,
                close_token,
                next_close_token,
                query,
                selected,
            } => {
                return match event {
                    ThemePickerEvent::Toggle | ThemePickerEvent::Open => {
                        let sel = catalog.iter().position(|p| p.id == active_id).unwrap_or(0);
                        (
                            Self::Open {
                                active_id,
                                query: String::new(),
                                selected: sel,
                                hovered_id: None,
                                pressed_id: None,
                                preview_active: false,
                                next_close_token,
                            },
                            vec![ThemePickerEffect::Show],
                        )
                    }
                    ThemePickerEvent::CloseFinished { token } if token == close_token => (
                        Self::Hidden {
                            active_id,
                            next_close_token,
                        },
                        vec![ThemePickerEffect::Hide],
                    ),
                    ThemePickerEvent::Disconnect => (
                        Self::Hidden {
                            active_id,
                            next_close_token,
                        },
                        vec![ThemePickerEffect::Hide],
                    ),
                    ThemePickerEvent::CloseFinished { .. }
                    | ThemePickerEvent::Dismiss
                    | ThemePickerEvent::Move(_)
                    | ThemePickerEvent::SelectIndex(_)
                    | ThemePickerEvent::SelectId(_)
                    | ThemePickerEvent::Hover(_)
                    | ThemePickerEvent::Press(_)
                    | ThemePickerEvent::Release { .. }
                    | ThemePickerEvent::InsertText(_)
                    | ThemePickerEvent::Backspace
                    | ThemePickerEvent::SetQuery(_)
                    | ThemePickerEvent::Escape
                    | ThemePickerEvent::Commit
                    | ThemePickerEvent::NextWallpaper
                    | ThemePickerEvent::SetActiveId(_) => (
                        Self::Closing {
                            active_id,
                            close_token,
                            next_close_token,
                            query,
                            selected,
                        },
                        Vec::new(),
                    ),
                };
            }
            Self::Open {
                active_id,
                query,
                selected,
                hovered_id,
                pressed_id,
                preview_active,
                next_close_token,
            } => OpenCtx {
                active_id,
                query,
                selected,
                hovered_id,
                pressed_id,
                preview_active,
                next_close_token,
            },
        };

        match event {
            ThemePickerEvent::Open
            | ThemePickerEvent::CloseFinished { .. }
            | ThemePickerEvent::NextWallpaper
            | ThemePickerEvent::SetActiveId(_) => (ctx.into_state(), Vec::new()),
            ThemePickerEvent::Toggle | ThemePickerEvent::Dismiss => ctx.dismiss(true, false),
            ThemePickerEvent::Disconnect => ctx.dismiss(false, true),
            ThemePickerEvent::Move(delta) => step_move(ctx, delta, catalog),
            ThemePickerEvent::SelectIndex(idx) => {
                let filtered = filter_catalog(catalog, &ctx.query);
                if filtered.is_empty() {
                    return ctx.select_filtered(0, &filtered);
                }
                ctx.select_filtered(idx.min(filtered.len() - 1), &filtered)
            }
            ThemePickerEvent::SelectId(target_id) => {
                let filtered = filter_catalog(catalog, &ctx.query);
                match filtered.iter().position(|(_, p)| p.id == target_id) {
                    Some(idx) => ctx.select_filtered(idx, &filtered),
                    None => (ctx.into_state(), Vec::new()),
                }
            }
            ThemePickerEvent::Hover(hovered_id) => {
                let mut next = ctx;
                next.hovered_id = hovered_id;
                (next.into_state(), Vec::new())
            }
            ThemePickerEvent::Press(pressed_id) => {
                let mut next = ctx;
                next.pressed_id = pressed_id;
                (next.into_state(), Vec::new())
            }
            ThemePickerEvent::Release { id } => step_release(ctx, id, catalog),
            ThemePickerEvent::InsertText(text) => {
                let mut next_query = ctx.query.clone();
                next_query.extend(text.chars().filter(|c| !c.is_control()));
                ctx.apply_query(next_query, catalog)
            }
            ThemePickerEvent::Backspace => {
                let mut next_query = ctx.query.clone();
                next_query.pop();
                ctx.apply_query(next_query, catalog)
            }
            ThemePickerEvent::SetQuery(next_query) => ctx.apply_query(next_query, catalog),
            ThemePickerEvent::Escape => {
                if ctx.query.is_empty() {
                    ctx.dismiss(true, false)
                } else {
                    ctx.apply_query(String::new(), catalog)
                }
            }
            ThemePickerEvent::Commit => ctx.commit(catalog),
        }
    }

    /// Checks structural invariants against `catalog`.
    pub fn check_invariants(&self, catalog: &[NamedPalette]) -> Result<(), InvariantViolation> {
        match self {
            Self::Hidden {
                next_close_token, ..
            } => ensure(*next_close_token >= 1, "ThemePickerState", || {
                format!("next_close_token {next_close_token} must be >= 1")
            }),
            Self::Open {
                active_id,
                query,
                selected,
                preview_active,
                next_close_token,
                ..
            } => {
                ensure(*next_close_token >= 1, "ThemePickerState", || {
                    format!("next_close_token {next_close_token} must be >= 1")
                })?;
                let filtered = filter_catalog(catalog, query);
                if filtered.is_empty() {
                    ensure(*selected == 0, "ThemePickerState", || {
                        format!("empty filter must have selected=0, got {selected}")
                    })?;
                    ensure(!*preview_active, "ThemePickerState", || {
                        "empty filter cannot have preview_active=true".to_owned()
                    })?;
                } else {
                    ensure(*selected < filtered.len(), "ThemePickerState", || {
                        format!("selected {selected} >= filtered len {}", filtered.len())
                    })?;
                    if *preview_active {
                        let is_active = filtered
                            .get(*selected)
                            .is_some_and(|(_, p)| p.id == *active_id);
                        ensure(!is_active, "ThemePickerState", || {
                            format!("preview_active cannot be true on active theme {active_id:?}")
                        })?;
                    }
                }
                Ok(())
            }
            Self::Closing {
                close_token,
                next_close_token,
                query,
                selected,
                ..
            } => {
                ensure(
                    *close_token > 0 && *close_token < *next_close_token,
                    "ThemePickerState",
                    || format!("close_token {close_token} out of range 1..{next_close_token}"),
                )?;
                let filtered = filter_catalog(catalog, query);
                if filtered.is_empty() {
                    ensure(*selected == 0, "ThemePickerState", || {
                        format!("closing empty filter must have selected=0, got {selected}")
                    })
                } else {
                    ensure(*selected < filtered.len(), "ThemePickerState", || {
                        format!(
                            "closing selected {selected} >= filtered len {}",
                            filtered.len()
                        )
                    })
                }
            }
        }
    }
}

fn step_move(
    ctx: OpenCtx,
    delta: i32,
    catalog: &[NamedPalette],
) -> (ThemePickerState, Vec<ThemePickerEffect>) {
    let filtered = filter_catalog(catalog, &ctx.query);
    if filtered.is_empty() {
        return ctx.select_filtered(0, &filtered);
    }
    let len_i = filtered.len() as i32;
    let next_idx = (ctx.selected as i32 + delta).rem_euclid(len_i) as usize;
    ctx.select_filtered(next_idx, &filtered)
}

fn step_release(
    mut ctx: OpenCtx,
    id: Option<String>,
    catalog: &[NamedPalette],
) -> (ThemePickerState, Vec<ThemePickerEffect>) {
    let Some(clicked_id) = id else {
        return ctx.dismiss(true, false);
    };
    let matches_pressed = ctx.pressed_id.as_deref() == Some(clicked_id.as_str());
    ctx.pressed_id = None;
    if !matches_pressed {
        return (ctx.into_state(), Vec::new());
    }
    let filtered = filter_catalog(catalog, &ctx.query);
    let Some(idx) = filtered.iter().position(|(_, p)| p.id == clicked_id) else {
        return (ctx.into_state(), Vec::new());
    };
    if idx == ctx.selected {
        ctx.commit(catalog)
    } else {
        ctx.select_filtered(idx, &filtered)
    }
}
