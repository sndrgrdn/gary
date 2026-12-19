#![forbid(unsafe_code)]

//! Domain vocabulary, flat permissions layer, and single `Platform` mapper boundary shared across
//! every Gary crate.

pub mod budget;
pub mod capability;
pub mod color;
pub mod geometry;
pub mod id;
pub mod input;
pub mod invariant;
pub mod permissions;
pub mod platform;
pub mod time;
pub mod topic_payload;

pub use budget::{RestartBudget, RestartOutcome};
pub use capability::{CapabilityName, Topic, TopicCapability};
pub use color::{ColorError, ColorExpr, Rgba, is_valid_color_token};
pub use geometry::{
    BarBackground, BarSection, DisplayInfo, NotchRange, Point, Rect, ScreenSelector, Size,
    SurfaceLayer,
};
pub use id::{
    DisplayId, IdError, Pid, PluginId, PluginKind, PluginOrigin, SlotKey, SurfaceAddress,
    SurfaceName,
};
pub use input::{
    CAPS_LOCK_KEYCODE, F18_KEYCODE, HID_USAGE_CAPS_LOCK, HID_USAGE_F18, Hotkey, HyperKeyDecision,
    HyperKeyEvent, HyperKeyGate, HyperKeyMapping, HyperKeySpec, HyperKeyTap, HyperKeyTrigger,
    InputError, KeyName, MediaKey, MediaKeyEvent, MediaKeyGate, ModifierSide, Modifiers,
    hyper_flags,
};
pub use invariant::{InvariantViolation, ensure};
pub use permissions::{Permission, PermissionReport, PermissionState, PermissionsPort};
pub use platform::{
    AirPlayTarget, AppInfo, AppsSnapshot, AudioApp, AudioDeviceState, AudioDeviceSummary,
    AudioMicUser, AudioScope, AudioSnapshot, AwakeMode, BarcodeResult, BatterySnapshot,
    BluetoothDevice, BluetoothNearbyDevice, BluetoothSnapshot, BrightnessDisplay,
    BrightnessSnapshot, CalendarEvent, CalendarInfo, CalendarSnapshot, CapabilityProbe,
    ClipboardContents, ClipboardSnapshot, DiagnosticsSnapshot, DockEdge, DockSnapshot, Equalizer,
    EqualizerBand, EqualizerBandType, FocusSnapshot, InstalledApp, MediaCommand, NotificationPost,
    NowPlayingSnapshot, PasteResult, Platform, PowerAction, RasterImage, RestoreState, ScreenArea,
    ScreenCaptureOptions, ScreenRecordOptions, SessionSnapshot, SystemSnapshot, TrayItem,
    TrayPressButton, TrayPressOptions, TraySnapshot, WallpaperInfo, WifiNetwork, WifiSnapshot,
};
pub use time::{Instant, WallTime, nanos};
pub use topic_payload::{ClockSnapshot, TopicPayload};
