#![forbid(unsafe_code)]

//! Minimal straitjacket Rust SDK for compiled-in Gary plugins.

pub mod effects;
pub mod plugin;
pub mod scalars;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod ui;

pub use gary_types::{
    AgentProblem, AgentProblemKind, AgentProviderId, AgentProviderSnapshot, AgentWindow,
    AgentsSnapshot, AirPlayTarget, AudioScope, AudioSnapshot, AwakeMode, BatterySnapshot,
    BluetoothDevice, BluetoothNearbyDevice, BluetoothSnapshot, BrightnessSnapshot, CalendarEvent,
    CalendarSnapshot, CapabilityName, ClockSnapshot, FocusSnapshot, InvariantViolation,
    MediaCommand, MediaKey, MediaKeyEvent, Modifiers, NowPlayingSnapshot, PermissionState,
    PowerAction, TopicCapability, TopicPayload, WeatherHour, WeatherSnapshot, WifiNetwork,
    WifiSnapshot, WmSnapshot, WorkspaceInfo,
};

pub use effects::{Effect, HostEffect, RedactedString};
pub use plugin::{
    AsyncResult, DynPluginSlot, GaryPlugin, Input, Never, Runtime, RuntimeError, Topics,
    manifest_for,
};
pub use scalars::{
    Align, Icon, Justify, Millis, NonNegF64, Percent, PluginPresence, RequestId, Surface,
    SurfaceEvent, Tone, Weight,
};
pub use ui::{
    ActionId, DragPhase, EmptyAction, IconButton, Label, ListRow, MenuBarItem, PanelTrailing,
    ProgressTrack, Segmented, Slider, SparklineProps, Stack, Switch, Symbol, Ui, UiEvent, UiNode,
    UiTree,
};
