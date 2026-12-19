#![forbid(unsafe_code)]

//! Safe `rustix`-backed Unix domain NDJSON socket server and client (`0o600`, 1 MiB cap, `SO_NOSIGPIPE`).

mod io;
mod server;

use std::error::Error;
use std::fmt;
use std::path::PathBuf;

pub use io::request_line;
pub use server::{AsyncHandler, Handler, ReplyHandle, ReplySink, Server, ServerConfig};

/// Client or server Unix socket error.
#[derive(Debug)]
pub enum SocketError {
    AlreadyRunning(PathBuf),
    Unreachable(PathBuf),
    TimedOut,
    TooLarge { limit: usize },
    Closed,
    InvalidUtf8,
    Io(std::io::Error),
}

impl fmt::Display for SocketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning(p) => {
                write!(f, "gary socket already listening at {}", p.display())
            }
            Self::Unreachable(p) => write!(f, "gary socket unreachable at {}", p.display()),
            Self::TimedOut => f.write_str("socket operation timed out"),
            Self::TooLarge { limit } => write!(f, "socket message exceeded {limit} bytes"),
            Self::Closed => f.write_str("socket peer closed connection"),
            Self::InvalidUtf8 => f.write_str("socket message was not valid UTF-8"),
            Self::Io(e) => write!(f, "socket I/O error: {e}"),
        }
    }
}

impl Error for SocketError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}
