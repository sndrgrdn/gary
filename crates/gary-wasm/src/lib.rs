#![forbid(unsafe_code)]

//! Wasmtime Component Model host runtime, capability-gated WIT bindings, and `gary-ui` lowering
//! for plugins compiled against `wit/gary.wit` (`gary:plugin@0.2.0`).

mod convert;
mod error;
mod icons;
mod lower;
mod slot;

pub use error::WasmError;
pub use lower::render_tree_to_el;
pub use slot::gary::plugin::clock::Snapshot as ClockSnapshot;
pub use slot::gary::plugin::events::{
    MediaKey, MediaKeyEvent, Modifiers, SurfaceEvent, TopicUpdate,
};
pub use slot::gary::plugin::ui::{Tree as UiTree, UiEvent};
pub use slot::{HostCommand, WasmEngine, WasmPluginSlot};
