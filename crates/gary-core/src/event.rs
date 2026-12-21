//! Pure inputs delivered to `Shell::step`.

use gary_config::{PluginManifest, ShellConfig, Theme};
use gary_protocol::{ProcessExit, Request};
use gary_types::{
    DisplayId, DisplayInfo, Instant, MediaKey, Modifiers, Pid, Rect, Rgba, SurfaceAddress,
    SurfaceLayer, Topic, TopicPayload, WallTime,
};

use crate::timer::{RequestId, TimerId};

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
    WallpaperBandSampled {
        display: DisplayId,
        average: Rgba,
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
    ClickOutside,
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
    MediaKeyPressed {
        key: MediaKey,
        down: bool,
        repeat: bool,
        modifiers: Modifiers,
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
