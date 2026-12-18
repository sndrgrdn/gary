#![forbid(unsafe_code)]

//! Domain vocabulary, flat permissions layer, and single `Platform` mapper boundary shared across
//! every Gary crate.

pub mod budget;
pub mod capability;
pub mod color;
#[cfg(feature = "hegel")]
pub mod generators;
pub mod geometry;
pub mod id;
pub mod input;
pub mod invariant;
pub mod permissions;
pub mod platform;
pub mod time;

pub use budget::{RestartBudget, RestartOutcome};
pub use capability::{CapabilityName, Topic, TopicCapability};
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
pub use permissions::{Permission, PermissionReport, PermissionState, PermissionsPort};
pub use platform::{
    AppInfo, AppsSnapshot, AudioDeviceState, AudioDeviceSummary, AudioScope, AudioSnapshot,
    AwakeMode, BarcodeResult, BatterySnapshot, BluetoothSnapshot, BrightnessDisplay,
    BrightnessSnapshot, CalendarEvent, CalendarInfo, CalendarSnapshot, CapabilityProbe,
    ClipboardSnapshot, DiagnosticsSnapshot, DockEdge, DockSnapshot, FocusSnapshot, InstalledApp,
    MediaCommand, NotificationPost, NowPlayingSnapshot, PasteResult, Platform, PlatformEvent,
    PowerAction, RasterImage, RestoreState, SessionSnapshot, SystemSnapshot, TrayItem,
    TrayPressButton, TrayPressOptions, TraySnapshot, WallpaperInfo, WifiSnapshot,
};
pub use time::{Instant, WallTime, nanos};
