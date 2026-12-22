//! Central push-wake registry connecting native macOS listeners to `Platform::set_feed_wake`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once};

use gary_types::CapabilityName;

type FeedWakeFn = Arc<dyn Fn(CapabilityName) + Send + Sync>;

static FEED_WAKE: Mutex<Option<FeedWakeFn>> = Mutex::new(None);
static PANEL_OPEN_BITS: AtomicU32 = AtomicU32::new(0);
static LISTENERS_STARTED: Once = Once::new();

/// Returns the bitmask of capabilities driven by live macOS push listeners or on-demand sampling.
pub(crate) const fn push_capabilities() -> u32 {
    CapabilityName::NowPlaying.bit()
        | CapabilityName::Battery.bit()
        | CapabilityName::Focus.bit()
        | CapabilityName::Audio.bit()
        | CapabilityName::Brightness.bit()
        | CapabilityName::WiFi.bit()
        | CapabilityName::Bluetooth.bit()
}

/// Installs or clears the host push-wake callback, registering native listeners once on install.
pub(crate) fn set_feed_wake(wake: Option<FeedWakeFn>) {
    let should_start = wake.is_some();
    let prev = {
        let guard = FEED_WAKE.lock();
        guard.ok().and_then(|mut slot| {
            let old = slot.take();
            *slot = wake;
            old
        })
    };
    drop(prev);
    if should_start {
        LISTENERS_STARTED.call_once(|| {
            crate::apps::ensure_apps_cache_started();
            crate::battery::ensure_listener();
            crate::audio::ensure_listener();
            crate::telemetry::ensure_focus_watcher();
            crate::telemetry::ensure_clock_observers();
            crate::wifi::ensure_listener();
            crate::bluetooth::ensure_listener();
        });
    }
}

/// Fires the installed push-wake callback outside any mutex lock.
pub(crate) fn notify(cap: CapabilityName) {
    let cb = {
        let guard = FEED_WAKE.lock();
        guard.ok().and_then(|slot| slot.as_ref().cloned())
    };
    if let Some(wake) = cb {
        wake(cap);
    }
}

/// Tracks whether a plugin panel for `cap` is currently mounted.
pub(crate) fn set_panel_open(cap: CapabilityName, open: bool) {
    let bit = cap.bit();
    if open {
        PANEL_OPEN_BITS.fetch_or(bit, Ordering::Release);
    } else {
        PANEL_OPEN_BITS.fetch_and(!bit, Ordering::Release);
    }
    match cap {
        CapabilityName::WiFi => crate::wifi::on_panel_open(open),
        CapabilityName::Bluetooth => crate::bluetooth::on_panel_open(open),
        _ => {}
    }
}

/// Returns `true` when a plugin panel for `cap` is currently mounted.
#[allow(dead_code)]
pub(crate) fn is_panel_open(cap: CapabilityName) -> bool {
    (PANEL_OPEN_BITS.load(Ordering::Acquire) & cap.bit()) != 0
}
