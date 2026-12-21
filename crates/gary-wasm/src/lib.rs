#![forbid(unsafe_code)]

//! Wasmtime Component Model host runtime, capability-gated WIT bindings, and `gary-ui` lowering
//! for plugins compiled against `wit/gary.wit` (`gary:plugin@0.2.0`).

mod convert;
mod error;
mod icons;
mod lower;
mod slot;

pub use convert::{awake_mode_to_wit, media_key_event_from_gary, topic_update_from_payload};
pub use error::WasmError;
pub use lower::{
    SymbolResolver, UiEventSink, render_tree_to_el, render_tree_to_el_interactive,
    render_tree_to_el_with_symbols,
};
pub use slot::gary::plugin as wit;
pub use slot::gary::plugin::clock::Snapshot as ClockSnapshot;
pub use slot::gary::plugin::events::{
    MediaKey, MediaKeyEvent, Modifiers, SurfaceEvent, TopicUpdate,
};
pub use slot::gary::plugin::ui::{Tree as UiTree, UiEvent};
pub use slot::{HostCommand, ValidatedTree, WasmEngine, WasmPluginSlot};

pub(crate) fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}
