//! Pure effect values returned from `Shell::step` for the host shell or simulator to execute.

use std::collections::BTreeSet;

use gary_protocol::{ProcessExit, Response};
use gary_types::{
    BarBackground, DisplayId, DockEdge, Hotkey, MediaKey, Modifiers, Pid, PluginId, Rect, Rgba,
    SlotKey, SurfaceLayer, SurfaceName, Topic, TopicPayload,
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
    /// Moves Gary's bar overlay aside (`aside = true`) to reveal the native menu bar, or restores it.
    SetBarOverlayReveal {
        display: DisplayId,
        aside: bool,
    },
    StartTopicFeed(Topic),
    StopTopicFeed(Topic),
    DeliverTopic {
        slot: SlotKey,
        topic: Topic,
        value: TopicPayload,
    },
    ApplyMenuBarHidden(bool),
    ApplyDockReserve(Option<(DockEdge, f64)>),
    PersistSystemRestore(bool),
    RegisterHotkey {
        slot: SlotKey,
        id: String,
        hotkey: Hotkey,
    },
    UnregisterHotkey {
        slot: SlotKey,
        id: String,
    },
    SyncMediaKeys {
        keys: BTreeSet<MediaKey>,
    },
    DispatchHotkey {
        slot: SlotKey,
        id: String,
        hotkey: Hotkey,
    },
    DispatchMediaKey {
        slot: SlotKey,
        key: MediaKey,
        down: bool,
        repeat: bool,
        modifiers: Modifiers,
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
