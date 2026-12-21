//! Native Rust + Rune application launcher with fuzzy frecency ranking, calculator/unit engine,
//! explicit state machine, and Tinted Glass view.

#![forbid(unsafe_code)]

pub mod calc;
pub mod catalog;
mod frecency_io;
pub mod host;
pub mod icons;
pub mod ranker;
pub mod state;
pub mod view;

use std::path::{Path, PathBuf};

use gary_ui::{OverlayKey, ThemeTokens};
use garyd_core::{BusMessage, BusRequest};

pub use calc::{CalcResult, evaluate};
pub use catalog::{
    AppEntry, CatalogCache, PlistMetadata, parse_info_plist_xml, scan_app_dirs,
    scan_app_dirs_cached,
};
pub use host::{
    DEFAULT_HOTKEY, EmbeddedLauncherConfig, EmbeddedOverlayGuard, attach_embedded_launcher,
    run_headless_launcher, run_standalone_launcher,
};
pub use icons::{
    APP_ICON_POINT_SIZE, APP_ICON_SCALE, AppIconCache, ICON_BATCH_SIZE, MAX_CACHED_APP_ICONS,
};
pub use ranker::{
    DEFAULT_HALF_LIFE_SECS, FrecencyIoError, FrecencyRecord, FrecencyStore, RankedApp, fuzzy_score,
    rank_apps,
};
use state::clamp_char_boundary;
pub use state::{
    CALC_ROW_KEY, DEFAULT_MAX_APP_RESULTS, LauncherEffect, LauncherEvent, LauncherPhase,
    LauncherState, QuerySelection, ResultItem, app_row_key,
};
pub use view::{
    ActivateRowFn, LAUNCHER_WIDTH, RESULTS_MAX_HEIGHT, render_launcher,
    render_launcher_interactive, render_launcher_with_icons,
};

/// Canonical `garyd` action and hotkey binding identifier for toggling the launcher.
pub const TOGGLE_ACTION: &str = garyd_core::LAUNCHER_TOGGLE_ACTION;

/// Outcome of routing an app launch through `garyd` or falling back to `/usr/bin/open`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchDispatch {
    /// Sent [`BusRequest::ActivateApp`] over the connected `garyd` bus.
    BusActivated { bundle_id: String },
    /// Fell back to spawning `/usr/bin/open` with `target`.
    OpenFallback { target: PathBuf },
}

/// Attempts to dispatch app activation through `send_bus` when `bundle_id` is available,
/// falling back to [`LaunchDispatch::OpenFallback`] when lacking a `bundle_id` or when
/// `send_bus` returns `false` (disconnected or write failed).
#[must_use]
pub fn plan_or_send_app_launch<F>(
    target: &Path,
    bundle_id: Option<&str>,
    send_bus: F,
) -> LaunchDispatch
where
    F: FnOnce(&BusRequest) -> bool,
{
    if let Some(bid) = bundle_id.filter(|s| !s.is_empty()) {
        let req = BusRequest::ActivateApp {
            bundle_id: bid.to_owned(),
        };
        if send_bus(&req) {
            return LaunchDispatch::BusActivated {
                bundle_id: bid.to_owned(),
            };
        }
    }
    LaunchDispatch::OpenFallback {
        target: target.to_path_buf(),
    }
}

/// Applies one incoming `garyd` [`BusMessage`] to `state` and `tokens`, returning any
/// resulting [`LauncherEffect`]s.
#[must_use]
pub fn handle_bus_message(
    state: &mut LauncherState,
    tokens: &mut ThemeTokens,
    msg: BusMessage,
    now_secs: u64,
) -> Vec<LauncherEffect> {
    match msg {
        BusMessage::Hotkey { id, .. } if id == TOGGLE_ACTION => {
            state.step(LauncherEvent::Toggle, now_secs)
        }
        BusMessage::Action { action } if action == TOGGLE_ACTION => {
            state.step(LauncherEvent::Toggle, now_secs)
        }
        BusMessage::Theme { theme, .. } => {
            *tokens = ThemeTokens::from_theme(&theme);
            Vec::new()
        }
        BusMessage::Welcome { .. }
        | BusMessage::Pong
        | BusMessage::Error { .. }
        | BusMessage::Hotkey { .. }
        | BusMessage::Action { .. }
        | BusMessage::Displays { .. }
        | BusMessage::Insets { .. }
        | BusMessage::Custom { .. } => Vec::new(),
    }
}

/// Routes one normalized [`OverlayKey`] event into [`LauncherState::step`], returning any
/// resulting [`LauncherEffect`]s.
///
/// `OverlayKey::Paste` is a no-op here because reading `pbpaste` happens asynchronously in the
/// binary host before re-entering as [`OverlayKey::Text`].
#[must_use]
pub fn handle_overlay_key(
    state: &mut LauncherState,
    key: OverlayKey,
    now_secs: u64,
) -> Vec<LauncherEffect> {
    match key {
        OverlayKey::Up => state.step(LauncherEvent::ArrowUp, now_secs),
        OverlayKey::Down => state.step(LauncherEvent::ArrowDown, now_secs),
        OverlayKey::Enter => state.step(LauncherEvent::Activate, now_secs),
        OverlayKey::Escape => state.step(LauncherEvent::Escape, now_secs),
        OverlayKey::Left => move_cursor(state, CursorMove::Left, now_secs),
        OverlayKey::Right => move_cursor(state, CursorMove::Right, now_secs),
        OverlayKey::Home => move_cursor(state, CursorMove::Home, now_secs),
        OverlayKey::End => move_cursor(state, CursorMove::End, now_secs),
        OverlayKey::SelectAll => {
            let LauncherPhase::Open { query, .. } = state.phase() else {
                return Vec::new();
            };
            if query.is_empty() {
                return Vec::new();
            }
            state.step(
                LauncherEvent::SelectionChanged(QuerySelection::All),
                now_secs,
            )
        }
        OverlayKey::Backspace => delete_edit(state, DeleteKind::BackwardChar, now_secs),
        OverlayKey::BackspaceWord => delete_edit(state, DeleteKind::BackwardWord, now_secs),
        OverlayKey::BackspaceLine => delete_edit(state, DeleteKind::BackwardLine, now_secs),
        OverlayKey::Delete => delete_edit(state, DeleteKind::ForwardChar, now_secs),
        OverlayKey::Char(ch) => {
            let mut buf = [0_u8; 4];
            let s = ch.encode_utf8(&mut buf);
            insert_text(state, s, now_secs)
        }
        OverlayKey::Text(text) => insert_text(state, &text, now_secs),
        OverlayKey::Copy => {
            let LauncherPhase::Open {
                query,
                selection,
                selected,
                results,
            } = state.phase()
            else {
                return Vec::new();
            };
            if *selection == QuerySelection::All && !query.is_empty() {
                return vec![LauncherEffect::CopyText {
                    text: query.clone(),
                }];
            }
            let text = match results.get(*selected) {
                Some(ResultItem::Calc(calc_res)) => calc_res.value.clone(),
                Some(ResultItem::App(app)) => app.path.to_string_lossy().into_owned(),
                None if !query.is_empty() => query.clone(),
                None => return Vec::new(),
            };
            vec![LauncherEffect::CopyText { text }]
        }
        OverlayKey::Cut => {
            let LauncherPhase::Open { query, .. } = state.phase() else {
                return Vec::new();
            };
            if query.is_empty() {
                return Vec::new();
            }
            let copied = query.clone();
            let mut effects = state.step(
                LauncherEvent::QueryEdited {
                    query: String::new(),
                    selection: QuerySelection::Caret(0),
                },
                now_secs,
            );
            effects.push(LauncherEffect::CopyText { text: copied });
            effects
        }
        OverlayKey::Paste => Vec::new(),
    }
}

enum CursorMove {
    Left,
    Right,
    Home,
    End,
}

enum DeleteKind {
    BackwardChar,
    ForwardChar,
    BackwardWord,
    BackwardLine,
}

fn move_cursor(state: &mut LauncherState, dir: CursorMove, now_secs: u64) -> Vec<LauncherEffect> {
    let LauncherPhase::Open {
        query, selection, ..
    } = state.phase()
    else {
        return Vec::new();
    };
    let next = match (dir, *selection) {
        (CursorMove::Home, _) | (CursorMove::Left, QuerySelection::All) => QuerySelection::Caret(0),
        (CursorMove::End, _) | (CursorMove::Right, QuerySelection::All) => {
            QuerySelection::Caret(query.len())
        }
        (CursorMove::Left, QuerySelection::Caret(pos)) => {
            QuerySelection::Caret(prev_char_boundary(query, pos))
        }
        (CursorMove::Right, QuerySelection::Caret(pos)) => {
            QuerySelection::Caret(next_char_boundary(query, pos))
        }
    };
    if next == *selection {
        return Vec::new();
    }
    state.step(LauncherEvent::SelectionChanged(next), now_secs)
}

fn insert_text(state: &mut LauncherState, text: &str, now_secs: u64) -> Vec<LauncherEffect> {
    if text.is_empty() {
        return Vec::new();
    }
    let LauncherPhase::Open {
        query, selection, ..
    } = state.phase()
    else {
        return Vec::new();
    };

    let (next_query, next_caret) = match *selection {
        QuerySelection::All => (text.to_owned(), text.len()),
        QuerySelection::Caret(pos) => {
            let at = clamp_char_boundary(query, pos);
            let mut next = String::with_capacity(query.len() + text.len());
            next.push_str(&query[..at]);
            next.push_str(text);
            next.push_str(&query[at..]);
            (next, at + text.len())
        }
    };

    state.step(
        LauncherEvent::QueryEdited {
            query: next_query,
            selection: QuerySelection::Caret(next_caret),
        },
        now_secs,
    )
}

fn delete_edit(state: &mut LauncherState, kind: DeleteKind, now_secs: u64) -> Vec<LauncherEffect> {
    let LauncherPhase::Open {
        query, selection, ..
    } = state.phase()
    else {
        return Vec::new();
    };
    if query.is_empty() {
        return Vec::new();
    }

    let (next_query, next_caret) = match *selection {
        QuerySelection::All => (String::new(), 0),
        QuerySelection::Caret(pos) => {
            let at = clamp_char_boundary(query, pos);
            match kind {
                DeleteKind::BackwardChar => {
                    let start = prev_char_boundary(query, at);
                    if start == at {
                        return Vec::new();
                    }
                    let mut next = String::with_capacity(query.len() - (at - start));
                    next.push_str(&query[..start]);
                    next.push_str(&query[at..]);
                    (next, start)
                }
                DeleteKind::ForwardChar => {
                    let end = next_char_boundary(query, at);
                    if end == at {
                        return Vec::new();
                    }
                    let mut next = String::with_capacity(query.len() - (end - at));
                    next.push_str(&query[..at]);
                    next.push_str(&query[end..]);
                    (next, at)
                }
                DeleteKind::BackwardWord => {
                    let start = prev_word_boundary(query, at);
                    if start == at {
                        return Vec::new();
                    }
                    let mut next = String::with_capacity(query.len() - (at - start));
                    next.push_str(&query[..start]);
                    next.push_str(&query[at..]);
                    (next, start)
                }
                DeleteKind::BackwardLine => {
                    if at == 0 {
                        return Vec::new();
                    }
                    (query[at..].to_owned(), 0)
                }
            }
        }
    };

    state.step(
        LauncherEvent::QueryEdited {
            query: next_query,
            selection: QuerySelection::Caret(next_caret),
        },
        now_secs,
    )
}

fn prev_char_boundary(s: &str, pos: usize) -> usize {
    let at = clamp_char_boundary(s, pos);
    if at == 0 {
        return 0;
    }
    s[..at].char_indices().next_back().map_or(0, |(idx, _)| idx)
}

fn next_char_boundary(s: &str, pos: usize) -> usize {
    let at = clamp_char_boundary(s, pos);
    if at >= s.len() {
        return s.len();
    }
    s[at..]
        .chars()
        .next()
        .map_or(s.len(), |ch| at + ch.len_utf8())
}

fn prev_word_boundary(s: &str, pos: usize) -> usize {
    let at = clamp_char_boundary(s, pos);
    let mut saw_alnum = false;
    for (idx, ch) in s[..at].char_indices().rev() {
        if ch.is_alphanumeric() {
            saw_alnum = true;
        } else if saw_alnum {
            return idx + ch.len_utf8();
        }
    }
    0
}
