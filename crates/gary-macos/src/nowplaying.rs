#![allow(unsafe_code)]

//! NowPlaying adapter using Gary's bundled `mediaremote-adapter.pl` (off-thread, process-group
//! isolated, bounded timeout, and 2s read cache).

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use gary_types::{MediaCommand, NowPlayingSnapshot};

static ADAPTER_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
static NP_CACHE: Mutex<Option<(Instant, NowPlayingSnapshot)>> = Mutex::new(None);

fn adapter_script() -> Option<&'static PathBuf> {
    ADAPTER_PATH
        .get_or_init(|| {
            let mut candidates = Vec::new();
            if let Ok(exe) = std::env::current_exe()
                && let Some(macos_dir) = exe.parent()
                && let Some(contents_dir) = macos_dir.parent()
            {
                candidates.push(
                    contents_dir
                        .join("Resources")
                        .join("mediaremote-adapter")
                        .join("mediaremote-adapter.pl"),
                );
            }
            if let Ok(cwd) = std::env::current_dir() {
                candidates.push(
                    cwd.join("Vendor")
                        .join("mediaremote-adapter")
                        .join("bin")
                        .join("mediaremote-adapter.pl"),
                );
            }
            candidates.into_iter().find(|p| p.is_file())
        })
        .as_ref()
}

fn run_adapter(args: &[&str], timeout: Duration) -> Option<String> {
    let script = adapter_script()?;
    let mut cmd = Command::new("/usr/bin/perl");
    cmd.arg(script)
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let stdout_handle = child.stdout.take().map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            drop(r.read_to_string(&mut buf));
            buf
        })
    });

    #[expect(
        clippy::disallowed_methods,
        reason = "macOS adapter enforces bounded subprocess deadline"
    )]
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let text = stdout_handle
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                return st.success().then_some(text);
            }
            Ok(None) => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "macOS adapter checks subprocess deadline"
                )]
                let now = Instant::now();
                if now >= deadline {
                    let pgid = child.id();
                    drop(
                        Command::new("/bin/kill")
                            .args(["-9", &format!("-{pgid}")])
                            .status(),
                    );
                    drop(child.kill());
                    drop(child.wait());
                    if let Some(h) = stdout_handle {
                        drop(h.join());
                    }
                    return None;
                }
                #[expect(
                    clippy::disallowed_methods,
                    reason = "macOS adapter polls subprocess without busy spinning"
                )]
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return None,
        }
    }
}

fn invalidate_cache() {
    if let Ok(mut g) = NP_CACHE.lock() {
        *g = None;
    }
}

/// Samples current NowPlaying metadata via `mediaremote-adapter.pl get` (2s cache).
#[must_use]
pub fn now_playing_snapshot() -> NowPlayingSnapshot {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS adapter caches short-lived NowPlaying reads"
    )]
    let now = Instant::now();
    if let Ok(g) = NP_CACHE.lock()
        && let Some((at, ref snap)) = *g
        && now.duration_since(at) < Duration::from_secs(2)
    {
        return snap.clone();
    }

    let snap = run_adapter(&["get"], Duration::from_millis(1500))
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .map(|v| NowPlayingSnapshot {
            title: v
                .get("title")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            artist: v
                .get("artist")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            album: v
                .get("album")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            is_playing: v
                .get("playing")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            duration: v
                .get("duration")
                .and_then(serde_json::Value::as_f64)
                .filter(|d| d.is_finite() && *d >= 0.0),
        })
        .unwrap_or_default();

    if let Ok(mut g) = NP_CACHE.lock() {
        *g = Some((now, snap.clone()));
    }
    snap
}

/// Sends a media playback command via `mediaremote-adapter.pl send <code>`.
pub fn send_media_command(cmd: MediaCommand) -> bool {
    invalidate_cache();
    let code = match cmd {
        MediaCommand::Play => "0",
        MediaCommand::Pause => "1",
        MediaCommand::Toggle => "2",
        MediaCommand::Next => "4",
        MediaCommand::Previous => "5",
    };
    run_adapter(&["send", code], Duration::from_millis(1500)).is_some()
}

/// Seeks active media to `seconds` via `mediaremote-adapter.pl seek <microseconds>`.
pub fn seek_media(seconds: f64) -> bool {
    if !seconds.is_finite() || seconds < 0.0 {
        return false;
    }
    invalidate_cache();
    let us = (seconds * 1_000_000.0).round() as i64;
    let arg = us.to_string();
    run_adapter(&["seek", &arg], Duration::from_millis(1500)).is_some()
}
