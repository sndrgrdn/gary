#![forbid(unsafe_code)]

//! Capability controllers and `@gary/<name>` host module bindings for all 32 Gary capabilities.
//!
//! Every capability routes host mutations through [`CapCommand`] so the shell coordinator
//! (`gary-core`) enforces ownership, claims, and crash-safe restoration, and tests run 100%
//! hermetically without touching the host macOS desktop.

pub mod commands;
pub mod registry;

pub use commands::{CapCommand, ToastLevel};
pub use registry::{CapabilityInfo, CapabilityRegistry, CapabilityRuntimeMode};
