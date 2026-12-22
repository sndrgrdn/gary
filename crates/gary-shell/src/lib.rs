#![forbid(unsafe_code)]

//! Rune desktop shell host driver connecting `gary-core`, `gary-plugin-sdk`, `gary-plugins`,
//! and `gary-socket` through `gary_types::Platform`.

mod agents_bridge;
mod bar_layout;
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
pub mod ui_lower;
mod weather_bridge;
mod wm_bridge;

pub use daemon_bridge::{DaemonBridge, DaemonBridgeMode};
pub use driver::{
    DirtyOverlays, IpcInbox, OverlayCommand, ShellDriver, ShellDriverConfig, ShellDriverError,
    start_ipc_server, start_ipc_server_with_wake,
};
pub use feeds::TopicFeedScheduler;
pub use gary_plugins::{BuiltinPlugin, builtin_plugins};
pub use live::{
    LiveAppState, monotonic_since, now_wall, run_live_shell, run_live_shell_with_daemon,
    run_live_shell_with_overlays,
};
pub use symbols::PlatformSymbolProvider;
pub use ui_lower::MARQUEE_CHAR_WIDTH_FACTOR;
