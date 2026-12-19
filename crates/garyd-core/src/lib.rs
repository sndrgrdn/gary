#![forbid(unsafe_code)]

//! Pure deterministic state machine, `keys.toml` parser, and NDJSON wire protocol for `garyd`.

mod core;
mod keys;
mod protocol;

pub use core::{DaemonCore, DaemonEffect, DaemonEvent, ThemeState};
pub use keys::{KeysConfig, KeysConfigError, ShortcutAction};
pub use protocol::{
    BusMessage, BusRequest, BusTopic, ClientId, DisplayInsets, HotkeyBinding,
    LAUNCHER_TOGGLE_ACTION, THEME_TOGGLE_ACTION,
};
