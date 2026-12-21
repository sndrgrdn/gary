//! Native macOS global hotkey API backed by the unified [`crate::hyperkey`] `HIDEventTap`.

pub use crate::hyperkey::{HotkeyCallback, set_global_hotkeys};
