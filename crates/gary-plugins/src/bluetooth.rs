//! Built-in `gary.bluetooth` plugin: menu bar status icon and device control panel.

use gary_plugin_sdk::{
    BluetoothDevice, BluetoothNearbyDevice, BluetoothSnapshot, CapabilityName, Effect, GaryPlugin,
    Icon, IconButton, Input, Label, ListRow, MenuBarItem, Never, PluginPresence, RequestId, Stack,
    Surface, SurfaceEvent, Switch, Symbol, Tone, TopicCapability, Topics, Ui,
};

use crate::request_seq::RequestSeq;

const BLUETOOTH_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Bluetooth) {
    Some(cap) => cap,
    None => panic!("bluetooth publishes a topic"),
};

/// In-flight asynchronous Bluetooth operation tracked by correlated [`RequestId`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PendingOp {
    #[default]
    Idle,
    Connecting {
        id: RequestId,
        address: String,
    },
    Disconnecting {
        id: RequestId,
        address: String,
    },
    Pairing {
        id: RequestId,
        address: String,
    },
}

impl PendingOp {
    const fn id(&self) -> Option<RequestId> {
        match self {
            Self::Idle => None,
            Self::Connecting { id, .. }
            | Self::Disconnecting { id, .. }
            | Self::Pairing { id, .. } => Some(*id),
        }
    }

    const fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }
}

/// Explicit nearby-device discovery state for [`BluetoothPlugin`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiscoveryPhase {
    #[default]
    Idle,
    Active,
}

impl DiscoveryPhase {
    const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }

    const fn toggled(self) -> Self {
        match self {
            Self::Idle => Self::Active,
            Self::Active => Self::Idle,
        }
    }
}

/// Explicit state machine for [`BluetoothPlugin`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BluetoothState {
    pub pending: PendingOp,
    pub discovery: DiscoveryPhase,
    pub requests: RequestSeq,
}

/// UI actions emitted by [`BluetoothPlugin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BluetoothEvent {
    TogglePanel,
    TogglePower,
    SetPower(bool),
    ToggleDevice { address: String, connected: bool },
    PairDevice { address: String },
    ToggleDiscovery,
    RequestAccess,
}

/// Menu bar item and panel displaying Bluetooth power state, paired devices, and discovery.
pub struct BluetoothPlugin;

impl GaryPlugin for BluetoothPlugin {
    type State = BluetoothState;
    type Event = BluetoothEvent;
    type Timer = Never;

    const ID: &'static str = "gary.bluetooth";
    const NAME: &'static str = "Bluetooth";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Bluetooth];
    const SUBSCRIBES: &'static [TopicCapability] = &[BLUETOOTH_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (BluetoothState::default(), Vec::new())
    }

    fn check_invariants(state: &Self::State) -> Result<(), gary_types::InvariantViolation> {
        match &state.pending {
            PendingOp::Idle => Ok(()),
            PendingOp::Connecting { id, address }
            | PendingOp::Disconnecting { id, address }
            | PendingOp::Pairing { id, address } => {
                state
                    .requests
                    .check_in_range("BluetoothPlugin", "pending", *id)?;
                if address.is_empty() {
                    return Err(gary_types::InvariantViolation::new(
                        "BluetoothPlugin",
                        "pending device address must be non-empty",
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
            Input::Action(BluetoothEvent::TogglePanel) => {
                (state, vec![Effect::SurfaceToggle(Surface::Panel)])
            }
            Input::Action(BluetoothEvent::TogglePower) => {
                let Some(snap) = topics.bluetooth.as_deref() else {
                    return (state, Vec::new());
                };
                if !is_ready(snap) {
                    return (state, Vec::new());
                }
                let next_power = snap.power != Some(true);
                let effects = power_effects(&mut state, next_power);
                (state, effects)
            }
            Input::Action(BluetoothEvent::SetPower(enabled)) => {
                let effects = power_effects(&mut state, enabled);
                (state, effects)
            }
            Input::Action(BluetoothEvent::ToggleDevice { address, connected }) => {
                if !state.pending.is_idle() || address.is_empty() {
                    return (state, Vec::new());
                }
                let Some(id) = state.requests.alloc() else {
                    return (state, Vec::new());
                };
                let effect = if connected {
                    state.pending = PendingOp::Disconnecting {
                        id,
                        address: address.clone(),
                    };
                    Effect::BluetoothDisconnect { id, address }
                } else {
                    state.pending = PendingOp::Connecting {
                        id,
                        address: address.clone(),
                    };
                    Effect::BluetoothConnect { id, address }
                };
                (state, vec![effect])
            }
            Input::Action(BluetoothEvent::PairDevice { address }) => {
                if !state.pending.is_idle() || address.is_empty() {
                    return (state, Vec::new());
                }
                let Some(id) = state.requests.alloc() else {
                    return (state, Vec::new());
                };
                state.pending = PendingOp::Pairing {
                    id,
                    address: address.clone(),
                };
                (state, vec![Effect::BluetoothPair { id, address }])
            }
            Input::Action(BluetoothEvent::ToggleDiscovery) => {
                state.discovery = state.discovery.toggled();
                let active = state.discovery.is_active();
                (state, vec![Effect::BluetoothDiscover(active)])
            }
            Input::Action(BluetoothEvent::RequestAccess) => {
                (state, vec![Effect::BluetoothRequestAccess])
            }
            Input::AsyncCompleted { id, result } => {
                if state.pending.id() != Some(id) {
                    return (state, Vec::new());
                }
                state.pending = PendingOp::Idle;
                let effects = match result {
                    Ok(_) => Vec::new(),
                    Err(err) => vec![Effect::LogWarn(format!(
                        "bluetooth request {id} failed: {err}"
                    ))],
                };
                (state, effects)
            }
            Input::Surface(SurfaceEvent::Closed(Surface::Panel)) => {
                let effects = stop_discovery(&mut state).into_iter().collect();
                (state, effects)
            }
            Input::Surface(
                SurfaceEvent::Opened(_) | SurfaceEvent::Closed(Surface::MenuBarItem | Surface::Osd),
            ) => (state, Vec::new()),
            Input::Topic(_) => {
                let active = topics.bluetooth.as_deref().is_some_and(is_powered);
                let effects = if active {
                    Vec::new()
                } else {
                    stop_discovery(&mut state).into_iter().collect()
                };
                (state, effects)
            }
            Input::MediaKey(_) => (state, Vec::new()),
            Input::TimerFired(timer) => match timer {},
        }
    }

    fn render(state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                let powered = topics.bluetooth.as_deref().is_some_and(is_powered);
                let tone = if powered { Tone::Fg } else { Tone::FgMuted };
                ui.menu_bar_item(
                    MenuBarItem::new("Bluetooth")
                        .on_press(BluetoothEvent::TogglePanel)
                        .on_middle_press(BluetoothEvent::TogglePower),
                    |ui| {
                        ui.symbol(Symbol::new(Icon::BluetoothWave).size(13.0).tone(tone));
                    },
                );
            }
            Surface::Panel => {
                ui.panel(296.0, |ui| {
                    let snap = topics.bluetooth.as_deref();
                    let ready = snap.is_some_and(is_ready);
                    let powered = snap.is_some_and(is_powered);

                    ui.panel_header_with("Bluetooth", |ui| {
                        ui.toggle_switch(
                            Switch::new(powered, "Bluetooth power")
                                .disabled(!ready)
                                .on_toggle(BluetoothEvent::SetPower),
                        );
                    });

                    let Some(snap) = snap else {
                        ui.empty_state_with_action(
                            Icon::BluetoothWave,
                            "Bluetooth access required",
                            "Grant access",
                            BluetoothEvent::RequestAccess,
                        );
                        return;
                    };

                    if !snap.available || snap.permission != "allowed" {
                        let message = if snap.permission != "allowed" {
                            "Bluetooth access required"
                        } else {
                            "Bluetooth unavailable"
                        };
                        ui.empty_state_with_action(
                            Icon::BluetoothWave,
                            message,
                            "Grant access",
                            BluetoothEvent::RequestAccess,
                        );
                        return;
                    }

                    if !powered {
                        ui.empty_state(Icon::BluetoothWave, "Bluetooth is off");
                        return;
                    }

                    let busy = !state.pending.is_idle();
                    ui.hairline();
                    render_paired_devices(ui, &snap.devices, &state.pending, busy);
                    ui.hairline();
                    render_nearby_devices(ui, &snap.nearby, &state.pending, state.discovery, busy);
                });
            }
            Surface::Osd => {}
        }
    }
}

fn is_ready(snap: &BluetoothSnapshot) -> bool {
    snap.available && snap.permission == "allowed"
}

fn is_powered(snap: &BluetoothSnapshot) -> bool {
    is_ready(snap) && snap.power == Some(true)
}

fn stop_discovery(state: &mut BluetoothState) -> Option<Effect<Never>> {
    match state.discovery {
        DiscoveryPhase::Active => {
            state.discovery = DiscoveryPhase::Idle;
            Some(Effect::BluetoothDiscover(false))
        }
        DiscoveryPhase::Idle => None,
    }
}

fn power_effects(state: &mut BluetoothState, enabled: bool) -> Vec<Effect<Never>> {
    let mut effects = vec![Effect::BluetoothSetPower(enabled)];
    if !enabled {
        effects.extend(stop_discovery(state));
    }
    effects
}

fn device_label<'a>(name: Option<&'a str>, address: &'a str) -> &'a str {
    name.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(address)
}

fn paired_meta(dev: &BluetoothDevice, pending: &PendingOp) -> Option<String> {
    match pending {
        PendingOp::Connecting { address, .. } if address == &dev.address => {
            Some("Connecting…".to_owned())
        }
        PendingOp::Disconnecting { address, .. } if address == &dev.address => {
            Some("Disconnecting…".to_owned())
        }
        PendingOp::Idle
        | PendingOp::Connecting { .. }
        | PendingOp::Disconnecting { .. }
        | PendingOp::Pairing { .. } => dev.battery.map(|pct| format!("{pct}%")),
    }
}

fn render_paired_devices(
    ui: &mut Ui<BluetoothEvent>,
    devices: &[BluetoothDevice],
    pending: &PendingOp,
    busy: bool,
) {
    ui.col(Stack::gap(6.0), |ui| {
        ui.section_label("Devices");
        if devices.is_empty() {
            ui.label(
                Label::new("No paired devices")
                    .size(12.0)
                    .tone(Tone::FgMuted),
            );
            return;
        }
        ui.col(Stack::gap(2.0), |ui| {
            for dev in devices {
                let label = device_label(dev.name.as_deref(), &dev.address);
                let mut row = ListRow::new(label)
                    .icon(Icon::BluetoothWave)
                    .selected(dev.connected)
                    .disabled(busy);
                if let Some(meta) = paired_meta(dev, pending) {
                    row = row.meta(meta);
                }
                if !busy {
                    row = row.on_press(BluetoothEvent::ToggleDevice {
                        address: dev.address.clone(),
                        connected: dev.connected,
                    });
                }
                ui.list_row(row);
            }
        });
    });
}

fn render_nearby_devices(
    ui: &mut Ui<BluetoothEvent>,
    nearby: &[BluetoothNearbyDevice],
    pending: &PendingOp,
    discovery: DiscoveryPhase,
    busy: bool,
) {
    let (discover_label, active, empty_msg) = match discovery {
        DiscoveryPhase::Active => ("Stop discovery", true, "Searching for nearby devices…"),
        DiscoveryPhase::Idle => ("Discover devices", false, "No nearby devices"),
    };
    ui.col(Stack::gap(6.0), |ui| {
        ui.row_between(|ui| {
            ui.section_label("Nearby");
            ui.icon_button(
                IconButton::new(Icon::Refresh, discover_label)
                    .size(18.0)
                    .icon_size(12.5)
                    .active(active)
                    .on_press(BluetoothEvent::ToggleDiscovery),
            );
        });
        if nearby.is_empty() {
            ui.label(Label::new(empty_msg).size(12.0).tone(Tone::FgMuted));
            return;
        }
        ui.col(Stack::gap(2.0), |ui| {
            for dev in nearby {
                let label = device_label(dev.name.as_deref(), &dev.address);
                let mut row = ListRow::new(label).icon(Icon::BluetoothWave).disabled(busy);
                if let PendingOp::Pairing { address, .. } = pending
                    && address == &dev.address
                {
                    row = row.meta("Pairing…");
                }
                if !busy {
                    row = row.on_press(BluetoothEvent::PairDevice {
                        address: dev.address.clone(),
                    });
                }
                ui.list_row(row);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{AsyncResult, HostEffect, TopicPayload, UiEvent, UiNode};
    use tear_pbt::prelude::*;

    fn find_switch_action(tree: &UiNode) -> Option<(gary_plugin_sdk::ActionId, bool, bool)> {
        tree.find_map(&mut |n| {
            if let UiNode::ToggleSwitch(sw) = n {
                Some((sw.on_toggle?, sw.checked, sw.disabled))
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

    fn find_bar_tone(tree: &UiNode) -> Option<Tone> {
        tree.find_map(&mut |n| {
            if let UiNode::Symbol(sym) = n
                && sym.icon == Icon::BluetoothWave
            {
                sym.tone
            } else {
                None
            }
        })
    }

    #[tear_pbt::test]
    fn bar_tone_power_toggle_and_access_gate_hold() {
        let perm_gen = gens::constant_from(["allowed", "denied", "notDetermined"]);
        let power_gen = gens::constant_from([None, Some(false), Some(true)]);

        property(
            gens::tuple((gens::bool(), perm_gen, power_gen)),
            |_cx, (available, permission, power)| {
                let mut h = Harness::<BluetoothPlugin>::new();
                let initial_bar = h.render(Surface::MenuBarItem).expect("bar renders");
                prop_assert_eq!(find_bar_tone(&initial_bar), Some(Tone::FgMuted));

                let snap = BluetoothSnapshot {
                    available,
                    permission: permission.to_owned(),
                    power,
                    devices: vec![BluetoothDevice {
                        address: "aa-bb-cc-dd-ee-01".to_owned(),
                        name: Some("AirPods".to_owned()),
                        connected: false,
                        battery: Some(72),
                    }],
                    nearby: Vec::new(),
                    missing: Vec::new(),
                };
                h.try_topic(TopicPayload::Bluetooth(Arc::new(snap.clone())))
                    .expect("topic");

                let expected_ready = available && permission == "allowed";
                let expected_powered = expected_ready && power == Some(true);
                let bar = h.render(Surface::MenuBarItem).expect("bar renders");
                let expected_tone = if expected_powered {
                    Tone::Fg
                } else {
                    Tone::FgMuted
                };
                prop_assert_eq!(find_bar_tone(&bar), Some(expected_tone));

                let (press, middle) = bar
                    .find_map(&mut |n| {
                        if let UiNode::MenuBarItem(p) = n {
                            Some((p.on_press?, p.on_middle_press?))
                        } else {
                            None
                        }
                    })
                    .expect("bar actions");
                h.dispatch_ui(UiEvent::Press(press));
                h.observe(&[HostEffect::SurfaceToggle(Surface::Panel)]);

                h.dispatch_ui(UiEvent::MiddlePress(middle));
                if expected_ready {
                    h.observe(&[HostEffect::BluetoothSetPower(!expected_powered)]);
                } else {
                    h.observe(&[]);
                }

                let panel = h.render(Surface::Panel).expect("panel renders");
                let (sw_action, checked, disabled) =
                    find_switch_action(&panel).expect("power switch");
                prop_assert_eq!(checked, expected_powered);
                prop_assert_eq!(disabled, !expected_ready);

                if !expected_ready {
                    let grant = panel
                        .find_map(&mut |n| {
                            if let UiNode::EmptyState(e) = n {
                                e.action.as_ref().map(|a| (a.label.clone(), a.on_action))
                            } else {
                                None
                            }
                        })
                        .expect("grant access action");
                    prop_assert_eq!(grant.0, "Grant access");
                    h.dispatch_ui(UiEvent::Press(grant.1));
                    h.observe(&[HostEffect::BluetoothRequestAccess]);
                    return;
                }

                h.dispatch_ui(UiEvent::Toggle {
                    action: sw_action,
                    checked: !checked,
                });
                h.observe(&[HostEffect::BluetoothSetPower(!checked)]);

                if !expected_powered {
                    let off_msg = panel.find_map(&mut |n| {
                        if let UiNode::EmptyState(e) = n {
                            Some(e.message.clone())
                        } else {
                            None
                        }
                    });
                    prop_assert_eq!(off_msg.as_deref(), Some("Bluetooth is off"));
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn device_ops_ignore_stale_requests_and_panel_close_stops_discovery() {
        #[derive(Clone, Copy, Debug)]
        enum OpKind {
            Connect,
            Disconnect,
            Pair,
        }

        let op_gen = gens::constant_from([OpKind::Connect, OpKind::Disconnect, OpKind::Pair]);
        let stale_delta_gen = gens::u64_range(1..=10);

        property(
            gens::tuple((op_gen, stale_delta_gen, gens::bool())),
            |_cx, (op_kind, stale_delta, fail_async)| {
                let mut h = Harness::<BluetoothPlugin>::new();
                let snap = BluetoothSnapshot {
                    available: true,
                    permission: "allowed".to_owned(),
                    power: Some(true),
                    devices: vec![
                        BluetoothDevice {
                            address: "aa-01".to_owned(),
                            name: Some("Headphones".to_owned()),
                            connected: false,
                            battery: Some(80),
                        },
                        BluetoothDevice {
                            address: "bb-02".to_owned(),
                            name: Some("Keyboard".to_owned()),
                            connected: true,
                            battery: Some(45),
                        },
                    ],
                    nearby: vec![BluetoothNearbyDevice {
                        address: "cc-03".to_owned(),
                        name: Some("Mouse".to_owned()),
                    }],
                    missing: Vec::new(),
                };
                h.try_topic(TopicPayload::Bluetooth(Arc::new(snap)))
                    .expect("topic");

                let panel = h.render(Surface::Panel).expect("panel renders");
                let discover_btn = find_icon_button(&panel, "Discover devices").expect("discover");
                h.dispatch_ui(UiEvent::Press(discover_btn));
                prop_assert_eq!(h.state().discovery, DiscoveryPhase::Active);
                h.observe(&[HostEffect::BluetoothDiscover(true)]);

                let expected_req = RequestId(1);
                let expected_effect = match op_kind {
                    OpKind::Connect => {
                        h.click_row(Surface::Panel, "Headphones");
                        prop_assert_eq!(
                            h.state().pending,
                            PendingOp::Connecting {
                                id: expected_req,
                                address: "aa-01".to_owned(),
                            }
                        );
                        HostEffect::BluetoothConnect {
                            id: expected_req,
                            address: "aa-01".to_owned(),
                        }
                    }
                    OpKind::Disconnect => {
                        h.click_row(Surface::Panel, "Keyboard");
                        prop_assert_eq!(
                            h.state().pending,
                            PendingOp::Disconnecting {
                                id: expected_req,
                                address: "bb-02".to_owned(),
                            }
                        );
                        HostEffect::BluetoothDisconnect {
                            id: expected_req,
                            address: "bb-02".to_owned(),
                        }
                    }
                    OpKind::Pair => {
                        h.click_row(Surface::Panel, "Mouse");
                        prop_assert_eq!(
                            h.state().pending,
                            PendingOp::Pairing {
                                id: expected_req,
                                address: "cc-03".to_owned(),
                            }
                        );
                        HostEffect::BluetoothPair {
                            id: expected_req,
                            address: "cc-03".to_owned(),
                        }
                    }
                };
                h.observe(&[expected_effect]);
                prop_assert!(h.check_invariants().is_ok());

                // Duplicate action while pending is ignored.
                h.try_send(Input::Action(BluetoothEvent::PairDevice {
                    address: "cc-03".to_owned(),
                }))
                .expect("duplicate ignored");
                h.observe(&[]);

                // Stale completion IDs are ignored without clearing pending op.
                let stale_id = RequestId(expected_req.0.saturating_add(stale_delta));
                h.try_async_completed(stale_id, Ok(AsyncResult::Unit))
                    .expect("stale ignored");
                prop_assert_eq!(h.state().pending.id(), Some(expected_req));
                h.observe(&[]);

                // Matching completion settles back to Idle.
                let completion = if fail_async {
                    Err("boom".to_owned())
                } else {
                    Ok(AsyncResult::Unit)
                };
                h.try_async_completed(expected_req, completion)
                    .expect("matching completion");
                prop_assert_eq!(h.state().pending, PendingOp::Idle);
                if fail_async {
                    let effects = std::mem::take(&mut h.recorded_effects);
                    prop_assert_eq!(effects.len(), 1);
                    prop_assert!(matches!(effects.first(), Some(HostEffect::LogWarn(_))));
                } else {
                    h.observe(&[]);
                }

                // Closing panel while discovering resets phase and emits BluetoothDiscover(false).
                h.try_surface(SurfaceEvent::Closed(Surface::Panel))
                    .expect("panel close");
                prop_assert_eq!(h.state().discovery, DiscoveryPhase::Idle);
                h.observe(&[HostEffect::BluetoothDiscover(false)]);

                // Closing again while idle emits nothing.
                h.try_surface(SurfaceEvent::Closed(Surface::Panel))
                    .expect("second panel close");
                h.observe(&[]);
                prop_assert!(h.check_invariants().is_ok());
            },
        )
        .check();
    }
}
