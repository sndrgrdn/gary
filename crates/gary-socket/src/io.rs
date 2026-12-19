//! Low-level non-blocking `rustix` poll/recv/send helpers and client request helper.

use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use gary_protocol::{LineBuffer, LineError};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::{
    AddressFamily, RecvFlags, SendFlags, SocketAddrUnix, SocketFlags, SocketType, connect, recv,
    send, socket_with,
};

use crate::SocketError;

#[cfg(target_vendor = "apple")]
const SEND_FLAGS: SendFlags = SendFlags::empty();
#[cfg(not(target_vendor = "apple"))]
const SEND_FLAGS: SendFlags = SendFlags::NOSIGNAL;

pub(crate) struct Stopped;

#[expect(
    clippy::disallowed_methods,
    reason = "socket deadlines are measured against the monotonic clock"
)]
pub(crate) fn monotonic_now() -> Instant {
    Instant::now()
}

pub(crate) fn configure_stream(stream: &UnixStream) -> std::io::Result<()> {
    stream.set_nonblocking(true)?;
    #[cfg(target_vendor = "apple")]
    rustix::net::sockopt::set_socket_nosigpipe(stream, true)?;
    Ok(())
}

pub(crate) fn poll_timeout(period: Option<Duration>) -> Option<Timespec> {
    period.map(|p| {
        let clamped = p.min(Duration::from_millis(i32::MAX as u64));
        Timespec {
            tv_sec: clamped.as_secs() as i64,
            tv_nsec: clamped.subsec_nanos().into(),
        }
    })
}

enum WaitTimeout {
    Expired,
    Poll(Option<Timespec>),
}

fn remaining_timeout(deadline: Option<Instant>) -> WaitTimeout {
    let Some(deadline) = deadline else {
        return WaitTimeout::Poll(None);
    };
    let now = monotonic_now();
    if now >= deadline {
        return WaitTimeout::Expired;
    }
    WaitTimeout::Poll(poll_timeout(Some(deadline.saturating_duration_since(now))))
}

fn wait_ready(
    stream: &UnixStream,
    flags: PollFlags,
    deadline: Option<Instant>,
    stop: Option<&UnixStream>,
) -> Result<bool, Stopped> {
    loop {
        let ts = match remaining_timeout(deadline) {
            WaitTimeout::Expired => return Ok(false),
            WaitTimeout::Poll(ts) => ts,
        };
        let mut fds = [
            PollFd::new(stream, flags),
            PollFd::new(stop.unwrap_or(stream), PollFlags::IN),
        ];
        let slice = if stop.is_some() {
            &mut fds[..]
        } else {
            &mut fds[..1]
        };
        match poll(slice, ts.as_ref()) {
            Ok(0) => {
                if deadline.is_none_or(|d| monotonic_now() < d) {
                    continue;
                }
                return Ok(false);
            }
            Ok(_) if stop.is_some() && slice.get(1).is_some_and(|fd| !fd.revents().is_empty()) => {
                return Err(Stopped);
            }
            Ok(_) if slice.first().is_some_and(|fd| !fd.revents().is_empty()) => return Ok(true),
            Ok(_) | Err(Errno::INTR) => {}
            Err(_) => return Ok(true),
        }
    }
}

pub(crate) fn send_some(stream: &UnixStream, bytes: &[u8]) -> Result<usize, Errno> {
    loop {
        match send(stream, bytes, SEND_FLAGS | SendFlags::DONTWAIT) {
            Err(Errno::INTR) => {}
            other => return other,
        }
    }
}

pub(crate) fn write_all(
    stream: &UnixStream,
    mut rest: &[u8],
    deadline: Option<Instant>,
    stop: Option<&UnixStream>,
) -> Result<Result<(), SocketError>, Stopped> {
    while !rest.is_empty() {
        if deadline.is_some_and(|d| monotonic_now() >= d) {
            return Ok(Err(SocketError::TimedOut));
        }
        match send_some(stream, rest) {
            Ok(0) => return Ok(Err(SocketError::Closed)),
            Ok(n) => {
                let Some(tail) = rest.get(n..) else {
                    return Ok(Err(SocketError::Closed));
                };
                rest = tail;
            }
            Err(Errno::AGAIN) => {
                if !wait_ready(stream, PollFlags::OUT, deadline, stop)? {
                    return Ok(Err(SocketError::TimedOut));
                }
            }
            Err(e) => return Ok(Err(SocketError::Io(e.into()))),
        }
    }
    Ok(Ok(()))
}

fn line_error_to_socket(error: LineError) -> SocketError {
    match error {
        LineError::InvalidUtf8 => SocketError::InvalidUtf8,
        LineError::TooLarge { limit } => SocketError::TooLarge { limit },
    }
}

pub(crate) fn read_line(
    stream: &UnixStream,
    limit: usize,
    deadline: Option<Instant>,
    stop: Option<&UnixStream>,
) -> Result<Result<String, SocketError>, Stopped> {
    let mut lb = LineBuffer::new(limit);
    let mut buf = [0u8; 4096];
    loop {
        if deadline.is_some_and(|d| monotonic_now() >= d) {
            return Ok(Err(SocketError::TimedOut));
        }
        match recv(stream, &mut buf, RecvFlags::DONTWAIT) {
            Ok((0, _)) => {
                return match lb.finish() {
                    Some(Ok(line)) => Ok(Ok(line)),
                    None => Ok(Err(SocketError::Closed)),
                    Some(Err(error)) => Ok(Err(line_error_to_socket(error))),
                };
            }
            Ok((n, _)) => {
                let Some(chunk) = buf.get(..n) else {
                    return Ok(Err(SocketError::Closed));
                };
                let mut first: Option<Result<String, LineError>> = None;
                lb.push_each(chunk, |item| {
                    if first.is_none() {
                        first = Some(item);
                    }
                });
                if let Some(item) = first {
                    return match item {
                        Ok(line) => Ok(Ok(line)),
                        Err(error) => Ok(Err(line_error_to_socket(error))),
                    };
                }
            }
            Err(Errno::INTR) => {}
            Err(Errno::AGAIN) => {
                if !wait_ready(stream, PollFlags::IN, deadline, stop)? {
                    return Ok(Err(SocketError::TimedOut));
                }
            }
            Err(e) => return Ok(Err(SocketError::Io(e.into()))),
        }
    }
}

fn connect_path(path: &Path, deadline: Option<Instant>) -> Result<UnixStream, SocketError> {
    let fd = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::empty(),
        None,
    )
    .map_err(|e| SocketError::Io(e.into()))?;
    let stream = UnixStream::from(fd);
    configure_stream(&stream).map_err(SocketError::Io)?;
    let addr =
        SocketAddrUnix::new(path).map_err(|_| SocketError::Unreachable(path.to_path_buf()))?;
    match connect(&stream, &addr) {
        Ok(()) => return Ok(stream),
        Err(e) if e == Errno::INPROGRESS || e == Errno::AGAIN || e == Errno::WOULDBLOCK => {}
        Err(_) => return Err(SocketError::Unreachable(path.to_path_buf())),
    }
    loop {
        if !wait_ready(&stream, PollFlags::OUT, deadline, None)
            .map_err(|Stopped| SocketError::Closed)?
        {
            return Err(SocketError::TimedOut);
        }
        match rustix::net::sockopt::socket_error(&stream) {
            Ok(Ok(())) => return Ok(stream),
            Ok(Err(_)) => return Err(SocketError::Unreachable(path.to_path_buf())),
            Err(Errno::INTR) => {}
            Err(_) => return Err(SocketError::Unreachable(path.to_path_buf())),
        }
    }
}

/// Connects to `path`, sends `line` terminated by `\n`, and returns the single-line response.
pub fn request_line(
    path: &Path,
    line: &str,
    limit: usize,
    timeout: Duration,
) -> Result<String, SocketError> {
    if line.len() > limit {
        return Err(SocketError::TooLarge { limit });
    }
    let deadline = monotonic_now().checked_add(timeout);
    let stream = connect_path(path, deadline)?;
    let mut wire = Vec::with_capacity(line.len().saturating_add(1));
    wire.extend_from_slice(line.as_bytes());
    wire.push(b'\n');
    match write_all(&stream, &wire, deadline, None) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(Stopped) => return Err(SocketError::Closed),
    }
    let _ignored = stream.shutdown(Shutdown::Write);
    match read_line(&stream, limit, deadline, None) {
        Ok(res) => res,
        Err(Stopped) => Err(SocketError::Closed),
    }
}
