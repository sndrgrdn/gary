//! Direct Unix-socket bridge between `gary-shell` and `$TMPDIR/gary-wm.sock`.
//!
//! Holds one persistent `subscribe workspaces` stream on a dedicated thread with bounded
//! exponential reconnect backoff and zero idle polling. Workspace switch commands open a short
//! half-closed request socket directly, matching `gary-wm`'s raw socket protocol.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gary_types::{WmSnapshot, WorkspaceInfo};

use crate::driver::{WakeSlot, fire_wake};

const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_REPLY_BYTES: usize = 4 * 1024;
const INITIAL_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(4);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const SWITCH_TIMEOUT: Duration = Duration::from_secs(1);

/// Parses one JSON event line emitted by `gary-wm subscribe workspaces`.
pub(crate) fn parse_workspaces_line(raw: &str) -> Option<WmSnapshot> {
    let ev: serde_json::Value = serde_json::from_str(raw).ok()?;
    if ev.get("_event").and_then(serde_json::Value::as_str) != Some("workspaces") {
        return None;
    }
    let items = ev.get("workspaces").and_then(serde_json::Value::as_array)?;
    let workspaces = items
        .iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(serde_json::Value::as_str)?;
            if id.is_empty() {
                return None;
            }
            Some(WorkspaceInfo {
                id: id.to_owned(),
                focused: item
                    .get("focused")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                visible: item
                    .get("visible")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                occupied: item
                    .get("occupied")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                monitor: item
                    .get("monitor")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
        .collect();
    Some(WmSnapshot {
        running: true,
        workspaces,
    })
}

/// Sends `workspace <workspace>` over `gary-wm`'s half-closed Unix socket protocol.
pub(crate) fn switch_workspace(socket_path: &Path, workspace: &str) -> Result<(), String> {
    if workspace.is_empty() || workspace.contains('\r') || workspace.contains('\n') {
        return Err("invalid workspace identifier".to_owned());
    }
    let mut stream = UnixStream::connect(socket_path)
        .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
    drop(stream.set_write_timeout(Some(SWITCH_TIMEOUT)));
    drop(stream.set_read_timeout(Some(SWITCH_TIMEOUT)));
    writeln!(stream, "workspace {workspace}").map_err(|e| format!("write command: {e}"))?;
    stream.flush().map_err(|e| format!("flush command: {e}"))?;
    stream
        .shutdown(Shutdown::Write)
        .map_err(|e| format!("shutdown write: {e}"))?;

    let mut reply = Vec::new();
    stream
        .take(MAX_REPLY_BYTES as u64)
        .read_to_end(&mut reply)
        .map_err(|e| format!("read reply: {e}"))?;
    let text = String::from_utf8_lossy(&reply);
    let mut lines = text.lines();
    match lines.next().map(str::trim) {
        Some("ok") => Ok(()),
        Some(other) => {
            let detail = lines.collect::<Vec<_>>().join(" ");
            if detail.is_empty() {
                Err(format!("gary-wm rejected command: {other}"))
            } else {
                Err(format!("gary-wm error: {detail}"))
            }
        }
        None => Err("gary-wm returned empty reply".to_owned()),
    }
}

enum LineRead {
    Line(String),
    TooLong,
    Eof,
}

fn read_bounded_line(reader: &mut impl Read, limit: usize) -> io::Result<LineRead> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = reader.read(&mut byte)?;
        if n == 0 {
            return if buf.is_empty() {
                Ok(LineRead::Eof)
            } else {
                Ok(LineRead::Line(String::from_utf8_lossy(&buf).into_owned()))
            };
        }
        if byte[0] == b'\n' {
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(LineRead::Line(String::from_utf8_lossy(&buf).into_owned()));
        }
        if buf.len() >= limit {
            loop {
                let m = reader.read(&mut byte)?;
                if m == 0 || byte[0] == b'\n' {
                    return Ok(LineRead::TooLong);
                }
            }
        }
        buf.push(byte[0]);
    }
}

struct BridgeControl {
    stop: (Mutex<bool>, Condvar),
    active_stream: Mutex<Option<UnixStream>>,
}

impl BridgeControl {
    fn is_stopped(&self) -> bool {
        *self.stop.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_backoff(&self, delay: Duration) -> bool {
        let guard = self.stop.0.lock().unwrap_or_else(PoisonError::into_inner);
        if *guard {
            return true;
        }
        let (guard, _) = self
            .stop
            .1
            .wait_timeout(guard, delay)
            .unwrap_or_else(PoisonError::into_inner);
        *guard
    }

    fn set_stream(&self, stream: Option<UnixStream>) {
        *self
            .active_stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = stream;
    }

    fn stop_and_shutdown(&self) {
        {
            let mut guard = self.stop.0.lock().unwrap_or_else(PoisonError::into_inner);
            *guard = true;
            self.stop.1.notify_all();
        }
        if let Some(stream) = self
            .active_stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            drop(stream.shutdown(Shutdown::Both));
        }
    }
}

/// Persistent background subscriber for `gary-wm.sock` workspace snapshots.
pub(crate) struct WmBridge {
    rx: mpsc::Receiver<WmSnapshot>,
    pending: Arc<AtomicBool>,
    control: Arc<BridgeControl>,
    thread: Option<JoinHandle<()>>,
}

impl WmBridge {
    /// Starts a supervised `subscribe workspaces` reader thread targeting `socket_path`.
    pub(crate) fn start(socket_path: PathBuf, wake: WakeSlot) -> Self {
        let (tx, rx) = mpsc::channel();
        let pending = Arc::new(AtomicBool::new(false));
        let control = Arc::new(BridgeControl {
            stop: (Mutex::new(false), Condvar::new()),
            active_stream: Mutex::new(None),
        });

        let pending_bg = Arc::clone(&pending);
        let control_bg = Arc::clone(&control);
        let thread = thread::Builder::new()
            .name("gary-wm-bridge".to_owned())
            .spawn(move || run_bridge_loop(socket_path, tx, pending_bg, control_bg, wake))
            .ok();

        Self {
            rx,
            pending,
            control,
            thread,
        }
    }

    /// Returns `true` when at least one new [`WmSnapshot`] is queued for draining.
    pub(crate) fn has_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }

    /// Drains queued snapshots, returning the newest one if any arrived.
    pub(crate) fn drain(&self) -> Option<WmSnapshot> {
        let mut latest = None;
        while let Ok(snap) = self.rx.try_recv() {
            latest = Some(snap);
        }
        self.pending.store(false, Ordering::Release);
        latest
    }
}

impl Drop for WmBridge {
    fn drop(&mut self) {
        self.control.stop_and_shutdown();
        if let Some(handle) = self.thread.take() {
            drop(handle.join());
        }
    }
}

fn emit_if_changed(
    last_emitted: &mut Option<WmSnapshot>,
    next: WmSnapshot,
    tx: &mpsc::Sender<WmSnapshot>,
    pending: &AtomicBool,
    wake: &WakeSlot,
) {
    if last_emitted.as_ref() == Some(&next) {
        return;
    }
    *last_emitted = Some(next.clone());
    pending.store(true, Ordering::Release);
    if tx.send(next).is_ok() {
        fire_wake(wake);
    }
}

fn run_bridge_loop(
    socket_path: PathBuf,
    tx: mpsc::Sender<WmSnapshot>,
    pending: Arc<AtomicBool>,
    control: Arc<BridgeControl>,
    wake: WakeSlot,
) {
    let mut backoff = INITIAL_BACKOFF;
    let mut last_emitted: Option<WmSnapshot> = None;

    while !control.is_stopped() {
        let mut saw_snapshot = false;
        if let Ok(mut stream) = UnixStream::connect(&socket_path) {
            if let Ok(cloned) = stream.try_clone() {
                control.set_stream(Some(cloned));
            }
            drop(stream.set_write_timeout(Some(WRITE_TIMEOUT)));
            let subscribed = stream
                .write_all(b"subscribe workspaces\n")
                .and_then(|()| stream.flush())
                .and_then(|()| stream.shutdown(Shutdown::Write))
                .is_ok();
            if subscribed
                && matches!(read_bounded_line(&mut stream, MAX_LINE_BYTES), Ok(LineRead::Line(first)) if first.trim() == "ok")
            {
                let mut reader = io::BufReader::new(stream);
                while !control.is_stopped() {
                    match read_bounded_line(&mut reader, MAX_LINE_BYTES) {
                        Ok(LineRead::Line(line)) => {
                            if let Some(snap) = parse_workspaces_line(&line) {
                                saw_snapshot = true;
                                backoff = INITIAL_BACKOFF;
                                emit_if_changed(&mut last_emitted, snap, &tx, &pending, &wake);
                            }
                        }
                        Ok(LineRead::TooLong) => continue,
                        Ok(LineRead::Eof) | Err(_) => break,
                    }
                }
            }
            control.set_stream(None);
        }

        if control.is_stopped() {
            break;
        }
        emit_if_changed(
            &mut last_emitted,
            WmSnapshot {
                running: false,
                workspaces: Vec::new(),
            },
            &tx,
            &pending,
            &wake,
        );
        if control.wait_backoff(backoff) {
            break;
        }
        backoff = if saw_snapshot {
            INITIAL_BACKOFF
        } else {
            backoff.saturating_mul(2).min(MAX_BACKOFF)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_workspaces_line_handles_valid_non_matching_and_malformed_lines() {
        let sample = r#"{"_event":"workspaces","_initial":"true","workspaces":[{"focused":false,"id":"1","monitor":"1","occupied":true,"visible":false},{"focused":true,"id":"2","monitor":"1","occupied":true,"visible":true},{"focused":false,"id":"","monitor":"1","occupied":false,"visible":false}]}"#;
        let parsed = parse_workspaces_line(sample).expect("valid workspaces event");
        assert!(parsed.running);
        assert_eq!(parsed.workspaces.len(), 2);
        assert_eq!(parsed.workspaces[0].id, "1");
        assert!(parsed.workspaces[0].occupied);
        assert!(!parsed.workspaces[0].focused);
        assert_eq!(parsed.workspaces[1].id, "2");
        assert!(parsed.workspaces[1].focused);

        assert_eq!(
            parse_workspaces_line(r#"{"_event":"focus-changed","_initial":"true"}"#),
            None
        );
        assert_eq!(parse_workspaces_line("{not json"), None);
    }

    #[test]
    fn switch_workspace_rejects_empty_and_newline_inputs() {
        let path = Path::new("/tmp/does-not-matter.sock");
        assert!(switch_workspace(path, "").is_err());
        assert!(switch_workspace(path, "2\nquit").is_err());
        assert!(switch_workspace(path, "2\rquit").is_err());
    }
}
