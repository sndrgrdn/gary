#![forbid(unsafe_code)]

//! Pure launcher core providing math evaluation, persistent frecency scoring, fuzzy search, and
//! an explicit launcher state machine.

pub mod frecency;
pub mod math;
pub mod search;
pub mod state;

pub use frecency::{FrecencyEntry, FrecencyStore, MAX_FRECENCY_ENTRIES};
pub use math::{MathResult, eval_math};
pub use search::{AppEntry, BuiltInCommand, LauncherRow, MAX_VISIBLE_ROWS, search_rows};
pub use state::{LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase};
