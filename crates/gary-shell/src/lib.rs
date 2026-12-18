#![forbid(unsafe_code)]

//! Rune desktop shell host driver connecting `gary-core`, `gary-script`, `gary-caps`,
//! `gary-pkg`, and `gary-socket` through `gary_types::Platform`.

pub mod builtins;
pub mod driver;
pub mod feeds;
mod inspect;
pub mod live;
pub mod symbols;

pub use builtins::{BuiltinPlugin, builtin_plugins};
pub use driver::{
    IpcInbox, OverlayCommand, ShellDriver, ShellDriverConfig, ShellDriverError, start_ipc_server,
    start_ipc_server_with_wake,
};
pub use feeds::TopicFeedScheduler;
pub use live::run_live_shell;
pub use symbols::PlatformSymbolProvider;
