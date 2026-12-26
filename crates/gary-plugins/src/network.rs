//! Built-in `gary.network` plugin: Wi-Fi status menu bar item and network management panel.

use gary_plugin_sdk::{
    AsyncResult, CapabilityName, Effect, GaryPlugin, Icon, IconButton, Input, InvariantViolation,
    Label, ListRow, MenuBarItem, Never, PluginPresence, RequestId, Stack, Surface, SurfaceEvent,
    Switch, Symbol, Tone, TopicCapability, Topics, Ui, WifiNetwork, WifiSnapshot,
};

use crate::request_seq::RequestSeq;

const WIFI_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::WiFi) {
    Some(cap) => cap,
    None => panic!("wifi publishes a topic"),
};

/// Scan request lifecycle state for [`NetworkPlugin`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScanPhase {
    #[default]
    Idle,
    Scanning(RequestId),
    Scanned(Vec<WifiNetwork>),
    Error(String),
}

/// Active network mutation awaiting a correlated host completion.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PendingOp {
    #[default]
    Idle,
    Joining {
        id: RequestId,
        ssid: String,
    },
    Forgetting {
        id: RequestId,
        ssid: String,
    },
}

/// Explicit state machine for [`NetworkPlugin`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkState {
    pub scan: ScanPhase,
    pub pending: PendingOp,
    pub requests: RequestSeq,
}

/// Interactive events emitted by [`NetworkPlugin`] surfaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetworkEvent {
    TogglePanel,
    TogglePower,
    SetPower(bool),
    Scan,
    Join(String),
    Forget(String),
    RequestLocation,
}

/// Menu bar item and panel displaying Wi-Fi status, power control, and scanned networks.
pub struct NetworkPlugin;

impl GaryPlugin for NetworkPlugin {
    type State = NetworkState;
    type Event = NetworkEvent;
    type Timer = Never;

    const ID: &'static str = "gary.network";
    const NAME: &'static str = "Network";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::WiFi];
    const SUBSCRIBES: &'static [TopicCapability] = &[WIFI_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (NetworkState::default(), Vec::new())
    }

    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation> {
        if let ScanPhase::Scanning(id) = state.scan {
            state.requests.check_in_range("NetworkState", "scan", id)?;
        }
        match &state.pending {
            PendingOp::Idle => Ok(()),
            PendingOp::Joining { id, ssid } | PendingOp::Forgetting { id, ssid } => {
                state
                    .requests
                    .check_in_range("NetworkState", "pending", *id)?;
                if ssid.trim().is_empty() {
                    return Err(InvariantViolation::new(
                        "NetworkState",
                        "pending SSID must not be blank",
                    ));
                }
                Ok(())
            }
        }
    }

    fn step(
        mut state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(NetworkEvent::TogglePanel) => {
                (state, vec![Effect::SurfaceToggle(Surface::Panel)])
            }
            Input::Action(NetworkEvent::TogglePower) => {
                let powered = topics.wifi.as_deref().is_some_and(is_powered);
                set_power(state, !powered)
            }
            Input::Action(NetworkEvent::SetPower(enabled)) => set_power(state, enabled),
            Input::Action(NetworkEvent::Scan) => {
                let Some(id) = state.requests.alloc() else {
                    return (state, Vec::new());
                };
                state.scan = ScanPhase::Scanning(id);
                (state, vec![Effect::WifiScan(id)])
            }
            Input::Action(NetworkEvent::Join(ssid)) => {
                let ssid = ssid.trim().to_owned();
                if ssid.is_empty() {
                    return (state, Vec::new());
                }
                let Some(id) = state.requests.alloc() else {
                    return (state, Vec::new());
                };
                state.pending = PendingOp::Joining {
                    id,
                    ssid: ssid.clone(),
                };
                (
                    state,
                    vec![Effect::WifiJoin {
                        id,
                        ssid,
                        password: None,
                    }],
                )
            }
            Input::Action(NetworkEvent::Forget(ssid)) => {
                let ssid = ssid.trim().to_owned();
                if ssid.is_empty() {
                    return (state, Vec::new());
                }
                let Some(id) = state.requests.alloc() else {
                    return (state, Vec::new());
                };
                state.pending = PendingOp::Forgetting {
                    id,
                    ssid: ssid.clone(),
                };
                (state, vec![Effect::WifiForget { id, ssid }])
            }
            Input::Action(NetworkEvent::RequestLocation) => {
                (state, vec![Effect::WifiRequestLocation])
            }
            Input::Topic(_) => {
                let clear_scan = topics.wifi.as_deref().is_some_and(|w| {
                    !w.available
                        || !is_powered(w)
                        || (matches!(state.scan, ScanPhase::Scanned(_)) && w.networks.is_some())
                });
                if clear_scan {
                    state.scan = ScanPhase::Idle;
                }
                (state, Vec::new())
            }
            Input::AsyncCompleted { id, result } => handle_async(state, id, result),
            Input::Surface(SurfaceEvent::Closed(Surface::Panel)) => {
                if matches!(state.scan, ScanPhase::Scanned(_) | ScanPhase::Error(_)) {
                    state.scan = ScanPhase::Idle;
                }
                (state, Vec::new())
            }
            Input::Surface(
                SurfaceEvent::Opened(_) | SurfaceEvent::Closed(Surface::MenuBarItem | Surface::Osd),
            )
            | Input::MediaKey(_) => (state, Vec::new()),
            Input::TimerFired(timer) => match timer {},
        }
    }

    fn render(state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                let (icon, tone) = menu_bar_icon(topics.wifi.as_deref());
                ui.menu_bar_item(
                    MenuBarItem::new("Network")
                        .on_press(NetworkEvent::TogglePanel)
                        .on_middle_press(NetworkEvent::TogglePower),
                    |ui| {
                        ui.symbol(Symbol::new(icon).size(14.0).tone(tone));
                    },
                );
            }
            Surface::Panel => {
                render_panel(state, topics.wifi.as_deref(), ui);
            }
            Surface::Osd => {}
        }
    }
}

fn set_power(mut state: NetworkState, enabled: bool) -> (NetworkState, Vec<Effect<Never>>) {
    if !enabled {
        state.scan = ScanPhase::Idle;
        state.pending = PendingOp::Idle;
    }
    (state, vec![Effect::WifiSetPower(enabled)])
}

fn handle_async(
    mut state: NetworkState,
    id: RequestId,
    result: Result<AsyncResult, String>,
) -> (NetworkState, Vec<Effect<Never>>) {
    if matches!(state.scan, ScanPhase::Scanning(active_id) if active_id == id) {
        state.scan = match result {
            Ok(AsyncResult::WifiScan(networks)) => ScanPhase::Scanned(networks),
            Ok(AsyncResult::Unit | AsyncResult::AirplayTargets(_)) => {
                ScanPhase::Error("Unexpected scan response".to_owned())
            }
            Err(err) => ScanPhase::Error(err),
        };
        return (state, Vec::new());
    }
    let op_label = match &state.pending {
        PendingOp::Joining { id: active_id, .. } if *active_id == id => Some("join"),
        PendingOp::Forgetting { id: active_id, .. } if *active_id == id => Some("forget"),
        PendingOp::Idle | PendingOp::Joining { .. } | PendingOp::Forgetting { .. } => None,
    };
    let Some(op) = op_label else {
        return (state, Vec::new());
    };
    state.pending = PendingOp::Idle;
    let effects = match result {
        Ok(_) => {
            if matches!(state.scan, ScanPhase::Scanned(_)) {
                state.scan = ScanPhase::Idle;
            }
            Vec::new()
        }
        Err(err) => vec![Effect::LogWarn(format!("wifi {op} failed: {err}"))],
    };
    (state, effects)
}

fn is_powered(snap: &WifiSnapshot) -> bool {
    snap.power.unwrap_or(snap.powered)
}

fn has_visible_ssid(snap: &WifiSnapshot) -> bool {
    trimmed_non_empty(snap.ssid.as_deref()).is_some()
        || snap.networks.as_deref().is_some_and(|nets| {
            nets.iter()
                .any(|n| trimmed_non_empty(n.ssid.as_deref()).is_some())
        })
}

fn needs_location(snap: &WifiSnapshot) -> bool {
    snap.location != "authorized" && !has_visible_ssid(snap)
}

fn trimmed_non_empty(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

fn menu_bar_icon(wifi: Option<&WifiSnapshot>) -> (Icon, Tone) {
    let Some(snap) = wifi else {
        return (Icon::WifiWarning, Tone::FgMuted);
    };
    if !snap.available {
        (Icon::WifiWarning, Tone::FgMuted)
    } else if !is_powered(snap) {
        (Icon::WifiSlash, Tone::FgMuted)
    } else if snap.connected {
        (Icon::Wifi, Tone::Fg)
    } else {
        (Icon::Wifi, Tone::FgMuted)
    }
}

fn render_panel(state: &NetworkState, wifi: Option<&WifiSnapshot>, ui: &mut Ui<NetworkEvent>) {
    let available = wifi.is_some_and(|w| w.available);
    let powered = wifi.is_some_and(is_powered);
    ui.panel(296.0, |ui| {
        ui.panel_header_with("Wi-Fi", |ui| {
            ui.toggle_switch(
                Switch::new(powered, "Wi-Fi power")
                    .disabled(!available)
                    .on_toggle(NetworkEvent::SetPower),
            );
        });
        let Some(snap) = wifi.filter(|w| w.available) else {
            ui.empty_state(Icon::WifiWarning, "Wi-Fi unavailable");
            return;
        };
        if !powered {
            ui.empty_state(Icon::WifiSlash, "Wi-Fi is off");
            return;
        }

        let current_ssid = trimmed_non_empty(snap.ssid.as_deref());
        if snap.connected || current_ssid.is_some() {
            let meta = current_network_meta(snap);
            let label = current_ssid.unwrap_or("Connected");
            let mut row = ListRow::new(label)
                .icon(Icon::Wifi)
                .icon_tone(Tone::Fg)
                .selected(true);
            if let Some(m) = meta {
                row = row.meta(m);
            }
            if let Some(ssid) = current_ssid {
                ui.list_row_with(row, |ui| forget_button(ssid, ui));
            } else {
                ui.list_row(row);
            }
            ui.hairline();
        }

        ui.col(Stack::gap(6.0), |ui| {
            ui.row_between(|ui| {
                ui.section_label("Networks");
                ui.icon_button(
                    IconButton::new(Icon::Refresh, "Scan")
                        .size(18.0)
                        .icon_size(12.5)
                        .on_press(NetworkEvent::Scan),
                );
            });

            let pending_label = match &state.pending {
                PendingOp::Idle => None,
                PendingOp::Joining { ssid, .. } => Some(format!("Joining {ssid}...")),
                PendingOp::Forgetting { ssid, .. } => Some(format!("Forgetting {ssid}...")),
            };
            if let Some(label) = pending_label {
                ui.label(Label::new(label).size(11.5).tone(Tone::FgMuted).truncate());
            }

            if needs_location(snap) {
                ui.empty_state_with_action(
                    Icon::LockShield,
                    "Location access is needed for Wi-Fi network names",
                    "Grant location access",
                    NetworkEvent::RequestLocation,
                );
            }

            match &state.scan {
                ScanPhase::Idle => match snap.networks.as_deref() {
                    Some(nets) if !nets.is_empty() => render_networks(nets, snap, current_ssid, ui),
                    Some(_) | None => {
                        ui.label(
                            Label::new("Scan to discover nearby networks")
                                .size(12.0)
                                .tone(Tone::FgMuted),
                        );
                    }
                },
                ScanPhase::Scanning(_) => {
                    ui.label(Label::new("Scanning...").size(12.0).tone(Tone::FgMuted));
                }
                ScanPhase::Error(err) => {
                    ui.label(Label::new(err.as_str()).size(12.0).tone(Tone::Warn));
                }
                ScanPhase::Scanned(nets) => {
                    if nets.is_empty() {
                        ui.empty_state(Icon::Wifi, "No networks found");
                    } else {
                        render_networks(nets, snap, current_ssid, ui);
                    }
                }
            }
        });
    });
}

fn render_networks(
    networks: &[WifiNetwork],
    snap: &WifiSnapshot,
    current_ssid: Option<&str>,
    ui: &mut Ui<NetworkEvent>,
) {
    ui.col_scrollable(Stack::gap(2.0), 220.0, |ui| {
        for net in networks {
            let ssid = trimmed_non_empty(net.ssid.as_deref());
            let selected = snap.connected && ssid.is_some() && ssid == current_ssid;
            let icon = if net.secure { Icon::Lock } else { Icon::Wifi };
            let meta = scanned_network_meta(net);
            match ssid {
                Some(name) => {
                    let row = ListRow::new(name)
                        .icon(icon)
                        .icon_tone(if selected {
                            Tone::Fg
                        } else {
                            Tone::FgSecondary
                        })
                        .meta(meta)
                        .selected(selected)
                        .on_press(NetworkEvent::Join(name.to_owned()));
                    if net.known {
                        ui.list_row_with(row, |ui| forget_button(name, ui));
                    } else {
                        ui.list_row(row);
                    }
                }
                None => {
                    ui.list_row(
                        ListRow::new("Hidden network")
                            .icon(icon)
                            .icon_tone(Tone::FgMuted)
                            .meta(meta)
                            .disabled(true),
                    );
                }
            }
        }
    });
}

fn forget_button(ssid: &str, ui: &mut Ui<NetworkEvent>) {
    ui.icon_button(
        IconButton::new(Icon::X, format!("Forget {ssid}"))
            .size(22.0)
            .icon_size(12.0)
            .on_press(NetworkEvent::Forget(ssid.to_owned())),
    );
}

fn current_network_meta(snap: &WifiSnapshot) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(rssi) = snap.rssi {
        parts.push(format!("{rssi} dBm"));
    }
    if let Some(channel) = snap.channel {
        parts.push(format!("Ch {channel}"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn scanned_network_meta(net: &WifiNetwork) -> String {
    let mut parts = vec![format!("{} dBm", net.rssi)];
    if let Some(channel) = net.channel {
        parts.push(format!("Ch {channel}"));
    }
    if net.secure {
        parts.push("Secured".to_owned());
    }
    if net.known {
        parts.push("Known".to_owned());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{HostEffect, TopicPayload, UiEvent, UiNode};
    use tear_pbt::prelude::*;

    fn wifi_topic_with_networks(
        available: bool,
        powered: bool,
        connected: bool,
        ssid: Option<&str>,
        location: &str,
        networks: Option<Vec<WifiNetwork>>,
    ) -> TopicPayload {
        TopicPayload::Wifi(Arc::new(WifiSnapshot {
            powered,
            power: Some(powered),
            available,
            location: location.to_owned(),
            connected,
            ssid: ssid.map(str::to_owned),
            rssi: connected.then_some(-45),
            channel: connected.then_some(36),
            networks,
            ..WifiSnapshot::default()
        }))
    }

    fn wifi_topic(
        available: bool,
        powered: bool,
        connected: bool,
        ssid: Option<&str>,
        location: &str,
    ) -> TopicPayload {
        wifi_topic_with_networks(available, powered, connected, ssid, location, None)
    }

    fn find_menu_bar_symbol(tree: &UiNode) -> Option<(Icon, Option<Tone>)> {
        tree.find_map(&mut |n| {
            if let UiNode::Symbol(sym) = n {
                Some((sym.icon, sym.tone))
            } else {
                None
            }
        })
    }

    fn find_switch_action(tree: &UiNode, label: &str) -> Option<gary_plugin_sdk::ActionId> {
        tree.find_map(&mut |n| {
            if let UiNode::ToggleSwitch(sw) = n
                && sw.label == label
                && !sw.disabled
            {
                sw.on_toggle
            } else {
                None
            }
        })
    }

    fn find_icon_button(tree: &UiNode, label: &str) -> Option<gary_plugin_sdk::ActionId> {
        tree.find_map(&mut |n| {
            if let UiNode::IconButton(btn) = n
                && btn.label == label
            {
                btn.on_press
            } else {
                None
            }
        })
    }

    fn find_empty_action(tree: &UiNode, label: &str) -> Option<gary_plugin_sdk::ActionId> {
        tree.find_map(&mut |n| {
            if let UiNode::EmptyState(e) = n
                && let Some(action) = &e.action
                && action.label == label
            {
                Some(action.on_action)
            } else {
                None
            }
        })
    }

    #[tear_pbt::test]
    fn icon_mapping_and_power_toggle_match_snapshot() {
        property(
            gens::tuple((
                gens::bool(),
                gens::bool(),
                gens::bool(),
                gens::constant_from([None, Some("   "), Some("GaryLab"), Some("Cafe")]),
                gens::constant_from(["authorized", "denied", "restricted", "notDetermined"]),
                gens::constant_from([None, Some(None), Some(Some("Guest"))]),
            )),
            |_cx, (available, powered, connected, ssid, location, scanned_ssid)| {
                let networks = scanned_ssid.map(|net_ssid| {
                    vec![WifiNetwork {
                        ssid: net_ssid.map(str::to_owned),
                        bssid: None,
                        rssi: -50,
                        noise: -90,
                        channel: Some(36),
                        secure: true,
                        known: false,
                    }]
                });
                let has_visible = trimmed_non_empty(ssid).is_some()
                    || networks.as_deref().is_some_and(|nets| {
                        nets.iter()
                            .any(|n| trimmed_non_empty(n.ssid.as_deref()).is_some())
                    });

                let mut h = Harness::<NetworkPlugin>::new();
                let before = h.render(Surface::MenuBarItem).expect("bar item");
                prop_assert_eq!(
                    find_menu_bar_symbol(&before),
                    Some((Icon::WifiWarning, Some(Tone::FgMuted)))
                );

                h.try_topic(wifi_topic_with_networks(
                    available, powered, connected, ssid, location, networks,
                ))
                .expect("wifi topic");

                let bar = h.render(Surface::MenuBarItem).expect("bar item");
                let expected = if !available {
                    (Icon::WifiWarning, Some(Tone::FgMuted))
                } else if !powered {
                    (Icon::WifiSlash, Some(Tone::FgMuted))
                } else if connected {
                    (Icon::Wifi, Some(Tone::Fg))
                } else {
                    (Icon::Wifi, Some(Tone::FgMuted))
                };
                prop_assert_eq!(find_menu_bar_symbol(&bar), Some(expected));

                let UiNode::MenuBarItem(item) = bar else {
                    prop_assert!(false, "expected MenuBarItem root");
                    return;
                };
                let press = item.on_press.expect("panel press");
                let middle = item.on_middle_press.expect("power middle press");

                h.dispatch_ui(UiEvent::Press(press));
                h.observe(&[HostEffect::SurfaceToggle(Surface::Panel)]);

                h.dispatch_ui(UiEvent::MiddlePress(middle));
                h.observe(&[HostEffect::WifiSetPower(!powered)]);

                let panel = h.render(Surface::Panel).expect("panel");
                let has_location_btn = find_empty_action(&panel, "Grant location access").is_some();
                prop_assert_eq!(
                    has_location_btn,
                    available && powered && location != "authorized" && !has_visible
                );
                let switch_action = find_switch_action(&panel, "Wi-Fi power");
                prop_assert_eq!(switch_action.is_some(), available);
                if let Some(action) = switch_action {
                    h.dispatch_ui(UiEvent::Toggle {
                        action,
                        checked: !powered,
                    });
                    h.observe(&[HostEffect::WifiSetPower(!powered)]);
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn correlated_scan_join_forget_ignore_stale_requests() {
        let net_gen = gens::tuple((
            gens::constant_from([Some("GaryLab"), Some("Guest"), None]),
            gens::i32_range(-95..=-25),
            gens::constant_from([None, Some(6), Some(36), Some(149)]),
            gens::bool(),
            gens::bool(),
        ))
        .map(|(ssid, rssi, channel, secure, known)| WifiNetwork {
            ssid: ssid.map(str::to_owned),
            bssid: None,
            rssi,
            noise: -90,
            channel,
            secure,
            known,
        });

        property(
            gens::tuple((gens::vec(net_gen, 0..=4), gens::bool(), gens::bool())),
            |_cx, (networks, scan_ok, op_ok)| {
                let mut h = Harness::<NetworkPlugin>::new();
                h.try_topic(wifi_topic(true, true, true, Some("GaryLab"), "authorized"))
                    .expect("wifi topic");

                let panel = h.render(Surface::Panel).expect("panel");
                let scan_btn = find_icon_button(&panel, "Scan").expect("scan button");
                h.dispatch_ui(UiEvent::Press(scan_btn));
                let req1 = RequestId(1);
                h.observe(&[HostEffect::WifiScan(req1)]);
                prop_assert_eq!(h.state().scan, ScanPhase::Scanning(req1));

                h.dispatch_ui(UiEvent::Press(scan_btn));
                let req2 = RequestId(2);
                h.observe(&[HostEffect::WifiScan(req2)]);
                prop_assert_eq!(h.state().scan, ScanPhase::Scanning(req2));

                h.try_async_completed(req1, Ok(AsyncResult::WifiScan(Vec::new())))
                    .expect("stale scan");
                h.observe(&[]);
                prop_assert_eq!(h.state().scan, ScanPhase::Scanning(req2));

                let scan_result = if scan_ok {
                    Ok(AsyncResult::WifiScan(networks.clone()))
                } else {
                    Err("scan failed".to_owned())
                };
                h.try_async_completed(req2, scan_result)
                    .expect("active scan");
                h.observe(&[]);
                if scan_ok {
                    prop_assert_eq!(h.state().scan, ScanPhase::Scanned(networks));
                } else {
                    prop_assert_eq!(h.state().scan, ScanPhase::Error("scan failed".to_owned()));
                }

                h.send(Input::Action(NetworkEvent::Join("Guest".to_owned())));
                let req3 = RequestId(3);
                h.observe(&[HostEffect::WifiJoin {
                    id: req3,
                    ssid: "Guest".to_owned(),
                    password: None,
                }]);
                prop_assert_eq!(
                    h.state().pending,
                    PendingOp::Joining {
                        id: req3,
                        ssid: "Guest".to_owned(),
                    }
                );

                h.send(Input::Action(NetworkEvent::Forget("GaryLab".to_owned())));
                let req4 = RequestId(4);
                h.observe(&[HostEffect::WifiForget {
                    id: req4,
                    ssid: "GaryLab".to_owned(),
                }]);
                prop_assert_eq!(
                    h.state().pending,
                    PendingOp::Forgetting {
                        id: req4,
                        ssid: "GaryLab".to_owned(),
                    }
                );

                h.try_async_completed(req3, Err("stale join error".to_owned()))
                    .expect("stale join");
                h.observe(&[]);
                prop_assert_eq!(
                    h.state().pending,
                    PendingOp::Forgetting {
                        id: req4,
                        ssid: "GaryLab".to_owned(),
                    }
                );

                let op_result = if op_ok {
                    Ok(AsyncResult::Unit)
                } else {
                    Err("busy".to_owned())
                };
                h.try_async_completed(req4, op_result)
                    .expect("active forget");
                prop_assert_eq!(h.state().pending, PendingOp::Idle);
                if op_ok {
                    h.observe(&[]);
                } else {
                    h.observe(&[HostEffect::LogWarn("wifi forget failed: busy".to_owned())]);
                }

                let next_before = h.state().requests.next_req();
                h.send(Input::Action(NetworkEvent::Join("   ".to_owned())));
                h.send(Input::Action(NetworkEvent::Forget(String::new())));
                h.observe(&[]);
                prop_assert_eq!(h.state().requests.next_req(), next_before);

                h.send(Input::Action(NetworkEvent::SetPower(false)));
                h.observe(&[HostEffect::WifiSetPower(false)]);
                prop_assert_eq!(h.state().scan, ScanPhase::Idle);
                prop_assert_eq!(h.state().pending, PendingOp::Idle);
                prop_assert!(h.check_invariants().is_ok());
            },
        )
        .check();
    }
}
