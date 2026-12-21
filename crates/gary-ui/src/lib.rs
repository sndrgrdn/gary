//! Shared Tinted Glass Rune UI kit for native Rust Gary clients (`gary-launcher`, `gary-theme`,
//! `gary-bar`).

#![forbid(unsafe_code)]

pub mod components;
pub mod overlay;
pub mod tokens;

pub use components::{
    ActionHint, GlassKind, ListRowProps, action_footer, empty_state, glass_surface,
    glass_surface_with_kind, hairline, inset, kbd, list_row, list_row_with_interactive,
    panel_header, section_label,
};
pub use overlay::{
    DEFAULT_OVERLAY_LEVEL, DEFAULT_UPPER_THIRD_MARGIN, OverlayAnchor, OverlayApp, OverlayDelegate,
    OverlayKey, OverlayOutcome, OverlayRect, OverlaySpec, OverlayWake, anchor_top_margin,
    compute_overlay_rect, map_key_event,
};
pub use tokens::ThemeTokens;
