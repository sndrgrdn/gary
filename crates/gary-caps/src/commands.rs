//! Pure capability command messages emitted by plugin host calls for `gary-shell` / `gary-core`.

use gary_types::{DockEdge, Hotkey, HyperKeySpec, SlotKey, SurfaceAddress};
use serde::{Deserialize, Serialize};

/// Severity level for `@gary/toast` notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToastLevel {
    Info,
    Success,
    Warn,
    Error,
}

/// Shell-coordinated host command emitted by a plugin calling a `@gary/*` capability module.
#[derive(Debug, Clone, PartialEq)]
pub enum CapCommand {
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
    DockSetAutohide {
        owner: SlotKey,
        hidden: bool,
    },
    ShowToast {
        owner: SlotKey,
        title: String,
        body: Option<String>,
        level: ToastLevel,
        duration_ms: u64,
    },
    SummonSurface {
        owner: SlotKey,
        address: SurfaceAddress,
    },
    ToggleSurface {
        owner: SlotKey,
        address: SurfaceAddress,
    },
    HideSurface {
        owner: SlotKey,
        address: SurfaceAddress,
    },
    RegisterHotkey {
        owner: SlotKey,
        id: String,
        hotkey: Hotkey,
    },
    UnregisterHotkey {
        owner: SlotKey,
        id: String,
    },
    SetHyperKey {
        owner: SlotKey,
        spec: HyperKeySpec,
    },
    ReleaseHyperKey {
        owner: SlotKey,
    },
}
