//! Pure deterministic `garyd` coordinator state machine.
//!
//! Invariants enforced on every transition:
//! - `ThemeState::Previewing { owner, .. }` always refers to a currently connected client.
//!   Disconnecting `owner` automatically reverts the preview and broadcasts the committed theme.
//! - Built-in `keys.toml` hotkeys take precedence over client claims; no hotkey has two active
//!   owners; disconnecting a client releases all of its hotkey claims and re-syncs the OS tap.
//! - Declarative `SetHotkeys` and `SetSubscriptions` replace the client's previous set atomically.

use std::collections::{BTreeMap, BTreeSet};

use gary_config::Theme;
use gary_types::{DisplayId, DisplayInfo, Hotkey, HyperKeySpec, InvariantViolation, ensure};

use crate::keys::{KeysConfig, ShortcutAction};
use crate::protocol::{BusMessage, BusTopic, ClientId, DisplayInsets, HotkeyBinding};

/// Explicit theme lifecycle state: illegal stuck-preview states are unrepresentable.
#[derive(Debug, Clone, PartialEq)]
pub enum ThemeState {
    Committed {
        theme: Theme,
    },
    Previewing {
        committed: Theme,
        preview: Theme,
        owner: ClientId,
    },
}

impl ThemeState {
    /// Returns the theme currently visible to clients (preview if active, else committed).
    #[must_use]
    pub fn active(&self) -> (&Theme, bool) {
        match self {
            Self::Committed { theme } => (theme, false),
            Self::Previewing { preview, .. } => (preview, true),
        }
    }

    /// Returns the committed theme on disk.
    #[must_use]
    pub fn committed(&self) -> &Theme {
        match self {
            Self::Committed { theme }
            | Self::Previewing {
                committed: theme, ..
            } => theme,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HotkeyOwner {
    Builtin,
    Client { client: ClientId, id: String },
}

#[derive(Debug, Clone, Default)]
struct ClientSession {
    name: String,
    subscriptions: BTreeSet<BusTopic>,
    hotkeys: BTreeMap<Hotkey, String>,
}

/// Deterministic input events processed by [`DaemonCore::step`].
#[derive(Debug, Clone, PartialEq)]
pub enum DaemonEvent {
    ClientConnected {
        client: ClientId,
        name: String,
    },
    ClientDisconnected {
        client: ClientId,
    },
    SetSubscriptions {
        client: ClientId,
        topics: Vec<BusTopic>,
    },
    SetHotkeys {
        client: ClientId,
        bindings: Vec<HotkeyBinding>,
    },
    HotkeyPressed {
        hotkey: Hotkey,
    },
    LoadKeysConfig {
        config: KeysConfig,
    },
    ThemePreview {
        client: ClientId,
        theme: Theme,
    },
    ThemeCommit {
        client: ClientId,
        theme: Theme,
    },
    ThemeRevert {
        client: ClientId,
    },
    UpdateDisplays {
        displays: Vec<DisplayInfo>,
    },
    UpdateInsets {
        client: ClientId,
        insets: BTreeMap<DisplayId, DisplayInsets>,
    },
    EmitAction {
        action: String,
    },
    ActivateApp {
        client: ClientId,
        bundle_id: String,
    },
    PublishCustom {
        client: ClientId,
        topic: String,
        payload: serde_json::Value,
    },
}

/// Pure side-effect data returned by [`DaemonCore::step`] for the imperative daemon shell to run.
#[derive(Debug, Clone, PartialEq)]
pub enum DaemonEffect {
    SendToClient {
        client: ClientId,
        message: BusMessage,
    },
    SyncHyperKey {
        spec: Option<HyperKeySpec>,
    },
    SyncHotkeys {
        hotkeys: BTreeSet<Hotkey>,
    },
    ActivateApp {
        target: String,
    },
    PersistTheme {
        theme: Theme,
    },
}

/// Pure deterministic core state of `garyd`.
#[derive(Debug, Clone)]
pub struct DaemonCore {
    keys: KeysConfig,
    theme: ThemeState,
    displays: Vec<DisplayInfo>,
    insets: Option<(ClientId, BTreeMap<DisplayId, DisplayInsets>)>,
    clients: BTreeMap<ClientId, ClientSession>,
    hotkey_owners: BTreeMap<Hotkey, HotkeyOwner>,
}

impl DaemonCore {
    /// Creates a new `DaemonCore` with initial committed theme and `keys.toml` config.
    #[must_use]
    pub fn new(theme: Theme, keys: KeysConfig) -> Self {
        let mut core = Self {
            keys,
            theme: ThemeState::Committed { theme },
            displays: Vec::new(),
            insets: None,
            clients: BTreeMap::new(),
            hotkey_owners: BTreeMap::new(),
        };
        core.rebuild_hotkey_index();
        core
    }

    /// Returns the initial sync effects to apply to the OS when `garyd` boots.
    #[must_use]
    pub fn boot_effects(&self) -> Vec<DaemonEffect> {
        vec![
            DaemonEffect::SyncHyperKey {
                spec: self.keys.hyper,
            },
            DaemonEffect::SyncHotkeys {
                hotkeys: self.active_hotkeys(),
            },
        ]
    }

    /// Returns the current [`ThemeState`].
    #[must_use]
    pub fn theme_state(&self) -> &ThemeState {
        &self.theme
    }

    /// Returns the currently active set of registered hotkeys (built-in union client claims).
    #[must_use]
    pub fn active_hotkeys(&self) -> BTreeSet<Hotkey> {
        self.hotkey_owners.keys().copied().collect()
    }

    /// Returns the number of currently connected clients.
    #[must_use]
    pub fn client_count(&self) -> usize {
        self.clients.len()
    }

    /// Verifies all structural invariants of [`DaemonCore`].
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if let ThemeState::Previewing { owner, .. } = &self.theme {
            ensure(self.clients.contains_key(owner), "DaemonCore", || {
                format!("theme preview owner {owner:?} is not connected")
            })?;
        }
        if let Some((owner, map)) = &self.insets {
            ensure(self.clients.contains_key(owner), "DaemonCore", || {
                format!("insets owner {owner:?} is not connected")
            })?;
            ensure(!map.is_empty(), "DaemonCore", || {
                "insets entry must be None when empty".to_owned()
            })?;
        }
        let mut expected_owners: BTreeMap<Hotkey, HotkeyOwner> = BTreeMap::new();
        for &hk in self.keys.shortcuts.keys() {
            expected_owners.insert(hk, HotkeyOwner::Builtin);
        }
        for (&cid, session) in &self.clients {
            for (&hk, id) in &session.hotkeys {
                ensure(!expected_owners.contains_key(&hk), "DaemonCore", || {
                    format!("duplicate active hotkey claim for {hk}")
                })?;
                expected_owners.insert(
                    hk,
                    HotkeyOwner::Client {
                        client: cid,
                        id: id.clone(),
                    },
                );
            }
        }
        ensure(self.hotkey_owners == expected_owners, "DaemonCore", || {
            "hotkey_owners index drifted from built-in + client claims".to_owned()
        })
    }

    /// Total deterministic transition function for `garyd`.
    #[must_use]
    pub fn step(&mut self, event: DaemonEvent) -> Vec<DaemonEffect> {
        let mut effects = Vec::new();
        match event {
            DaemonEvent::ClientConnected { client, name } => {
                let prev = self.clients.insert(
                    client,
                    ClientSession {
                        name,
                        subscriptions: BTreeSet::new(),
                        hotkeys: BTreeMap::new(),
                    },
                );
                if let Some(removed) = prev {
                    if !removed.hotkeys.is_empty() {
                        self.rebuild_hotkey_index();
                        effects.push(DaemonEffect::SyncHotkeys {
                            hotkeys: self.active_hotkeys(),
                        });
                    }
                    self.release_client_ownership(client, &mut effects);
                }
                effects.push(DaemonEffect::SendToClient {
                    client,
                    message: BusMessage::Welcome { client },
                });
            }
            DaemonEvent::ClientDisconnected { client } => {
                let Some(removed) = self.clients.remove(&client) else {
                    return effects;
                };
                if !removed.hotkeys.is_empty() {
                    self.rebuild_hotkey_index();
                    effects.push(DaemonEffect::SyncHotkeys {
                        hotkeys: self.active_hotkeys(),
                    });
                }
                self.release_client_ownership(client, &mut effects);
            }
            DaemonEvent::SetSubscriptions { client, topics } => {
                let Some(session) = self.clients.get_mut(&client) else {
                    return effects;
                };
                let next: BTreeSet<BusTopic> = topics.into_iter().collect();
                let added: Vec<BusTopic> =
                    next.difference(&session.subscriptions).cloned().collect();
                session.subscriptions = next;

                for topic in added {
                    match topic {
                        BusTopic::Theme => {
                            let (theme, preview) = self.theme.active();
                            effects.push(DaemonEffect::SendToClient {
                                client,
                                message: BusMessage::Theme {
                                    theme: theme.clone(),
                                    preview,
                                },
                            });
                        }
                        BusTopic::Displays => {
                            effects.push(DaemonEffect::SendToClient {
                                client,
                                message: BusMessage::Displays {
                                    displays: self.displays.clone(),
                                },
                            });
                        }
                        BusTopic::Insets => {
                            effects.push(DaemonEffect::SendToClient {
                                client,
                                message: BusMessage::Insets {
                                    insets: self
                                        .insets
                                        .as_ref()
                                        .map_or_else(BTreeMap::new, |(_, map)| map.clone()),
                                },
                            });
                        }
                        BusTopic::Actions | BusTopic::Custom(_) => {}
                    }
                }
            }
            DaemonEvent::SetHotkeys { client, bindings } => {
                let Some(my_name) = self.clients.get(&client).map(|s| s.name.clone()) else {
                    return effects;
                };
                // Check conflicts against built-in shortcuts and other connected clients.
                // Duplicate hotkeys within the same request keep the first binding.
                // A reconnecting client with the same non-empty name takes over from its stale socket.
                let mut accepted = BTreeMap::new();
                let mut takeovers: Vec<(ClientId, Hotkey)> = Vec::new();
                for binding in bindings {
                    if accepted.contains_key(&binding.hotkey) {
                        continue;
                    }
                    let conflict = match self.hotkey_owners.get(&binding.hotkey) {
                        Some(HotkeyOwner::Builtin) => Some("built-in keys.toml".to_owned()),
                        Some(HotkeyOwner::Client { client: other, .. }) => {
                            if *other == client {
                                None
                            } else {
                                let other_name = self
                                    .clients
                                    .get(other)
                                    .map_or("another client", |c| c.name.as_str());
                                if !my_name.is_empty() && other_name == my_name {
                                    takeovers.push((*other, binding.hotkey));
                                    None
                                } else {
                                    Some(other_name.to_owned())
                                }
                            }
                        }
                        None => None,
                    };
                    if let Some(holder) = conflict {
                        effects.push(DaemonEffect::SendToClient {
                            client,
                            message: BusMessage::Error {
                                message: format!(
                                    "hotkey {} already claimed by {holder}",
                                    binding.hotkey
                                ),
                            },
                        });
                    } else {
                        accepted.insert(binding.hotkey, binding.id);
                    }
                }
                let prev_hotkeys = self.active_hotkeys();
                for (other, hk) in takeovers {
                    if let Some(other_session) = self.clients.get_mut(&other) {
                        other_session.hotkeys.remove(&hk);
                    }
                    effects.push(DaemonEffect::SendToClient {
                        client: other,
                        message: BusMessage::Error {
                            message: format!("hotkey {hk} taken over by reconnecting {my_name}"),
                        },
                    });
                }
                if let Some(session) = self.clients.get_mut(&client) {
                    session.hotkeys = accepted;
                }
                self.rebuild_hotkey_index();
                let next_hotkeys = self.active_hotkeys();
                if next_hotkeys != prev_hotkeys {
                    effects.push(DaemonEffect::SyncHotkeys {
                        hotkeys: next_hotkeys,
                    });
                }
            }
            DaemonEvent::HotkeyPressed { hotkey } => {
                match self.hotkey_owners.get(&hotkey).cloned() {
                    Some(HotkeyOwner::Builtin) => {
                        if let Some(action) = self.keys.shortcuts.get(&hotkey).cloned() {
                            match action {
                                ShortcutAction::Activate(target) => {
                                    effects.push(DaemonEffect::ActivateApp { target });
                                }
                                ShortcutAction::Emit(action) => {
                                    self.broadcast_topic(
                                        &BusTopic::Actions,
                                        BusMessage::Action { action },
                                        &mut effects,
                                    );
                                }
                            }
                        }
                    }
                    Some(HotkeyOwner::Client { client, id }) => {
                        effects.push(DaemonEffect::SendToClient {
                            client,
                            message: BusMessage::Hotkey { id, hotkey },
                        });
                    }
                    None => {}
                }
            }
            DaemonEvent::LoadKeysConfig { config } => {
                let prev_hyper = self.keys.hyper;
                let prev_hotkeys = self.active_hotkeys();
                self.keys = config;
                // Evict any client hotkey now claimed by built-in keys.toml.
                let builtin_set: BTreeSet<Hotkey> = self.keys.shortcuts.keys().copied().collect();
                for (&cid, session) in &mut self.clients {
                    let evicted: Vec<Hotkey> = session
                        .hotkeys
                        .keys()
                        .copied()
                        .filter(|hk| builtin_set.contains(hk))
                        .collect();
                    for hk in evicted {
                        session.hotkeys.remove(&hk);
                        effects.push(DaemonEffect::SendToClient {
                            client: cid,
                            message: BusMessage::Error {
                                message: format!("hotkey {hk} preempted by keys.toml"),
                            },
                        });
                    }
                }
                self.rebuild_hotkey_index();
                if self.keys.hyper != prev_hyper {
                    effects.push(DaemonEffect::SyncHyperKey {
                        spec: self.keys.hyper,
                    });
                }
                let next_hotkeys = self.active_hotkeys();
                if next_hotkeys != prev_hotkeys {
                    effects.push(DaemonEffect::SyncHotkeys {
                        hotkeys: next_hotkeys,
                    });
                }
            }
            DaemonEvent::ThemePreview { client, theme } => {
                if !self.clients.contains_key(&client) {
                    return effects;
                }
                if let ThemeState::Previewing { owner, .. } = &self.theme
                    && !self.can_take_over(*owner, client)
                {
                    let holder = self
                        .clients
                        .get(owner)
                        .map_or("another client", |c| c.name.as_str());
                    effects.push(DaemonEffect::SendToClient {
                        client,
                        message: BusMessage::Error {
                            message: format!("theme preview already owned by {holder}"),
                        },
                    });
                    return effects;
                }
                let committed = self.theme.committed().clone();
                self.theme = ThemeState::Previewing {
                    committed,
                    preview: theme.clone(),
                    owner: client,
                };
                self.broadcast_topic(
                    &BusTopic::Theme,
                    BusMessage::Theme {
                        theme,
                        preview: true,
                    },
                    &mut effects,
                );
            }
            DaemonEvent::ThemeCommit { client, theme } => {
                if !self.clients.contains_key(&client) {
                    return effects;
                }
                self.theme = ThemeState::Committed {
                    theme: theme.clone(),
                };
                effects.push(DaemonEffect::PersistTheme {
                    theme: theme.clone(),
                });
                self.broadcast_topic(
                    &BusTopic::Theme,
                    BusMessage::Theme {
                        theme,
                        preview: false,
                    },
                    &mut effects,
                );
            }
            DaemonEvent::ThemeRevert { client } => {
                if matches!(&self.theme, ThemeState::Previewing { owner, .. } if *owner == client) {
                    let committed = self.theme.committed().clone();
                    self.theme = ThemeState::Committed {
                        theme: committed.clone(),
                    };
                    self.broadcast_topic(
                        &BusTopic::Theme,
                        BusMessage::Theme {
                            theme: committed,
                            preview: false,
                        },
                        &mut effects,
                    );
                }
            }
            DaemonEvent::UpdateDisplays { displays } => {
                if displays != self.displays {
                    self.displays = displays.clone();
                    self.broadcast_topic(
                        &BusTopic::Displays,
                        BusMessage::Displays { displays },
                        &mut effects,
                    );
                }
            }
            DaemonEvent::UpdateInsets { client, insets } => {
                if !self.clients.contains_key(&client) {
                    return effects;
                }
                if let Some((owner, _)) = &self.insets
                    && !self.can_take_over(*owner, client)
                {
                    let holder = self
                        .clients
                        .get(owner)
                        .map_or("another client", |c| c.name.as_str());
                    effects.push(DaemonEffect::SendToClient {
                        client,
                        message: BusMessage::Error {
                            message: format!("insets already owned by {holder}"),
                        },
                    });
                    return effects;
                }
                let changed = match &self.insets {
                    Some((_, current)) => current != &insets,
                    None => !insets.is_empty(),
                };
                self.insets = if insets.is_empty() {
                    None
                } else {
                    Some((client, insets.clone()))
                };
                if changed {
                    self.broadcast_topic(
                        &BusTopic::Insets,
                        BusMessage::Insets { insets },
                        &mut effects,
                    );
                }
            }
            DaemonEvent::EmitAction { action } => {
                self.broadcast_topic(
                    &BusTopic::Actions,
                    BusMessage::Action { action },
                    &mut effects,
                );
            }
            DaemonEvent::ActivateApp { client, bundle_id } => {
                if !self.clients.contains_key(&client) {
                    return effects;
                }
                if bundle_id.trim().is_empty() {
                    effects.push(DaemonEffect::SendToClient {
                        client,
                        message: BusMessage::Error {
                            message: "activateApp requires a non-empty bundleId".to_owned(),
                        },
                    });
                } else {
                    effects.push(DaemonEffect::ActivateApp { target: bundle_id });
                }
            }
            DaemonEvent::PublishCustom {
                client,
                topic,
                payload,
            } => {
                if !self.clients.contains_key(&client) {
                    return effects;
                }
                self.broadcast_topic(
                    &BusTopic::Custom(topic.clone()),
                    BusMessage::Custom { topic, payload },
                    &mut effects,
                );
            }
        }
        effects
    }

    fn can_take_over(&self, owner: ClientId, requester: ClientId) -> bool {
        if owner == requester {
            return true;
        }
        match (self.clients.get(&owner), self.clients.get(&requester)) {
            (Some(a), Some(b)) => !b.name.is_empty() && a.name == b.name,
            _ => false,
        }
    }

    fn release_client_ownership(&mut self, client: ClientId, effects: &mut Vec<DaemonEffect>) {
        if matches!(&self.theme, ThemeState::Previewing { owner, .. } if *owner == client) {
            let committed = self.theme.committed().clone();
            self.theme = ThemeState::Committed {
                theme: committed.clone(),
            };
            self.broadcast_topic(
                &BusTopic::Theme,
                BusMessage::Theme {
                    theme: committed,
                    preview: false,
                },
                effects,
            );
        }
        if matches!(&self.insets, Some((owner, _)) if *owner == client) {
            self.insets = None;
            self.broadcast_topic(
                &BusTopic::Insets,
                BusMessage::Insets {
                    insets: BTreeMap::new(),
                },
                effects,
            );
        }
    }

    fn rebuild_hotkey_index(&mut self) {
        self.hotkey_owners.clear();
        for &hk in self.keys.shortcuts.keys() {
            self.hotkey_owners.insert(hk, HotkeyOwner::Builtin);
        }
        for (&client, session) in &self.clients {
            for (&hk, id) in &session.hotkeys {
                self.hotkey_owners.entry(hk).or_insert(HotkeyOwner::Client {
                    client,
                    id: id.clone(),
                });
            }
        }
    }

    fn broadcast_topic(
        &self,
        topic: &BusTopic,
        message: BusMessage,
        effects: &mut Vec<DaemonEffect>,
    ) {
        for (&client, session) in &self.clients {
            if session.subscriptions.contains(topic) {
                effects.push(DaemonEffect::SendToClient {
                    client,
                    message: message.clone(),
                });
            }
        }
    }
}
