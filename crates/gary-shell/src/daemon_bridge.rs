//! Non-blocking bridge between `gary-bar` (`gary-shell`) and `garyd.sock`.
//!
//! Uses [`ClientSupervisor`] to maintain a persistent subscription to [`BusTopic::Theme`] with
//! exponential reconnect backoff, and publishes per-display [`DisplayInsets`] asynchronously via
//! a dedicated writer thread that caches and re-sends the latest insets on every (re)connect.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use gary_client::{
    ClientSender, ClientSupervisor, ConnectionState, SupervisorConfig, SupervisorEvent,
    load_standalone_theme,
};
use gary_config::Theme;
use gary_types::{DisplayId, InvariantViolation};
use garyd_core::{BusMessage, BusTopic, DisplayInsets};

/// Connection mode of [`DaemonBridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonBridgeMode {
    /// Connected to a live `garyd` bus; receives theme updates and publishes insets.
    Connected,
    /// Attempting initial connection to `garyd` in the background (fallback theme active).
    Connecting,
    /// Disconnected from `garyd`; reconnecting with exponential backoff in the background.
    Reconnecting,
    /// Explicitly standalone (`DaemonBridge::standalone`); no socket connection is attempted.
    Standalone,
    /// Bridge has been closed or dropped.
    Closed,
}

enum WriterCommand {
    Connected,
    UpdateInsets(BTreeMap<DisplayId, DisplayInsets>),
}

enum BridgeState {
    Standalone {
        theme: Theme,
    },
    Supervised {
        fallback_theme: Theme,
        supervisor: ClientSupervisor,
        writer_tx: mpsc::Sender<WriterCommand>,
        last_insets: Option<BTreeMap<DisplayId, DisplayInsets>>,
        writer_thread: JoinHandle<()>,
    },
    Closed,
}

/// Optional, non-blocking client bridge to `garyd.sock` for live theme sync and bar inset publishing.
pub struct DaemonBridge {
    state: BridgeState,
}

impl DaemonBridge {
    /// Creates an explicitly standalone bridge without attempting any socket connection.
    #[must_use]
    pub const fn standalone(theme: Theme) -> Self {
        Self {
            state: BridgeState::Standalone { theme },
        }
    }

    /// Connects to `garyd` at `socket_path` with background supervision and automatic reconnect.
    ///
    /// If `garyd` is already reachable, the bridge returns in [`DaemonBridgeMode::Connected`].
    /// Otherwise it loads `palette_path` as the fallback theme and reconnects in the background.
    /// `on_theme` is invoked on the supervisor thread for every [`BusMessage::Theme`] pushed by
    /// `garyd` (initial active theme, live previews, commits, and reverts).
    #[must_use]
    pub fn connect_or_standalone<F>(
        socket_path: &Path,
        palette_path: Option<&Path>,
        on_theme: F,
    ) -> Self
    where
        F: Fn(Theme, bool) + Send + Sync + 'static,
    {
        let fallback_theme = load_standalone_theme(palette_path);
        let (writer_tx, writer_rx) = mpsc::channel::<WriterCommand>();

        let config = SupervisorConfig::new(socket_path.to_path_buf(), "gary-bar")
            .with_subscriptions(vec![BusTopic::Theme]);
        let tx_for_events = writer_tx.clone();
        let supervisor = ClientSupervisor::connect_or_start(config, move |event| match event {
            SupervisorEvent::Connected { .. } => {
                drop(tx_for_events.send(WriterCommand::Connected));
            }
            SupervisorEvent::Message(BusMessage::Theme { theme, preview }) => {
                on_theme(theme, preview);
            }
            SupervisorEvent::Message(_) | SupervisorEvent::Disconnected => {}
        });

        let sender = supervisor.sender();
        let Ok(writer_thread) = thread::Builder::new()
            .name("gary-daemon-writer".to_owned())
            .spawn(move || run_writer_loop(&sender, &writer_rx))
        else {
            drop(supervisor);
            return Self::standalone(fallback_theme);
        };

        Self {
            state: BridgeState::Supervised {
                fallback_theme,
                supervisor,
                writer_tx,
                last_insets: None,
                writer_thread,
            },
        }
    }

    /// Returns the current [`DaemonBridgeMode`] reflecting live supervisor liveness.
    #[must_use]
    pub fn mode(&self) -> DaemonBridgeMode {
        match &self.state {
            BridgeState::Standalone { .. } => DaemonBridgeMode::Standalone,
            BridgeState::Supervised { supervisor, .. } => match supervisor.state() {
                ConnectionState::Connecting { .. } => DaemonBridgeMode::Connecting,
                ConnectionState::Connected { .. } => DaemonBridgeMode::Connected,
                ConnectionState::Reconnecting { .. } => DaemonBridgeMode::Reconnecting,
                ConnectionState::Stopped => DaemonBridgeMode::Closed,
            },
            BridgeState::Closed => DaemonBridgeMode::Closed,
        }
    }

    /// Returns `true` when connected to a live `garyd` bus.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.mode() == DaemonBridgeMode::Connected
    }

    /// Returns the fallback theme while standalone or not yet connected, or `None` when connected
    /// or closed.
    #[must_use]
    pub fn standalone_theme(&self) -> Option<&Theme> {
        match &self.state {
            BridgeState::Standalone { theme } => Some(theme),
            BridgeState::Supervised {
                fallback_theme,
                supervisor,
                ..
            } => match supervisor.state() {
                ConnectionState::Connecting { .. } | ConnectionState::Reconnecting { .. } => {
                    Some(fallback_theme)
                }
                ConnectionState::Connected { .. } | ConnectionState::Stopped => None,
            },
            BridgeState::Closed => None,
        }
    }

    /// Verifies invariants of the underlying supervisor state machine.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        match &self.state {
            BridgeState::Supervised { supervisor, .. } => supervisor.check_invariants(),
            BridgeState::Standalone { .. } | BridgeState::Closed => Ok(()),
        }
    }

    /// Publishes per-display reserved bar insets to `garyd` asynchronously, deduplicating
    /// unchanged maps and caching them for automatic resend after reconnect.
    ///
    /// No-op in standalone or closed mode.
    pub fn update_insets(&mut self, insets: BTreeMap<DisplayId, DisplayInsets>) {
        if let BridgeState::Supervised {
            writer_tx,
            last_insets,
            ..
        } = &mut self.state
        {
            if last_insets.as_ref() == Some(&insets) {
                return;
            }
            *last_insets = Some(insets.clone());
            drop(writer_tx.send(WriterCommand::UpdateInsets(insets)));
        }
    }

    /// Clears published insets on `garyd` (e.g. during clean shutdown).
    pub fn clear_insets(&mut self) {
        self.update_insets(BTreeMap::new());
    }
}

impl Drop for DaemonBridge {
    fn drop(&mut self) {
        let prev = std::mem::replace(&mut self.state, BridgeState::Closed);
        if let BridgeState::Supervised {
            mut supervisor,
            writer_tx,
            writer_thread,
            ..
        } = prev
        {
            // Stop the supervisor before joining the writer thread both so any in-flight write
            // unblocks immediately via socket shutdown and because the supervisor callback owns a
            // clone of writer_tx that must drop before writer_rx exits.
            supervisor.stop();
            drop(writer_tx);
            drop(writer_thread.join());
        }
    }
}

fn run_writer_loop(sender: &ClientSender, writer_rx: &mpsc::Receiver<WriterCommand>) {
    let mut cached_insets: Option<BTreeMap<DisplayId, DisplayInsets>> = None;

    while let Ok(cmd) = writer_rx.recv() {
        match cmd {
            WriterCommand::Connected => {}
            WriterCommand::UpdateInsets(insets) => {
                cached_insets = Some(insets);
            }
        }
        if let Some(insets) = &cached_insets {
            drop(sender.update_insets(insets.clone()));
        }
    }
}
