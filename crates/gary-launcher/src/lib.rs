//! Native Rust + Rune application launcher with fuzzy frecency ranking, calculator/unit engine,
//! explicit state machine, and Tinted Glass view.

#![forbid(unsafe_code)]

pub mod calc;
pub mod catalog;
pub mod ranker;
pub mod state;
pub mod view;

use gary_ui::ThemeTokens;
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
