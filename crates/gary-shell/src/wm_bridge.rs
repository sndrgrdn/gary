//! Direct Unix-socket bridge between `gary-shell` and `$TMPDIR/carapace.sock`.

use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gary_types::{WmSnapshot, WorkspaceInfo};
use serde::Deserialize;

use crate::driver::{WakeSlot, fire_wake};

const INITIAL_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(4);
const IO_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(tag = "_event")]
enum WmEvent {
    #[serde(rename = "workspaces")]
    Workspaces { workspaces: Vec<WorkspaceInfo> },
}

pub(crate) fn parse_workspaces_line(raw: &str) -> Option<WmSnapshot> {
    let WmEvent::Workspaces { mut workspaces } = serde_json::from_str(raw).ok()?;
    workspaces.retain(|w| !w.id.is_empty());
    Some(WmSnapshot {
        running: true,
        workspaces,
    })
}

pub(crate) fn switch_workspace(socket_path: &Path, workspace: &str) -> Result<(), String> {
    if workspace.is_empty() || workspace.contains(['\r', '\n']) {
        return Err("invalid workspace identifier".to_owned());
    }
    let mut stream = UnixStream::connect(socket_path)
        .map_err(|e| format!("connect {}: {e}", socket_path.display()))?;
    drop(stream.set_write_timeout(Some(IO_TIMEOUT)));
    writeln!(stream, "workspace {workspace}")
        .and_then(|()| stream.flush())
        .and_then(|()| stream.shutdown(Shutdown::Write))
        .map_err(|e| format!("send workspace command: {e}"))
}

pub(crate) struct WmBridge {
    latest: Arc<Mutex<Option<WmSnapshot>>>,
    stream: Arc<Mutex<Option<UnixStream>>>,
    stop_tx: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl WmBridge {
    pub(crate) fn start(socket_path: PathBuf, wake: WakeSlot) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let stream = Arc::new(Mutex::new(None));
        let (stop_tx, stop_rx) = mpsc::channel();
        let (l, s) = (Arc::clone(&latest), Arc::clone(&stream));
        let thread = thread::Builder::new()
            .name("gary-wm-bridge".to_owned())
            .spawn(move || run_loop(socket_path, l, s, stop_rx, wake))
            .ok();
        Self {
            latest,
            stream,
            stop_tx: Some(stop_tx),
            thread,
        }
    }

    pub(crate) fn drain(&self) -> Option<WmSnapshot> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl Drop for WmBridge {
    fn drop(&mut self) {
        drop(self.stop_tx.take());
        let stream = {
            let mut guard = self.stream.lock().unwrap_or_else(PoisonError::into_inner);
            guard.take()
        };
        if let Some(stream) = stream {
            drop(stream.shutdown(Shutdown::Both));
        }
        if let Some(handle) = self.thread.take() {
            drop(handle.join());
        }
    }
}

fn run_loop(
    socket_path: PathBuf,
    latest: Arc<Mutex<Option<WmSnapshot>>>,
    active_stream: Arc<Mutex<Option<UnixStream>>>,
    stop_rx: mpsc::Receiver<()>,
    wake: WakeSlot,
) {
    let mut backoff = INITIAL_BACKOFF;
    let mut last: Option<WmSnapshot> = None;
    let mut emit = |next: WmSnapshot| {
        if last.as_ref() != Some(&next) {
            last = Some(next.clone());
            let prev = {
                let mut guard = latest.lock().unwrap_or_else(PoisonError::into_inner);
                guard.replace(next)
            };
            drop(prev);
            fire_wake(&wake);
        }
    };

    loop {
        let mut saw = false;
        if let Ok(mut stream) = UnixStream::connect(&socket_path) {
            let cloned = stream.try_clone().ok();
            let prev_stream = {
                let mut guard = active_stream.lock().unwrap_or_else(PoisonError::into_inner);
                std::mem::replace(&mut *guard, cloned)
            };
            drop(prev_stream);
            drop(stream.set_write_timeout(Some(IO_TIMEOUT)));
            let ok = stream
                .write_all(b"subscribe workspaces\n")
                .and_then(|()| stream.flush())
                .and_then(|()| stream.shutdown(Shutdown::Write))
                .is_ok();
            if ok {
                let mut lines = BufReader::new(stream).lines();
                if matches!(lines.next(), Some(Ok(first)) if first.trim() == "ok") {
                    for line in lines {
                        let Ok(line) = line else { break };
                        if let Some(snap) = parse_workspaces_line(&line) {
                            saw = true;
                            emit(snap);
                        }
                    }
                }
            }
            let prev_stream = {
                let mut guard = active_stream.lock().unwrap_or_else(PoisonError::into_inner);
                guard.take()
            };
            drop(prev_stream);
        }
        emit(WmSnapshot::default());
        if !matches!(
            stop_rx.recv_timeout(backoff),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
        backoff = if saw {
            INITIAL_BACKOFF
        } else {
            backoff.saturating_mul(2).min(MAX_BACKOFF)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn parse_workspaces_line_roundtrips_and_switch_rejects_control_chars() {
        let ws = gens::tuple((
            gens::constant_from(["", "1", "2", "3", "web"]),
            gens::bool(),
            gens::bool(),
            gens::bool(),
        ))
        .map(|(id, focused, visible, occupied)| WorkspaceInfo {
            id: id.to_owned(),
            focused,
            visible,
            occupied,
            monitor: "1".to_owned(),
        });
        #[derive(serde::Serialize)]
        struct WireWorkspaces<'a> {
            #[serde(rename = "_event")]
            event: &'static str,
            workspaces: &'a [WorkspaceInfo],
        }
        property(gens::vec(ws, 0..=6), |_cx, list| {
            let line = serde_json::to_string(&WireWorkspaces {
                event: "workspaces",
                workspaces: &list,
            })
            .expect("serialize workspaces event");
            let parsed = parse_workspaces_line(&line).expect("valid workspaces event");
            let expected: Vec<WorkspaceInfo> =
                list.into_iter().filter(|w| !w.id.is_empty()).collect();
            prop_assert!(parsed.running);
            prop_assert_eq!(parsed.workspaces, expected);
        })
        .check();

        assert_eq!(parse_workspaces_line(r#"{"_event":"focus-changed"}"#), None);
        assert_eq!(parse_workspaces_line("{not json"), None);
        let sock = Path::new("/tmp/unused.sock");
        assert!(switch_workspace(sock, "").is_err());
        assert!(switch_workspace(sock, "1\nquit").is_err());
        assert!(switch_workspace(sock, "1\rquit").is_err());
    }
}
