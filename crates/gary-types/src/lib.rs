#![forbid(unsafe_code)]

//! Domain vocabulary and pure value types shared across every Gary crate.

pub mod budget;
pub mod capability;
pub mod color;
#[cfg(feature = "hegel")]
pub mod generators;
pub mod geometry;
pub mod id;
pub mod input;
pub mod invariant;
pub mod time;

pub use budget::{RestartBudget, RestartOutcome};
pub use capability::{CapabilityName, Permission, Topic, TopicCapability};
pub use color::{ColorError, ColorExpr, Rgba, is_valid_color_token};
pub use geometry::{
    BarBackground, BarSection, DisplayInfo, Edges, ExclusionMode, NotchRange, Point, Rect,
    ScreenSelector, Size, SurfaceBackground, SurfaceLayer,
};
pub use id::{
    DisplayId, IdError, Pid, PluginId, PluginKind, PluginOrigin, SlotKey, SurfaceAddress,
    SurfaceName,
};
pub use input::{Hotkey, HyperKeySpec, InputError, KeyName, MediaKey, Modifiers};
pub use invariant::{InvariantViolation, ensure};
pub use time::{Instant, WallTime, nanos};
