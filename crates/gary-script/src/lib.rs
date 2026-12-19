#![forbid(unsafe_code)]

//! Per-slot `rune-psychoscript` VM runtime, `.psbc` precompilation, `@gary/*` host modules, and
//! custom Rune `HostNode`s (`<sf-symbol>`, `<material>`, `<divider>`).

pub mod host_nodes;
pub mod modules;
pub mod serde_bridge;
pub mod vm;

pub use host_nodes::{SymbolProvider, build_host_nodes};
pub use modules::{
    CapabilityBinder, HostBinder, HostBridge, HostBridgeData, LogRecord, PluginCallRequest,
    PluginStorageEntry, SharedHostBridge,
};
pub use rune::Tx;
pub use rune_psychoscript::Data;
pub use serde_bridge::{serialize_to_data, serialize_to_val};
pub use vm::{PluginVm, PluginVmConfig, ReloadOutcome, ScriptError, precompile_sources};
