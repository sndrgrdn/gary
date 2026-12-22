#![forbid(unsafe_code)]

//! Native Rust + Rune system-wide Equalizer Gary App with curated presets,
//! 10-band ISO graphic mode, interactive parametric curve mode, and per-output persistence.

pub mod curve;
pub mod dsp_math;
pub mod overlay;
pub mod presets;
pub mod state;
mod state_compose;
pub mod storage;
pub mod view;
mod view_tabs;

pub use overlay::{EqOverlayState, attach_equalizer_overlay};
pub use presets::{
    EqPreset, PresetCategory, built_in_presets, format_apo_text, parse_apo_text,
    preset_matches_output, suggested_preset_for_output,
};
pub use state::{
    AbSlot, EqualizerEffect, EqualizerEvent, EqualizerMachine, EqualizerPhase, FeedbackBanner,
    OutputState, PresetFilter,
};
pub use storage::{DeviceEqProfile, EqMode, EqSnapshot, EqualizerStore};
pub use view::{
    EQ_OVERLAY_WIDTH, EQ_SHADOW_PAD, EQ_WINDOW_WIDTH, EqDispatchFn, EqHostAction, EqHostFn,
    render_equalizer, render_equalizer_padded,
};
