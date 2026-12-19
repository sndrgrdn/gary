#![forbid(unsafe_code)]

//! Rune desktop shell host driver connecting `gary-core`, `gary-script`, `gary-caps`,
//! `gary-pkg`, and `gary-socket` through `gary_types::Platform`.

mod bar_layout;
pub mod builtins;
pub mod check;
pub mod daemon_bridge;
mod disk;
pub mod driver;
mod effects;
pub mod feeds;
pub mod headless;
mod inspect;
mod ipc;
pub mod live;
mod scheduler;
pub mod symbols;

pub use builtins::{BuiltinPlugin, builtin_plugins};
pub use check::{CheckedSurface, PluginCheckOptions, PluginCheckReport, check_plugin_dir};
pub use daemon_bridge::{DaemonBridge, DaemonBridgeMode};
pub use driver::{
    DirtyOverlays, IpcInbox, OverlayCommand, ShellDriver, ShellDriverConfig, ShellDriverError,
    ToastItem, start_ipc_server, start_ipc_server_with_wake,
};
pub use feeds::TopicFeedScheduler;
pub use live::{
    LiveAppState, monotonic_since, now_wall, run_live_shell, run_live_shell_with_daemon,
    run_live_shell_with_overlays,
};
pub use symbols::PlatformSymbolProvider;
