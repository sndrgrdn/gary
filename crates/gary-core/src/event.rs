//! Pure inputs delivered to `Shell::step`.

use gary_config::{PluginManifest, ShellConfig, Theme};
use gary_protocol::{ProcessExit, Request, TopicRecord};
use gary_types::{
    DisplayId, DisplayInfo, DockEdge, Hotkey, Instant, MediaKey, Modifiers, Pid, PluginId, Rect,
    Rgba, SlotKey, SurfaceAddress, SurfaceLayer, SurfaceName, Topic, TopicPayload, WallTime,
};

use crate::timer::{RequestId, TimerId, VmId};

/// Complete deterministic input envelope for one `Shell::step` transition.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub now: Instant,
    pub wall: WallTime,
    pub event: Event,
}

/// External and internal events entering `Shell`.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Started {
        own_pid: Pid,
        drives_system: bool,
        displays: Vec<DisplayInfo>,
        config: ShellConfig,
        theme: Theme,
        catalog: Vec<PluginManifest>,
    },
    DisplaysChanged {
        displays: Vec<DisplayInfo>,
        focused: Option<DisplayId>,
    },
    ConfigReloaded {
        config: ShellConfig,
        theme: Theme,
        catalog: Vec<PluginManifest>,
    },
    ThemeApplied {
        theme: Theme,
    },
    WallpaperChanged,
    WallpaperBandSampled {
        display: DisplayId,
        average: Rgba,
    },
    VmLoaded {
        slot: SlotKey,
        vm: VmId,
    },
    VmFailed {
        slot: SlotKey,
        vm: VmId,
        reason: String,
    },
    ShowSurface {
        address: SurfaceAddress,
        origin: Option<Rect>,
        layer: SurfaceLayer,
        focusable: bool,
    },
    HideSurface {
        address: SurfaceAddress,
    },
    SurfaceFocusLost {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
    },
    ClickOutside,
    UnhandledKey {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
        key: String,
    },
    TopEdgeEntered {
        display: DisplayId,
        native_menu_bar_shown: bool,
    },
    MenuBarRevealSampled {
        display: DisplayId,
        pointer_in_band: bool,
        native_menu_bar_revealed: bool,
    },
    TopicPublished {
        topic: Topic,
        value: TopicPayload,
    },
    BeginReplay {
        records: Vec<TopicRecord>,
        scoped_plugin: Option<PluginId>,
    },
    EndReplay,
    ClaimMenuBarHide {
        owner: SlotKey,
    },
    ReleaseMenuBarHide {
        owner: SlotKey,
    },
    ClaimDockReserve {
        owner: SlotKey,
        edge: DockEdge,
        size: f64,
    },
    ReleaseDockReserve {
        owner: SlotKey,
    },
    HotkeyPressed {
        hotkey: Hotkey,
    },
    RegisterPluginHotkey {
        slot: SlotKey,
        id: String,
        hotkey: Hotkey,
    },
    UnregisterPluginHotkey {
        slot: SlotKey,
        id: String,
    },
    MediaKeyPressed {
        key: MediaKey,
        down: bool,
        repeat: bool,
        modifiers: Modifiers,
    },
    FrameRecorded {
        duration_ns: u64,
    },
    IpcRequest {
        id: RequestId,
        request: Request,
    },
    Timer(TimerId),
    ShutdownRequested {
        exit: ProcessExit,
    },
}
