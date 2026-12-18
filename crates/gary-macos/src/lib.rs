//! macOS platform wrappers for Gary.
//!
//! This is the only crate in the workspace permitted to use `unsafe`, opted in per FFI module
//! with `#![allow(unsafe_code)]` and `// SAFETY:` comments on every block.

#[cfg(target_os = "macos")]
pub mod clipboard;
#[cfg(target_os = "macos")]
pub mod display;
pub mod restore;
#[cfg(target_os = "macos")]
pub mod spi;
#[cfg(target_os = "macos")]
pub mod symbols;
#[cfg(target_os = "macos")]
pub mod system;
#[cfg(target_os = "macos")]
pub mod vision;

pub use restore::{RestoreState, SystemRestoreFile};
