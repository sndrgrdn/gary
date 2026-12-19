//! Native Tinted Glass theme switcher and external target applier (`gary-theme`).

#![forbid(unsafe_code)]

pub mod catalog;
pub mod state;
pub mod targets;
pub mod view;

use std::error::Error;
use std::fmt;

use gary_client::{ClientError, GaryClient, GaryWriter};
use gary_ui::{OverlayKey, ThemeTokens};
use garyd_core::BusMessage;

pub use catalog::{
    NamedPalette, builtin_palettes, is_dark_palette, load_catalog, parse_named_palette,
};
pub use state::{ThemePickerEffect, ThemePickerEvent, ThemePickerState};
pub use targets::{
    ExternalTargetPaths, TargetSyncError, TargetWrite, apply_target_writes, macos_dark_mode,
    render_ghostty_theme, render_neovim_lua, render_target_writes, write_file_atomic,
};
pub use view::{PICKER_WIDTH, render_theme_picker};

/// Action string broadcast on `BusTopic::Actions` to toggle the theme picker.
pub const TOGGLE_ACTION: &str = "gary-theme:toggle";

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

trait ThemeBusSink {
    fn send_preview(&mut self, theme: gary_config::Theme) -> Result<(), ClientError>;
    fn send_commit(&mut self, theme: gary_config::Theme) -> Result<(), ClientError>;
    fn send_revert(&mut self) -> Result<(), ClientError>;
}

impl ThemeBusSink for GaryClient {
    fn send_preview(&mut self, theme: gary_config::Theme) -> Result<(), ClientError> {
        self.theme_preview(theme)
    }

    fn send_commit(&mut self, theme: gary_config::Theme) -> Result<(), ClientError> {
        self.theme_commit(theme)
    }

    fn send_revert(&mut self) -> Result<(), ClientError> {
        self.theme_revert()
    }
}

impl ThemeBusSink for GaryWriter {
    fn send_preview(&mut self, theme: gary_config::Theme) -> Result<(), ClientError> {
        self.theme_preview(theme)
    }

    fn send_commit(&mut self, theme: gary_config::Theme) -> Result<(), ClientError> {
        self.theme_commit(theme)
    }

    fn send_revert(&mut self) -> Result<(), ClientError> {
        self.theme_revert()
    }
}

fn dispatch_effects_inner<S: ThemeBusSink>(
    effects: &[ThemePickerEffect],
    mut sink: Option<&mut S>,
    targets: &ExternalTargetPaths,
) -> Result<(), DispatchError> {
    for effect in effects {
        match effect {
            ThemePickerEffect::SendPreview(theme) => {
                if let Some(s) = sink.as_deref_mut() {
                    s.send_preview(theme.clone())?;
                }
            }
            ThemePickerEffect::SendCommit(theme) => {
                if let Some(s) = sink.as_deref_mut() {
                    s.send_commit(theme.clone())?;
                }
            }
            ThemePickerEffect::SendRevert => {
                if let Some(s) = sink.as_deref_mut() {
                    s.send_revert()?;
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

/// Executes [`ThemePickerEffect`] items against an optional connected [`GaryClient`] and explicit
/// [`ExternalTargetPaths`].
pub fn dispatch_effects(
    effects: &[ThemePickerEffect],
    client: Option<&mut GaryClient>,
    targets: &ExternalTargetPaths,
) -> Result<(), DispatchError> {
    dispatch_effects_inner(effects, client, targets)
}

/// Executes [`ThemePickerEffect`] items against an optional cloned [`GaryWriter`] and explicit
/// [`ExternalTargetPaths`].
pub fn dispatch_effects_with_writer(
    effects: &[ThemePickerEffect],
    writer: Option<&mut GaryWriter>,
    targets: &ExternalTargetPaths,
) -> Result<(), DispatchError> {
    dispatch_effects_inner(effects, writer, targets)
}
