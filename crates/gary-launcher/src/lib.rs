#![forbid(unsafe_code)]

//! Pure launcher core providing math evaluation, persistent frecency scoring, fuzzy search, and
//! an explicit launcher state machine.

pub mod calc_history;
pub mod convert;
pub mod emoji;
pub mod frecency;
pub mod fx;
pub mod math;
pub mod overlay;
pub mod prefs;
pub mod ranker;
pub mod search;
pub mod state;
pub mod view;

pub use calc_history::{CALC_HISTORY_RETENTION_SECS, CalcHistoryEntry, CalcHistoryStore};
pub use convert::{ConvertContext, eval_conversion};
pub use emoji::{
    EMOJI_COLUMNS, EmojiCatalog, EmojiEntry, EmojiPrefsStore, EmojiSection, RenderedEmoji,
    SkinTone, apply_skin_tone, emoji_catalog, emoji_sections, flatten_emoji_sections,
    move_emoji_selection,
};
pub use frecency::{FrecencyEntry, FrecencyStore, MAX_FRECENCY_ENTRIES};
pub use fx::{FX_STALE_SECS, FxBridge, FxRates};
pub use math::{MathResult, eval_math};
pub use overlay::{LauncherOverlayState, attach_launcher_overlay};
pub use prefs::{LauncherPrefsStore, LearnedTerm, MAX_ALIASES, MAX_FAVORITES, MAX_LEARNED_TERMS};
pub use ranker::{fold_text, fuzzy_match_score, score_candidate};
pub use search::{
    AppEntry, BuiltInCommand, LauncherRow, MAX_VISIBLE_ROWS, next_meeting, search_rows,
    search_rows_with_context, search_rows_with_prefs,
};
pub use state::{
    CALC_ROW_KEY, LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase, LauncherSubView,
    MAX_QUERY_CHARS, QuerySelection, meeting_open_url, result_row_key, schedule_events,
};
pub use view::{
    ActivateRowFn, LAUNCHER_SHADOW_PAD, LAUNCHER_WIDTH, RESULTS_MAX_HEIGHT, SEARCH_BAR_HEIGHT,
    render_calc_history_view, render_emoji_view, render_launcher, render_launcher_full_padded,
    render_launcher_interactive, render_launcher_padded, render_schedule_view,
};
