//! Reusable reconnecting supervisor for persistent `garyd` clients.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gary_types::{DisplayId, InvariantViolation, ensure};
use garyd_core::{BusMessage, BusRequest, BusTopic, ClientId, DisplayInsets, HotkeyBinding};

use crate::state::{ConnectionEffect, ConnectionEvent, ConnectionState, ReconnectStateMachine};
use crate::{ClientError, GaryClient, GaryWriter};

/// Delay before retrying `SetHotkeys` after `garyd` replies with a claim conflict error.
pub const HOTKEY_RETRY_DELAY: Duration = Duration::from_millis(100);

/// Maximum number of `SetHotkeys` retries per connection before surfacing the error.
pub const MAX_HOTKEY_RETRIES: u32 = 10;

/// Declarative connection and registration settings for [`ClientSupervisor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorConfig {
    pub socket_path: PathBuf,
    pub client_name: String,
    pub subscriptions: Vec<BusTopic>,
    pub hotkeys: Vec<HotkeyBinding>,
}

impl SupervisorConfig {
    /// Creates a config with empty subscriptions and hotkeys.
    #[must_use]
    pub fn new(socket_path: PathBuf, client_name: impl Into<String>) -> Self {
        Self {
            socket_path,
            client_name: client_name.into(),
            subscriptions: Vec::new(),
            hotkeys: Vec::new(),
        }
    }

    /// Sets the topics automatically re-subscribed on every connect/reconnect.
    #[must_use]
    pub fn with_subscriptions(mut self, subscriptions: Vec<BusTopic>) -> Self {
        self.subscriptions = subscriptions;
        self
    }

    /// Sets the hotkeys automatically re-claimed on every connect/reconnect.
    #[must_use]
    pub fn with_hotkeys(mut self, hotkeys: Vec<HotkeyBinding>) -> Self {
        self.hotkeys = hotkeys;
        self
    }
}

/// Lifecycle and bus message events delivered by [`ClientSupervisor`].
#[derive(Debug, Clone, PartialEq)]
pub enum SupervisorEvent {
    Connected { client_id: ClientId },
    Message(BusMessage),
    Disconnected,
}

enum HotkeyClaimState {
    None,
    Pending {
        retries: u32,
        saw_error: bool,
        fence_after_user_pongs: u64,
    },
    RetryScheduled {
        retries: u32,
        retry_at: Duration,
    },
    Claimed,
    Failed,
}

struct SharedInner {
    machine: ReconnectStateMachine,
    shutdown_handle: Option<GaryWriter>,
}

struct WriterSlot {
    writer: Option<GaryWriter>,
    user_pings_sent: u64,
}

struct Shared {
    inner: Mutex<SharedInner>,
    active_writer: Mutex<WriterSlot>,
    wake: Condvar,
}

impl Shared {
    fn new(
        machine: ReconnectStateMachine,
        writer: Option<GaryWriter>,
        shutdown: Option<GaryWriter>,
    ) -> Self {
        Self {
            inner: Mutex::new(SharedInner {
                machine,
                shutdown_handle: shutdown,
            }),
            active_writer: Mutex::new(WriterSlot {
                writer,
                user_pings_sent: 0,
            }),
            wake: Condvar::new(),
        }
    }

    fn is_stopped(&self) -> bool {
        matches!(self.state(), ConnectionState::Stopped)
    }

    fn state(&self) -> ConnectionState {
        self.inner
            .lock()
            .map_or(ConnectionState::Stopped, |guard| guard.machine.state())
    }

    fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| InvariantViolation::new("ClientSupervisor", "state lock poisoned"))?;
        guard.machine.check_invariants()?;
        ensure(
            guard.shutdown_handle.is_some() == guard.machine.state().is_connected(),
            "ClientSupervisor",
            || "shutdown_handle presence must match Connected state".to_owned(),
        )?;
        Ok(())
    }

    fn clear_active_writer(&self) {
        let Ok(mut guard) = self.active_writer.lock() else {
            return;
        };
        let old = guard.writer.take();
        guard.user_pings_sent = 0;
        drop(guard);
        drop(old);
    }

    fn send_hotkey_retry(&self, bindings: Vec<HotkeyBinding>) -> Result<u64, ClientError> {
        let mut guard = self.active_writer.lock().map_err(|_| ClientError::Closed)?;
        let Some(writer) = guard.writer.as_mut() else {
            return Err(ClientError::Closed);
        };
        writer.send(&BusRequest::SetHotkeys { bindings })?;
        writer.send(&BusRequest::Ping)?;
        Ok(guard.user_pings_sent)
    }

    fn transition_disconnected(&self, now: Duration) -> Vec<ConnectionEffect> {
        let Ok(mut guard) = self.inner.lock() else {
            self.clear_active_writer();
            return Vec::new();
        };
        let (old, effects) = if matches!(guard.machine.state(), ConnectionState::Stopped) {
            (None, Vec::new())
        } else {
            (
                guard.shutdown_handle.take(),
                guard.machine.step(ConnectionEvent::Disconnected { now }),
            )
        };
        drop(guard);
        drop(old);
        self.clear_active_writer();
        effects
    }

    fn transition_stopped(&self) -> Option<GaryWriter> {
        let Ok(mut guard) = self.inner.lock() else {
            return None;
        };
        let effects = guard.machine.step(ConnectionEvent::Stop);
        let handle = guard.shutdown_handle.take();
        self.wake.notify_all();
        drop(guard);
        drop(effects);
        handle
    }

    fn stop_and_clear(&self) {
        if let Some(handle) = self.transition_stopped() {
            drop(handle.shutdown());
        }
        self.clear_active_writer();
    }

    fn step_machine(&self, event: ConnectionEvent) -> Vec<ConnectionEffect> {
        self.inner
            .lock()
            .map_or_else(|_| Vec::new(), |mut guard| guard.machine.step(event))
    }

    fn wait_and_retry(&self, epoch: &Instant, delay: Duration) -> bool {
        let deadline = epoch.elapsed().saturating_add(delay);
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        loop {
            if matches!(guard.machine.state(), ConnectionState::Stopped) {
                return false;
            }
            let now = epoch.elapsed();
            if now >= deadline {
                let effects = guard.machine.step(ConnectionEvent::RetryDue);
                drop(guard);
                drop(effects);
                return true;
            }
            let remaining = deadline.saturating_sub(now);
            guard = match self.wake.wait_timeout(guard, remaining) {
                Ok((next, _)) => next,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }
}

/// Thread-safe handle routing outbound requests to the supervisor's active connection.
#[derive(Clone)]
pub struct ClientSender {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for ClientSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientSender")
            .field("state", &self.state())
            .finish()
    }
}

impl ClientSender {
    /// Sends one [`BusRequest`] over the active connection, or returns [`ClientError::Closed`]
    /// if disconnected.
    pub fn send(&self, req: &BusRequest) -> Result<(), ClientError> {
        let mut guard = self
            .shared
            .active_writer
            .lock()
            .map_err(|_| ClientError::Closed)?;
        let Some(writer) = guard.writer.as_mut() else {
            return Err(ClientError::Closed);
        };
        writer.send(req)?;
        if matches!(req, BusRequest::Ping) {
            guard.user_pings_sent = guard.user_pings_sent.saturating_add(1);
        }
        Ok(())
    }

    /// Publishes per-display reserved bar insets over the active connection.
    pub fn update_insets(
        &self,
        insets: BTreeMap<DisplayId, DisplayInsets>,
    ) -> Result<(), ClientError> {
        self.send(&BusRequest::UpdateInsets { insets })
    }

    /// Returns the supervisor's current [`ConnectionState`].
    #[must_use]
    pub fn state(&self) -> ConnectionState {
        self.shared.state()
    }

    /// Returns `true` when the supervisor has an active connection.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.state().is_connected()
    }

    /// Returns the active [`ClientId`] while connected.
    #[must_use]
    pub fn client_id(&self) -> Option<ClientId> {
        self.state().client_id()
    }
}

/// Background supervisor that maintains a persistent `garyd` connection with exponential backoff,
/// automatic re-subscription, and hotkey claim retries.
pub struct ClientSupervisor {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl ClientSupervisor {
    /// Starts supervising `config` asynchronously without blocking the caller on initial connect.
    #[must_use]
    pub fn start<F>(config: SupervisorConfig, on_event: F) -> Self
    where
        F: Fn(SupervisorEvent) + Send + 'static,
    {
        #[expect(
            clippy::disallowed_methods,
            reason = "OS client supervisor anchors monotonic clock at startup"
        )]
        let epoch = Instant::now();
        let shared = Arc::new(Shared::new(ReconnectStateMachine::new(), None, None));
        let thread = spawn_supervisor(Arc::clone(&shared), config, epoch, None, on_event);
        if thread.is_none() {
            shared.stop_and_clear();
        }
        Self { shared, thread }
    }

    /// Attempts one synchronous connect and registration before spawning the supervisor thread.
    ///
    /// If `garyd` is already listening, the returned supervisor is immediately in
    /// [`ConnectionState::Connected`]. Otherwise it starts in [`ConnectionState::Reconnecting`]
    /// and retries in the background.
    #[must_use]
    pub fn connect_or_start<F>(config: SupervisorConfig, on_event: F) -> Self
    where
        F: Fn(SupervisorEvent) + Send + 'static,
    {
        #[expect(
            clippy::disallowed_methods,
            reason = "OS client supervisor anchors monotonic clock at startup"
        )]
        let epoch = Instant::now();
        let mut machine = ReconnectStateMachine::new();
        if let Ok((client, has_hotkeys)) = connect_and_register(&config)
            && let (Ok(writer), Ok(shutdown)) =
                (client.try_clone_writer(), client.try_clone_writer())
        {
            drop(machine.step(ConnectionEvent::Connected {
                client_id: client.client_id(),
                now: epoch.elapsed(),
            }));
            let shared = Arc::new(Shared::new(machine, Some(writer), Some(shutdown)));
            let thread = spawn_supervisor(
                Arc::clone(&shared),
                config,
                epoch,
                Some((client, has_hotkeys)),
                on_event,
            );
            if thread.is_none() {
                shared.stop_and_clear();
            }
            return Self { shared, thread };
        }
        drop(machine.step(ConnectionEvent::ConnectFailed));
        let shared = Arc::new(Shared::new(machine, None, None));
        let thread = spawn_supervisor(Arc::clone(&shared), config, epoch, None, on_event);
        if thread.is_none() {
            shared.stop_and_clear();
        }
        Self { shared, thread }
    }

    /// Returns a cloneable thread-safe sender targeting the active connection.
    #[must_use]
    pub fn sender(&self) -> ClientSender {
        ClientSender {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Returns the current [`ConnectionState`].
    #[must_use]
    pub fn state(&self) -> ConnectionState {
        self.shared.state()
    }

    /// Returns `true` when connected to a live `garyd` bus.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.state().is_connected()
    }

    /// Verifies state machine invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.shared.check_invariants()
    }

    /// Stops reconnection, shuts down the active socket immediately, and joins the background
    /// thread. Calling `stop` more than once is a no-op.
    pub fn stop(&mut self) {
        if let Some(handle) = self.shared.transition_stopped() {
            drop(handle.shutdown());
        }
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
        self.shared.clear_active_writer();
    }
}

impl Drop for ClientSupervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn reconnect_delay(effects: &[ConnectionEffect]) -> Option<Duration> {
    effects.iter().find_map(|eff| match *eff {
        ConnectionEffect::WaitAndReconnect { delay } => Some(delay),
        ConnectionEffect::AttemptConnect
        | ConnectionEffect::EmitConnected { .. }
        | ConnectionEffect::EmitDisconnected => None,
    })
}

fn connect_and_register(config: &SupervisorConfig) -> Result<(GaryClient, bool), ClientError> {
    let mut client = GaryClient::connect(&config.socket_path, &config.client_name)?;
    if !config.subscriptions.is_empty() {
        client.set_subscriptions(config.subscriptions.clone())?;
    }
    let has_hotkeys = !config.hotkeys.is_empty();
    if has_hotkeys {
        client.set_hotkeys(config.hotkeys.clone())?;
        client.ping()?;
    }
    Ok((client, has_hotkeys))
}

fn spawn_supervisor<F>(
    shared: Arc<Shared>,
    config: SupervisorConfig,
    epoch: Instant,
    initial: Option<(GaryClient, bool)>,
    on_event: F,
) -> Option<JoinHandle<()>>
where
    F: Fn(SupervisorEvent) + Send + 'static,
{
    thread::Builder::new()
        .name(format!("{}-supervisor", config.client_name))
        .spawn(move || {
            run_supervisor(&shared, &config, &epoch, initial, &on_event);
        })
        .ok()
}

fn install_connection(shared: &Shared, client: &GaryClient, now: Duration) -> bool {
    let (Ok(writer), Ok(shutdown)) = (client.try_clone_writer(), client.try_clone_writer()) else {
        drop(shared.step_machine(ConnectionEvent::ConnectFailed));
        return false;
    };
    // Lock order: active_writer -> inner (no path acquires active_writer while holding inner).
    let Ok(mut writer_guard) = shared.active_writer.lock() else {
        return false;
    };
    let Ok(mut inner_guard) = shared.inner.lock() else {
        drop(writer_guard);
        return false;
    };
    if matches!(inner_guard.machine.state(), ConnectionState::Stopped) {
        drop(inner_guard);
        drop(writer_guard);
        return false;
    }
    let prev_writer = writer_guard.writer.replace(writer);
    writer_guard.user_pings_sent = 0;
    let prev_shutdown = inner_guard.shutdown_handle.replace(shutdown);
    let effects = inner_guard.machine.step(ConnectionEvent::Connected {
        client_id: client.client_id(),
        now,
    });
    drop(inner_guard);
    drop(writer_guard);
    drop(effects);
    drop(prev_shutdown);
    drop(prev_writer);
    true
}

fn run_supervisor<F>(
    shared: &Arc<Shared>,
    config: &SupervisorConfig,
    epoch: &Instant,
    mut initial: Option<(GaryClient, bool)>,
    on_event: &F,
) where
    F: Fn(SupervisorEvent),
{
    let mut connected_emitted = false;
    loop {
        if shared.is_stopped() {
            break;
        }
        if let ConnectionState::Reconnecting { backoff, .. } = shared.state() {
            if !shared.wait_and_retry(epoch, backoff) {
                break;
            }
            continue;
        }

        let (mut client, has_hotkeys, preinstalled) = match initial.take() {
            Some((client, has_hotkeys)) => (client, has_hotkeys, true),
            None => match connect_and_register(config) {
                Ok((client, has_hotkeys)) => (client, has_hotkeys, false),
                Err(_) => {
                    let effects = shared.step_machine(ConnectionEvent::ConnectFailed);
                    if let Some(delay) = reconnect_delay(&effects)
                        && !shared.wait_and_retry(epoch, delay)
                    {
                        break;
                    }
                    continue;
                }
            },
        };

        if !preinstalled && !install_connection(shared, &client, epoch.elapsed()) {
            drop(client.shutdown());
            if shared.is_stopped() {
                break;
            }
            continue;
        }
        if shared.is_stopped() {
            drop(client.shutdown());
            break;
        }

        on_event(SupervisorEvent::Connected {
            client_id: client.client_id(),
        });
        connected_emitted = true;

        read_connection_loop(shared, config, epoch, &mut client, has_hotkeys, on_event);
        drop(client.shutdown());
        drop(client);

        let effects = shared.transition_disconnected(epoch.elapsed());
        if shared.is_stopped() {
            break;
        }
        if effects
            .iter()
            .any(|eff| matches!(eff, ConnectionEffect::EmitDisconnected))
        {
            on_event(SupervisorEvent::Disconnected);
            connected_emitted = false;
        }
        if let Some(delay) = reconnect_delay(&effects)
            && !shared.wait_and_retry(epoch, delay)
        {
            break;
        }
    }

    shared.stop_and_clear();
    if connected_emitted {
        on_event(SupervisorEvent::Disconnected);
    }
}

fn read_connection_loop<F>(
    shared: &Arc<Shared>,
    config: &SupervisorConfig,
    epoch: &Instant,
    client: &mut GaryClient,
    has_hotkeys: bool,
    on_event: &F,
) where
    F: Fn(SupervisorEvent),
{
    let mut user_pongs_seen: u64 = 0;
    let mut claim_state = if has_hotkeys {
        HotkeyClaimState::Pending {
            retries: 0,
            saw_error: false,
            fence_after_user_pongs: 0,
        }
    } else {
        HotkeyClaimState::None
    };

    loop {
        if shared.is_stopped() {
            break;
        }

        if let HotkeyClaimState::RetryScheduled { retries, retry_at } = claim_state {
            let now = epoch.elapsed();
            if now >= retry_at {
                let Ok(fence_after_user_pongs) = shared.send_hotkey_retry(config.hotkeys.clone())
                else {
                    break;
                };
                claim_state = HotkeyClaimState::Pending {
                    retries,
                    saw_error: false,
                    fence_after_user_pongs,
                };
                if client.set_read_timeout(None).is_err() {
                    break;
                }
            } else if client
                .set_read_timeout(Some(retry_at.saturating_sub(now)))
                .is_err()
            {
                break;
            }
        }

        match client.read_message() {
            Ok(Some(msg)) => match claim_state {
                HotkeyClaimState::Pending {
                    retries,
                    saw_error,
                    fence_after_user_pongs,
                } => match msg {
                    BusMessage::Error { .. } => {
                        if retries == MAX_HOTKEY_RETRIES {
                            on_event(SupervisorEvent::Message(msg));
                        }
                        claim_state = HotkeyClaimState::Pending {
                            retries,
                            saw_error: true,
                            fence_after_user_pongs,
                        };
                    }
                    BusMessage::Pong => {
                        if user_pongs_seen < fence_after_user_pongs {
                            user_pongs_seen = user_pongs_seen.saturating_add(1);
                            on_event(SupervisorEvent::Message(BusMessage::Pong));
                        } else {
                            claim_state = if !saw_error {
                                HotkeyClaimState::Claimed
                            } else if retries < MAX_HOTKEY_RETRIES {
                                HotkeyClaimState::RetryScheduled {
                                    retries: retries.saturating_add(1),
                                    retry_at: epoch.elapsed().saturating_add(HOTKEY_RETRY_DELAY),
                                }
                            } else {
                                HotkeyClaimState::Failed
                            };
                        }
                    }
                    other => on_event(SupervisorEvent::Message(other)),
                },
                HotkeyClaimState::None
                | HotkeyClaimState::RetryScheduled { .. }
                | HotkeyClaimState::Claimed
                | HotkeyClaimState::Failed => {
                    if matches!(msg, BusMessage::Pong) {
                        user_pongs_seen = user_pongs_seen.saturating_add(1);
                    }
                    on_event(SupervisorEvent::Message(msg));
                }
            },
            Ok(None) => break,
            Err(ClientError::Io(ref err))
                if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
                    && matches!(claim_state, HotkeyClaimState::RetryScheduled { .. }) => {}
            Err(_) => break,
        }
    }
}
