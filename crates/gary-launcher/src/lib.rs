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

pub use convert::{ConvertContext, eval_conversion};
pub use frecency::{FrecencyEntry, FrecencyStore, MAX_FRECENCY_ENTRIES};
pub use fx::{FX_STALE_SECS, FxBridge, FxRates};
pub use math::{MathResult, eval_math};
pub use overlay::{LAUNCHER_WIDTH, LauncherOverlayState, attach_launcher_overlay};
pub use search::{
    AppEntry, BuiltInCommand, LauncherRow, MAX_VISIBLE_ROWS, search_rows, search_rows_with_context,
};
pub use state::{LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase};
