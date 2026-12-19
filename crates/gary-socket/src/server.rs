//! Multiplexed non-blocking `poll`-driven NDJSON Unix socket server with `flock` exclusive startup,
//! bounded concurrent clients (zero head-of-line blocking), pipelined requests, async replies,
//! and `0o600` permissions.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gary_protocol::{LineBuffer, MAX_MESSAGE_BYTES};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;

use crate::SocketError;
use crate::io::{configure_stream, monotonic_now, poll_timeout, send_some};

const MAX_CONCURRENT_CLIENTS: usize = 64;
const MAX_POLL_FDS: usize = 2 + MAX_CONCURRENT_CLIENTS;
const STOP_WAKE: u8 = b'!';
const REPLY_WAKE: u8 = b'R';
const ACCEPT_ERROR_PAUSE: Duration = Duration::from_millis(50);
const MAX_READS_PER_EVENT: usize = 4;

/// Synchronous line handler invoked by [`Server`] for each incoming NDJSON line.
pub trait Handler: Send + 'static {
    fn handle(&mut self, line: &str) -> String;
}

impl<F: FnMut(&str) -> String + Send + 'static> Handler for F {
    fn handle(&mut self, line: &str) -> String {
        self(line)
    }
}

/// Non-blocking line handler invoked by [`Server`] for each incoming NDJSON line.
///
/// The handler must return promptly and deliver its reply later through [`ReplyHandle`].
pub trait AsyncHandler: Send + 'static {
    fn handle(&mut self, line: &str, reply: ReplyHandle);
}

impl<F: FnMut(&str, ReplyHandle) + Send + 'static> AsyncHandler for F {
    fn handle(&mut self, line: &str, reply: ReplyHandle) {
        self(line, reply);
    }
}

struct ReplyMessage {
    request_id: u64,
    line: String,
}

struct ReplyMailbox {
    queue: Mutex<VecDeque<ReplyMessage>>,
    wake: UnixStream,
}

/// One-shot handle delivered with an asynchronous request line.
pub struct ReplyHandle {
    request_id: u64,
    mailbox: Arc<ReplyMailbox>,
}

/// Alias for the reply handle passed to asynchronous handlers.
pub type ReplySink = ReplyHandle;

impl ReplyHandle {
    #[must_use]
    pub const fn request_id(&self) -> u64 {
        self.request_id
    }

    /// Queues one reply line for the server loop and wakes it through the wake socketpair.
    pub fn send(self, line: impl Into<String>) -> bool {
        let mut queue = self
            .mailbox
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.push_back(ReplyMessage {
            request_id: self.request_id,
            line: line.into(),
        });
        drop(queue);
        match send_some(&self.mailbox.wake, &[REPLY_WAKE]) {
            Ok(_) | Err(Errno::AGAIN) => true,
            Err(_) => false,
        }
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

enum DispatchHandler {
    Sync(Box<dyn Handler>),
    Async(Box<dyn AsyncHandler>),
}

enum ClientPhase {
    Reading,
    WaitingReply {
        request_id: u64,
        started_at: Instant,
    },
    Writing {
        buf: Vec<u8>,
        offset: usize,
    },
}

struct ClientConn {
    stream: UnixStream,
    line_buf: LineBuffer,
    pending_lines: VecDeque<String>,
    peer_closed: bool,
    phase: ClientPhase,
    deadline: Option<Instant>,
}

impl ClientConn {
    fn new(stream: UnixStream, cfg: &ServerConfig, now: Instant) -> Self {
        Self {
            stream,
            line_buf: LineBuffer::new(cfg.max_line_bytes),
            pending_lines: VecDeque::new(),
            peer_closed: false,
            phase: ClientPhase::Reading,
            deadline: deadline_after(now, cfg.receive_timeout),
        }
    }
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
        Self::launch(cfg, false, DispatchHandler::Sync(Box::new(handler)))
    }

    /// Starts only if no live server currently accepts connections at `cfg.path`.
    pub fn start_exclusive(cfg: ServerConfig, handler: impl Handler) -> Result<Self, SocketError> {
        Self::launch(cfg, true, DispatchHandler::Sync(Box::new(handler)))
    }

    /// Binds `cfg.path` and serves requests through the non-blocking async handler API.
    pub fn start_async(
        cfg: ServerConfig,
        handler: impl FnMut(&str, ReplyHandle) + Send + 'static,
    ) -> Result<Self, SocketError> {
        Self::launch(cfg, false, DispatchHandler::Async(Box::new(handler)))
    }

    /// Starts exclusively and serves requests through the non-blocking async handler API.
    pub fn start_exclusive_async(
        cfg: ServerConfig,
        handler: impl FnMut(&str, ReplyHandle) + Send + 'static,
    ) -> Result<Self, SocketError> {
        Self::launch(cfg, true, DispatchHandler::Async(Box::new(handler)))
    }

    fn launch(
        cfg: ServerConfig,
        exclusive: bool,
        handler: DispatchHandler,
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
            if rustix::fs::flock(&f, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_err()
            {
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
        let mut socket_guard = SocketPathGuard::new(path.clone());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(SocketError::Io)?;
        listener.set_nonblocking(true).map_err(SocketError::Io)?;

        let (waker, wake) = UnixStream::pair().map_err(SocketError::Io)?;
        configure_stream(&waker).map_err(SocketError::Io)?;
        configure_stream(&wake).map_err(SocketError::Io)?;
        let reply_wake = waker.try_clone().map_err(SocketError::Io)?;
        configure_stream(&reply_wake).map_err(SocketError::Io)?;
        let mailbox = Arc::new(ReplyMailbox {
            queue: Mutex::new(VecDeque::new()),
            wake: reply_wake,
        });

        let handle = thread::Builder::new()
            .name("gary.socket".to_owned())
            .spawn(move || server_loop(listener, wake, cfg, handler, mailbox))
            .map_err(SocketError::Io)?;
        socket_guard.disarm();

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
            let _ignored = send_some(&waker, &[STOP_WAKE]);
            drop(handle.join());
            drop(fs::remove_file(&self.path));
            if let Some(ref lp) = self.lock_path {
                drop(fs::remove_file(lp));
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

struct SocketPathGuard {
    path: PathBuf,
    armed: bool,
}

impl SocketPathGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for SocketPathGuard {
    fn drop(&mut self) {
        if self.armed {
            drop(fs::remove_file(&self.path));
        }
    }
}

fn deadline_after(now: Instant, timeout: Duration) -> Option<Instant> {
    now.checked_add(timeout)
}

fn server_loop(
    listener: UnixListener,
    mut wake: UnixStream,
    cfg: ServerConfig,
    handler: DispatchHandler,
    mailbox: Arc<ReplyMailbox>,
) {
    let mut engine = Engine {
        handler,
        mailbox,
        cfg,
        next_request_id: 1,
    };
    let mut clients: Vec<ClientConn> = Vec::with_capacity(MAX_CONCURRENT_CLIENTS);
    let mut poll_map: Vec<usize> = Vec::with_capacity(MAX_CONCURRENT_CLIENTS);
    let mut client_revents: Vec<PollFlags> = Vec::with_capacity(MAX_CONCURRENT_CLIENTS);
    let mut dead: Vec<usize> = Vec::with_capacity(MAX_CONCURRENT_CLIENTS);
    let mut reply_scratch: VecDeque<ReplyMessage> = VecDeque::new();
    let mut scratch = [0u8; 4096];
    let mut wake_buf = [0u8; 256];
    let mut accept_pause_until: Option<Instant> = None;

    loop {
        let now = monotonic_now();
        if let Some(until) = accept_pause_until
            && now >= until
        {
            accept_pause_until = None;
        }
        let listener_active =
            clients.len() < MAX_CONCURRENT_CLIENTS && accept_pause_until.is_none();
        let timeout = next_poll_timeout(&clients, accept_pause_until, now);
        let ts = poll_timeout(timeout);

        poll_map.clear();
        let mut fds: [PollFd<'_>; MAX_POLL_FDS] =
            std::array::from_fn(|_| PollFd::new(&listener, PollFlags::empty()));
        fds[0] = PollFd::new(
            &listener,
            if listener_active {
                PollFlags::IN
            } else {
                PollFlags::empty()
            },
        );
        fds[1] = PollFd::new(&wake, PollFlags::IN);
        let mut poll_count = 2usize;
        for (idx, client) in clients.iter().enumerate() {
            let events = match &client.phase {
                ClientPhase::Reading if !client.peer_closed => PollFlags::IN,
                ClientPhase::Writing { .. } => PollFlags::OUT,
                ClientPhase::Reading | ClientPhase::WaitingReply { .. } => continue,
            };
            poll_map.push(idx);
            if let Some(slot) = fds.get_mut(poll_count) {
                *slot = PollFd::new(&client.stream, events);
            }
            poll_count += 1;
        }
        match poll(&mut fds[..poll_count], ts.as_ref()) {
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(_) => break,
        }

        let listen_ready = listener_active && fds[0].revents() != PollFlags::empty();
        let wake_ready = fds[1].revents() != PollFlags::empty();
        client_revents.clear();
        for entry in fds.iter().take(poll_count).skip(2) {
            client_revents.push(entry.revents());
        }

        if wake_ready {
            let mut stop = false;
            let mut reply_signal = false;
            loop {
                match wake.read(&mut wake_buf) {
                    Ok(0) => {
                        stop = true;
                        break;
                    }
                    Ok(n) => {
                        if let Some(bytes) = wake_buf.get(..n) {
                            if bytes.contains(&STOP_WAKE) {
                                stop = true;
                                break;
                            }
                            if bytes.contains(&REPLY_WAKE) {
                                reply_signal = true;
                            }
                        } else {
                            reply_signal = true;
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => {
                        stop = true;
                        break;
                    }
                }
            }
            if stop {
                break;
            }
            if reply_signal {
                let mut queue = engine
                    .mailbox
                    .queue
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                std::mem::swap(&mut *queue, &mut reply_scratch);
            }
        }

        let now = monotonic_now();
        dead.clear();
        for (idx, client) in clients.iter().enumerate() {
            if client.deadline.is_some_and(|deadline| now >= deadline) {
                dead.push(idx);
            }
        }

        for (slot, &idx) in poll_map.iter().enumerate() {
            if dead.contains(&idx) {
                continue;
            }
            let revents = client_revents
                .get(slot)
                .copied()
                .unwrap_or(PollFlags::empty());
            if revents.is_empty() {
                continue;
            }
            if let Some(client) = clients.get_mut(idx)
                && engine.handle_event(client, &mut scratch)
            {
                mark_dead(&mut dead, idx);
            }
        }

        while let Some(reply) = reply_scratch.pop_front() {
            let target = clients.iter().position(|client| match &client.phase {
                ClientPhase::WaitingReply { request_id, .. } => *request_id == reply.request_id,
                ClientPhase::Reading | ClientPhase::Writing { .. } => false,
            });
            let Some(idx) = target else { continue };
            if dead.contains(&idx) {
                continue;
            }
            if let Some(client) = clients.get_mut(idx)
                && engine.deliver_reply(client, reply)
            {
                mark_dead(&mut dead, idx);
            }
        }

        if !dead.is_empty() {
            dead.sort_unstable();
            dead.dedup();
            for &idx in dead.iter().rev() {
                if idx < clients.len() {
                    let removed = clients.swap_remove(idx);
                    drop(removed.stream.shutdown(Shutdown::Both));
                    drop(removed);
                }
            }
        }

        if listen_ready && clients.len() < MAX_CONCURRENT_CLIENTS && accept_pause_until.is_none() {
            loop {
                if clients.len() >= MAX_CONCURRENT_CLIENTS {
                    break;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        if configure_stream(&stream).is_ok() {
                            let accept_now = monotonic_now();
                            clients.push(ClientConn::new(stream, &engine.cfg, accept_now));
                        } else {
                            drop(stream);
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => {
                        accept_pause_until = deadline_after(monotonic_now(), ACCEPT_ERROR_PAUSE);
                        break;
                    }
                }
            }
        }
    }
}

fn mark_dead(dead: &mut Vec<usize>, idx: usize) {
    if !dead.contains(&idx) {
        dead.push(idx);
    }
}

enum WriteOutcome {
    Blocked,
    Complete,
    Failed,
}

fn flush_write(client: &mut ClientConn) -> WriteOutcome {
    let ClientPhase::Writing { buf, offset } = &mut client.phase else {
        return WriteOutcome::Complete;
    };
    loop {
        let Some(rest) = buf.get(*offset..) else {
            return WriteOutcome::Failed;
        };
        if rest.is_empty() {
            return WriteOutcome::Complete;
        }
        match client.stream.write(rest) {
            Ok(0) => return WriteOutcome::Failed,
            Ok(n) => *offset = offset.saturating_add(n),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return WriteOutcome::Blocked,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return WriteOutcome::Failed,
        }
    }
}

fn set_writing(client: &mut ClientConn, mut reply: String, at: Instant, send_timeout: Duration) {
    if !reply.ends_with('\n') {
        reply.push('\n');
    }
    client.phase = ClientPhase::Writing {
        buf: reply.into_bytes(),
        offset: 0,
    };
    client.deadline = deadline_after(at, send_timeout);
}

struct Engine {
    handler: DispatchHandler,
    mailbox: Arc<ReplyMailbox>,
    cfg: ServerConfig,
    next_request_id: u64,
}

impl Engine {
    fn dispatch(&mut self, client: &mut ClientConn, line: String) {
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1);
        let started_at = monotonic_now();
        client.phase = ClientPhase::WaitingReply {
            request_id,
            started_at,
        };
        client.deadline = deadline_after(started_at, self.cfg.receive_timeout);
        match &mut self.handler {
            DispatchHandler::Sync(handler) => {
                let reply = handler.handle(&line);
                let finished_at = monotonic_now();
                set_writing(client, reply, finished_at, self.cfg.send_timeout);
            }
            DispatchHandler::Async(handler) => {
                let handle = ReplyHandle {
                    request_id,
                    mailbox: Arc::clone(&self.mailbox),
                };
                handler.handle(&line, handle);
            }
        }
    }

    fn handle_event(&mut self, client: &mut ClientConn, scratch: &mut [u8]) -> bool {
        if matches!(client.phase, ClientPhase::Reading) {
            self.read_available(client, scratch)
        } else if matches!(client.phase, ClientPhase::Writing { .. }) {
            self.advance(client)
        } else {
            false
        }
    }

    fn read_available(&mut self, client: &mut ClientConn, scratch: &mut [u8]) -> bool {
        let mut reads = 0usize;
        loop {
            match client.stream.read(scratch) {
                Ok(0) => {
                    if let Some(tail) = client.line_buf.finish() {
                        match tail {
                            Ok(line) => client.pending_lines.push_back(line),
                            Err(_) => return true,
                        }
                    }
                    client.peer_closed = true;
                    break;
                }
                Ok(n) => {
                    let Some(chunk) = scratch.get(..n) else {
                        return true;
                    };
                    let mut failed = false;
                    {
                        let ClientConn {
                            line_buf,
                            pending_lines,
                            ..
                        } = &mut *client;
                        line_buf.push_each(chunk, |item| match item {
                            Ok(line) => pending_lines.push_back(line),
                            Err(_) => failed = true,
                        });
                    }
                    if failed {
                        return true;
                    }
                    if !client.pending_lines.is_empty() {
                        break;
                    }
                    reads = reads.saturating_add(1);
                    if reads >= MAX_READS_PER_EVENT {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return true,
            }
        }
        if let Some(line) = client.pending_lines.pop_front() {
            self.dispatch(client, line);
            self.advance(client)
        } else {
            client.peer_closed
        }
    }

    fn advance(&mut self, client: &mut ClientConn) -> bool {
        loop {
            if !matches!(client.phase, ClientPhase::Writing { .. }) {
                return false;
            }
            match flush_write(client) {
                WriteOutcome::Blocked => return false,
                WriteOutcome::Failed => return true,
                WriteOutcome::Complete => {
                    if let Some(line) = client.pending_lines.pop_front() {
                        self.dispatch(client, line);
                        if matches!(client.phase, ClientPhase::WaitingReply { .. }) {
                            return false;
                        }
                        continue;
                    }
                    if client.peer_closed {
                        return true;
                    }
                    client.phase = ClientPhase::Reading;
                    let now = monotonic_now();
                    client.deadline = deadline_after(now, self.cfg.receive_timeout);
                    return false;
                }
            }
        }
    }

    fn deliver_reply(&mut self, client: &mut ClientConn, reply: ReplyMessage) -> bool {
        let started_at = match &client.phase {
            ClientPhase::WaitingReply {
                request_id,
                started_at,
            } if *request_id == reply.request_id => *started_at,
            ClientPhase::Reading
            | ClientPhase::WaitingReply { .. }
            | ClientPhase::Writing { .. } => return false,
        };
        let finished_at = monotonic_now().max(started_at);
        set_writing(client, reply.line, finished_at, self.cfg.send_timeout);
        self.advance(client)
    }
}

fn next_poll_timeout(
    clients: &[ClientConn],
    accept_pause_until: Option<Instant>,
    now: Instant,
) -> Option<Duration> {
    let mut earliest = accept_pause_until;
    for client in clients {
        if let Some(deadline) = client.deadline {
            earliest = Some(match earliest {
                Some(current) => current.min(deadline),
                None => deadline,
            });
        }
    }
    earliest.map(|deadline| deadline.saturating_duration_since(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_path_guard_removes_file_until_disarmed() {
        let dir = std::env::temp_dir().join(format!("gary-sock-guard-{}", std::process::id()));
        assert!(fs::create_dir_all(&dir).is_ok());
        let path = dir.join("guard.sock");
        assert!(fs::write(&path, b"x").is_ok());
        {
            let _guard = SocketPathGuard::new(path.clone());
            assert!(path.exists());
        }
        assert!(!path.exists());
        assert!(fs::write(&path, b"y").is_ok());
        {
            let mut guard = SocketPathGuard::new(path.clone());
            guard.disarm();
        }
        assert!(path.exists());
        drop(fs::remove_dir_all(dir));
    }
}
