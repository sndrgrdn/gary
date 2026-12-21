#![forbid(unsafe_code)]

//! Pure launcher core providing math evaluation, persistent frecency scoring, fuzzy search, and
//! an explicit launcher state machine.

pub mod convert;
pub mod frecency;
pub mod fx;
pub mod math;
pub mod overlay;
pub mod search;
pub mod state;
pub mod view;

pub use convert::{ConvertContext, eval_conversion};
pub use frecency::{FrecencyEntry, FrecencyStore, MAX_FRECENCY_ENTRIES};
pub use fx::{FX_STALE_SECS, FxBridge, FxRates};
pub use math::{MathResult, eval_math};
pub use overlay::{LauncherOverlayState, attach_launcher_overlay};
pub use search::{
    AppEntry, BuiltInCommand, LauncherRow, MAX_VISIBLE_ROWS, search_rows, search_rows_with_context,
};
pub use state::{
    CALC_ROW_KEY, LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase, MAX_QUERY_CHARS,
    QuerySelection, result_row_key,
};
pub use view::{
    ActivateRowFn, LAUNCHER_SHADOW_PAD, LAUNCHER_WIDTH, RESULTS_MAX_HEIGHT, SEARCH_BAR_HEIGHT,
    render_launcher, render_launcher_interactive, render_launcher_padded,
};
