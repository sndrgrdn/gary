use std::collections::{BTreeMap, BTreeSet};

use gary_config::{Palette, Theme};
use gary_types::{Hotkey, Rgba};
use garyd_core::{
    BusMessage, BusTopic, ClientId, DaemonCore, DaemonEffect, DaemonEvent, HotkeyBinding,
    KeysConfig, ThemeState,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

const CLIENT_IDS: [u64; 3] = [1, 2, 3];
const HOTKEY_SPECS: [&str; 3] = ["cmd+space", "hyper+return", "ctrl+alt+t"];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum DaemonAction {
    Connect { client: u64 },
    Disconnect { client: u64 },
    SubscribeTheme { client: u64 },
    UnsubscribeAll { client: u64 },
    SetHotkeys { client: u64, mask: u8 },
    HotkeyPressed { key_idx: u8 },
    LoadKeysConfig { profile: u8 },
    ThemePreview { client: u64, theme_idx: u8 },
    ThemeCommit { client: u64, theme_idx: u8 },
    ThemeRevert { client: u64 },
}

fn make_theme(idx: u8) -> Result<Theme, Failure> {
    let mut theme = Theme::from_palette(&Palette::default());
    match idx {
        1 => {
            theme
                .colors
                .insert("accent".to_owned(), Rgba::from_u8(0xff, 0x55, 0x00, 0xff));
            theme.bar.height = 36.0;
        }
        2 => {
            let light = Palette::parse_toml(
                "background = \"#f5f5f7\"\nforeground = \"#1d1d1f\"\naccent = \"#0071e3\"\ngood = \"#1e8e3e\"\nwarn = \"#b45309\"\nbad = \"#c5221f\"\nmuted = \"#6e6e73\"\nsurface = \"#ffffff\"\n",
            )
            .map_err(|e| Failure::assert("daemon-light-palette-parse", e.to_string()))?;
            theme = Theme::from_palette(&light);
            theme.bar.height = 40.0;
        }
        _ => {}
    }
    Ok(theme)
}

fn make_keys_config(profile: u8) -> Result<KeysConfig, Failure> {
    let raw = match profile {
        1 => {
            r#"
[shortcuts]
"hyper+return" = { activate = "com.superlogical.rex" }
"#
        }
        2 => {
            r#"
[shortcuts]
"hyper+return" = { activate = "com.superlogical.rex" }
"ctrl+alt+t" = { emit = "toggle-panel" }
"#
        }
        _ => "",
    };
    KeysConfig::parse_toml(raw).map_err(|e| Failure::assert("keys-config", e.to_string()))
}

fn hotkey_at(idx: u8) -> Result<Hotkey, Failure> {
    let raw = HOTKEY_SPECS
        .get(usize::from(idx))
        .copied()
        .unwrap_or(HOTKEY_SPECS[0]);
    Hotkey::parse(raw).map_err(|e| Failure::assert("hotkey", e.to_string()))
}

pub struct DaemonCoreApp {
    core: DaemonCore,
    connected: BTreeSet<ClientId>,
    theme_subscribers: BTreeSet<ClientId>,
    client_hotkeys: BTreeMap<ClientId, BTreeSet<Hotkey>>,
    builtin_hotkeys: BTreeSet<Hotkey>,
    synced_hotkeys: BTreeSet<Hotkey>,
}

impl DaemonCoreApp {
    fn open() -> Result<Self, Failure> {
        let keys = make_keys_config(1)?;
        let builtin_hotkeys: BTreeSet<Hotkey> = keys.shortcuts.keys().copied().collect();
        let core = DaemonCore::new(make_theme(0)?, keys);
        let mut synced_hotkeys = BTreeSet::new();
        for effect in core.boot_effects() {
            if let DaemonEffect::SyncHotkeys { hotkeys } = effect {
                synced_hotkeys = hotkeys;
            }
        }
        Ok(Self {
            core,
            connected: BTreeSet::new(),
            theme_subscribers: BTreeSet::new(),
            client_hotkeys: BTreeMap::new(),
            builtin_hotkeys,
            synced_hotkeys,
        })
    }

    fn apply(&mut self, action: DaemonAction) -> Result<Value, Failure> {
        let prev_theme = self.core.theme_state().clone();

        let (event, next_builtins) = match action.clone() {
            DaemonAction::Connect { client } => (
                DaemonEvent::ClientConnected {
                    client: ClientId(client),
                    name: format!("client-{client}"),
                },
                None,
            ),
            DaemonAction::Disconnect { client } => (
                DaemonEvent::ClientDisconnected {
                    client: ClientId(client),
                },
                None,
            ),
            DaemonAction::SubscribeTheme { client } => (
                DaemonEvent::SetSubscriptions {
                    client: ClientId(client),
                    topics: vec![BusTopic::Theme, BusTopic::Actions],
                },
                None,
            ),
            DaemonAction::UnsubscribeAll { client } => (
                DaemonEvent::SetSubscriptions {
                    client: ClientId(client),
                    topics: Vec::new(),
                },
                None,
            ),
            DaemonAction::SetHotkeys { client, mask } => {
                let mut bindings = Vec::new();
                for bit in 0u8..3 {
                    if (mask & (1 << bit)) != 0 {
                        bindings.push(HotkeyBinding::new(format!("hk-{bit}"), hotkey_at(bit)?));
                    }
                }
                (
                    DaemonEvent::SetHotkeys {
                        client: ClientId(client),
                        bindings,
                    },
                    None,
                )
            }
            DaemonAction::HotkeyPressed { key_idx } => (
                DaemonEvent::HotkeyPressed {
                    hotkey: hotkey_at(key_idx)?,
                },
                None,
            ),
            DaemonAction::LoadKeysConfig { profile } => {
                let config = make_keys_config(profile)?;
                let builtins: BTreeSet<Hotkey> = config.shortcuts.keys().copied().collect();
                (DaemonEvent::LoadKeysConfig { config }, Some(builtins))
            }
            DaemonAction::ThemePreview { client, theme_idx } => (
                DaemonEvent::ThemePreview {
                    client: ClientId(client),
                    theme: make_theme(theme_idx)?,
                },
                None,
            ),
            DaemonAction::ThemeCommit { client, theme_idx } => (
                DaemonEvent::ThemeCommit {
                    client: ClientId(client),
                    theme: make_theme(theme_idx)?,
                },
                None,
            ),
            DaemonAction::ThemeRevert { client } => (
                DaemonEvent::ThemeRevert {
                    client: ClientId(client),
                },
                None,
            ),
        };

        let effects = self.core.step(event);

        // Update shadow state for connected clients, theme subscribers, built-ins, and synced OS tap.
        match &action {
            DaemonAction::Connect { client } => {
                let cid = ClientId(*client);
                self.connected.insert(cid);
                self.theme_subscribers.remove(&cid);
                self.client_hotkeys.remove(&cid);
            }
            DaemonAction::Disconnect { client } => {
                let cid = ClientId(*client);
                self.connected.remove(&cid);
                self.theme_subscribers.remove(&cid);
                self.client_hotkeys.remove(&cid);
            }
            DaemonAction::SubscribeTheme { client } => {
                let cid = ClientId(*client);
                if self.connected.contains(&cid) {
                    self.theme_subscribers.insert(cid);
                }
            }
            DaemonAction::UnsubscribeAll { client } => {
                self.theme_subscribers.remove(&ClientId(*client));
            }
            DaemonAction::SetHotkeys { client, mask } => {
                let cid = ClientId(*client);
                if self.connected.contains(&cid) {
                    let mut accepted = BTreeSet::new();
                    let mut conflicts = 0usize;
                    for bit in 0u8..3 {
                        if (mask & (1 << bit)) != 0 {
                            let hk = hotkey_at(bit)?;
                            let taken_by_other = self.client_hotkeys.iter().any(|(other, keys)| {
                                *other != cid
                                    && self.connected.contains(other)
                                    && keys.contains(&hk)
                            });
                            if self.builtin_hotkeys.contains(&hk) || taken_by_other {
                                conflicts += 1;
                            } else {
                                accepted.insert(hk);
                            }
                        }
                    }
                    let err_count = effects
                        .iter()
                        .filter(|fx| {
                            matches!(
                                fx,
                                DaemonEffect::SendToClient {
                                    client: target,
                                    message: BusMessage::Error { .. },
                                } if *target == cid
                            )
                        })
                        .count();
                    if err_count != conflicts {
                        return Err(Failure::mismatch(
                            "hotkey-conflict-error-count",
                            conflicts,
                            err_count,
                        ));
                    }
                    self.client_hotkeys.insert(cid, accepted);
                }
            }
            _ => {}
        }
        if let Some(builtins) = next_builtins {
            self.builtin_hotkeys = builtins;
            for keys in self.client_hotkeys.values_mut() {
                keys.retain(|hk| !self.builtin_hotkeys.contains(hk));
            }
        }
        for effect in &effects {
            if let DaemonEffect::SyncHotkeys { hotkeys } = effect {
                self.synced_hotkeys = hotkeys.clone();
            }
            if let DaemonEffect::SendToClient { client, .. } = effect
                && !self.connected.contains(client)
            {
                return Err(Failure::assert(
                    "send-to-disconnected-client",
                    format!("emitted SendToClient for disconnected {client:?} on {action:?}"),
                ));
            }
        }

        // Verify OS tap sync never drifts from DaemonCore's active hotkey set.
        if self.synced_hotkeys != self.core.active_hotkeys() {
            return Err(Failure::assert(
                "hotkey-tap-drift",
                format!(
                    "synced OS hotkeys {:?} != core active hotkeys {:?}",
                    self.synced_hotkeys,
                    self.core.active_hotkeys()
                ),
            ));
        }

        // Verify preview auto-revert when preview owner disconnects.
        if let DaemonAction::Disconnect { client } = action
            && let ThemeState::Previewing {
                owner, committed, ..
            } = &prev_theme
        {
            let cid = ClientId(client);
            if *owner == cid {
                let expected = ThemeState::Committed {
                    theme: committed.clone(),
                };
                if self.core.theme_state() != &expected {
                    return Err(Failure::assert(
                        "preview-not-reverted-on-owner-disconnect",
                        "disconnecting preview owner did not revert to committed theme",
                    ));
                }
                for &sub in &self.theme_subscribers {
                    let received = effects.iter().any(|fx| {
                        matches!(
                            fx,
                            DaemonEffect::SendToClient {
                                client: target,
                                message: BusMessage::Theme { theme, preview: false },
                            } if *target == sub && theme == committed
                        )
                    });
                    if !received {
                        return Err(Failure::assert(
                            "revert-broadcast-missing",
                            format!("subscriber {sub:?} missed Theme revert on owner disconnect"),
                        ));
                    }
                }
            } else if !matches!(
                self.core.theme_state(),
                ThemeState::Previewing { owner: cur, .. } if cur == owner
            ) {
                return Err(Failure::assert(
                    "non-owner-disconnect-reverted-preview",
                    "disconnecting a non-owner client reverted active theme preview",
                ));
            }
        }

        // Verify ThemeRevert by a non-owner never reverts an active preview.
        if let DaemonAction::ThemeRevert { client } = action
            && let ThemeState::Previewing { owner, .. } = &prev_theme
            && *owner != ClientId(client)
            && !matches!(
                self.core.theme_state(),
                ThemeState::Previewing { owner: cur, .. } if cur == owner
            )
        {
            return Err(Failure::assert(
                "non-owner-revert-cleared-preview",
                "ThemeRevert by non-owner cleared active theme preview",
            ));
        }

        // Verify ThemeCommit by a connected client persists and exits Previewing.
        if let DaemonAction::ThemeCommit { client, .. } = action
            && self.connected.contains(&ClientId(client))
        {
            let persisted = effects
                .iter()
                .any(|fx| matches!(fx, DaemonEffect::PersistTheme { .. }));
            if !persisted {
                return Err(Failure::assert(
                    "commit-missing-persist",
                    "ThemeCommit by connected client did not emit PersistTheme",
                ));
            }
            if !matches!(self.core.theme_state(), ThemeState::Committed { .. }) {
                return Err(Failure::assert(
                    "commit-left-previewing",
                    "ThemeCommit did not transition ThemeState to Committed",
                ));
            }
        }

        // Verify ThemePreview broadcast reaches all connected theme subscribers when accepted,
        // and rejects with BusMessage::Error without stealing ownership when another client owns it.
        if let DaemonAction::ThemePreview { client, theme_idx } = action
            && self.connected.contains(&ClientId(client))
        {
            let cid = ClientId(client);
            let blocked_by_other = matches!(
                &prev_theme,
                ThemeState::Previewing { owner, .. } if *owner != cid
            );
            if blocked_by_other {
                let got_error = effects.iter().any(|fx| {
                    matches!(
                        fx,
                        DaemonEffect::SendToClient {
                            client: target,
                            message: BusMessage::Error { .. },
                        } if *target == cid
                    )
                });
                if !got_error {
                    return Err(Failure::assert(
                        "preview-takeover-missing-error",
                        format!("client {client} preview blocked by another owner without Error"),
                    ));
                }
            } else {
                let expected_theme = make_theme(theme_idx)?;
                for &sub in &self.theme_subscribers {
                    let received = effects.iter().any(|fx| {
                        matches!(
                            fx,
                            DaemonEffect::SendToClient {
                                client: target,
                                message: BusMessage::Theme { theme, preview: true },
                            } if *target == sub && theme == &expected_theme
                        )
                    });
                    if !received {
                        return Err(Failure::assert(
                            "preview-broadcast-missing",
                            format!("subscriber {sub:?} missed ThemePreview from client {client}"),
                        ));
                    }
                }
            }
        }

        // Verify built-in hotkeys take precedence on HotkeyPressed, and client hotkeys route
        // strictly to the owning client(s) while preserving partial-disconnect isolation.
        if let DaemonAction::HotkeyPressed { key_idx } = action {
            let hk = hotkey_at(key_idx)?;
            if self.builtin_hotkeys.contains(&hk) {
                if effects.iter().any(|fx| {
                    matches!(
                        fx,
                        DaemonEffect::SendToClient {
                            message: BusMessage::Hotkey { .. },
                            ..
                        }
                    )
                }) {
                    return Err(Failure::assert(
                        "builtin-hotkey-routed-to-client",
                        format!("built-in hotkey {hk} was routed as client Hotkey message"),
                    ));
                }
            } else {
                let owners: BTreeSet<ClientId> = self
                    .client_hotkeys
                    .iter()
                    .filter(|(cid, keys)| self.connected.contains(cid) && keys.contains(&hk))
                    .map(|(cid, _)| *cid)
                    .collect();
                let sent_to: BTreeSet<ClientId> = effects
                    .iter()
                    .filter_map(|fx| match fx {
                        DaemonEffect::SendToClient {
                            client,
                            message: BusMessage::Hotkey { .. },
                        } => Some(*client),
                        _ => None,
                    })
                    .collect();
                if !sent_to.is_subset(&owners) {
                    return Err(Failure::assert(
                        "hotkey-routed-to-non-owner",
                        format!(
                            "hotkey {hk} sent to {sent_to:?}, expected subset of owners {owners:?}"
                        ),
                    ));
                }
                if !owners.is_empty() && sent_to.is_empty() {
                    return Err(Failure::assert(
                        "hotkey-dropped-for-owner",
                        format!("hotkey {hk} has owners {owners:?} but was not routed"),
                    ));
                }
            }
        }

        // Partial-disconnect cleanup: active_hotkeys must match builtins + remaining clients' keys.
        let mut expected_active = self.builtin_hotkeys.clone();
        for (cid, keys) in &self.client_hotkeys {
            if self.connected.contains(cid) {
                expected_active.extend(keys.iter().copied());
            }
        }
        if self.core.active_hotkeys() != expected_active {
            return Err(Failure::assert(
                "active-hotkeys-shadow-mismatch",
                format!(
                    "core active hotkeys {:?} != expected {:?}",
                    self.core.active_hotkeys(),
                    expected_active
                ),
            ));
        }

        // When all clients are disconnected: zero leaked client hotkeys and no stuck preview.
        if self.connected.is_empty() {
            if self.core.active_hotkeys() != self.builtin_hotkeys {
                return Err(Failure::assert(
                    "leaked-client-hotkeys",
                    format!(
                        "active hotkeys {:?} != built-in {:?} with 0 clients connected",
                        self.core.active_hotkeys(),
                        self.builtin_hotkeys
                    ),
                ));
            }
            if !matches!(self.core.theme_state(), ThemeState::Committed { .. }) {
                return Err(Failure::assert(
                    "stuck-theme-preview",
                    "ThemeState remained Previewing with 0 clients connected",
                ));
            }
        }

        Ok(json!({
            "clients": self.core.client_count(),
            "hotkeys": self.core.active_hotkeys().len(),
            "previewing": matches!(self.core.theme_state(), ThemeState::Previewing { .. }),
            "effects": effects.len(),
        }))
    }
}

struct DaemonCoreHost;

impl Host for DaemonCoreHost {
    type App = DaemonCoreApp;
    type Action = DaemonAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<DaemonCoreApp, Failure> {
        DaemonCoreApp::open()
    }

    fn act(
        &self,
        app: &mut DaemonCoreApp,
        action: DaemonAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &DaemonCoreApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "clients": app.core.client_count(),
            "hotkeys": app.core.active_hotkeys().len(),
            "previewing": matches!(app.core.theme_state(), ThemeState::Previewing { .. }),
        }))
    }
}

pub struct DaemonCoreTest;

impl Test for DaemonCoreTest {
    type State = ();
    type Action = DaemonAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "daemon-core".to_owned(),
            description: Some(
                "DaemonCore invariants, connection-scoped hotkey cleanup, and theme preview auto-revert"
                    .to_owned(),
            ),
            max_steps: Some(40),
            bug: None,
            services: None,
            hosts: vec!["daemon".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("daemon", DaemonCoreHost)
    }

    fn state(&self) {}

    fn choices(&self, w: &World<'_, ()>) -> Vec<Choice<DaemonAction>> {
        let app = w.app::<DaemonCoreApp>("daemon");
        let mut out = Vec::new();
        for cid in CLIENT_IDS {
            if !app.connected.contains(&ClientId(cid)) {
                out.push(Choice::exact(DaemonAction::Connect { client: cid }).weight(3));
            } else {
                out.push(Choice::exact(DaemonAction::Disconnect { client: cid }).weight(3));
                out.push(Choice::exact(DaemonAction::SubscribeTheme { client: cid }).weight(2));
                out.push(Choice::exact(DaemonAction::UnsubscribeAll { client: cid }));
                for mask in [0u8, 1, 2, 3, 5, 7] {
                    out.push(Choice::exact(DaemonAction::SetHotkeys {
                        client: cid,
                        mask,
                    }));
                }
                for theme_idx in 0u8..3 {
                    out.push(
                        Choice::exact(DaemonAction::ThemePreview {
                            client: cid,
                            theme_idx,
                        })
                        .weight(2),
                    );
                    out.push(Choice::exact(DaemonAction::ThemeCommit {
                        client: cid,
                        theme_idx,
                    }));
                }
                out.push(Choice::exact(DaemonAction::ThemeRevert { client: cid }).weight(2));
            }
        }
        for key_idx in 0u8..3 {
            out.push(Choice::exact(DaemonAction::HotkeyPressed { key_idx }).weight(2));
        }
        for profile in 0u8..3 {
            out.push(Choice::exact(DaemonAction::LoadKeysConfig { profile }));
        }
        out
    }

    fn act(&self, w: &mut World<'_, ()>, action: DaemonAction) -> Result<(), Failure> {
        w.send("daemon", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<DaemonCoreApp>("daemon");
        app.core
            .check_invariants()
            .map_err(|v| Failure::assert("invariants", v.to_string()))
    }
}
