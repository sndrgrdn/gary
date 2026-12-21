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
pub use error::WasmError;
pub use icons::IconCache;
pub use lower::{RenderAssets, RenderOptions, SymbolResolver, UiEventSink, render_tree_to_el};
pub use slot::gary::plugin::ui::UiEvent;
pub use slot::{HostCommand, WasmEngine, WasmPluginSlot};
pub use tree::ValidatedTree;

#[cfg(feature = "test-support")]
pub use convert::{
    awake_mode_to_wit, media_key_event_from_gary, topic_update_from_payload, wifi_network_to_wit,
};
#[cfg(feature = "test-support")]
pub use icons::render_icon_with_cache;
#[cfg(feature = "test-support")]
pub use slot::gary::plugin as wit;
#[cfg(feature = "test-support")]
pub use slot::gary::plugin::clock::Snapshot as ClockSnapshot;
#[cfg(feature = "test-support")]
pub use slot::gary::plugin::events::{
    MediaKey, MediaKeyEvent, Modifiers, SurfaceEvent, TopicUpdate,
};
#[cfg(feature = "test-support")]
pub use slot::gary::plugin::ui::Tree as UiTree;

pub(crate) fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        let clamped = value.clamp(0.0, 1.0);
        if clamped == 0.0 { 0.0 } else { clamped }
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::clamp_unit;

    #[test]
    fn clamp_unit_normalizes_negative_zero_and_non_finite() {
        let neg_zero = clamp_unit(-0.0);
        assert_eq!(neg_zero, 0.0);
        assert!(!neg_zero.is_sign_negative());
        assert_eq!(clamp_unit(f32::NAN), 0.0);
        assert_eq!(clamp_unit(f32::INFINITY), 0.0);
        assert_eq!(clamp_unit(f32::NEG_INFINITY), 0.0);
        assert_eq!(clamp_unit(-2.0), 0.0);
        assert_eq!(clamp_unit(2.0), 1.0);
        assert_eq!(clamp_unit(0.42), 0.42);
    }
}
