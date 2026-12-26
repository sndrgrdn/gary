//! Shared Carbon Glass Rune UI kit for the Shell, Menu Bar, Panels, and OSDs.

#![forbid(unsafe_code)]

pub mod components;
pub mod tokens;

pub use components::{
    EASE_OUT_STRONG, GlassSurfaceProps, ListRowProps, control_slide_anim, glass_surface, hairline,
    hover_exit_anim, list_row_with_interactive, panel_header, press_down_anim, press_up_anim,
    section_label,
};
pub use tokens::{
    BAR_DARK_BRIGHTNESS, BAR_GLASS_BLUR, BAR_GLASS_SATURATION, BAR_LIGHT_BRIGHTNESS,
    BAR_LIGHT_LIFT, ThemeTokens,
};
