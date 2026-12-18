//! Low-level non-blocking `rustix` poll/recv/send helpers and client request helper.

use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use gary_protocol::{LineBuffer, LineError};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::{RecvFlags, SendFlags, recv, send};

use crate::SocketError;

#[cfg(target_vendor = "apple")]
const SEND_FLAGS: SendFlags = SendFlags::empty();
#[cfg(not(target_vendor = "apple"))]
const SEND_FLAGS: SendFlags = SendFlags::NOSIGNAL;

pub(crate) struct Stopped;

pub(crate) fn poll_timeout(period: Option<Duration>) -> Option<Timespec> {
    period.map(|p| {
        let clamped = p.min(Duration::from_millis(i32::MAX as u64));
        Timespec {
            tv_sec: clamped.as_secs() as i64,
            tv_nsec: clamped.subsec_nanos().into(),
        }
    })
}

fn wait_ready(
    stream: &UnixStream,
    flags: PollFlags,
    timeout: Option<&Timespec>,
    stop: Option<&UnixStream>,
) -> Result<bool, Stopped> {
    loop {
        let mut fds = [
            PollFd::new(stream, flags),
            PollFd::new(stop.unwrap_or(stream), PollFlags::IN),
        ];
        let slice = if stop.is_some() {
            &mut fds[..]
        } else {
            &mut fds[..1]
        };
        match poll(slice, timeout) {
            Ok(0) => return Ok(false),
            Ok(_) if stop.is_some() && !slice[1].revents().is_empty() => return Err(Stopped),
            Ok(_) if !slice[0].revents().is_empty() => return Ok(true),
            Ok(_) | Err(Errno::INTR) => {}
            Err(_) => return Ok(true),
        }
    }
}

pub(crate) fn send_some(stream: &UnixStream, bytes: &[u8]) -> Result<usize, Errno> {
    #[cfg(target_vendor = "apple")]
    let _ignored = rustix::net::sockopt::set_socket_nosigpipe(stream, true);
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
    timeout: Option<Duration>,
    stop: Option<&UnixStream>,
) -> Result<Result<(), SocketError>, Stopped> {
    let ts = poll_timeout(timeout);
    while !rest.is_empty() {
        match send_some(stream, rest) {
            Ok(0) => return Ok(Err(SocketError::Closed)),
            Ok(n) => rest = &rest[n..],
            Err(Errno::AGAIN) => {
                if !wait_ready(stream, PollFlags::OUT, ts.as_ref(), stop)? {
                    return Ok(Err(SocketError::TimedOut));
                }
            }
            Err(e) => return Ok(Err(SocketError::Io(e.into()))),
        }
    }
    Ok(Ok(()))
}

pub(crate) fn read_line(
    stream: &UnixStream,
    limit: usize,
    timeout: Option<Duration>,
    stop: Option<&UnixStream>,
) -> Result<Result<String, SocketError>, Stopped> {
    let ts = poll_timeout(timeout);
    let mut lb = LineBuffer::new(limit);
    let mut buf = [0u8; 4096];
    loop {
        match recv(stream, &mut buf, RecvFlags::DONTWAIT) {
            Ok((0, _)) => {
                return match lb.finish() {
                    Some(Ok(line)) => Ok(Ok(line)),
                    None => Ok(Err(SocketError::Closed)),
                    Some(Err(LineError::InvalidUtf8)) => Ok(Err(SocketError::InvalidUtf8)),
                    Some(Err(LineError::TooLarge { limit })) => {
                        Ok(Err(SocketError::TooLarge { limit }))
                    }
                };
            }
            Ok((n, _)) => {
                if let Some(first) = lb.push(&buf[..n]).into_iter().next() {
                    return match first {
                        Ok(line) => Ok(Ok(line)),
                        Err(LineError::InvalidUtf8) => Ok(Err(SocketError::InvalidUtf8)),
                        Err(LineError::TooLarge { limit }) => {
                            Ok(Err(SocketError::TooLarge { limit }))
                        }
                    };
                }
            }
            Err(Errno::INTR) => {}
            Err(Errno::AGAIN) => {
                if !wait_ready(stream, PollFlags::IN, ts.as_ref(), stop)? {
                    return Ok(Err(SocketError::TimedOut));
                }
            }
            Err(e) => return Ok(Err(SocketError::Io(e.into()))),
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
    let stream =
        UnixStream::connect(path).map_err(|_| SocketError::Unreachable(path.to_path_buf()))?;
    stream.set_nonblocking(true).map_err(SocketError::Io)?;
    let mut wire = Vec::with_capacity(line.len() + 1);
    wire.extend_from_slice(line.as_bytes());
    wire.push(b'\n');
    match write_all(&stream, &wire, Some(timeout), None) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(Stopped) => return Err(SocketError::Closed),
    }
    let _ignored = stream.shutdown(Shutdown::Write);
    match read_line(&stream, limit, Some(timeout), None) {
        Ok(res) => res,
        Err(Stopped) => Err(SocketError::Closed),
    }
}
