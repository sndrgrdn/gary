#![forbid(unsafe_code)]

//! Configuration parsing, validation, crash-restore persistence, and path layout for Gary.

#[cfg(feature = "hegel")]
pub mod generators;
pub mod manifest;
pub mod package;
pub mod palette;
pub mod paths;
pub mod restore;
pub mod shell;
pub mod theme;

pub use manifest::{ManifestError, PluginManifest};
pub use package::{PackageError, PackageIdentity, PackageSource};
pub use palette::{Palette, PaletteError};
pub use paths::GaryPaths;
pub use restore::SystemRestoreFile;
pub use shell::{ShellConfig, ShellConfigError};
pub use theme::{BarTheme, FontTheme, RadiusTheme, SpacingTheme, Theme, ThemeError};
