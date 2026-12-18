#![forbid(unsafe_code)]

//! Rune desktop shell host driver connecting `gary-core`, `gary-script`, `gary-caps`,
//! `gary-pkg`, and `gary-socket` through `gary_types::Platform`.

pub mod builtins;
pub mod driver;
pub mod symbols;

pub use builtins::{BuiltinPlugin, builtin_plugins};
pub use driver::{ShellDriver, ShellDriverConfig, ShellDriverError};
pub use symbols::PlatformSymbolProvider;
