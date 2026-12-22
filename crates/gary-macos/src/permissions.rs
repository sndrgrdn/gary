//! Dedicated macOS 27.3 implementation of [`gary_types::PermissionsPort`].
//!
//! Uses native macOS check/prompt APIs (`AXIsProcessTrustedWithOptions`, `TCCAccessPreflight`)
//! with System Settings deep-link fallback so Gary can grant everything cleanly in one layer.

use std::process::Command;

use gary_types::{Permission, PermissionState, PermissionsPort};

use crate::spi;

/// macOS 27.3 permissions backend implementing [`PermissionsPort`].
#[derive(Debug, Default)]
pub struct MacosPermissions;

impl MacosPermissions {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn tcc_service(perm: Permission) -> &'static str {
        match perm {
            Permission::Accessibility => "kTCCServiceAccessibility",
            Permission::AudioCapture => "kTCCServiceAudioCapture",
            Permission::Automation => "kTCCServiceAppleEvents",
            Permission::Bluetooth => "kTCCServiceBluetoothAlways",
            Permission::Calendars => "kTCCServiceCalendar",
            Permission::Camera => "kTCCServiceCamera",
            Permission::Location => "kTCCServiceLocation",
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
            Some(Permission::Camera) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera"
            }
            Some(Permission::Location) => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices"
            }
            None => "x-apple.systempreferences:com.apple.preference.security?Privacy",
        }
    }
}

impl PermissionsPort for MacosPermissions {
    fn check(&self, perm: Permission) -> PermissionState {
        match perm {
            Permission::Accessibility => match spi::ax_is_trusted() {
                Some(true) => PermissionState::Granted,
                Some(false) => PermissionState::NotDetermined,
                None => PermissionState::Unavailable,
            },
            other => match spi::tcc_preflight(Self::tcc_service(other)) {
                Some(0) => PermissionState::Granted,
                Some(1) => PermissionState::Denied,
                Some(_) => PermissionState::NotDetermined,
                None => PermissionState::Unavailable,
            },
        }
    }

    fn request(&self, perm: Permission) -> PermissionState {
        let current = self.check(perm);
        if current.is_granted() {
            return current;
        }
        if perm == Permission::Accessibility && spi::ax_request_trust_prompt() == Some(true) {
            return PermissionState::Granted;
        }
        if perm == Permission::Calendars {
            let state = crate::calendar::request_calendar_access();
            if state.is_granted() {
                return state;
            }
        }
        if perm == Permission::Camera {
            let state = crate::camera::request_camera_access();
            if state.is_granted() {
                return state;
            }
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
