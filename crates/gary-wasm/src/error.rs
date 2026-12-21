//! Error type returned by [`crate::WasmEngine`], [`crate::WasmPluginSlot`], and tree validation.

use std::error::Error;
use std::fmt;

/// Failures produced while loading, calling, or validating a Wasm plugin component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WasmError {
    Io(String),
    Compile(String),
    Instantiate(String),
    Call(String),
    Trapped(String),
    InvalidTree(String),
}

impl fmt::Display for WasmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "wasm I/O error: {msg}"),
            Self::Compile(msg) => write!(f, "wasm compile error: {msg}"),
            Self::Instantiate(msg) => write!(f, "wasm instantiate error: {msg}"),
            Self::Call(msg) => write!(f, "wasm call error: {msg}"),
            Self::Trapped(msg) => write!(f, "wasm plugin trapped: {msg}"),
            Self::InvalidTree(msg) => write!(f, "invalid ui tree: {msg}"),
        }
    }
}

impl Error for WasmError {}
