//! Pure effect values returned from `Shell::step` for the host shell or simulator to execute.

use std::collections::BTreeSet;

use gary_protocol::{ProcessExit, Response};
use gary_types::{
    BarBackground, DisplayId, MediaKey, Modifiers, Pid, PluginId, Rect, Rgba, SurfaceLayer,
    SurfaceName, Topic, TopicPayload,
};

use crate::timer::{RequestId, TimerCommand};

/// Every observable side effect emitted by `gary-core`.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Timer(TimerCommand),
    MountSurface {
        plugin: PluginId,
        surface: SurfaceName,
        display: DisplayId,
        layer: SurfaceLayer,
        focusable: bool,
        rect: Rect,
    },
    ParkSurface {
        plugin: PluginId,
        surface: SurfaceName,
        display: DisplayId,
    },
    UnmountSurface {
        plugin: PluginId,
        surface: SurfaceName,
        display: DisplayId,
    },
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
        plugin: PluginId,
        topic: Topic,
        value: TopicPayload,
    },
    SyncMediaKeys {
        keys: BTreeSet<MediaKey>,
    },
    DispatchMediaKey {
        plugin: PluginId,
        key: MediaKey,
        down: bool,
        repeat: bool,
        modifiers: Modifiers,
    },
    IpcReply {
        id: RequestId,
        response: Response,
    },
    Exit(ProcessExit),
}
