#![allow(unsafe_code)]

//! NowPlaying adapter using Gary's bundled `mediaremote-adapter.pl` (`stream --no-diff`) in a
//! dedicated background thread for sub-100ms play/pause/track/artwork updates, plus bounded
//! command/seek subprocess helpers.

use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use gary_types::{MediaCommand, NowPlayingSnapshot};

static ADAPTER_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
static FRAMEWORK_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
static LATEST: Mutex<NowPlayingSnapshot> = Mutex::new(NowPlayingSnapshot {
    title: None,
    artist: None,
    album: None,
    is_playing: false,
    duration: None,
    elapsed: None,
    artwork: None,
});

enum CommandRequest {
    Send {
        code: &'static str,
        reply: SyncSender<bool>,
    },
    Seek {
        microseconds: String,
        reply: SyncSender<bool>,
    },
}

static STREAM_STARTED: OnceLock<()> = OnceLock::new();
static CMD_WORKER: OnceLock<Option<Sender<CommandRequest>>> = OnceLock::new();

fn lock_latest() -> MutexGuard<'static, NowPlayingSnapshot> {
    match LATEST.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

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

fn adapter_framework() -> Option<&'static PathBuf> {
    FRAMEWORK_PATH
        .get_or_init(|| {
            let mut candidates = Vec::new();
            if let Ok(exe) = std::env::current_exe()
                && let Some(macos_dir) = exe.parent()
                && let Some(contents_dir) = macos_dir.parent()
            {
                candidates.push(
                    contents_dir
                        .join("Frameworks")
                        .join("MediaRemoteAdapter.framework"),
                );
            }
            candidates.into_iter().find(|p| p.is_dir())
        })
        .as_ref()
}

fn parse_snapshot(raw: &str) -> Option<NowPlayingSnapshot> {
    let v = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    let payload = v.get("payload").unwrap_or(&v);
    if payload.is_null() {
        return Some(NowPlayingSnapshot::default());
    }
    let artwork = payload
        .get("artworkData")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|data| {
            let mime = payload
                .get("artworkMimeType")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("image/jpeg");
            format!("data:{mime};base64,{data}")
        });
    Some(NowPlayingSnapshot {
        title: payload
            .get("title")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        artist: payload
            .get("artist")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        album: payload
            .get("album")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        is_playing: payload
            .get("playing")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        duration: payload
            .get("duration")
            .and_then(serde_json::Value::as_f64)
            .filter(|d| d.is_finite() && *d >= 0.0),
        elapsed: payload
            .get("elapsedTime")
            .and_then(serde_json::Value::as_f64)
            .filter(|d| d.is_finite() && *d >= 0.0),
        artwork,
    })
}

fn ensure_stream_started() {
    STREAM_STARTED.get_or_init(|| {
        drop(
            std::thread::Builder::new()
                .name("gary-nowplaying-stream".to_owned())
                .spawn(stream_loop),
        );
    });
}

fn stream_loop() {
    loop {
        let (Some(script), Some(framework)) = (adapter_script(), adapter_framework()) else {
            return;
        };
        let mut cmd = Command::new("/usr/bin/perl");
        cmd.arg(script)
            .arg(framework)
            .args(["stream", "--no-diff"])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Ok(mut child) = cmd.spawn() {
            if let Some(stdout) = child.stdout.take() {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    let Ok(text) = line else { break };
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Some(snap) = parse_snapshot(trimmed) {
                        *lock_latest() = snap;
                    }
                }
            }
            let pgid = child.id() as libc::pid_t;
            // SAFETY: `child` was spawned in its own process group (`process_group(0)`).
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
            drop(child.kill());
            drop(child.wait());
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "macOS stream worker waits briefly before reconnecting after EOF"
        )]
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn run_adapter(args: &[&str], timeout: Duration) -> Option<String> {
    let script = adapter_script()?;
    let framework = adapter_framework()?;
    let mut cmd = Command::new("/usr/bin/perl");
    cmd.arg(script)
        .arg(framework)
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
                    let pgid = child.id() as libc::pid_t;
                    // SAFETY: `child` was spawned in its own process group (`process_group(0)`).
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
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

fn cmd_worker_sender() -> Option<&'static Sender<CommandRequest>> {
    CMD_WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<CommandRequest>();
            std::thread::Builder::new()
                .name("gary-nowplaying-cmd".to_owned())
                .spawn(move || {
                    while let Ok(request) = rx.recv() {
                        match request {
                            CommandRequest::Send { code, reply } => {
                                let ok = run_adapter(&["send", code], Duration::from_millis(1500))
                                    .is_some();
                                if reply.send(ok).is_err() {}
                            }
                            CommandRequest::Seek {
                                microseconds,
                                reply,
                            } => {
                                let ok = run_adapter(
                                    &["seek", &microseconds],
                                    Duration::from_millis(1500),
                                )
                                .is_some();
                                if reply.send(ok).is_err() {}
                            }
                        }
                    }
                })
                .ok()
                .map(|_| tx)
        })
        .as_ref()
}

/// Returns the latest live Now Playing snapshot from the streaming MediaRemote adapter.
#[must_use]
pub fn now_playing_snapshot() -> NowPlayingSnapshot {
    ensure_stream_started();
    lock_latest().clone()
}

/// Sends a media playback command via `mediaremote-adapter.pl send <code>`.
#[must_use]
pub fn send_media_command(cmd: MediaCommand) -> bool {
    let code = match cmd {
        MediaCommand::Play => "0",
        MediaCommand::Pause => "1",
        MediaCommand::Toggle => "2",
        MediaCommand::Next => "4",
        MediaCommand::Previous => "5",
    };
    let Some(tx) = cmd_worker_sender() else {
        return false;
    };
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    if tx
        .send(CommandRequest::Send {
            code,
            reply: reply_tx,
        })
        .is_err()
    {
        return false;
    }
    reply_rx
        .recv_timeout(Duration::from_millis(2000))
        .unwrap_or(false)
}

/// Seeks active media to `seconds` via `mediaremote-adapter.pl seek <microseconds>`.
#[must_use]
pub fn seek_media(seconds: f64) -> bool {
    if !seconds.is_finite() || seconds < 0.0 {
        return false;
    }
    let micros = (seconds * 1_000_000.0).round() as u64;
    let Some(tx) = cmd_worker_sender() else {
        return false;
    };
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    if tx
        .send(CommandRequest::Seek {
            microseconds: micros.to_string(),
            reply: reply_tx,
        })
        .is_err()
    {
        return false;
    }
    reply_rx
        .recv_timeout(Duration::from_millis(2000))
        .unwrap_or(false)
}
