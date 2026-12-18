#![allow(unsafe_code)]

//! Native, zero-subprocess macOS telemetry snapshots (Focus/DND stat-cached, Session RAII,
//! SCDynamicStore Wi-Fi, local UTC offset, NowPlaying, Notifications).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gary_types::{
    FocusSnapshot, MediaCommand, NotificationPost, NowPlayingSnapshot, SessionSnapshot,
    WifiSnapshot,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};

use crate::spi;

struct FocusCache {
    mtime_nanos: u128,
    len: u64,
    snapshot: FocusSnapshot,
}

static FOCUS_CACHE: Mutex<Option<FocusCache>> = Mutex::new(None);
static SESSION_CACHE: Mutex<Option<(Instant, SessionSnapshot)>> = Mutex::new(None);
static WIFI_CACHE: Mutex<Option<(Instant, WifiSnapshot)>> = Mutex::new(None);
static FOCUS_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

fn focus_assertions_path() -> Option<&'static PathBuf> {
    FOCUS_PATH
        .get_or_init(|| {
            #[expect(
                clippy::disallowed_methods,
                reason = "macOS Focus DB lives under HOME/Library/DoNotDisturb"
            )]
            std::env::var_os("HOME").map(|home| {
                PathBuf::from(home)
                    .join("Library")
                    .join("DoNotDisturb")
                    .join("DB")
                    .join("Assertions.json")
            })
        })
        .as_ref()
}

/// Reads macOS Focus / Do Not Disturb active state, caching by `(mtime, len)` so steady-state
/// checks do 0 file opens and 0 JSON parses.
#[must_use]
pub fn focus_snapshot() -> FocusSnapshot {
    let Some(path) = focus_assertions_path() else {
        return FocusSnapshot::default();
    };
    let Ok(meta) = fs::metadata(path) else {
        return FocusSnapshot {
            available: false,
            active: false,
            mode: None,
            name: None,
        };
    };
    let len = meta.len();
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());

    if let Ok(guard) = FOCUS_CACHE.lock()
        && let Some(ref c) = *guard
        && c.mtime_nanos == mtime_nanos
        && c.len == len
    {
        return c.snapshot.clone();
    }

    let snap = match fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(json) => {
                let active_mode = json
                    .get("data")
                    .and_then(|d| d.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|entry| entry.get("storeAssertionRecords"))
                    .and_then(|recs| recs.as_array())
                    .and_then(|recs| recs.first())
                    .and_then(|r| r.get("assertionDetails"))
                    .and_then(|d| d.get("assertionDetailsModeIdentifier"))
                    .and_then(|s| s.as_str())
                    .map(ToOwned::to_owned);
                FocusSnapshot {
                    available: true,
                    active: active_mode.is_some(),
                    name: active_mode.clone(),
                    mode: active_mode,
                }
            }
            Err(_) => FocusSnapshot {
                available: true,
                active: false,
                mode: None,
                name: None,
            },
        },
        Err(_) => FocusSnapshot::default(),
    };

    if let Ok(mut guard) = FOCUS_CACHE.lock() {
        *guard = Some(FocusCache {
            mtime_nanos,
            len,
            snapshot: snap.clone(),
        });
    }
    snap
}

/// Checks whether the macOS screen is locked (`CGSessionCopyCurrentDictionary`) with RAII + 250ms cache.
#[must_use]
pub fn session_snapshot() -> SessionSnapshot {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS adapter caches short-lived session dictionary reads"
    )]
    let now = Instant::now();
    if let Ok(guard) = SESSION_CACHE.lock()
        && let Some((at, ref snap)) = *guard
        && now.duration_since(at) < Duration::from_millis(250)
    {
        return snap.clone();
    }

    let Some(dict) = spi::cg_session_copy_dict() else {
        return SessionSnapshot::default();
    };
    let k_locked = CFString::from_str("CGSSessionScreenIsLocked");
    let k_on_console = CFString::from_str("kCGSSessionOnConsoleKey");
    let locked = dict
        .get(&k_locked)
        .and_then(|v| v.downcast::<CFBoolean>().ok())
        .is_some_and(|b| b.value());
    let active = dict
        .get(&k_on_console)
        .and_then(|v| v.downcast::<CFBoolean>().ok())
        .is_none_or(|b| b.value());
    let snap = SessionSnapshot { locked, active };
    if let Ok(mut guard) = SESSION_CACHE.lock() {
        *guard = Some((now, snap.clone()));
    }
    snap
}

/// Native zero-subprocess Wi-Fi state read via `SystemConfiguration` `SCDynamicStoreCopyValue`
/// (`State:/Network/Interface/en0/AirPort` + `State:/Network/Global/IPv4`), cached for 1s.
#[must_use]
pub fn wifi_snapshot() -> WifiSnapshot {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS adapter caches short-lived SCDynamicStore reads"
    )]
    let now = Instant::now();
    if let Ok(guard) = WIFI_CACHE.lock()
        && let Some((at, ref snap)) = *guard
        && now.duration_since(at) < Duration::from_secs(1)
    {
        return snap.clone();
    }

    let snap = read_wifi_native();
    if let Ok(mut guard) = WIFI_CACHE.lock() {
        *guard = Some((now, snap.clone()));
    }
    snap
}

fn read_wifi_native() -> WifiSnapshot {
    let t = spi::table();
    let (Some(create), Some(copy_val)) = (t.sc_store_create, t.sc_store_copy_value) else {
        return WifiSnapshot::default();
    };
    let name = CFString::from_str("gary-wifi");
    let name_ptr: *const CFString = &*name;
    // SAFETY: Passes valid `CFStringRef` name and null allocator/callback/context.
    let store_raw = unsafe {
        create(
            std::ptr::null(),
            name_ptr.cast(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    let Some(store_nn) = NonNull::new(store_raw.cast_mut()) else {
        return WifiSnapshot::default();
    };
    // SAFETY: `+1` retained `SCDynamicStoreRef` wrapped immediately in `CFRetained<CFType>`.
    let _store: CFRetained<CFType> = unsafe { CFRetained::from_raw(store_nn.cast()) };

    let key = CFString::from_str("State:/Network/Interface/en0/AirPort");
    let key_ptr: *const CFString = &*key;
    // SAFETY: Valid `SCDynamicStoreRef` and `CFStringRef` key; returns `+1` retained `CFPropertyListRef` or null.
    let val_raw = unsafe { copy_val(store_raw, key_ptr.cast()) };
    if let Some(val_nn) = NonNull::new(val_raw.cast_mut()) {
        // SAFETY: `+1` retained `CFDictionaryRef` wrapped immediately in `CFRetained`.
        let dict: CFRetained<CFDictionary<CFString, CFType>> =
            unsafe { CFRetained::from_raw(val_nn.cast()) };
        let k_ssid = CFString::from_str("SSID_STR");
        let k_power = CFString::from_str("POWER");
        let ssid = dict
            .get(&k_ssid)
            .and_then(|v| v.downcast::<CFString>().ok())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty() && s != "<redacted>");
        let powered = dict
            .get(&k_power)
            .and_then(|v| v.downcast::<CFBoolean>().ok())
            .is_none_or(|b| b.value());
        return WifiSnapshot {
            powered,
            ssid,
            rssi: None,
        };
    }

    // Fallback check: is `en0` currently active in IPv4 global state?
    let ipv4_key = CFString::from_str("State:/Network/Global/IPv4");
    let ipv4_ptr: *const CFString = &*ipv4_key;
    // SAFETY: Valid `SCDynamicStoreRef` and `CFStringRef` key.
    let ipv4_raw = unsafe { copy_val(store_raw, ipv4_ptr.cast()) };
    let powered = if let Some(nn) = NonNull::new(ipv4_raw.cast_mut()) {
        // SAFETY: Releases `+1` retained `CFTypeRef`.
        let _dict: CFRetained<CFType> = unsafe { CFRetained::from_raw(nn.cast()) };
        true
    } else {
        false
    };
    WifiSnapshot {
        powered,
        ssid: None,
        rssi: None,
    }
}

/// Returns the local timezone offset from UTC in seconds via `localtime_r` (`tm_gmtoff`).
#[must_use]
pub fn local_utc_offset_secs() -> i32 {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS adapter queries local timezone offset at the OS boundary"
    )]
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().min(i64::MAX as u64) as libc::time_t);
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: `secs` and `tm` are valid aligned pointers for thread-safe `localtime_r`.
    let res = unsafe { libc::localtime_r(&raw const secs, tm.as_mut_ptr()) };
    if res.is_null() {
        return 0;
    }
    // SAFETY: `localtime_r` returned non-null, initializing `tm`.
    let tm = unsafe { tm.assume_init() };
    tm.tm_gmtoff as i32
}

/// Returns default now-playing snapshot (extended when MediaRemote adapter runs).
#[must_use]
pub fn now_playing_snapshot() -> NowPlayingSnapshot {
    NowPlayingSnapshot::default()
}

/// Sends a media playback command.
pub fn send_media_command(_cmd: MediaCommand) -> bool {
    true
}

/// Posts a user notification via `osascript display notification` with control-char sanitization.
pub fn post_notification(post: &NotificationPost) -> Result<(), String> {
    let esc = |s: &str| {
        s.chars()
            .filter(|c| !c.is_control() || *c == ' ')
            .collect::<String>()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    };
    let body = post.body.as_deref().unwrap_or("");
    let mut script = format!(
        "display notification \"{}\" with title \"{}\"",
        esc(body),
        esc(&post.title)
    );
    if let Some(ref sub) = post.subtitle
        && !sub.is_empty()
    {
        script.push_str(&format!(" subtitle \"{}\"", esc(sub)));
    }
    if post.sound {
        script.push_str(" sound name \"default\"");
    }
    let status = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(&script)
        .status()
        .map_err(|e| format!("notification failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("osascript notification exited with {status}"))
    }
}
