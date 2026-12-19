//! Native Tinted Glass theme switcher and external target applier (`gary-theme`).

#![forbid(unsafe_code)]

pub mod catalog;
pub mod state;
pub mod targets;
pub mod view;

use std::error::Error;
use std::fmt;

use gary_client::{ClientError, GaryClient};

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

/// Executes [`ThemePickerEffect`] items against an optional connected [`GaryClient`] and explicit
/// [`ExternalTargetPaths`].
pub fn dispatch_effects(
    effects: &[ThemePickerEffect],
    client: Option<&mut GaryClient>,
    targets: &ExternalTargetPaths,
) -> Result<(), DispatchError> {
    let mut client = client;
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
