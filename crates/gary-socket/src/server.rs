//! Single-thread `poll`-driven NDJSON Unix socket server with bounded client count and `0o600` mode.

use std::fs;
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gary_protocol::MAX_MESSAGE_BYTES;
use rustix::event::{PollFd, PollFlags, poll};

use crate::SocketError;
use crate::io::{Stopped, read_line, send_some, write_all};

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

/// Running Unix domain socket server; stops and unlinks its socket on drop.
pub struct Server {
    path: PathBuf,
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
        if exclusive && UnixStream::connect(&path).is_ok() {
            return Err(SocketError::AlreadyRunning(path));
        }
        let _ignored = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(SocketError::Io)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(SocketError::Io)?;
        listener.set_nonblocking(true).map_err(SocketError::Io)?;

        let (waker, wake) = UnixStream::pair().map_err(SocketError::Io)?;
        wake.set_nonblocking(true).map_err(SocketError::Io)?;

        let handle = thread::Builder::new()
            .name("gary.socket".to_owned())
            .spawn(move || {
                loop {
                    let mut fds = [
                        PollFd::new(&listener, PollFlags::IN),
                        PollFd::new(&wake, PollFlags::IN),
                    ];
                    match poll(&mut fds, None) {
                        Ok(_) if !fds[1].revents().is_empty() => break,
                        Ok(_) if !fds[0].revents().is_empty() => loop {
                            match listener.accept() {
                                Ok((stream, _)) => {
                                    let _ignored = stream.set_nonblocking(true);
                                    match read_line(
                                        &stream,
                                        cfg.max_line_bytes,
                                        Some(cfg.receive_timeout),
                                        Some(&wake),
                                    ) {
                                        Ok(Ok(line)) => {
                                            let mut reply = handler.handle(&line);
                                            if !reply.ends_with('\n') {
                                                reply.push('\n');
                                            }
                                            if write_all(
                                                &stream,
                                                reply.as_bytes(),
                                                Some(cfg.send_timeout),
                                                Some(&wake),
                                            )
                                            .is_err()
                                            {
                                                return;
                                            }
                                        }
                                        Ok(Err(_)) => {}
                                        Err(Stopped) => return,
                                    }
                                    let _ignored = stream.shutdown(Shutdown::Both);
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                                Err(_) => break,
                            }
                        },
                        Ok(_) => {}
                        Err(rustix::io::Errno::INTR) => {}
                        Err(_) => break,
                    }
                }
            })
            .map_err(SocketError::Io)?;

        Ok(Self {
            path,
            thread: Some((waker, handle)),
        })
    }

    /// Stops the server thread and removes the socket path.
    pub fn stop(&mut self) {
        if let Some((waker, handle)) = self.thread.take() {
            let _ignored = send_some(&waker, b"!");
            let _ignored = handle.join();
            let _ignored = fs::remove_file(&self.path);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}
