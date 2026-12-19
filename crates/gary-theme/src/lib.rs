//! Native Tinted Glass theme switcher and external target applier (`gary-theme`).

#![forbid(unsafe_code)]

pub mod catalog;
pub mod host;
pub mod state;
pub mod targets;
pub mod view;

use std::error::Error;
use std::fmt;

use gary_client::{ClientError, ClientSender, GaryClient};
use gary_ui::{OverlayKey, ThemeTokens};
use garyd_core::{BusMessage, BusRequest};

pub use catalog::{
    NamedPalette, builtin_palettes, is_dark_palette, load_catalog, load_catalog_from_dirs,
    match_palette_id, parse_named_palette,
};
pub use host::{
    EmbeddedOverlayGuard, EmbeddedThemeConfig, attach_embedded_theme, run_headless_theme,
    run_standalone_theme,
};
pub use state::{ThemePickerEffect, ThemePickerEvent, ThemePickerState};
pub use targets::{
    ExternalTargetPaths, TargetSyncError, TargetSyncWorker, TargetWrite, apply_target_writes,
    macos_dark_mode, render_ghostty_theme, render_neovim_lua, render_target_writes,
    write_file_atomic,
};
pub use view::{
    PICKER_LIST_MAX_HEIGHT, PICKER_WIDTH, render_theme_picker, render_theme_picker_interactive,
    row_key,
};

/// Action string broadcast on `BusTopic::Actions` to toggle the theme picker.
pub const TOGGLE_ACTION: &str = garyd_core::THEME_TOGGLE_ACTION;

/// Error dispatching [`ThemePickerEffect`] items to `garyd` and external targets.
#[derive(Debug)]
pub enum DispatchError {
    /// Failed to send a theme preview, commit, or revert message to `garyd`.
    Client(ClientError),
    /// Failed to write an external target configuration file.
    Target(TargetSyncError),
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Client(err) => write!(f, "garyd dispatch error: {err}"),
            Self::Target(err) => write!(f, "external target sync error: {err}"),
        }
    }
}

impl Error for DispatchError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Client(err) => Some(err),
            Self::Target(err) => Some(err),
        }
    }
}

impl From<ClientError> for DispatchError {
    fn from(value: ClientError) -> Self {
        Self::Client(value)
    }
}

impl From<TargetSyncError> for DispatchError {
    fn from(value: TargetSyncError) -> Self {
        Self::Target(value)
    }
}

/// Applies one incoming `garyd` [`BusMessage`] to `state` and `tokens`, returning any resulting
/// [`ThemePickerEffect`]s.
///
/// Committed `BusMessage::Theme` updates synchronize `state.active_id` against `catalog` so
/// subsequent commits do not overwrite the real active theme with a fallback default. While a
/// local preview is active ([`ThemePickerState::Previewing`]), incoming `BusMessage::Theme`
/// echoes do not overwrite the displayed `tokens`.
#[must_use]
pub fn handle_bus_message(
    state: &mut ThemePickerState,
    tokens: &mut ThemeTokens,
    msg: BusMessage,
    catalog: &[NamedPalette],
) -> Vec<ThemePickerEffect> {
    match msg {
        BusMessage::Hotkey { id, .. } if id == TOGGLE_ACTION => {
            state.step(ThemePickerEvent::Toggle, catalog)
        }
        BusMessage::Action { action } if action == TOGGLE_ACTION => {
            state.step(ThemePickerEvent::Toggle, catalog)
        }
        BusMessage::Theme {
            theme,
            preview: false,
        } => {
            let matched_id = match_palette_id(&theme, catalog)
                .unwrap_or_default()
                .to_owned();
            let effects = state.step(ThemePickerEvent::Committed(matched_id), catalog);
            if !state.is_previewing() {
                *tokens = ThemeTokens::from_theme(&theme);
            }
            effects
        }
        BusMessage::Theme {
            theme,
            preview: true,
        } => {
            if !state.is_previewing() {
                *tokens = ThemeTokens::from_theme(&theme);
            }
            Vec::new()
        }
        BusMessage::Error { message } => {
            eprintln!("gary-theme: garyd error: {message}");
            Vec::new()
        }
        BusMessage::Welcome { .. }
        | BusMessage::Pong
        | BusMessage::Hotkey { .. }
        | BusMessage::Action { .. }
        | BusMessage::Displays { .. }
        | BusMessage::Insets { .. }
        | BusMessage::Custom { .. } => Vec::new(),
    }
}

/// Routes one normalized [`OverlayKey`] event into [`ThemePickerState::step`], returning any
/// resulting [`ThemePickerEffect`]s.
#[must_use]
pub fn handle_overlay_key(
    state: &mut ThemePickerState,
    key: OverlayKey,
    catalog: &[NamedPalette],
) -> Vec<ThemePickerEffect> {
    match key {
        OverlayKey::Up => state.step(ThemePickerEvent::ArrowUp, catalog),
        OverlayKey::Down => state.step(ThemePickerEvent::ArrowDown, catalog),
        OverlayKey::Enter => state.step(ThemePickerEvent::Confirm, catalog),
        OverlayKey::Escape => state.step(ThemePickerEvent::Cancel, catalog),
        OverlayKey::Left
        | OverlayKey::Right
        | OverlayKey::Home
        | OverlayKey::End
        | OverlayKey::Backspace
        | OverlayKey::BackspaceWord
        | OverlayKey::BackspaceLine
        | OverlayKey::Delete
        | OverlayKey::Char(_)
        | OverlayKey::Text(_)
        | OverlayKey::SelectAll
        | OverlayKey::Copy
        | OverlayKey::Cut
        | OverlayKey::Paste => Vec::new(),
    }
}

/// Sends a single bus-facing [`ThemePickerEffect`] over `sender`, ignoring non-bus effects.
pub fn send_theme_effect(
    effect: &ThemePickerEffect,
    sender: &ClientSender,
) -> Result<(), ClientError> {
    match effect {
        ThemePickerEffect::SendPreview(theme) => sender.send(&BusRequest::ThemePreview {
            theme: theme.clone(),
        }),
        ThemePickerEffect::SendCommit(theme) => sender.send(&BusRequest::ThemeCommit {
            theme: theme.clone(),
        }),
        ThemePickerEffect::SendRevert => sender.send(&BusRequest::ThemeRevert),
        ThemePickerEffect::SyncExternalTargets(_) => Ok(()),
    }
}

/// Executes [`ThemePickerEffect`] items against an optional connected [`GaryClient`] and explicit
/// [`ExternalTargetPaths`].
pub fn dispatch_effects(
    effects: &[ThemePickerEffect],
    mut client: Option<&mut GaryClient>,
    targets: &ExternalTargetPaths,
) -> Result<(), DispatchError> {
    for effect in effects {
        match effect {
            ThemePickerEffect::SendPreview(theme) => {
                if let Some(c) = client.as_deref_mut() {
                    c.theme_preview(theme.clone())?;
                }
            }
            ThemePickerEffect::SendCommit(theme) => {
                if let Some(c) = client.as_deref_mut() {
                    c.theme_commit(theme.clone())?;
                }
            }
            ThemePickerEffect::SendRevert => {
                if let Some(c) = client.as_deref_mut() {
                    c.theme_revert()?;
                }
            }
            ThemePickerEffect::SyncExternalTargets(palette) => {
                let writes = render_target_writes(palette, targets);
                apply_target_writes(&writes)?;
            }
        }
    }
    Ok(())
}
