//! Dedicated macOS 27 implementation of [`gary_types::PermissionsPort`].
//!
//! Handles all 9 Gary app-level permissions cleanly in one place (`check`, `check_all`,
//! `request`, `request_all`, `open_settings`).

use std::process::Command;

use gary_types::{Permission, PermissionState, PermissionsPort};

use crate::spi;

/// macOS 27 permissions backend implementing [`PermissionsPort`].
#[derive(Debug, Default)]
pub struct MacosPermissions;

impl MacosPermissions {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn tcc_service(perm: Permission) -> Option<&'static str> {
        match perm {
            Permission::Accessibility => Some("kTCCServiceAccessibility"),
            Permission::AudioCapture => Some("kTCCServiceAudioCapture"),
            Permission::Automation => Some("kTCCServiceAppleEvents"),
            Permission::Bluetooth => Some("kTCCServiceBluetoothAlways"),
            Permission::Calendars => Some("kTCCServiceCalendar"),
            Permission::FullDiskAccess => Some("kTCCServiceSystemPolicyAllFiles"),
            Permission::Location => Some("kTCCServiceLocation"),
            Permission::Notifications => None,
            Permission::ScreenRecording => Some("kTCCServiceScreenCapture"),
        }
    }

    fn settings_url(perm: Option<Permission>) -> &'static str {
        match perm {
            Some(Permission::Accessibility) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            Some(Permission::AudioCapture) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture"
            }
            Some(Permission::Automation) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation"
            }
            Some(Permission::Bluetooth) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Bluetooth"
            }
            Some(Permission::Calendars) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars"
            }
            Some(Permission::FullDiskAccess) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"
            }
            Some(Permission::Location) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices"
            }
            Some(Permission::Notifications) => {
                "x-apple.systempreferences:com.apple.Notifications-Settings.extension"
            }
            Some(Permission::ScreenRecording) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            None => "x-apple.systempreferences:com.apple.preference.security?Privacy",
        }
    }
}

impl PermissionsPort for MacosPermissions {
    fn check(&self, perm: Permission) -> PermissionState {
        let Some(service) = Self::tcc_service(perm) else {
            return PermissionState::NotDetermined;
        };
        match spi::tcc_preflight(service) {
            Some(0) => PermissionState::Granted,
            Some(1) => PermissionState::Denied,
            Some(_) => PermissionState::NotDetermined,
            None => PermissionState::Unavailable,
        }
    }

    fn request(&self, perm: Permission) -> PermissionState {
        let current = self.check(perm);
        if current.is_granted() {
            return current;
        }
        let _opened = self.open_settings(Some(perm));
        self.check(perm)
    }

    fn open_settings(&self, perm: Option<Permission>) -> bool {
        Command::new("/usr/bin/open")
            .arg(Self::settings_url(perm))
            .status()
            .is_ok_and(|s| s.success())
    }
}
