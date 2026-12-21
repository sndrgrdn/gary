//! IPC channel bridge and overlay lifecycle command/dirty-flag types shared between
//! [`crate::driver::ShellDriver`] and [`crate::live`].

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use gary_protocol::Response;
use gary_socket::ReplyHandle;
use gary_types::{
    BarBackground, DisplayId, Instant, MediaKey, PluginId, Rect, SurfaceLayer, SurfaceName,
};

/// Pending IPC line received on the background `gary-socket` thread awaiting UI-thread dispatch.
pub struct IpcEnvelope {
    pub(crate) line: String,
    pub(crate) reply: ReplyHandle,
}

/// Receiving end of the `gary-socket` -> UI-thread IPC bridge.
pub struct IpcInbox {
    pub(crate) rx: Receiver<IpcEnvelope>,
}

/// One queued toast notification with an explicit expiry timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastItem {
    pub title: String,
    pub body: Option<String>,
    pub expires_at: Instant,
}

/// Live compositor frame/present counters sampled from an active Rune overlay handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlaySurfaceMetrics {
    pub name: String,
    pub redraws: u64,
    pub presents: u64,
    pub presents_per_sec: u64,
    pub skipped: u64,
    pub occluded: u64,
}

/// Explicit per-overlay dirty tracking so background ticks only repaint changed surfaces.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DirtyOverlays {
    pub bar_dirty: bool,
    pub toasts_dirty: bool,
    pub dirty_surfaces: BTreeSet<PluginId>,
}

impl DirtyOverlays {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.bar_dirty && !self.toasts_dirty && self.dirty_surfaces.is_empty()
    }
}

/// Lifecycle commands produced by [`crate::driver::ShellDriver`] for the live Rune overlay host.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayCommand {
    SyncBuiltinBar {
        enabled: bool,
        displays: Vec<DisplayId>,
        background: BarBackground,
    },
    SetBarOverlayReveal {
        display: DisplayId,
        aside: bool,
    },
    MountSurface {
        plugin: PluginId,
        surface: SurfaceName,
        display: DisplayId,
        layer: SurfaceLayer,
        focusable: bool,
        rect: Rect,
    },
    ParkSurface {
        plugin: PluginId,
        surface: SurfaceName,
        display: DisplayId,
    },
    UnmountSurface {
        plugin: PluginId,
        surface: SurfaceName,
        display: DisplayId,
    },
    SyncMediaKeys {
        keys: BTreeSet<MediaKey>,
    },
}

fn encode_reply(resp: &Response) -> String {
    resp.encode_line()
        .unwrap_or_else(|_| r#"{"status":"error","message":"encode failed"}"#.to_owned())
}

/// Starts an exclusive `gary-socket` server forwarding NDJSON lines over an `mpsc` channel to the UI thread.
pub fn start_ipc_server(
    socket_path: PathBuf,
) -> Result<(gary_socket::Server, IpcInbox), gary_socket::SocketError> {
    start_ipc_server_with_wake(socket_path, || {})
}

/// Starts an exclusive `gary-socket` server that invokes `on_wake` whenever a request arrives.
pub fn start_ipc_server_with_wake(
    socket_path: PathBuf,
    on_wake: impl Fn() + Send + Sync + 'static,
) -> Result<(gary_socket::Server, IpcInbox), gary_socket::SocketError> {
    let (tx, rx) = mpsc::channel::<IpcEnvelope>();
    let server = gary_socket::Server::start_exclusive_async(
        gary_socket::ServerConfig::new(socket_path),
        move |line: &str, reply: ReplyHandle| match tx.send(IpcEnvelope {
            line: line.to_owned(),
            reply,
        }) {
            Ok(()) => on_wake(),
            Err(err) => {
                let envelope = err.0;
                let _sent = envelope
                    .reply
                    .send(encode_reply(&Response::err("shell shutting down")));
            }
        },
    )?;
    Ok((server, IpcInbox { rx }))
}
