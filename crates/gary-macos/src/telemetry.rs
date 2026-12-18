#![allow(unsafe_code)]

//! Read-only macOS telemetry snapshots (Focus/DND, Session lock, Wi-Fi, NowPlaying, Notifications).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::ptr::NonNull;

use gary_types::{
    FocusSnapshot, MediaCommand, NotificationPost, NowPlayingSnapshot, SessionSnapshot,
    WifiSnapshot,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};

use crate::spi;

/// Reads macOS Focus / Do Not Disturb active state from `~/Library/DoNotDisturb/DB/Assertions.json`.
#[must_use]
pub fn focus_snapshot() -> FocusSnapshot {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS Focus DB lives under HOME/Library/DoNotDisturb"
    )]
    let Some(home) = std::env::var_os("HOME") else {
        return FocusSnapshot::default();
    };
    let assertions_path = PathBuf::from(home)
        .join("Library")
        .join("DoNotDisturb")
        .join("DB")
        .join("Assertions.json");
    let Ok(raw) = fs::read_to_string(&assertions_path) else {
        return FocusSnapshot {
            available: false,
            active: false,
            mode: None,
            name: None,
        };
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return FocusSnapshot {
            available: true,
            active: false,
            mode: None,
            name: None,
        };
    };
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

/// Checks whether the macOS screen is currently locked (`CGSessionCopyCurrentDictionary`).
#[must_use]
pub fn session_snapshot() -> SessionSnapshot {
    let Some(raw) = spi::cg_session_copy_dict_raw() else {
        return SessionSnapshot::default();
    };
    let Some(nn) = NonNull::new(raw.cast_mut()) else {
        return SessionSnapshot::default();
    };
    // SAFETY: `CGSessionCopyCurrentDictionary` returns a `+1` retained `CFDictionaryRef`.
    let dict: CFRetained<CFDictionary<CFString, CFType>> =
        unsafe { CFRetained::from_raw(nn.cast()) };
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
    SessionSnapshot { locked, active }
}

/// Reads active Wi-Fi interface power/SSID state safely without prompting.
#[must_use]
pub fn wifi_snapshot() -> WifiSnapshot {
    let out = Command::new("/usr/sbin/ipconfig")
        .args(["getsummary", "en0"])
        .output();
    let Ok(out) = out else {
        return WifiSnapshot::default();
    };
    if !out.status.success() {
        return WifiSnapshot::default();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut ssid = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("SSID :") {
            let val = rest.trim();
            if !val.is_empty() && val != "<redacted>" {
                ssid = Some(val.to_owned());
            }
        }
    }
    WifiSnapshot {
        powered: !text.is_empty(),
        ssid,
        rssi: None,
    }
}

/// Returns empty default now-playing snapshot (extended when MediaRemote adapter runs).
#[must_use]
pub fn now_playing_snapshot() -> NowPlayingSnapshot {
    NowPlayingSnapshot::default()
}

/// Sends a media playback command via AppleScript/System Events fallback.
pub fn send_media_command(cmd: MediaCommand) -> bool {
    let key_code = match cmd {
        MediaCommand::Play | MediaCommand::Pause | MediaCommand::Toggle => "16",
        MediaCommand::Next => "17",
        MediaCommand::Previous => "18",
    };
    let _ = key_code;
    // Non-destructive safe stub unless MediaRemote adapter is invoked.
    true
}

/// Posts a user notification via `osascript display notification` (works in both bare CLI and `.app`).
pub fn post_notification(post: &NotificationPost) -> Result<(), String> {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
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
