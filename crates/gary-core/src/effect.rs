//! Pure effect values returned from `Shell::step` for the host shell or simulator to execute.

use gary_protocol::{ProcessExit, Response};
use gary_types::{
    BarBackground, DisplayId, Hotkey, MediaKey, Permission, Pid, PluginId, Rect, Rgba, SlotKey,
    SurfaceLayer, SurfaceName, Topic,
};

use crate::timer::{RequestId, TimerCommand, VmId};

/// Every observable side effect emitted by `gary-core`.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Timer(TimerCommand),
    StartVm {
        slot: SlotKey,
        vm: VmId,
        entry_point: String,
    },
    StopVm {
        slot: SlotKey,
        vm: VmId,
    },
    MountSurface {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
        layer: SurfaceLayer,
        focusable: bool,
        rect: Rect,
    },
    ParkSurface {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
    },
    UnmountSurface {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
    },
    SetClickOutsideMonitor(bool),
    RestoreAppFocus(Pid),
    SyncBuiltinBar {
        enabled: bool,
        displays: Vec<DisplayId>,
        background: BarBackground,
    },
    SetBarContrastForeground {
        display: DisplayId,
        color: Option<Rgba>,
    },
    SampleWallpaperBand {
        display: DisplayId,
    },
    SetBarOverlayReveal {
        display: DisplayId,
        level: isize,
        opacity: f64,
    },
    StartTopicFeed(Topic),
    StopTopicFeed(Topic),
    DeliverTopic {
        slot: SlotKey,
        topic: Topic,
        value: serde_json::Value,
    },
    ApplyMenuBarHidden(bool),
    ApplyDockReserve(Option<(String, f64)>),
    PersistSystemRestore(bool),
    DispatchHotkey {
        slot: SlotKey,
        hotkey: Hotkey,
    },
    DispatchMediaKey {
        slot: SlotKey,
        key: MediaKey,
        down: bool,
    },
    SummonOnboarding {
        missing: Vec<Permission>,
    },
    IpcReply {
        id: RequestId,
        response: Response,
    },
    Log {
        level: &'static str,
        message: String,
    },
    NotifyPluginDisabled {
        plugin: PluginId,
        reason: String,
    },
    Exit(ProcessExit),
}
