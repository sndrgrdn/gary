//! Persistent bidirectional Unix-socket NDJSON bus server driving [`DaemonCore`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gary_config::Theme;
use gary_types::{Hotkey, HyperKeySpec, Platform};
use garyd_core::{
    BusMessage, BusRequest, ClientId, DaemonCore, DaemonEffect, DaemonEvent, KeysConfig,
};

const MAX_LINE_BYTES: usize = 1024 * 1024;
const CLIENT_OUTBOUND_CAPACITY: usize = 64;

/// Runtime hooks implemented by the OS adapter (or a test double) for [`DaemonHandle`].
pub trait DaemonEffectsSink: Send + Sync + 'static {
    fn attach_event_sender(&self, _sender: Arc<dyn Fn(DaemonEvent) + Send + Sync>) {}
    fn sync_hyperkey(&self, spec: Option<HyperKeySpec>);
    fn sync_hotkeys(&self, hotkeys: &BTreeSet<Hotkey>);
    fn activate_app(&self, target: &str);
    fn persist_theme(&self, theme: &Theme);
}

type EventSender = Arc<dyn Fn(DaemonEvent) + Send + Sync>;

/// Default sink backed by `Arc<dyn Platform>`.
pub struct PlatformEffectsSink {
    platform: Arc<dyn Platform>,
    palette_path: Option<PathBuf>,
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
            event_sender: Mutex::new(None),
            tmp_seq: AtomicU64::new(0),
        }
    }
}

fn format_palette_toml(theme: &Theme) -> String {
    let mut out = String::new();
    for (name, color) in &theme.colors {
        if !gary_types::is_valid_color_token(name) {
            continue;
        }
        out.push_str(name);
        out.push_str(" = \"");
        out.push_str(&color.to_hex());
        out.push_str("\"\n");
    }
    out
}

fn write_palette_atomic(path: &Path, theme: &Theme, seq: &AtomicU64) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("palette.toml");
    let n = seq.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{n}", std::process::id()));
    let content = format_palette_toml(theme);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    if let Err(err) = file
        .write_all(content.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        drop(std::fs::remove_file(&tmp_path));
        return Err(err);
    }
    drop(file);
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        drop(std::fs::remove_file(&tmp_path));
        return Err(err);
    }
    Ok(())
}

impl DaemonEffectsSink for PlatformEffectsSink {
    fn attach_event_sender(&self, sender: Arc<dyn Fn(DaemonEvent) + Send + Sync>) {
        if let Ok(mut guard) = self.event_sender.lock() {
            *guard = Some(sender);
        }
    }

    fn sync_hyperkey(&self, spec: Option<HyperKeySpec>) {
        if let Err(err) = self.platform.set_hyperkey(spec) {
            eprintln!("garyd: set_hyperkey failed: {err}");
        }
    }

    fn sync_hotkeys(&self, hotkeys: &BTreeSet<Hotkey>) {
        let on_press = if hotkeys.is_empty() {
            None
        } else {
            self.event_sender
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .map(|send| {
                    Arc::new(move |hotkey: Hotkey| {
                        send(DaemonEvent::HotkeyPressed { hotkey });
                    }) as Arc<dyn Fn(Hotkey) + Send + Sync>
                })
        };
        if let Err(err) = self.platform.set_global_hotkeys(hotkeys.clone(), on_press) {
            eprintln!("garyd: set_global_hotkeys failed: {err}");
        }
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

struct ClientOutbound {
    tx: mpsc::SyncSender<Vec<u8>>,
    stream: UnixStream,
}

impl ClientOutbound {
    fn spawn(client: ClientId, stream: UnixStream) -> Option<Self> {
        let Ok(mut write_stream) = stream.try_clone() else {
            drop(stream.shutdown(Shutdown::Both));
            return None;
        };
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(CLIENT_OUTBOUND_CAPACITY);
        let spawned = thread::Builder::new()
            .name(format!("garyd-writer-{}", client.0))
            .spawn(move || {
                while let Ok(bytes) = rx.recv() {
                    if write_stream.write_all(&bytes).is_err() || write_stream.flush().is_err() {
                        drop(write_stream.shutdown(Shutdown::Both));
                        break;
                    }
                }
            });
        if spawned.is_err() {
            drop(stream.shutdown(Shutdown::Both));
            return None;
        }
        Some(Self { tx, stream })
    }

    fn shutdown(&self) {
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
    sink: &Arc<dyn DaemonEffectsSink>,
) {
    let mut queue = VecDeque::from(effects);
    while let Some(effect) = queue.pop_front() {
        match effect {
            DaemonEffect::SendToClient { client, message } => {
                let Some(outbound) = clients.get(&client) else {
                    continue;
                };
                let Ok(mut bytes) = serde_json::to_vec(&message) else {
                    continue;
                };
                bytes.push(b'\n');
                if outbound.tx.try_send(bytes).is_err() {
                    if let Some(outbound) = clients.remove(&client) {
                        outbound.shutdown();
                    }
                    queue.extend(core.step(DaemonEvent::ClientDisconnected { client }));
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
    let mut clients: BTreeMap<ClientId, ClientOutbound> = BTreeMap::new();
    let boot_fx = core.boot_effects();
    dispatch_effects(&mut core, boot_fx, &mut clients, &sink);

    while let Ok(cmd) = rx.recv() {
        match cmd {
            LoopCommand::ClientConnected {
                client,
                name,
                writer,
            } => {
                let Some(outbound) = ClientOutbound::spawn(client, writer) else {
                    continue;
                };
                clients.insert(client, outbound);
                let fx = core.step(DaemonEvent::ClientConnected { client, name });
                dispatch_effects(&mut core, fx, &mut clients, &sink);
            }
            LoopCommand::ClientDisconnected { client } => {
                if let Some(outbound) = clients.remove(&client) {
                    outbound.shutdown();
                    let fx = core.step(DaemonEvent::ClientDisconnected { client });
                    dispatch_effects(&mut core, fx, &mut clients, &sink);
                }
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
                dispatch_effects(&mut core, fx, &mut clients, &sink);
            }
            LoopCommand::InjectEvent(event) => {
                let fx = core.step(event);
                dispatch_effects(&mut core, fx, &mut clients, &sink);
            }
            LoopCommand::Shutdown => {
                for (_, outbound) in std::mem::take(&mut clients) {
                    outbound.shutdown();
                }
                sink.sync_hyperkey(None);
                sink.sync_hotkeys(&BTreeSet::new());
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gary_config::Palette;
    use gary_types::Rgba;

    #[test]
    fn format_and_write_palette_skips_invalid_color_tokens() {
        let mut theme = Theme::from_palette(&Palette::default());
        let accent = Rgba::from_u8(0x12, 0x34, 0x56, 0xff);
        theme.colors.insert("accent".to_owned(), accent);
        theme
            .colors
            .insert("bad key".to_owned(), Rgba::from_u8(1, 2, 3, 255));
        theme
            .colors
            .insert("bad\"quote".to_owned(), Rgba::from_u8(4, 5, 6, 255));
        theme
            .colors
            .insert("bad=val\ninjected".to_owned(), Rgba::from_u8(7, 8, 9, 255));
        theme
            .colors
            .insert(String::new(), Rgba::from_u8(10, 11, 12, 255));
        theme
            .colors
            .insert("x".repeat(65), Rgba::from_u8(13, 14, 15, 255));

        let dir = std::env::temp_dir().join(format!(
            "garyd-palette-validate-test-{}",
            std::process::id()
        ));
        drop(std::fs::remove_dir_all(&dir));
        let path = dir.join("palette.toml");
        let seq = AtomicU64::new(0);

        write_palette_atomic(&path, &theme, &seq).expect("write palette");
        let raw = std::fs::read_to_string(&path).expect("read palette");
        let parsed = Palette::parse_toml(&raw).expect("palette.toml parses cleanly");

        assert_eq!(parsed.get("accent"), Some(accent));
        assert_eq!(parsed.get("bad key"), None);
        assert_eq!(parsed.get("bad\"quote"), None);
        assert_eq!(parsed.get("bad=val\ninjected"), None);
        assert_eq!(parsed.get(""), None);
        assert_eq!(parsed.get(&"x".repeat(65)), None);

        drop(std::fs::remove_dir_all(&dir));
    }
}
