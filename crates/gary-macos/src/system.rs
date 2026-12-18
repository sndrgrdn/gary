#![allow(unsafe_code)]

//! Read-only macOS 27 system telemetry (`gary_types::SystemSnapshot`).

use gary_types::SystemSnapshot;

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
