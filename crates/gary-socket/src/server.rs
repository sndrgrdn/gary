//! Multiplexed non-blocking `poll`-driven NDJSON Unix socket server with `flock` exclusive startup,
//! bounded concurrent clients (zero head-of-line blocking), and `0o600` permissions.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gary_protocol::{LineBuffer, MAX_MESSAGE_BYTES};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::{FlockOperation, flock};

use crate::SocketError;
use crate::io::send_some;

const MAX_CONCURRENT_CLIENTS: usize = 64;

/// Synchronous line handler invoked by [`Server`] for each incoming NDJSON line.
pub trait Handler: Send + 'static {
    fn handle(&mut self, line: &str) -> String;
}

impl<F: FnMut(&str) -> String + Send + 'static> Handler for F {
    fn handle(&mut self, line: &str) -> String {
        self(line)
    }
}

/// Configuration for [`Server`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    pub path: PathBuf,
    pub max_line_bytes: usize,
    pub receive_timeout: Duration,
    pub send_timeout: Duration,
}

impl ServerConfig {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            max_line_bytes: MAX_MESSAGE_BYTES,
            receive_timeout: Duration::from_secs(5),
            send_timeout: Duration::from_secs(5),
        }
    }
}

enum ClientPhase {
    Reading { buf: LineBuffer },
    Writing { reply: Vec<u8>, written: usize },
}

struct ClientConn {
    stream: UnixStream,
    phase: ClientPhase,
    deadline: Instant,
}

/// Running Unix domain socket server; stops and unlinks its socket on drop.
pub struct Server {
    path: PathBuf,
    lock_path: Option<PathBuf>,
    _lock_file: Option<File>,
    thread: Option<(UnixStream, JoinHandle<()>)>,
}

impl Server {
    /// Binds `cfg.path` (replacing any stale socket file) and starts serving requests.
    pub fn start(cfg: ServerConfig, handler: impl Handler) -> Result<Self, SocketError> {
        Self::launch(cfg, false, handler)
    }

    /// Starts only if no live server currently accepts connections at `cfg.path`.
    pub fn start_exclusive(cfg: ServerConfig, handler: impl Handler) -> Result<Self, SocketError> {
        Self::launch(cfg, true, handler)
    }

    fn launch(
        cfg: ServerConfig,
        exclusive: bool,
        mut handler: impl Handler,
    ) -> Result<Self, SocketError> {
        let path = cfg.path.clone();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(SocketError::Io)?;
        }

        // Atomic exclusive startup lock eliminates the connect -> remove_file -> bind TOCTOU race.
        let (lock_path, lock_file) = if exclusive {
            let lp = PathBuf::from(format!("{}.lock", path.display()));
            let f = OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .truncate(false)
                .open(&lp)
                .map_err(SocketError::Io)?;
            if flock(&f, FlockOperation::NonBlockingLockExclusive).is_err() {
                return Err(SocketError::AlreadyRunning(path));
            }
            if UnixStream::connect(&path).is_ok() {
                return Err(SocketError::AlreadyRunning(path));
            }
            (Some(lp), Some(f))
        } else {
            (None, None)
        };

        drop(fs::remove_file(&path));
        let listener = UnixListener::bind(&path).map_err(SocketError::Io)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(SocketError::Io)?;
        listener.set_nonblocking(true).map_err(SocketError::Io)?;

        let (waker, wake) = UnixStream::pair().map_err(SocketError::Io)?;
        wake.set_nonblocking(true).map_err(SocketError::Io)?;

        let handle = thread::Builder::new()
            .name("gary.socket".to_owned())
            .spawn(move || {
                let mut clients: Vec<ClientConn> = Vec::new();
                let mut scratch = [0u8; 4096];

                loop {
                    let poll_timeout = next_poll_timeout(&clients);
                    let mut fds = Vec::with_capacity(2 + clients.len());
                    fds.push(PollFd::new(&listener, PollFlags::IN));
                    fds.push(PollFd::new(&wake, PollFlags::IN));
                    for c in &clients {
                        let flags = match c.phase {
                            ClientPhase::Reading { .. } => PollFlags::IN,
                            ClientPhase::Writing { .. } => PollFlags::OUT,
                        };
                        fds.push(PollFd::new(&c.stream, flags));
                    }

                    let ts = poll_timeout.map(|d| rustix::event::Timespec {
                        tv_sec: d.as_secs().min(i64::MAX as u64) as i64,
                        tv_nsec: i64::from(d.subsec_nanos()),
                    });
                    match poll(&mut fds, ts.as_ref()) {
                        Ok(_) => {}
                        Err(rustix::io::Errno::INTR) => continue,
                        Err(_) => break,
                    }

                    if !fds[1].revents().is_empty() {
                        break;
                    }

                    let listen_ready = !fds[0].revents().is_empty();
                    let mut client_revents: Vec<PollFlags> =
                        fds.iter().skip(2).map(PollFd::revents).collect();

                    #[expect(
                        clippy::disallowed_methods,
                        reason = "socket server enforces per-client I/O timeouts against monotonic clock"
                    )]
                    let now = Instant::now();

                    let mut idx = 0usize;
                    while idx < clients.len() {
                        let rev = client_revents.get(idx).copied().unwrap_or(PollFlags::empty());
                        let expired = now >= clients[idx].deadline;
                        let mut remove = false;

                        if expired {
                            remove = true;
                        } else if !rev.is_empty() {
                            let conn = &mut clients[idx];
                            match &mut conn.phase {
                                ClientPhase::Reading { buf } => {
                                    let mut got_line: Option<String> = None;
                                    let mut closed = false;
                                    loop {
                                        match conn.stream.read(&mut scratch) {
                                            Ok(0) => {
                                                if let Some(Ok(line)) = buf.finish() {
                                                    got_line = Some(line);
                                                }
                                                closed = true;
                                                break;
                                            }
                                            Ok(n) => {
                                                let lines = buf.push(&scratch[..n]);
                                                if let Some(first) = lines.into_iter().next() {
                                                    match first {
                                                        Ok(line) => got_line = Some(line),
                                                        Err(_) => closed = true,
                                                    }
                                                    break;
                                                }
                                            }
                                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                                break;
                                            }
                                            Err(_) => {
                                                closed = true;
                                                break;
                                            }
                                        }
                                    }
                                    if let Some(line) = got_line {
                                        let mut reply = handler.handle(&line);
                                        if !reply.ends_with('\n') {
                                            reply.push('\n');
                                        }
                                        conn.phase = ClientPhase::Writing {
                                            reply: reply.into_bytes(),
                                            written: 0,
                                        };
                                        conn.deadline = now + cfg.send_timeout;
                                        if flush_write(conn) {
                                            remove = true;
                                        }
                                    } else if closed {
                                        remove = true;
                                    }
                                }
                                ClientPhase::Writing { .. } => {
                                    if flush_write(conn) {
                                        remove = true;
                                    }
                                }
                            }
                        }

                        if remove {
                            let dead = clients.swap_remove(idx);
                            if idx < client_revents.len() {
                                client_revents.swap_remove(idx);
                            }
                            drop(dead.stream.shutdown(Shutdown::Both));
                        } else {
                            idx += 1;
                        }
                    }

                    if listen_ready {
                        while clients.len() < MAX_CONCURRENT_CLIENTS {
                            match listener.accept() {
                                Ok((stream, _)) => {
                                    if stream.set_nonblocking(true).is_ok() {
                                        clients.push(ClientConn {
                                            stream,
                                            phase: ClientPhase::Reading {
                                                buf: LineBuffer::new(cfg.max_line_bytes),
                                            },
                                            deadline: now + cfg.receive_timeout,
                                        });
                                    }
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                                Err(_) => break,
                            }
                        }
                    }
                }
            })
            .map_err(SocketError::Io)?;

        Ok(Self {
            path,
            lock_path,
            _lock_file: lock_file,
            thread: Some((waker, handle)),
        })
    }

    /// Stops the server thread and removes the socket path.
    pub fn stop(&mut self) {
        if let Some((waker, handle)) = self.thread.take() {
            let _ignored = send_some(&waker, b"!");
            drop(handle.join());
            drop(fs::remove_file(&self.path));
            if let Some(ref lp) = self.lock_path {
                drop(fs::remove_file(lp));
            }
        }
    }
}

fn flush_write(conn: &mut ClientConn) -> bool {
    let ClientPhase::Writing { reply, written } = &mut conn.phase else {
        return false;
    };
    while *written < reply.len() {
        match conn.stream.write(&reply[*written..]) {
            Ok(0) => return true,
            Ok(n) => *written += n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return false,
            Err(_) => return true,
        }
    }
    true
}

fn next_poll_timeout(clients: &[ClientConn]) -> Option<Duration> {
    let earliest = clients.iter().map(|c| c.deadline).min()?;
    #[expect(
        clippy::disallowed_methods,
        reason = "computes remaining poll timeout until earliest client deadline"
    )]
    let now = Instant::now();
    Some(earliest.saturating_duration_since(now))
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}
