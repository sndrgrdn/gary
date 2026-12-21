use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use gary_socket::{Server, ServerConfig, SocketError, request_line};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World, parallel_round};

static NEXT_SOCK: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum SocketAction {
    Echo { tag: u32 },
    SlowChunkedEcho { tag: u32 },
    StalledHalfLine,
    OversizedLine,
    EmptyClose,
    DuplicateExclusiveStart,
}

pub struct SocketApp {
    _server: Server,
    stalled: Mutex<Vec<UnixStream>>,
    sock_path: PathBuf,
    dir: PathBuf,
}

impl SocketApp {
    fn open() -> Result<Self, Failure> {
        let id = NEXT_SOCK.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("gary-tear-sock-{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).map_err(|e| Failure::assert("mkdir", e.to_string()))?;
        let sock_path = dir.join("gary.sock");
        let mut cfg = ServerConfig::new(sock_path.clone());
        cfg.max_line_bytes = 512;
        cfg.receive_timeout = Duration::from_millis(120);
        cfg.send_timeout = Duration::from_millis(200);
        let server = Server::start_exclusive(cfg, |line: &str| format!("echo:{line}"))
            .map_err(|e| Failure::assert("server-start", e.to_string()))?;
        Ok(Self {
            _server: server,
            stalled: Mutex::new(Vec::new()),
            sock_path,
            dir,
        })
    }

    fn run_action(&self, action: SocketAction) -> Result<Value, Failure> {
        match action {
            SocketAction::Echo { tag } => {
                let payload = format!("msg-{tag}");
                let reply =
                    request_line(&self.sock_path, &payload, 512, Duration::from_millis(500))
                        .map_err(|e| Failure::assert("echo-failed", format!("tag {tag}: {e}")))?;
                let expected = format!("echo:{payload}");
                if reply != expected {
                    return Err(Failure::mismatch("echo-crosstalk", expected, reply));
                }
                Ok(json!({ "ok": true, "tag": tag }))
            }
            SocketAction::SlowChunkedEcho { tag } => {
                let mut stream = UnixStream::connect(&self.sock_path)
                    .map_err(|e| Failure::assert("slow-connect", e.to_string()))?;
                drop(stream.set_read_timeout(Some(Duration::from_millis(500))));
                let part1 = format!("slow-{tag}-");
                let part2 = "end\n";
                stream
                    .write_all(part1.as_bytes())
                    .and_then(|()| stream.flush())
                    .map_err(|e| Failure::assert("slow-w1", e.to_string()))?;
                stream
                    .write_all(part2.as_bytes())
                    .map_err(|e| Failure::assert("slow-w2", e.to_string()))?;
                drop(stream.shutdown(std::net::Shutdown::Write));
                let mut buf = String::new();
                stream
                    .read_to_string(&mut buf)
                    .map_err(|e| Failure::assert("slow-read", e.to_string()))?;
                let expected = format!("echo:slow-{tag}-end");
                if buf.trim_end_matches('\n') != expected {
                    return Err(Failure::mismatch("slow-echo-mismatch", expected, buf));
                }
                Ok(json!({ "ok": true, "tag": tag }))
            }
            SocketAction::StalledHalfLine => {
                if let Ok(mut stream) = UnixStream::connect(&self.sock_path) {
                    drop(stream.write_all(b"partial-no-newline"));
                    let mut guard = self.stalled.lock().unwrap_or_else(PoisonError::into_inner);
                    if guard.len() >= 16 {
                        guard.remove(0);
                    }
                    guard.push(stream);
                }
                Ok(json!({ "stalled": true }))
            }
            SocketAction::OversizedLine => {
                let mut stream = UnixStream::connect(&self.sock_path)
                    .map_err(|e| Failure::assert("oversized-connect", e.to_string()))?;
                // OS-level SO_RCVTIMEO guard only; a timeout must fail below instead of passing.
                drop(stream.set_read_timeout(Some(Duration::from_millis(500))));
                let big = vec![b'x'; 700];
                let write_res = stream
                    .write_all(&big)
                    .and_then(|()| stream.write_all(b"\n"));
                let rejected_on_write = match &write_res {
                    Ok(()) => false,
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::BrokenPipe
                                | std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::ConnectionAborted
                        ) =>
                    {
                        true
                    }
                    Err(err) => {
                        return Err(Failure::assert(
                            "oversized-line-write-err",
                            format!("unexpected write error on oversized line: {err}"),
                        ));
                    }
                };
                drop(stream.shutdown(std::net::Shutdown::Write));
                let mut buf = String::new();
                let read_res = stream.read_to_string(&mut buf);
                if buf.starts_with("echo:") {
                    return Err(Failure::assert(
                        "oversized-line-echoed",
                        format!(
                            "server echoed oversized line ({} bytes) despite max_line_bytes=512",
                            buf.len()
                        ),
                    ));
                }
                let closed_or_rejected = match read_res {
                    Ok(_) => buf.is_empty() || rejected_on_write,
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        return Err(Failure::assert(
                            "oversized-line-timed-out",
                            "server stalled instead of closing/rejecting oversized line",
                        ));
                    }
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::BrokenPipe
                                | std::io::ErrorKind::UnexpectedEof
                        ) =>
                    {
                        true
                    }
                    Err(err) => {
                        return Err(Failure::assert(
                            "oversized-line-unexpected-io-err",
                            format!("unexpected read error on oversized line: {err}"),
                        ));
                    }
                };
                if !closed_or_rejected {
                    return Err(Failure::assert(
                        "oversized-line-unexpected-reply",
                        format!("expected close or error on oversized line, got {buf:?}"),
                    ));
                }
                Ok(json!({ "oversized": true, "rejected": true }))
            }
            SocketAction::EmptyClose => {
                drop(UnixStream::connect(&self.sock_path));
                Ok(json!({ "empty": true }))
            }
            SocketAction::DuplicateExclusiveStart => {
                let res = Server::start_exclusive(
                    ServerConfig::new(self.sock_path.clone()),
                    |l: &str| l.to_owned(),
                );
                match res {
                    Err(SocketError::AlreadyRunning(_)) => Ok(json!({ "rejected": true })),
                    Ok(_) => Err(Failure::assert(
                        "duplicate-start-succeeded",
                        "second start_exclusive stole the live socket",
                    )),
                    Err(other) => Err(Failure::assert(
                        "duplicate-start-wrong-err",
                        format!("expected AlreadyRunning, got {other}"),
                    )),
                }
            }
        }
    }
}

impl Drop for SocketApp {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.dir));
    }
}

struct SocketHost;

impl Host for SocketHost {
    type App = SocketApp;
    type Action = SocketAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<SocketApp, Failure> {
        SocketApp::open()
    }

    fn act(
        &self,
        app: &mut SocketApp,
        action: SocketAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.run_action(action)
    }

    fn round(
        &self,
        app: &mut SocketApp,
        actions: Vec<SocketAction>,
        _ctx: &HostCtx,
    ) -> Result<Vec<Value>, Failure> {
        parallel_round(app, actions, |app, action| app.run_action(action))
    }

    fn observe(&self, app: &SocketApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({ "socket_exists": app.sock_path.exists() }))
    }
}

pub struct SocketRaceTest;

impl Test for SocketRaceTest {
    type State = ();
    type Action = SocketAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "socket-race".to_owned(),
            description: Some(
                "Concurrent gary-socket multiplexed poll server: cross-talk, HOL blocking, oversized lines, flock"
                    .to_owned(),
            ),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec!["sock".to_owned()],
            concurrency: Some(3),
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("sock", SocketHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<SocketAction>> {
        vec![
            Choice::exact(SocketAction::Echo { tag: 1 }).weight(3),
            Choice::exact(SocketAction::Echo { tag: 2 }).weight(3),
            Choice::exact(SocketAction::SlowChunkedEcho { tag: 3 }).weight(2),
            Choice::exact(SocketAction::StalledHalfLine).weight(2),
            Choice::exact(SocketAction::OversizedLine),
            Choice::exact(SocketAction::EmptyClose),
            Choice::exact(SocketAction::DuplicateExclusiveStart),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: SocketAction) -> Result<(), Failure> {
        w.send("sock", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<SocketApp>("sock");
        // After any concurrent chaos round, a fresh ping MUST succeed cleanly.
        let reply = request_line(&app.sock_path, "health", 512, Duration::from_millis(500))
            .map_err(|e| Failure::assert("server-unhealthy", e.to_string()))?;
        if reply != "echo:health" {
            return Err(Failure::mismatch("health-mismatch", "echo:health", reply));
        }
        Ok(())
    }
}
