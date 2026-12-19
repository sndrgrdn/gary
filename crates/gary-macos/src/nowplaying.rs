#![allow(unsafe_code)]

//! NowPlaying adapter using Gary's bundled `mediaremote-adapter.pl` (off-thread, process-group
//! isolated, bounded timeout, and 2s read cache).

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use gary_types::{MediaCommand, NowPlayingSnapshot};

const CACHE_TTL: Duration = Duration::from_secs(2);

static ADAPTER_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

struct CacheState {
    entry: Option<(Instant, NowPlayingSnapshot)>,
    refresh_queued: bool,
    generation: u64,
}

impl CacheState {
    const fn new() -> Self {
        Self {
            entry: None,
            refresh_queued: false,
            generation: 0,
        }
    }
}

static CACHE: Mutex<CacheState> = Mutex::new(CacheState::new());

enum Request {
    Refresh {
        generation: u64,
    },
    Send {
        code: &'static str,
        reply: SyncSender<bool>,
    },
    Seek {
        microseconds: String,
        reply: SyncSender<bool>,
    },
}

static WORKER: OnceLock<Option<Sender<Request>>> = OnceLock::new();

fn lock_cache() -> MutexGuard<'static, CacheState> {
    match CACHE.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn worker_sender() -> Option<&'static Sender<Request>> {
    WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Request>();
            std::thread::Builder::new()
                .name("gary-nowplaying".to_owned())
                .spawn(move || worker_loop(rx))
                .ok()
                .map(|_| tx)
        })
        .as_ref()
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

fn fetch_snapshot() -> NowPlayingSnapshot {
    run_adapter(&["get"], Duration::from_millis(1500))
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
        .unwrap_or_default()
}

#[expect(
    clippy::disallowed_methods,
    reason = "NowPlaying worker stamps cache completion time on a monotonic clock"
)]
fn worker_loop(rx: mpsc::Receiver<Request>) {
    while let Ok(request) = rx.recv() {
        match request {
            Request::Refresh { generation } => {
                let wanted = lock_cache().generation == generation;
                if wanted {
                    let snapshot = fetch_snapshot();
                    let mut state = lock_cache();
                    if state.generation == generation {
                        state.entry = Some((Instant::now(), snapshot));
                    }
                    state.refresh_queued = false;
                } else {
                    lock_cache().refresh_queued = false;
                }
            }
            Request::Send { code, reply } => {
                let ok = run_adapter(&["send", code], Duration::from_millis(1500)).is_some();
                if reply.send(ok).is_err() {}
            }
            Request::Seek {
                microseconds,
                reply,
            } => {
                let ok =
                    run_adapter(&["seek", &microseconds], Duration::from_millis(1500)).is_some();
                if reply.send(ok).is_err() {}
            }
        }
    }
}

fn invalidate_locked(state: &mut CacheState) {
    state.entry = None;
    state.generation = state.generation.wrapping_add(1);
}

/// Returns the cached NowPlaying metadata immediately and refreshes asynchronously when stale.
#[must_use]
#[expect(
    clippy::disallowed_methods,
    reason = "NowPlaying snapshot cache checks monotonic TTL on the calling thread"
)]
pub fn now_playing_snapshot() -> NowPlayingSnapshot {
    let (cached, trigger) = {
        let mut state = lock_cache();
        let now = Instant::now();
        let fresh = state
            .entry
            .as_ref()
            .is_some_and(|(at, _)| now.duration_since(*at) < CACHE_TTL);
        let cached = state
            .entry
            .as_ref()
            .map(|(_, snapshot)| snapshot.clone())
            .unwrap_or_default();
        let trigger = if !fresh && !state.refresh_queued {
            state.refresh_queued = true;
            Some(state.generation)
        } else {
            None
        };
        (cached, trigger)
    };
    if let Some(generation) = trigger {
        let queued =
            worker_sender().is_some_and(|tx| tx.send(Request::Refresh { generation }).is_ok());
        if !queued {
            lock_cache().refresh_queued = false;
        }
    }
    cached
}

/// Sends a media playback command via `mediaremote-adapter.pl send <code>`.
pub fn send_media_command(cmd: MediaCommand) -> bool {
    let code = match cmd {
        MediaCommand::Play => "0",
        MediaCommand::Pause => "1",
        MediaCommand::Toggle => "2",
        MediaCommand::Next => "4",
        MediaCommand::Previous => "5",
    };
    invalidate_locked(&mut lock_cache());
    let Some(tx) = worker_sender() else {
        return false;
    };
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    if tx
        .send(Request::Send {
            code,
            reply: reply_tx,
        })
        .is_err()
    {
        return false;
    }
    reply_rx.recv().unwrap_or(false)
}

/// Seeks active media to `seconds` via `mediaremote-adapter.pl seek <microseconds>`.
pub fn seek_media(seconds: f64) -> bool {
    if !seconds.is_finite() || seconds < 0.0 {
        return false;
    }
    let us = (seconds * 1_000_000.0).round() as i64;
    let microseconds = us.to_string();
    invalidate_locked(&mut lock_cache());
    let Some(tx) = worker_sender() else {
        return false;
    };
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    if tx
        .send(Request::Seek {
            microseconds,
            reply: reply_tx,
        })
        .is_err()
    {
        return false;
    }
    reply_rx.recv().unwrap_or(false)
}
