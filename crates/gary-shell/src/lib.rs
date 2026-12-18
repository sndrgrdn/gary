#![forbid(unsafe_code)]

//! Rune desktop shell host driver connecting `gary-core`, `gary-script`, `gary-caps`,
//! `gary-macos`, `gary-pkg`, and `gary-socket`.

pub mod bar;
pub mod builtins;
pub mod driver;
pub mod symbols;

pub use bar::render_builtin_bar;
pub use builtins::{BuiltinPlugin, builtin_plugins};
pub use driver::{DriverMode, ShellDriver, ShellDriverConfig, ShellDriverError};
pub use symbols::MacSymbolProvider;
