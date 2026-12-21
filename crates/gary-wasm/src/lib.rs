#![forbid(unsafe_code)]

//! Wasmtime Component Model host runtime, capability-gated WIT bindings, and `gary-ui` lowering
//! for plugins compiled against `wit/gary.wit` (`gary:plugin@0.2.0`).

mod artwork;
mod convert;
mod error;
mod icons;
mod lower;
mod slot;
mod tree;

pub use artwork::ArtworkCache;
pub use convert::{
    awake_mode_to_wit, media_key_event_from_gary, topic_update_from_payload, wifi_network_to_wit,
};
pub use error::WasmError;
pub use lower::{
    RenderAssets, SymbolResolver, UiEventSink, render_tree_to_el, render_tree_to_el_interactive,
    render_tree_to_el_with_assets, render_tree_to_el_with_symbols,
};
pub use slot::gary::plugin as wit;
pub use slot::gary::plugin::clock::Snapshot as ClockSnapshot;
pub use slot::gary::plugin::events::{
    MediaKey, MediaKeyEvent, Modifiers, SurfaceEvent, TopicUpdate,
};
pub use slot::gary::plugin::ui::{Tree as UiTree, UiEvent};
pub use slot::{HostCommand, WasmEngine, WasmPluginSlot};
pub use tree::ValidatedTree;

pub(crate) fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}
