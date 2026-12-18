//! Dedicated flat app-level macOS permissions model and [`PermissionsPort`].
//!
//! Permissions are decoupled from plugin manifests and capability catalogs: Gary manages its
//! flat set of app-level macOS permissions (`Permission::ALL`) cleanly in one layer, and can
//! check or request individual permissions or everything at once (`request_all`).

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::id::IdError;

/// App-level macOS permission managed by Gary's permissions layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    Accessibility,
    AudioCapture,
    Automation,
    Bluetooth,
    Calendars,
    FullDiskAccess,
    Location,
    Notifications,
    ScreenRecording,
}

impl Permission {
    pub const ALL: [Self; 9] = [
        Self::Accessibility,
        Self::AudioCapture,
        Self::Automation,
        Self::Bluetooth,
        Self::Calendars,
        Self::FullDiskAccess,
        Self::Location,
        Self::Notifications,
        Self::ScreenRecording,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accessibility => "accessibility",
            Self::AudioCapture => "audio-capture",
            Self::Automation => "automation",
            Self::Bluetooth => "bluetooth",
            Self::Calendars => "calendars",
            Self::FullDiskAccess => "full-disk-access",
            Self::Location => "location",
            Self::Notifications => "notifications",
            Self::ScreenRecording => "screen-recording",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, IdError> {
        match raw {
            "accessibility" => Ok(Self::Accessibility),
            "audio-capture" => Ok(Self::AudioCapture),
            "automation" => Ok(Self::Automation),
            "bluetooth" => Ok(Self::Bluetooth),
            "calendars" => Ok(Self::Calendars),
            "full-disk-access" => Ok(Self::FullDiskAccess),
            "location" => Ok(Self::Location),
            "notifications" => Ok(Self::Notifications),
            "screen-recording" => Ok(Self::ScreenRecording),
            _ => Err(IdError::UnknownPermission(raw.to_owned())),
        }
    }

    /// Whether macOS typically requires restarting Gary after granting this permission.
    #[must_use]
    pub const fn needs_restart_after_grant(self) -> bool {
        matches!(self, Self::ScreenRecording | Self::FullDiskAccess)
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Permission {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Permission {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Observed authorization state for one macOS permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionState {
    Granted,
    Denied,
    NotDetermined,
    Unavailable,
}

impl PermissionState {
    #[must_use]
    pub const fn is_granted(self) -> bool {
        matches!(self, Self::Granted)
    }
}

/// Snapshot of every Gary permission and its authorization status.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionReport {
    pub statuses: BTreeMap<Permission, PermissionState>,
}

impl PermissionReport {
    #[must_use]
    pub fn all_granted(&self) -> bool {
        Permission::ALL
            .into_iter()
            .all(|p| self.statuses.get(&p).copied() == Some(PermissionState::Granted))
    }

    #[must_use]
    pub fn missing(&self) -> Vec<Permission> {
        Permission::ALL
            .into_iter()
            .filter(|p| self.statuses.get(p).copied() != Some(PermissionState::Granted))
            .collect()
    }

    #[must_use]
    pub fn granted(&self) -> Vec<Permission> {
        Permission::ALL
            .into_iter()
            .filter(|p| self.statuses.get(p).copied() == Some(PermissionState::Granted))
            .collect()
    }
}

/// Pure port for Gary's dedicated permissions layer, implemented once by `gary-macos` (or a fake in tests).
pub trait PermissionsPort: Send + Sync + 'static {
    /// Checks the current state of one permission without prompting.
    fn check(&self, perm: Permission) -> PermissionState;

    /// Checks every Gary permission without prompting.
    fn check_all(&self) -> PermissionReport {
        let mut statuses = BTreeMap::new();
        for perm in Permission::ALL {
            statuses.insert(perm, self.check(perm));
        }
        PermissionReport { statuses }
    }

    /// Requests one permission (prompting or opening System Settings as needed).
    fn request(&self, perm: Permission) -> PermissionState;

    /// Requests every ungranted Gary permission so all capabilities work out of the box.
    fn request_all(&self) -> PermissionReport {
        let mut statuses = BTreeMap::new();
        for perm in Permission::ALL {
            let cur = self.check(perm);
            let next = if cur.is_granted() {
                cur
            } else {
                self.request(perm)
            };
            statuses.insert(perm, next);
        }
        PermissionReport { statuses }
    }

    /// Opens macOS System Settings to the Privacy pane for `perm` (or Privacy root if `None`).
    fn open_settings(&self, perm: Option<Permission>) -> bool;
}
