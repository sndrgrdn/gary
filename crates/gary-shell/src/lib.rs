#![forbid(unsafe_code)]

//! Rune desktop shell host driver connecting `gary-core`, `gary-script`, `gary-caps`,
//! `gary-pkg`, and `gary-socket` through `gary_types::Platform`.

pub mod builtins;
pub mod check;
mod disk;
pub mod driver;
mod effects;
pub mod feeds;
mod inspect;
mod ipc;
pub mod live;
mod scheduler;
pub mod symbols;

pub use builtins::{BuiltinPlugin, builtin_plugins};
pub use check::{PluginCheckOptions, PluginCheckReport, check_plugin_dir};
pub use driver::{
    DirtyOverlays, IpcInbox, OverlayCommand, ShellDriver, ShellDriverConfig, ShellDriverError,
    ToastItem, start_ipc_server, start_ipc_server_with_wake,
};
pub use feeds::TopicFeedScheduler;
pub use live::{monotonic_since, now_wall, run_live_shell};
pub use symbols::PlatformSymbolProvider;
