//! Pure capability command messages emitted by plugin host calls for `gary-shell` / `gary-core`.

use gary_types::{Permission, SlotKey, SurfaceAddress};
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

/// Host command emitted by a plugin calling a `@gary/*` capability module.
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
        edge: String,
        size: f64,
    },
    ReleaseDockReserve {
        owner: SlotKey,
    },
    ShowToast {
        owner: SlotKey,
        title: String,
        body: Option<String>,
        level: ToastLevel,
        duration_ms: u64,
    },
    SetBrightness {
        owner: SlotKey,
        display_id: Option<u32>,
        level: f32,
    },
    SetClipboardText {
        owner: SlotKey,
        text: String,
    },
    Notify {
        owner: SlotKey,
        title: String,
        body: String,
    },
    SummonSurface {
        owner: SlotKey,
        address: SurfaceAddress,
    },
    HideSurface {
        owner: SlotKey,
        address: SurfaceAddress,
    },
    RequestPermission {
        owner: SlotKey,
        permission: Permission,
    },
    Invoke {
        owner: SlotKey,
        capability: &'static str,
        method: String,
        args: Vec<serde_json::Value>,
    },
}
