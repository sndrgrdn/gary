//! Persistent bidirectional Unix-socket NDJSON bus server driving [`DaemonCore`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gary_config::Theme;
use gary_types::{DisplayInfo, Hotkey, HyperKeySpec, Platform};
use garyd_core::{
    BusMessage, BusRequest, ClientId, DaemonCore, DaemonEffect, DaemonEvent, KeysConfig,
};

use crate::effects::{EffectCommand, KeysWatcher, run_effects_worker};
use crate::palette_file::write_palette_atomic;

const MAX_LINE_BYTES: usize = 1024 * 1024;
const CLIENT_OUTBOUND_CAPACITY: usize = 64;
const TICK_INTERVAL: Duration = Duration::from_millis(500);

/// Runtime hooks implemented by the OS adapter (or a test double) for [`DaemonHandle`].
pub trait DaemonEffectsSink: Send + Sync + 'static {
    fn attach_event_sender(&self, _sender: Arc<dyn Fn(DaemonEvent) + Send + Sync>) {}
    fn sync_hyperkey(&self, spec: Option<HyperKeySpec>) -> Result<(), String>;
    fn sync_hotkeys(&self, hotkeys: &BTreeSet<Hotkey>) -> Result<(), String>;
    fn activate_app(&self, target: &str);
    fn persist_theme(&self, theme: &Theme);
    /// Re-enables input taps and re-applies keyboard remaps after sleep/wake or hotplug.
    fn refresh_input(&self) -> Result<(), String> {
        Ok(())
    }
}

type EventSender = Arc<dyn Fn(DaemonEvent) + Send + Sync>;
type RefreshHook = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// Default sink backed by `Arc<dyn Platform>`.
pub struct PlatformEffectsSink {
    platform: Arc<dyn Platform>,
    palette_path: Option<PathBuf>,
    refresh_hook: Option<RefreshHook>,
    event_sender: Mutex<Option<EventSender>>,
    tmp_seq: AtomicU64,
}

impl PlatformEffectsSink {
    /// Creates a sink that forwards OS effects to `platform`.
    #[must_use]
    pub fn new(platform: Arc<dyn Platform>, palette_path: Option<PathBuf>) -> Self {
        Self {
            platform,
            palette_path,
            refresh_hook: None,
            event_sender: Mutex::new(None),
            tmp_seq: AtomicU64::new(0),
        }
    }

    /// Attaches an optional callback invoked by [`DaemonEffectsSink::refresh_input`] after
    /// sleep/wake or keyboard attach.
    #[must_use]
    pub fn with_refresh_hook(mut self, hook: RefreshHook) -> Self {
        self.refresh_hook = Some(hook);
        self
    }
}

impl DaemonEffectsSink for PlatformEffectsSink {
    fn attach_event_sender(&self, sender: Arc<dyn Fn(DaemonEvent) + Send + Sync>) {
        let mut guard = self
            .event_sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let prev = guard.replace(sender);
        drop(guard);
        drop(prev);
    }

    fn sync_hyperkey(&self, spec: Option<HyperKeySpec>) -> Result<(), String> {
        self.platform.set_hyperkey(spec)
    }

    fn sync_hotkeys(&self, hotkeys: &BTreeSet<Hotkey>) -> Result<(), String> {
        let on_press = if hotkeys.is_empty() {
            None
        } else {
            self.event_sender
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
                .map(|send| {
                    Arc::new(move |hotkey: Hotkey| {
                        send(DaemonEvent::HotkeyPressed { hotkey });
                    }) as Arc<dyn Fn(Hotkey) + Send + Sync>
                })
        };
        self.platform.set_global_hotkeys(hotkeys.clone(), on_press)
    }

    fn activate_app(&self, target: &str) {
        if let Err(err) = self.platform.activate_app(target) {
            eprintln!("garyd: activate_app({target}) failed: {err}");
        }
    }

    fn persist_theme(&self, theme: &Theme) {
        let Some(ref path) = self.palette_path else {
            return;
        };
        if let Err(err) = write_palette_atomic(path, theme, &self.tmp_seq) {
            eprintln!("garyd: persist_theme({}) failed: {err}", path.display());
        }
    }

    fn refresh_input(&self) -> Result<(), String> {
        match &self.refresh_hook {
            Some(hook) => hook(),
            None => Ok(()),
        }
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
    RefreshAfterWake,
    Shutdown,
}

/// Handle to a running `garyd` Unix-socket server allowing event injection and clean shutdown.
pub struct DaemonHandle {
    socket_path: PathBuf,
    tx: mpsc::Sender<LoopCommand>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    loop_thread: Option<JoinHandle<()>>,
    // Held for the entire daemon lifetime after removing the socket; never unlinked.
    _lock_file: File,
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

    /// Publishes an updated display snapshot into `DaemonCore` (`BusTopic::Displays`).
    pub fn update_displays(&self, displays: Vec<DisplayInfo>) -> Result<(), String> {
        self.inject(DaemonEvent::UpdateDisplays { displays })
    }

    /// Schedules asynchronous input-tap re-enable and HID keyboard remap recovery on the effects
    /// worker thread.
    pub fn refresh_input(&self) -> Result<(), String> {
        self.tx
            .send(LoopCommand::RefreshAfterWake)
            .map_err(|_| "garyd event loop closed".to_owned())
    }

    /// Stops the listener, event loop, and effect worker and removes the Unix socket file.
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

fn lock_file_path(socket_path: &Path) -> PathBuf {
    let mut os = socket_path.as_os_str().to_owned();
    os.push(".lock");
    PathBuf::from(os)
}

fn acquire_instance_lock(socket_path: &Path) -> Result<File, String> {
    let lock_path = lock_file_path(socket_path);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("failed to open lockfile {}: {e}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(format!(
            "garyd already running (lock held on {})",
            lock_path.display()
        )),
        Err(TryLockError::Error(e)) => Err(format!("failed to lock {}: {e}", lock_path.display())),
    }
}

/// Starts a `garyd` Unix-socket server at `socket_path` with initial theme, `keys.toml`, and sink.
pub fn start_daemon(
    socket_path: PathBuf,
    initial_theme: Theme,
    keys: KeysConfig,
    sink: Arc<dyn DaemonEffectsSink>,
) -> Result<DaemonHandle, String> {
    start_daemon_with_keys_path(socket_path, initial_theme, keys, None, sink)
}

/// Starts a `garyd` Unix-socket server and optionally watches `keys_path` (mtime + inode) for
/// live reloads.
pub fn start_daemon_with_keys_path(
    socket_path: PathBuf,
    initial_theme: Theme,
    keys: KeysConfig,
    keys_path: Option<PathBuf>,
    sink: Arc<dyn DaemonEffectsSink>,
) -> Result<DaemonHandle, String> {
    if let Some(parent) = socket_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create socket dir {}: {e}", parent.display()))?;
    }

    let lock_file = acquire_instance_lock(&socket_path)?;
    match std::fs::remove_file(&socket_path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!(
                "failed to remove stale socket {}: {e}",
                socket_path.display()
            ));
        }
    }

    let listener = UnixListener::bind(&socket_path)
        .map_err(|e| format!("failed to bind {}: {e}", socket_path.display()))?;
    if let Err(e) = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600)) {
        drop(listener);
        drop(std::fs::remove_file(&socket_path));
        return Err(format!(
            "failed to set permissions on {}: {e}",
            socket_path.display()
        ));
    }
    listener
        .set_nonblocking(false)
        .map_err(|e| format!("failed to configure listener: {e}"))?;

    let (tx, rx) = mpsc::channel::<LoopCommand>();
    let stop = Arc::new(AtomicBool::new(false));
    let next_id = Arc::new(AtomicU64::new(1));

    let inject_tx = tx.clone();
    sink.attach_event_sender(Arc::new(move |event| {
        drop(inject_tx.send(LoopCommand::InjectEvent(event)));
    }));

    let (effects_tx, effects_rx) = mpsc::channel::<EffectCommand>();
    let worker_sink = Arc::clone(&sink);
    let worker_handle = thread::Builder::new()
        .name("garyd-effects".to_owned())
        .spawn(move || run_effects_worker(worker_sink, effects_rx))
        .map_err(|e| format!("failed to spawn garyd-effects thread: {e}"))?;

    let loop_thread = thread::Builder::new()
        .name("garyd-core".to_owned())
        .spawn(move || {
            run_event_loop(
                initial_theme,
                keys,
                keys_path,
                effects_tx,
                worker_handle,
                rx,
            )
        })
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
        _lock_file: lock_file,
    })
}

struct OutboundQueue {
    items: VecDeque<Arc<[u8]>>,
    pending_theme: Option<Arc<[u8]>>,
    closed: bool,
}

struct ClientOutbound {
    shared: Arc<(Mutex<OutboundQueue>, Condvar)>,
    stream: UnixStream,
}

impl ClientOutbound {
    fn spawn(client: ClientId, stream: UnixStream) -> Option<Self> {
        let Ok(mut write_stream) = stream.try_clone() else {
            drop(stream.shutdown(Shutdown::Both));
            return None;
        };
        let shared = Arc::new((
            Mutex::new(OutboundQueue {
                items: VecDeque::new(),
                pending_theme: None,
                closed: false,
            }),
            Condvar::new(),
        ));
        let worker_shared = Arc::clone(&shared);
        let spawned = thread::Builder::new()
            .name(format!("garyd-writer-{}", client.0))
            .spawn(move || {
                let (lock, cv) = &*worker_shared;
                loop {
                    let frame = {
                        let mut q = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        while q.items.is_empty() && q.pending_theme.is_none() && !q.closed {
                            q = cv.wait(q).unwrap_or_else(PoisonError::into_inner);
                        }
                        if let Some(bytes) = q.items.pop_front() {
                            bytes
                        } else if let Some(bytes) = q.pending_theme.take() {
                            bytes
                        } else {
                            break;
                        }
                    };
                    if write_stream.write_all(&frame).is_err() || write_stream.flush().is_err() {
                        drop(write_stream.shutdown(Shutdown::Both));
                        let mut q = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        q.closed = true;
                        break;
                    }
                }
            });
        if spawned.is_err() {
            drop(stream.shutdown(Shutdown::Both));
            return None;
        }
        Some(Self { shared, stream })
    }

    fn try_send(&self, bytes: Arc<[u8]>) -> bool {
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if q.closed {
            return false;
        }
        let needed = 1 + usize::from(q.pending_theme.is_some());
        if q.items.len() + needed > CLIENT_OUTBOUND_CAPACITY {
            return false;
        }
        if let Some(theme_bytes) = q.pending_theme.take() {
            q.items.push_back(theme_bytes);
        }
        q.items.push_back(bytes);
        cv.notify_one();
        true
    }

    fn try_send_theme(&self, bytes: Arc<[u8]>) -> bool {
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if q.closed {
            drop(q);
            return false;
        }
        let prev = q.pending_theme.replace(bytes);
        cv.notify_one();
        drop(q);
        drop(prev);
        true
    }

    fn shutdown(&self) {
        let (lock, cv) = &*self.shared;
        let (items, pending_theme) = {
            let mut q = lock.lock().unwrap_or_else(PoisonError::into_inner);
            q.closed = true;
            (std::mem::take(&mut q.items), q.pending_theme.take())
        };
        cv.notify_all();
        drop(items);
        drop(pending_theme);
        drop(self.stream.shutdown(Shutdown::Both));
    }
}

fn read_bounded_line(reader: &mut BufReader<UnixStream>, buf: &mut Vec<u8>) -> bool {
    buf.clear();
    loop {
        let max_to_read =
            u64::try_from((MAX_LINE_BYTES + 1).saturating_sub(buf.len())).unwrap_or(u64::MAX);
        match reader.by_ref().take(max_to_read).read_until(b'\n', buf) {
            Ok(0) => return !buf.is_empty(),
            Ok(_) => {
                if buf.len() > MAX_LINE_BYTES {
                    return false;
                }
                if buf.last() == Some(&b'\n') {
                    return true;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
}

fn handle_client_reader(client: ClientId, stream: UnixStream, tx: mpsc::Sender<LoopCommand>) {
    drop(stream.set_write_timeout(Some(Duration::from_millis(500))));
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let mut writer = Some(writer);
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::with_capacity(512);
    let mut greeted = false;

    while read_bounded_line(&mut reader, &mut buf) {
        let Ok(req) = serde_json::from_slice::<BusRequest>(&buf) else {
            continue;
        };
        if !greeted {
            let name = match req {
                BusRequest::Hello { name } => name,
                other => {
                    greeted = true;
                    let Some(w) = writer.take() else {
                        break;
                    };
                    if tx
                        .send(LoopCommand::ClientConnected {
                            client,
                            name: format!("client-{}", client.0),
                            writer: w,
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
            let Some(w) = writer.take() else {
                break;
            };
            if tx
                .send(LoopCommand::ClientConnected {
                    client,
                    name,
                    writer: w,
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

fn dispatch_effects(
    core: &mut DaemonCore,
    effects: Vec<DaemonEffect>,
    clients: &mut BTreeMap<ClientId, ClientOutbound>,
    effects_tx: &mpsc::Sender<EffectCommand>,
) {
    let mut queue = VecDeque::from(effects);
    let mut last_encoded: Option<(BusMessage, Arc<[u8]>)> = None;

    while let Some(effect) = queue.pop_front() {
        match effect {
            DaemonEffect::SendToClient { client, message } => {
                let Some(outbound) = clients.get(&client) else {
                    continue;
                };
                let is_theme = matches!(message, BusMessage::Theme { .. });
                let encoded = match last_encoded.as_ref() {
                    Some((prev, bytes)) if prev == &message => Arc::clone(bytes),
                    _ => {
                        let Ok(mut raw) = serde_json::to_vec(&message) else {
                            continue;
                        };
                        raw.push(b'\n');
                        let bytes: Arc<[u8]> = Arc::from(raw);
                        last_encoded = Some((message, Arc::clone(&bytes)));
                        bytes
                    }
                };
                let sent = if is_theme {
                    outbound.try_send_theme(encoded)
                } else {
                    outbound.try_send(encoded)
                };
                if !sent {
                    if let Some(outbound) = clients.remove(&client) {
                        outbound.shutdown();
                    }
                    queue.extend(core.step(DaemonEvent::ClientDisconnected { client }));
                }
            }
            DaemonEffect::SyncHyperKey { spec } => {
                drop(effects_tx.send(EffectCommand::SyncHyperKey(spec)));
            }
            DaemonEffect::SyncHotkeys { hotkeys } => {
                drop(effects_tx.send(EffectCommand::SyncHotkeys(hotkeys)));
            }
            DaemonEffect::ActivateApp { target } => {
                drop(effects_tx.send(EffectCommand::ActivateApp(target)));
            }
            DaemonEffect::PersistTheme { theme } => {
                drop(effects_tx.send(EffectCommand::PersistTheme(theme)));
            }
        }
    }

    if let Err(violation) = core.check_invariants() {
        eprintln!("garyd: invariant violation: {violation}");
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "imperative daemon runtime schedules periodic retry and keys.toml watch ticks"
)]
fn monotonic_now() -> std::time::Instant {
    std::time::Instant::now()
}

fn run_event_loop(
    initial_theme: Theme,
    keys: KeysConfig,
    keys_path: Option<PathBuf>,
    effects_tx: mpsc::Sender<EffectCommand>,
    worker_handle: JoinHandle<()>,
    rx: mpsc::Receiver<LoopCommand>,
) {
    let mut core = DaemonCore::new(initial_theme, keys);
    let mut clients: BTreeMap<ClientId, ClientOutbound> = BTreeMap::new();
    let mut keys_watcher = keys_path.map(KeysWatcher::new);
    let boot_fx = core.boot_effects();
    dispatch_effects(&mut core, boot_fx, &mut clients, &effects_tx);

    let mut next_tick = monotonic_now() + TICK_INTERVAL;

    loop {
        let remaining = next_tick.saturating_duration_since(monotonic_now());
        match rx.recv_timeout(remaining) {
            Ok(LoopCommand::ClientConnected {
                client,
                name,
                writer,
            }) => {
                let Some(outbound) = ClientOutbound::spawn(client, writer) else {
                    continue;
                };
                clients.insert(client, outbound);
                let fx = core.step(DaemonEvent::ClientConnected { client, name });
                dispatch_effects(&mut core, fx, &mut clients, &effects_tx);
            }
            Ok(LoopCommand::ClientDisconnected { client }) => {
                if let Some(outbound) = clients.remove(&client) {
                    outbound.shutdown();
                    let fx = core.step(DaemonEvent::ClientDisconnected { client });
                    dispatch_effects(&mut core, fx, &mut clients, &effects_tx);
                }
            }
            Ok(LoopCommand::ClientRequest { client, request }) => {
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
                    BusRequest::ActivateApp { bundle_id } => {
                        core.step(DaemonEvent::ActivateApp { client, bundle_id })
                    }
                    BusRequest::PublishCustom { topic, payload } => {
                        core.step(DaemonEvent::PublishCustom {
                            client,
                            topic,
                            payload,
                        })
                    }
                };
                dispatch_effects(&mut core, fx, &mut clients, &effects_tx);
            }
            Ok(LoopCommand::InjectEvent(event)) => {
                let fx = core.step(event);
                dispatch_effects(&mut core, fx, &mut clients, &effects_tx);
            }
            Ok(LoopCommand::RefreshAfterWake) => {
                drop(effects_tx.send(EffectCommand::RefreshAfterWake));
            }
            Ok(LoopCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                for (_, outbound) in std::mem::take(&mut clients) {
                    outbound.shutdown();
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        if monotonic_now() >= next_tick {
            next_tick = monotonic_now() + TICK_INTERVAL;
            drop(effects_tx.send(EffectCommand::RetryTick));
            if let Some(watcher) = keys_watcher.as_mut()
                && let Some(config) = watcher.poll_update()
            {
                let fx = core.step(DaemonEvent::LoadKeysConfig { config });
                dispatch_effects(&mut core, fx, &mut clients, &effects_tx);
            }
        }
    }

    drop(effects_tx.send(EffectCommand::Shutdown));
    drop(effects_tx);
    drop(worker_handle.join());
}
