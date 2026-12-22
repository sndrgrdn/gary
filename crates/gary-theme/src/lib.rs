#![forbid(unsafe_code)]

//! Cover-flow Tinted Glass theme switcher for Gary with live preview, `state.json` wallpaper
//! cycling, and atomic sync to approved targets (Gary, Wallpaper, macOS appearance, Rex, Helium,
//! Ghostty, Cursor, pi, and Superego).

pub mod catalog;
pub mod layout;
pub mod overlay;
pub mod state;
pub mod target_templates;
pub mod targets;
pub mod view;

pub use catalog::{
    NamedPalette, ThemeMode, ThemeStateFile, display_name_from_stem, is_dark_palette,
    load_catalog_from_dirs, load_theme_state, parse_colors_toml, parse_hex_rgb, save_theme_state,
};
pub use layout::{
    CAPTION_GAP, CAPTION_HEIGHT, CAROUSEL_GAP, CAROUSEL_STEP, CHROME_HEIGHT, CarouselLayout,
    EXPANDED_HEIGHT, EXPANSION_WIDTH, SLICE_HEIGHT, SLICE_WIDTH, TOP_MARGIN, VisibleSlot,
    compute_layout, hit_test, slot_corner_radius, slot_frame, slot_opacity, visible_slots,
};
pub use overlay::{
    NEXT_WALLPAPER_ACTION, PREVIEW_MAX_SIDE, TOGGLE_ACTION, attach_theme_overlay,
    theme_preview_limits,
};
pub use state::{
    SCROLL_STEP_THRESHOLD, ThemePickerEffect, ThemePickerEvent, ThemePickerState, filter_catalog,
};
pub use targets::{
    ExternalTargetPaths, TargetSyncWorker, TargetWrite, WallpaperHook, render_target_writes,
    try_render_target_writes, write_file_atomic,
};
pub use view::{
    CAPTION_DOT_KEYS, CAPTION_PILL_KEY, CardClickFn, CardHoverFn, card_key, render_theme_picker,
    render_theme_picker_interactive,
};
