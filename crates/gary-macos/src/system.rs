#![allow(unsafe_code)]

//! Read-only macOS system telemetry (load average, uptime, CPU count, TCC permission snapshot).

use std::collections::BTreeSet;

use gary_types::Permission;

use crate::spi;

/// Read-only system health snapshot published on the `system` topic.
#[derive(Debug, Clone, PartialEq)]
pub struct SystemSnapshot {
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub cpu_count: usize,
}

/// Samples POSIX load averages and logical CPU count (read-only, zero side effects).
#[must_use]
pub fn system_snapshot() -> SystemSnapshot {
    let mut loads = [0.0_f64; 3];
    // SAFETY: `loads` is a valid 3-element `f64` buffer passed to POSIX `getloadavg`.
    let got = unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) };
    let (l1, l5, l15) = if got == 3 {
        (loads[0], loads[1], loads[2])
    } else {
        (0.0, 0.0, 0.0)
    };
    let cpu_count = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    SystemSnapshot {
        load_1m: l1,
        load_5m: l5,
        load_15m: l15,
        cpu_count,
    }
}

/// Non-prompting read-only TCC preflight snapshot for permissions verifiable without prompts.
#[must_use]
pub fn preflight_permissions() -> BTreeSet<Permission> {
    let mut granted = BTreeSet::new();
    let checks = [
        ("kTCCServiceAccessibility", Permission::Accessibility),
        ("kTCCServiceAudioCapture", Permission::AudioCapture),
        ("kTCCServiceScreenCapture", Permission::ScreenRecording),
        (
            "kTCCServiceSystemPolicyAllFiles",
            Permission::FullDiskAccess,
        ),
        ("kTCCServiceCalendar", Permission::Calendars),
        ("kTCCServiceBluetoothAlways", Permission::Bluetooth),
    ];
    for (service, perm) in checks {
        if spi::tcc_preflight(service) == Some(0) {
            granted.insert(perm);
        }
    }
    granted
}
