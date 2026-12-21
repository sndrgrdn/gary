//! Pure, deterministic connection lifecycle and exponential backoff state machine.

use std::time::Duration;

use gary_types::{InvariantViolation, ensure};
use garyd_core::ClientId;

/// Initial delay before retrying a failed or dropped `garyd` connection.
pub const INITIAL_BACKOFF: Duration = Duration::from_millis(100);

/// Maximum delay between reconnect attempts.
pub const MAX_BACKOFF: Duration = Duration::from_secs(5);

/// Minimum connection uptime after which reconnect backoff resets to [`INITIAL_BACKOFF`].
pub const HEALTHY_RESET_THRESHOLD: Duration = Duration::from_secs(1);

/// Computes capped exponential reconnect backoff (`100ms -> 5s`) for zero-based `attempt`.
#[must_use]
pub fn backoff_for_attempt(attempt: u32) -> Duration {
    let shift = attempt.min(6);
    let multiplier = 1u32 << shift;
    INITIAL_BACKOFF.saturating_mul(multiplier).min(MAX_BACKOFF)
}

/// Connection phase of [`ReconnectStateMachine`] and [`crate::ClientSupervisor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    /// Attempting to establish a connection; `attempt` counts prior consecutive failures or
    /// short-lived connections.
    Connecting { attempt: u32 },
    /// Active connection established at monotonic offset `connected_at`.
    Connected {
        client_id: ClientId,
        connected_at: Duration,
        attempt: u32,
    },
    /// Waiting `backoff` after a failed or dropped connection before retrying.
    Reconnecting { attempt: u32, backoff: Duration },
    /// Stopped cleanly; no further connection attempts will be made.
    Stopped,
}

impl ConnectionState {
    /// Returns `true` when this state represents an active connection.
    #[must_use]
    pub const fn is_connected(self) -> bool {
        matches!(self, Self::Connected { .. })
    }

    /// Returns the assigned [`ClientId`] while connected.
    #[must_use]
    pub const fn client_id(self) -> Option<ClientId> {
        match self {
            Self::Connected { client_id, .. } => Some(client_id),
            Self::Connecting { .. } | Self::Reconnecting { .. } | Self::Stopped => None,
        }
    }
}

/// Input event for [`ReconnectStateMachine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionEvent {
    Connected { client_id: ClientId, now: Duration },
    ConnectFailed,
    Disconnected { now: Duration },
    RetryDue,
    Stop,
}

/// Output effect emitted by [`ReconnectStateMachine::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionEffect {
    AttemptConnect,
    EmitConnected { client_id: ClientId },
    EmitDisconnected,
    WaitAndReconnect { delay: Duration },
}

/// Pure, deterministic connection lifecycle and exponential backoff state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectStateMachine {
    state: ConnectionState,
}

impl Default for ReconnectStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl ReconnectStateMachine {
    /// Creates a state machine in [`ConnectionState::Connecting`] with `attempt: 0`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: ConnectionState::Connecting { attempt: 0 },
        }
    }

    /// Returns the current [`ConnectionState`].
    #[must_use]
    pub const fn state(&self) -> ConnectionState {
        self.state
    }

    /// Advances the machine by one event and returns effects for the driver to execute.
    #[must_use]
    pub fn step(&mut self, event: ConnectionEvent) -> Vec<ConnectionEffect> {
        match (self.state, event) {
            (
                ConnectionState::Connecting { attempt }
                | ConnectionState::Reconnecting { attempt, .. },
                ConnectionEvent::Connected { client_id, now },
            ) => {
                self.state = ConnectionState::Connected {
                    client_id,
                    connected_at: now,
                    attempt,
                };
                vec![ConnectionEffect::EmitConnected { client_id }]
            }
            (
                ConnectionState::Connecting { attempt }
                | ConnectionState::Reconnecting { attempt, .. },
                ConnectionEvent::ConnectFailed,
            ) => {
                let backoff = backoff_for_attempt(attempt);
                self.state = ConnectionState::Reconnecting {
                    attempt: attempt.saturating_add(1),
                    backoff,
                };
                vec![ConnectionEffect::WaitAndReconnect { delay: backoff }]
            }
            (
                ConnectionState::Connected {
                    connected_at,
                    attempt,
                    ..
                },
                ConnectionEvent::Disconnected { now },
            ) => {
                let prior_attempt = if now.saturating_sub(connected_at) >= HEALTHY_RESET_THRESHOLD {
                    0
                } else {
                    attempt
                };
                let backoff = backoff_for_attempt(prior_attempt);
                self.state = ConnectionState::Reconnecting {
                    attempt: prior_attempt.saturating_add(1),
                    backoff,
                };
                vec![
                    ConnectionEffect::EmitDisconnected,
                    ConnectionEffect::WaitAndReconnect { delay: backoff },
                ]
            }
            (ConnectionState::Reconnecting { attempt, .. }, ConnectionEvent::RetryDue) => {
                self.state = ConnectionState::Connecting { attempt };
                vec![ConnectionEffect::AttemptConnect]
            }
            (ConnectionState::Connected { .. }, ConnectionEvent::Stop) => {
                self.state = ConnectionState::Stopped;
                vec![ConnectionEffect::EmitDisconnected]
            }
            (
                ConnectionState::Connecting { .. } | ConnectionState::Reconnecting { .. },
                ConnectionEvent::Stop,
            ) => {
                self.state = ConnectionState::Stopped;
                Vec::new()
            }
            (
                ConnectionState::Stopped,
                ConnectionEvent::Connected { .. }
                | ConnectionEvent::ConnectFailed
                | ConnectionEvent::Disconnected { .. }
                | ConnectionEvent::RetryDue
                | ConnectionEvent::Stop,
            )
            | (
                ConnectionState::Connected { .. },
                ConnectionEvent::Connected { .. }
                | ConnectionEvent::ConnectFailed
                | ConnectionEvent::RetryDue,
            )
            | (
                ConnectionState::Connecting { .. } | ConnectionState::Reconnecting { .. },
                ConnectionEvent::Disconnected { .. },
            )
            | (ConnectionState::Connecting { .. }, ConnectionEvent::RetryDue) => Vec::new(),
        }
    }

    /// Verifies that the current state and backoff invariants hold.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        match self.state {
            ConnectionState::Reconnecting { attempt, backoff } => {
                ensure(attempt >= 1, "ReconnectStateMachine", || {
                    "reconnecting state must have attempt >= 1".to_owned()
                })?;
                ensure(
                    backoff >= INITIAL_BACKOFF && backoff <= MAX_BACKOFF,
                    "ReconnectStateMachine",
                    || {
                        format!(
                            "backoff {backoff:?} outside [{INITIAL_BACKOFF:?}, {MAX_BACKOFF:?}]"
                        )
                    },
                )?;
                let expected = backoff_for_attempt(attempt - 1);
                ensure(backoff == expected, "ReconnectStateMachine", || {
                    format!("backoff {backoff:?} != expected {expected:?} for attempt {attempt}")
                })?;
                Ok(())
            }
            ConnectionState::Connecting { .. }
            | ConnectionState::Connected { .. }
            | ConnectionState::Stopped => Ok(()),
        }
    }
}
