//! Non-blocking bridge between `gary-bar` (`gary-shell`) and `garyd.sock`.
//!
//! When `garyd` is reachable, subscribes to [`BusTopic::Theme`] on a background reader thread
//! (zero idle wakeups) and publishes per-display [`DisplayInsets`] asynchronously via a dedicated
//! writer thread. When `garyd` is absent, falls back cleanly to standalone mode.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use gary_client::{BusMode, GaryClient, GaryWriter};
use gary_config::{Palette, Theme};
use gary_types::DisplayId;
use garyd_core::{BusMessage, BusTopic, DisplayInsets};

/// Connection mode of [`DaemonBridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonBridgeMode {
    /// Connected to a live `garyd` bus; receives theme updates and publishes insets.
    Connected,
    /// Standalone fallback (`garyd` was not reachable); `update_insets` is a no-op.
    Standalone,
}

enum BridgeState {
    Standalone {
        theme: Theme,
    },
    Connected {
        insets_tx: mpsc::Sender<BTreeMap<DisplayId, DisplayInsets>>,
        last_insets: Option<BTreeMap<DisplayId, DisplayInsets>>,
        shutdown_handle: GaryWriter,
        writer_thread: JoinHandle<()>,
        reader_thread: JoinHandle<()>,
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

    /// Connects to `garyd` at `socket_path`, or falls back to standalone mode loading `palette_path`.
    ///
    /// When connected, `on_theme` is invoked on a background thread for every [`BusMessage::Theme`]
    /// pushed by `garyd` (initial active theme, live previews, commits, and reverts).
    #[must_use]
    pub fn connect_or_standalone<F>(
        socket_path: &Path,
        palette_path: Option<&Path>,
        on_theme: F,
    ) -> Self
    where
        F: Fn(Theme, bool) + Send + Sync + 'static,
    {
        let mut client =
            match GaryClient::connect_or_standalone(socket_path, "gary-bar", palette_path) {
                BusMode::Connected(client) => client,
                BusMode::Standalone { theme } => return Self::standalone(theme),
            };

        if client.set_subscriptions(vec![BusTopic::Theme]).is_err() {
            return Self::standalone(load_standalone_theme(palette_path));
        }

        let Ok(mut writer) = client.try_clone_writer() else {
            return Self::standalone(load_standalone_theme(palette_path));
        };
        let Ok(shutdown_handle) = client.try_clone_writer() else {
            return Self::standalone(load_standalone_theme(palette_path));
        };

        let (insets_tx, insets_rx) = mpsc::channel::<BTreeMap<DisplayId, DisplayInsets>>();

        let Ok(writer_thread) = thread::Builder::new()
            .name("gary-daemon-writer".to_owned())
            .spawn(move || {
                while let Ok(insets) = insets_rx.recv() {
                    if writer.update_insets(insets).is_err() {
                        break;
                    }
                }
            })
        else {
            return Self::standalone(load_standalone_theme(palette_path));
        };

        let Ok(reader_thread) = thread::Builder::new()
            .name("gary-daemon-reader".to_owned())
            .spawn(move || {
                loop {
                    match client.read_message() {
                        Ok(Some(BusMessage::Theme { theme, preview })) => {
                            on_theme(theme, preview);
                        }
                        Ok(Some(_)) => {}
                        Ok(None) | Err(_) => break,
                    }
                }
            })
        else {
            drop(insets_tx);
            drop(writer_thread.join());
            return Self::standalone(load_standalone_theme(palette_path));
        };

        Self {
            state: BridgeState::Connected {
                insets_tx,
                last_insets: None,
                shutdown_handle,
                writer_thread,
                reader_thread,
            },
        }
    }

    /// Returns whether this bridge is connected to `garyd` or running standalone.
    #[must_use]
    pub const fn mode(&self) -> DaemonBridgeMode {
        match &self.state {
            BridgeState::Connected { .. } => DaemonBridgeMode::Connected,
            BridgeState::Standalone { .. } | BridgeState::Closed => DaemonBridgeMode::Standalone,
        }
    }

    /// Returns `true` when connected to a live `garyd` bus.
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        matches!(self.state, BridgeState::Connected { .. })
    }

    /// Returns the fallback theme loaded in standalone mode, or `None` when connected to `garyd`.
    #[must_use]
    pub const fn standalone_theme(&self) -> Option<&Theme> {
        match &self.state {
            BridgeState::Standalone { theme } => Some(theme),
            BridgeState::Connected { .. } | BridgeState::Closed => None,
        }
    }

    /// Publishes per-display reserved bar insets to `garyd` asynchronously, deduplicating unchanged maps.
    ///
    /// No-op in standalone mode.
    pub fn update_insets(&mut self, insets: BTreeMap<DisplayId, DisplayInsets>) {
        if let BridgeState::Connected {
            insets_tx,
            last_insets,
            ..
        } = &mut self.state
        {
            if last_insets.as_ref() == Some(&insets) {
                return;
            }
            *last_insets = Some(insets.clone());
            drop(insets_tx.send(insets));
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
        if let BridgeState::Connected {
            insets_tx,
            shutdown_handle,
            writer_thread,
            reader_thread,
            ..
        } = prev
        {
            drop(insets_tx);
            drop(writer_thread.join());
            drop(shutdown_handle.shutdown());
            drop(reader_thread.join());
        }
    }
}

fn load_standalone_theme(palette_path: Option<&Path>) -> Theme {
    let palette = palette_path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| Palette::parse_toml(&raw).ok())
        .unwrap_or_default();
    Theme::from_palette(&palette)
}
