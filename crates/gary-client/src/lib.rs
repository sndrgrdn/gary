#![forbid(unsafe_code)]

//! Persistent NDJSON Unix-socket client for `garyd`, with standalone `palette.toml` fallback.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gary_config::{Palette, Theme};
use gary_types::DisplayId;
use garyd_core::{BusMessage, BusRequest, BusTopic, ClientId, DisplayInsets, HotkeyBinding};

mod state;
mod supervisor;

pub use state::{
    ConnectionEffect, ConnectionEvent, ConnectionState, HEALTHY_RESET_THRESHOLD, INITIAL_BACKOFF,
    MAX_BACKOFF, ReconnectStateMachine, backoff_for_attempt,
};
pub use supervisor::{
    ClientSender, ClientSupervisor, HOTKEY_RETRY_DELAY, MAX_HOTKEY_RETRIES, SupervisorConfig,
    SupervisorEvent,
};

const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Loads `palette.toml` from `palette_path` (falling back to [`Palette::default`]) and returns
/// the derived [`Theme`] for standalone mode.
#[must_use]
pub fn load_standalone_theme(palette_path: Option<&Path>) -> Theme {
    let palette = palette_path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| Palette::parse_toml(&raw).ok())
        .unwrap_or_default();
    Theme::from_palette(&palette)
}

/// Default `garyd` Unix socket path (`$TMPDIR/garyd.sock`).
#[must_use]
pub fn default_socket_path() -> PathBuf {
    #[expect(
        clippy::disallowed_methods,
        reason = "resolving default runtime socket directory reads TMPDIR at the OS client boundary"
    )]
    let base = std::env::var_os("TMPDIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    base.join("garyd.sock")
}

/// Client connection or framing error.
#[derive(Debug)]
pub enum ClientError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Closed,
    UnexpectedWelcome(Box<BusMessage>),
    FrameTooLarge { limit: usize },
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "garyd client I/O error: {e}"),
            Self::Json(e) => write!(f, "garyd client JSON error: {e}"),
            Self::Closed => f.write_str("garyd closed the connection"),
            Self::UnexpectedWelcome(msg) => write!(f, "unexpected handshake message: {msg:?}"),
            Self::FrameTooLarge { limit } => write!(f, "garyd frame exceeded {limit} bytes"),
        }
    }
}

impl Error for ClientError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for ClientError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for ClientError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Connection mode returned by [`GaryClient::connect_or_standalone`].
#[derive(Debug)]
pub enum BusMode {
    Connected(GaryClient),
    Standalone { theme: Theme },
}

/// Cloned write half of a [`GaryClient`] connection sharing the same underlying Unix socket
/// and `garyd` [`ClientId`]. Safe to hold on a UI thread while another thread blocks in
/// [`GaryClient::read_message`].
#[derive(Debug)]
pub struct GaryWriter {
    client_id: ClientId,
    writer: UnixStream,
}

fn write_request(writer: &mut UnixStream, req: &BusRequest) -> Result<(), ClientError> {
    let mut payload = serde_json::to_vec(req)?;
    payload.push(b'\n');
    writer.write_all(&payload)?;
    writer.flush()?;
    Ok(())
}

struct LineReader {
    reader: BufReader<UnixStream>,
    line_buf: Vec<u8>,
}

impl fmt::Debug for LineReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LineReader")
            .field("buffered_bytes", &self.line_buf.len())
            .finish()
    }
}

impl LineReader {
    fn new(stream: UnixStream) -> Self {
        Self {
            reader: BufReader::new(stream),
            line_buf: Vec::with_capacity(512),
        }
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<(), ClientError> {
        self.reader.get_ref().set_read_timeout(timeout)?;
        Ok(())
    }

    fn read_message(&mut self) -> Result<Option<BusMessage>, ClientError> {
        loop {
            let max_to_read =
                u64::try_from((MAX_LINE_BYTES + 1).saturating_sub(self.line_buf.len()))
                    .unwrap_or(u64::MAX);
            match self
                .reader
                .by_ref()
                .take(max_to_read)
                .read_until(b'\n', &mut self.line_buf)
            {
                Ok(0) => {
                    if self.line_buf.is_empty() {
                        return Ok(None);
                    }
                    break;
                }
                Ok(_) => {
                    if self.line_buf.len() > MAX_LINE_BYTES {
                        self.line_buf.clear();
                        return Err(ClientError::FrameTooLarge {
                            limit: MAX_LINE_BYTES,
                        });
                    }
                    if self.line_buf.last() == Some(&b'\n') {
                        break;
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    return Err(ClientError::Io(err));
                }
                Err(err) => {
                    self.line_buf.clear();
                    return Err(ClientError::Io(err));
                }
            }
        }
        let parsed = serde_json::from_slice(&self.line_buf);
        self.line_buf.clear();
        Ok(Some(parsed?))
    }
}

impl GaryWriter {
    /// Returns the monotonic [`ClientId`] assigned by `garyd`.
    #[must_use]
    pub const fn client_id(&self) -> ClientId {
        self.client_id
    }

    /// Sends one NDJSON [`BusRequest`] frame to `garyd`.
    pub fn send(&mut self, req: &BusRequest) -> Result<(), ClientError> {
        write_request(&mut self.writer, req)
    }

    /// Broadcasts a connection-scoped live theme preview to all `Theme` subscribers.
    pub fn theme_preview(&mut self, theme: Theme) -> Result<(), ClientError> {
        self.send(&BusRequest::ThemePreview { theme })
    }

    /// Commits a theme persistently and broadcasts it to all `Theme` subscribers.
    pub fn theme_commit(&mut self, theme: Theme) -> Result<(), ClientError> {
        self.send(&BusRequest::ThemeCommit { theme })
    }

    /// Reverts an active preview owned by this client.
    pub fn theme_revert(&mut self) -> Result<(), ClientError> {
        self.send(&BusRequest::ThemeRevert)
    }

    /// Publishes per-display reserved bar insets.
    pub fn update_insets(
        &mut self,
        insets: BTreeMap<DisplayId, DisplayInsets>,
    ) -> Result<(), ClientError> {
        self.send(&BusRequest::UpdateInsets { insets })
    }

    /// Broadcasts a named action on the `Actions` topic.
    pub fn emit_action(&mut self, action: impl Into<String>) -> Result<(), ClientError> {
        self.send(&BusRequest::EmitAction {
            action: action.into(),
        })
    }

    /// Shuts down both halves of the underlying Unix socket so any blocked reader exits cleanly.
    pub fn shutdown(&self) -> Result<(), ClientError> {
        self.writer.shutdown(Shutdown::Both)?;
        Ok(())
    }
}

/// Persistent bidirectional client connected to `garyd.sock`.
#[derive(Debug)]
pub struct GaryClient {
    writer: GaryWriter,
    reader: LineReader,
}

impl GaryClient {
    /// Connects to `socket_path` and completes the `Hello` -> `Welcome` handshake.
    pub fn connect(socket_path: &Path, name: impl Into<String>) -> Result<Self, ClientError> {
        let stream = UnixStream::connect(socket_path)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let read_clone = stream.try_clone()?;
        let mut client = Self {
            writer: GaryWriter {
                client_id: ClientId(0),
                writer: stream,
            },
            reader: LineReader::new(read_clone),
        };
        client.send(&BusRequest::Hello { name: name.into() })?;
        match client.read_message()? {
            Some(BusMessage::Welcome { client: id }) => {
                client.writer.client_id = id;
                client.set_read_timeout(None)?;
                Ok(client)
            }
            Some(other) => Err(ClientError::UnexpectedWelcome(Box::new(other))),
            None => Err(ClientError::Closed),
        }
    }

    /// Connects to `garyd` if running; otherwise loads `palette.toml` directly for standalone mode.
    #[must_use]
    pub fn connect_or_standalone(
        socket_path: &Path,
        name: impl Into<String>,
        palette_path: Option<&Path>,
    ) -> BusMode {
        if let Ok(client) = Self::connect(socket_path, name) {
            return BusMode::Connected(client);
        }
        BusMode::Standalone {
            theme: load_standalone_theme(palette_path),
        }
    }

    /// Returns the monotonic [`ClientId`] assigned by `garyd`.
    #[must_use]
    pub const fn client_id(&self) -> ClientId {
        self.writer.client_id()
    }

    /// Clones the write half of this connection so another thread can send requests while
    /// this client blocks in [`Self::read_message`].
    pub fn try_clone_writer(&self) -> Result<GaryWriter, ClientError> {
        Ok(GaryWriter {
            client_id: self.writer.client_id(),
            writer: self.writer.writer.try_clone()?,
        })
    }

    /// Shuts down both halves of the underlying Unix socket so any blocked reader exits cleanly.
    pub fn shutdown(&self) -> Result<(), ClientError> {
        self.writer.shutdown()
    }

    /// Configures read timeout on the underlying Unix stream (`None` = blocking).
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<(), ClientError> {
        self.reader.set_read_timeout(timeout)
    }

    /// Sends one NDJSON [`BusRequest`] frame to `garyd`.
    pub fn send(&mut self, req: &BusRequest) -> Result<(), ClientError> {
        self.writer.send(req)
    }

    /// Replaces this client's active topic subscriptions.
    pub fn set_subscriptions(&mut self, topics: Vec<BusTopic>) -> Result<(), ClientError> {
        self.send(&BusRequest::SetSubscriptions { topics })
    }

    /// Replaces this client's declarative hotkey bindings.
    pub fn set_hotkeys(&mut self, bindings: Vec<HotkeyBinding>) -> Result<(), ClientError> {
        self.send(&BusRequest::SetHotkeys { bindings })
    }

    /// Broadcasts a connection-scoped live theme preview to all `Theme` subscribers.
    pub fn theme_preview(&mut self, theme: Theme) -> Result<(), ClientError> {
        self.writer.theme_preview(theme)
    }

    /// Commits a theme persistently and broadcasts it to all `Theme` subscribers.
    pub fn theme_commit(&mut self, theme: Theme) -> Result<(), ClientError> {
        self.writer.theme_commit(theme)
    }

    /// Reverts an active preview owned by this client.
    pub fn theme_revert(&mut self) -> Result<(), ClientError> {
        self.writer.theme_revert()
    }

    /// Publishes per-display reserved bar insets.
    pub fn update_insets(
        &mut self,
        insets: BTreeMap<DisplayId, DisplayInsets>,
    ) -> Result<(), ClientError> {
        self.writer.update_insets(insets)
    }

    /// Broadcasts a named action (e.g. `"gary-launcher:toggle"`) on the `Actions` topic.
    pub fn emit_action(&mut self, action: impl Into<String>) -> Result<(), ClientError> {
        self.writer.emit_action(action)
    }

    /// Publishes a JSON payload on a custom topic.
    pub fn publish_custom(
        &mut self,
        topic: impl Into<String>,
        payload: serde_json::Value,
    ) -> Result<(), ClientError> {
        self.send(&BusRequest::PublishCustom {
            topic: topic.into(),
            payload,
        })
    }

    /// Sends a heartbeat ping.
    pub fn ping(&mut self) -> Result<(), ClientError> {
        self.send(&BusRequest::Ping)
    }

    /// Reads the next NDJSON [`BusMessage`] pushed by `garyd`, returning `Ok(None)` on clean EOF.
    pub fn read_message(&mut self) -> Result<Option<BusMessage>, ClientError> {
        self.reader.read_message()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    fn client_from_pair() -> (GaryClient, UnixStream) {
        let (client_stream, peer_stream) = UnixStream::pair().expect("unix stream pair");
        let read_clone = client_stream.try_clone().expect("clone stream");
        let client = GaryClient {
            writer: GaryWriter {
                client_id: ClientId(1),
                writer: client_stream,
            },
            reader: LineReader::new(read_clone),
        };
        (client, peer_stream)
    }

    #[test]
    fn oversized_frame_without_newline_returns_frame_too_large_bounded() {
        let (mut client, mut peer) = client_from_pair();
        let writer = thread::spawn(move || {
            let chunk = vec![b'a'; 64 * 1024];
            for _ in 0..((MAX_LINE_BYTES * 4) / chunk.len()) {
                if peer.write_all(&chunk).is_err() {
                    break;
                }
            }
        });

        let err = client
            .read_message()
            .expect_err("oversized frame must error");
        assert!(matches!(
            err,
            ClientError::FrameTooLarge { limit } if limit == MAX_LINE_BYTES
        ));
        assert!(client.reader.line_buf.is_empty());
        assert!(client.reader.line_buf.capacity() <= MAX_LINE_BYTES * 2 + 4096);

        drop(client);
        writer.join().expect("writer thread join");
    }

    #[test]
    fn partial_frame_across_read_timeout_is_reassembled() {
        let (mut client, mut peer) = client_from_pair();
        client
            .set_read_timeout(Some(Duration::from_millis(40)))
            .expect("set short read timeout");

        let expected = BusMessage::Action {
            action: "gary-launcher:toggle".to_owned(),
        };
        let mut frame = serde_json::to_vec(&expected).expect("serialize message");
        frame.push(b'\n');
        let split = frame.len() / 2;

        peer.write_all(&frame[..split]).expect("write first half");
        peer.flush().expect("flush first half");

        let err = client.read_message().expect_err("first read must time out");
        assert!(matches!(
            err,
            ClientError::Io(ref io_err)
                if matches!(io_err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
        ));
        assert_eq!(client.reader.line_buf.len(), split);

        peer.write_all(&frame[split..]).expect("write second half");
        peer.flush().expect("flush second half");

        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set generous read timeout");
        let msg = client.read_message().expect("reassembled read");
        assert_eq!(msg, Some(expected));
        assert!(client.reader.line_buf.is_empty());
    }
}
