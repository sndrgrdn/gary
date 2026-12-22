#![forbid(unsafe_code)]

//! Domain vocabulary, flat permissions layer, and single `Platform` mapper boundary shared across
//! every Gary crate.

pub mod agents;
pub mod budget;
pub mod capability;
pub mod color;
pub mod equalizer;
pub mod geometry;
pub mod id;
pub mod input;
pub mod invariant;
pub mod permissions;
pub mod platform;
pub mod time;
pub mod topic_payload;

pub use agents::{
    AgentProblem, AgentProblemKind, AgentProviderId, AgentProviderSnapshot, AgentWindow,
    AgentsSnapshot,
};
pub use budget::{RestartBudget, RestartOutcome};
pub use capability::{CapabilityName, Topic, TopicCapability};
pub use color::{ColorError, ColorExpr, Rgba, is_valid_color_token};
pub use equalizer::{
    AudioOutputKind, BiquadCoeffs, Equalizer, EqualizerBand, EqualizerBandType, EqualizerSummary,
    QuickEqPreset,
};
pub use geometry::{
    BarBackground, BarSection, DisplayInfo, NotchRange, Point, Rect, ScreenSelector, Size,
    SurfaceLayer,
};
pub use id::{DisplayId, IdError, Pid, PluginId, SurfaceAddress, SurfaceName};
pub use input::{
    CAPS_LOCK_KEYCODE, F18_KEYCODE, HID_USAGE_CAPS_LOCK, HID_USAGE_F18, Hotkey, HyperKeyDecision,
    HyperKeyEvent, HyperKeyGate, HyperKeyMapping, HyperKeySpec, HyperKeyTap, HyperKeyTrigger,
    InputError, KeyName, MediaKey, MediaKeyEvent, MediaKeyGate, ModifierSide, Modifiers,
    hyper_flags,
};
pub use invariant::{InvariantViolation, ensure};
pub use permissions::{Permission, PermissionReport, PermissionState, PermissionsPort};
pub use platform::{
    AirPlayTarget, AudioDeviceState, AudioDeviceSummary, AudioMicUser, AudioScope, AudioSnapshot,
    AwakeMode, BatterySnapshot, BluetoothDevice, BluetoothNearbyDevice, BluetoothSnapshot,
    BrightnessDisplay, BrightnessSnapshot, CalendarEvent, CalendarSnapshot, CameraDevice,
    CameraFrame, CameraPosition, CameraResolution, CameraSystemEffects, CapabilityProbe,
    DiagnosticsSnapshot, DockEdge, FocusSnapshot, InstalledApp, MediaCommand, NowPlayingSnapshot,
    Platform, PowerAction, RasterImage, RestoreState, WeatherHour, WeatherSnapshot, WifiNetwork,
    WifiSnapshot, WmSnapshot, WorkspaceInfo, extract_meeting_url,
};
pub use time::{Instant, WallTime, nanos};
pub use topic_payload::{ClockSnapshot, TopicPayload};
