//! Native Rust + Rune application launcher with fuzzy frecency ranking, calculator/unit engine,
//! explicit state machine, and Tinted Glass view.

#![forbid(unsafe_code)]

pub mod calc;
pub mod catalog;
pub mod ranker;
pub mod state;
pub mod view;

use gary_ui::{OverlayKey, ThemeTokens};
use garyd_core::BusMessage;

pub use calc::{CalcResult, evaluate};
pub use catalog::{AppEntry, scan_app_dirs};
pub use ranker::{
    DEFAULT_HALF_LIFE_SECS, FrecencyRecord, FrecencyStore, RankedApp, fuzzy_score, rank_apps,
};
pub use state::{
    DEFAULT_MAX_APP_RESULTS, LauncherEffect, LauncherEvent, LauncherPhase, LauncherState,
    ResultItem,
};
pub use view::{LAUNCHER_WIDTH, render_launcher};

/// Canonical `garyd` action and hotkey binding identifier for toggling the launcher.
pub const TOGGLE_ACTION: &str = "gary-launcher:toggle";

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
        OverlayKey::Backspace => {
            let LauncherPhase::Open { query, .. } = state.phase() else {
                return Vec::new();
            };
            let mut next = query.clone();
            if next.pop().is_none() {
                return Vec::new();
            }
            state.step(LauncherEvent::QueryChanged(next), now_secs)
        }
        OverlayKey::Char(ch) => {
            let LauncherPhase::Open { query, .. } = state.phase() else {
                return Vec::new();
            };
            let mut next = query.clone();
            next.push(ch);
            state.step(LauncherEvent::QueryChanged(next), now_secs)
        }
        OverlayKey::Text(text) => {
            let LauncherPhase::Open { query, .. } = state.phase() else {
                return Vec::new();
            };
            let mut next = query.clone();
            next.push_str(&text);
            state.step(LauncherEvent::QueryChanged(next), now_secs)
        }
        OverlayKey::Left
        | OverlayKey::Right
        | OverlayKey::Home
        | OverlayKey::End
        | OverlayKey::BackspaceWord
        | OverlayKey::BackspaceLine
        | OverlayKey::Delete
        | OverlayKey::SelectAll
        | OverlayKey::Cut
        | OverlayKey::Paste => Vec::new(),
        OverlayKey::Copy => {
            let LauncherPhase::Open {
                query,
                selected,
                results,
            } = state.phase()
            else {
                return Vec::new();
            };
            match results.get(*selected) {
                Some(ResultItem::Calc(_)) => state.step(LauncherEvent::Activate, now_secs),
                _ if !query.is_empty() => vec![LauncherEffect::CopyText {
                    text: query.clone(),
                }],
                _ => Vec::new(),
            }
        }
    }
}
