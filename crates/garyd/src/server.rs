//! Persistent bidirectional Unix-socket NDJSON bus server driving [`DaemonCore`].

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gary_config::Theme;
use gary_types::{Hotkey, HyperKeySpec, Platform};
use garyd_core::{
    BusMessage, BusRequest, ClientId, DaemonCore, DaemonEffect, DaemonEvent, KeysConfig,
};

const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Runtime hooks implemented by the OS adapter (or a test double) for [`DaemonServer`].
pub trait DaemonEffectsSink: Send + Sync + 'static {
    fn sync_hyperkey(&self, spec: Option<HyperKeySpec>);
    fn sync_hotkeys(&self, hotkeys: &BTreeSet<Hotkey>);
    fn activate_app(&self, target: &str);
    fn persist_theme(&self, theme: &Theme);
}

/// Default sink backed by `Arc<dyn Platform>`.
pub struct PlatformEffectsSink {
    platform: Arc<dyn Platform>,
    palette_path: Option<PathBuf>,
}

impl PlatformEffectsSink {
    /// Creates a sink that forwards OS effects to `platform`.
    #[must_use]
    pub fn new(platform: Arc<dyn Platform>, palette_path: Option<PathBuf>) -> Self {
        Self {
            platform,
            palette_path,
        }
    }
}

impl DaemonEffectsSink for PlatformEffectsSink {
    fn sync_hyperkey(&self, spec: Option<HyperKeySpec>) {
        if let Err(err) = self.platform.set_hyperkey(spec) {
            eprintln!("garyd: set_hyperkey failed: {err}");
        }
    }

    fn sync_hotkeys(&self, _hotkeys: &BTreeSet<Hotkey>) {}

    fn activate_app(&self, target: &str) {
        if let Err(err) = self.platform.activate_app(target) {
            eprintln!("garyd: activate_app({target}) failed: {err}");
        }
    }

    fn persist_theme(&self, _theme: &Theme) {
        let _ = &self.palette_path;
    }
}

enum LoopCommand {
    ClientConnected {
        client: ClientId,
        name: String,
        writer: UnixStream,
    },
    ClientDisconnected {
        client: ClientId,
    },
    ClientRequest {
        client: ClientId,
        request: BusRequest,
    },
    InjectEvent(DaemonEvent),
    Shutdown,
}

/// Handle to a running [`DaemonServer`] allowing event injection and clean shutdown.
pub struct DaemonHandle {
    socket_path: PathBuf,
    tx: mpsc::Sender<LoopCommand>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    loop_thread: Option<JoinHandle<()>>,
}

impl DaemonHandle {
    /// Returns the bound Unix socket path.
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Injects an external [`DaemonEvent`] (such as `HotkeyPressed` or `LoadKeysConfig`).
    pub fn inject(&self, event: DaemonEvent) -> Result<(), String> {
        self.tx
            .send(LoopCommand::InjectEvent(event))
            .map_err(|_| "garyd event loop closed".to_owned())
    }

    /// Stops the listener and event loop and removes the Unix socket file.
    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        drop(UnixStream::connect(&self.socket_path));
        drop(self.tx.send(LoopCommand::Shutdown));
        if let Some(th) = self.accept_thread.take() {
            drop(th.join());
        }
        if let Some(th) = self.loop_thread.take() {
            drop(th.join());
        }
        drop(std::fs::remove_file(&self.socket_path));
    }
}

impl Drop for DaemonHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// Starts a `garyd` Unix-socket server at `socket_path` with initial theme, `keys.toml`, and sink.
pub fn start_daemon(
    socket_path: PathBuf,
    initial_theme: Theme,
    keys: KeysConfig,
    sink: Arc<dyn DaemonEffectsSink>,
) -> Result<DaemonHandle, String> {
    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create socket dir {}: {e}", parent.display()))?;
    }
    if socket_path.exists() {
        if UnixStream::connect(&socket_path).is_ok() {
            return Err(format!(
                "garyd already running at {}",
                socket_path.display()
            ));
        }
        drop(std::fs::remove_file(&socket_path));
    }

    let listener = UnixListener::bind(&socket_path)
        .map_err(|e| format!("failed to bind {}: {e}", socket_path.display()))?;
    drop(std::fs::set_permissions(
        &socket_path,
        std::fs::Permissions::from_mode(0o600),
    ));
    listener
        .set_nonblocking(false)
        .map_err(|e| format!("failed to configure listener: {e}"))?;

    let (tx, rx) = mpsc::channel::<LoopCommand>();
    let stop = Arc::new(AtomicBool::new(false));
    let next_id = Arc::new(AtomicU64::new(1));

    let loop_sink = Arc::clone(&sink);
    let loop_thread = thread::Builder::new()
        .name("garyd-core".to_owned())
        .spawn(move || run_event_loop(initial_theme, keys, loop_sink, rx))
        .map_err(|e| format!("failed to spawn garyd-core thread: {e}"))?;

    let accept_tx = tx.clone();
    let accept_stop = Arc::clone(&stop);
    let accept_thread = thread::Builder::new()
        .name("garyd-accept".to_owned())
        .spawn(move || {
            for incoming in listener.incoming() {
                if accept_stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = incoming else {
                    continue;
                };
                let cid = ClientId(next_id.fetch_add(1, Ordering::Relaxed));
                let c_tx = accept_tx.clone();
                drop(
                    thread::Builder::new()
                        .name(format!("garyd-client-{}", cid.0))
                        .spawn(move || handle_client_reader(cid, stream, c_tx)),
                );
            }
        })
        .map_err(|e| format!("failed to spawn garyd-accept thread: {e}"))?;

    Ok(DaemonHandle {
        socket_path,
        tx,
        stop,
        accept_thread: Some(accept_thread),
        loop_thread: Some(loop_thread),
    })
}

fn handle_client_reader(client: ClientId, stream: UnixStream, tx: mpsc::Sender<LoopCommand>) {
    drop(stream.set_write_timeout(Some(Duration::from_millis(500))));
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::with_capacity(512);
    let mut greeted = false;

    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else {
            break;
        };
        if n == 0 || buf.len() > MAX_LINE_BYTES {
            break;
        }
        let Ok(req) = serde_json::from_slice::<BusRequest>(&buf) else {
            continue;
        };
        if !greeted {
            let name = match req {
                BusRequest::Hello { name } => name,
                other => {
                    greeted = true;
                    let Ok(w2) = writer.try_clone() else {
                        break;
                    };
                    if tx
                        .send(LoopCommand::ClientConnected {
                            client,
                            name: format!("client-{}", client.0),
                            writer: w2,
                        })
                        .is_err()
                    {
                        break;
                    }
                    if tx
                        .send(LoopCommand::ClientRequest {
                            client,
                            request: other,
                        })
                        .is_err()
                    {
                        break;
                    }
                    continue;
                }
            };
            greeted = true;
            let Ok(w2) = writer.try_clone() else {
                break;
            };
            if tx
                .send(LoopCommand::ClientConnected {
                    client,
                    name,
                    writer: w2,
                })
                .is_err()
            {
                break;
            }
            continue;
        }
        if tx
            .send(LoopCommand::ClientRequest {
                client,
                request: req,
            })
            .is_err()
        {
            break;
        }
    }

    if greeted {
        drop(tx.send(LoopCommand::ClientDisconnected { client }));
    }
}

fn write_message(writer: &mut UnixStream, msg: &BusMessage) -> bool {
    let Ok(mut bytes) = serde_json::to_vec(msg) else {
        return false;
    };
    bytes.push(b'\n');
    writer.write_all(&bytes).is_ok() && writer.flush().is_ok()
}

fn dispatch_effects(
    effects: Vec<DaemonEffect>,
    writers: &mut BTreeMap<ClientId, UnixStream>,
    sink: &Arc<dyn DaemonEffectsSink>,
) {
    for effect in effects {
        match effect {
            DaemonEffect::SendToClient { client, message } => {
                if let Some(w) = writers.get_mut(&client)
                    && !write_message(w, &message)
                {
                    writers.remove(&client);
                }
            }
            DaemonEffect::SyncHyperKey { spec } => sink.sync_hyperkey(spec),
            DaemonEffect::SyncHotkeys { hotkeys } => sink.sync_hotkeys(&hotkeys),
            DaemonEffect::ActivateApp { target } => sink.activate_app(&target),
            DaemonEffect::PersistTheme { theme } => sink.persist_theme(&theme),
        }
    }
}

fn run_event_loop(
    initial_theme: Theme,
    keys: KeysConfig,
    sink: Arc<dyn DaemonEffectsSink>,
    rx: mpsc::Receiver<LoopCommand>,
) {
    let mut core = DaemonCore::new(initial_theme, keys);
    let mut writers: BTreeMap<ClientId, UnixStream> = BTreeMap::new();
    dispatch_effects(core.boot_effects(), &mut writers, &sink);

    while let Ok(cmd) = rx.recv() {
        match cmd {
            LoopCommand::ClientConnected {
                client,
                name,
                writer,
            } => {
                writers.insert(client, writer);
                let fx = core.step(DaemonEvent::ClientConnected { client, name });
                dispatch_effects(fx, &mut writers, &sink);
            }
            LoopCommand::ClientDisconnected { client } => {
                writers.remove(&client);
                let fx = core.step(DaemonEvent::ClientDisconnected { client });
                dispatch_effects(fx, &mut writers, &sink);
            }
            LoopCommand::ClientRequest { client, request } => {
                let fx = match request {
                    BusRequest::Hello { .. } => Vec::new(),
                    BusRequest::Ping => vec![DaemonEffect::SendToClient {
                        client,
                        message: BusMessage::Pong,
                    }],
                    BusRequest::SetSubscriptions { topics } => {
                        core.step(DaemonEvent::SetSubscriptions { client, topics })
                    }
                    BusRequest::SetHotkeys { bindings } => {
                        core.step(DaemonEvent::SetHotkeys { client, bindings })
                    }
                    BusRequest::ThemePreview { theme } => {
                        core.step(DaemonEvent::ThemePreview { client, theme })
                    }
                    BusRequest::ThemeCommit { theme } => {
                        core.step(DaemonEvent::ThemeCommit { client, theme })
                    }
                    BusRequest::ThemeRevert => core.step(DaemonEvent::ThemeRevert { client }),
                    BusRequest::UpdateInsets { insets } => {
                        core.step(DaemonEvent::UpdateInsets { client, insets })
                    }
                    BusRequest::EmitAction { action } => {
                        core.step(DaemonEvent::EmitAction { action })
                    }
                    BusRequest::PublishCustom { topic, payload } => {
                        core.step(DaemonEvent::PublishCustom {
                            client,
                            topic,
                            payload,
                        })
                    }
                };
                dispatch_effects(fx, &mut writers, &sink);
            }
            LoopCommand::InjectEvent(event) => {
                let fx = core.step(event);
                dispatch_effects(fx, &mut writers, &sink);
            }
            LoopCommand::Shutdown => {
                sink.sync_hyperkey(None);
                break;
            }
        }
    }
}
