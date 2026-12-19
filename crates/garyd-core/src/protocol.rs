//! Typed NDJSON wire protocol between `garyd` and its clients (`gary-bar`, `gary-launcher`,
//! `gary-theme`, `gary-wm`, `gary` CLI).

use std::collections::BTreeMap;

use gary_config::Theme;
use gary_types::{DisplayId, DisplayInfo, Hotkey};
use serde::{Deserialize, Serialize};

/// Canonical bus action name that toggles the resident launcher overlay.
pub const LAUNCHER_TOGGLE_ACTION: &str = "gary-launcher:toggle";

/// Canonical bus action name that toggles the resident theme picker overlay.
pub const THEME_TOGGLE_ACTION: &str = "gary-theme:toggle";

/// Monotonic connection identifier assigned by `garyd` on socket accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ClientId(pub u64);

/// Pub/sub topics clients can subscribe to on `garyd.sock`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "camelCase")]
pub enum BusTopic {
    Theme,
    Displays,
    Insets,
    Actions,
    Custom(String),
}

/// One declarative hotkey binding requested by a connected client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyBinding {
    pub id: String,
    pub hotkey: Hotkey,
}

impl HotkeyBinding {
    /// Creates a new binding from an identifier and parsed [`Hotkey`].
    #[must_use]
    pub fn new(id: impl Into<String>, hotkey: Hotkey) -> Self {
        Self {
            id: id.into(),
            hotkey,
        }
    }
}

/// Per-display reserved screen insets published by bar clients (e.g. `gary-bar`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInsets {
    pub top: f64,
    pub bottom: f64,
    pub left: f64,
    pub right: f64,
}

/// Client -> `garyd` request frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BusRequest {
    Hello {
        name: String,
    },
    SetSubscriptions {
        topics: Vec<BusTopic>,
    },
    SetHotkeys {
        bindings: Vec<HotkeyBinding>,
    },
    ThemePreview {
        theme: Theme,
    },
    ThemeCommit {
        theme: Theme,
    },
    ThemeRevert,
    UpdateInsets {
        insets: BTreeMap<DisplayId, DisplayInsets>,
    },
    EmitAction {
        action: String,
    },
    ActivateApp {
        #[serde(rename = "bundleId")]
        bundle_id: String,
    },
    PublishCustom {
        topic: String,
        payload: serde_json::Value,
    },
    Ping,
}

/// `garyd` -> Client event/reply frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BusMessage {
    Welcome {
        client: ClientId,
    },
    Pong,
    Error {
        message: String,
    },
    Hotkey {
        id: String,
        hotkey: Hotkey,
    },
    Action {
        action: String,
    },
    Theme {
        theme: Theme,
        preview: bool,
    },
    Displays {
        displays: Vec<DisplayInfo>,
    },
    Insets {
        insets: BTreeMap<DisplayId, DisplayInsets>,
    },
    Custom {
        topic: String,
        payload: serde_json::Value,
    },
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn activate_app_request_uses_camel_case_bundle_id() {
        let req = BusRequest::ActivateApp {
            bundle_id: "com.apple.Finder".to_owned(),
        };
        let wire = serde_json::to_string(&req).expect("serialize ActivateApp");
        assert_eq!(
            wire,
            r#"{"type":"activateApp","bundleId":"com.apple.Finder"}"#
        );
        let parsed: BusRequest = serde_json::from_str(&wire).expect("deserialize ActivateApp");
        assert_eq!(parsed, req);
    }
}
