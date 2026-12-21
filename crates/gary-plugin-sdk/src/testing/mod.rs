//! Hermetic in-memory test harness, capability-checking mock host, and `tear-pbt` fuzzer.

mod fuzz;
mod harness;
mod mock;

pub use fuzz::{FuzzConfig, FuzzFailure, FuzzReport, FuzzStep, fuzz_plugin};
pub use harness::Harness;
pub use mock::MockHost;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gary_types::{
        AirPlayTarget, CapabilityName, ClockSnapshot, InvariantViolation, MediaKeyEvent,
        TopicCapability, TopicPayload, WifiNetwork,
    };

    const CLOCK_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Clock) {
        Some(cap) => cap,
        None => panic!("clock publishes a topic"),
    };

    use super::*;
    use crate::effects::{Effect, HostEffect};
    use crate::plugin::{
        AsyncResult, DynPluginSlot, GaryPlugin, Input, Never, Runtime, RuntimeError, Topics,
        manifest_for,
    };
    use crate::scalars::{Icon, Millis, Percent, PluginPresence, RequestId, Surface, SurfaceEvent};
    use crate::ui::{ListRow, MenuBarItem, Slider, Symbol, Ui, UiEvent};

    #[test]
    fn boot_invariant_failure_rejects_runtime_new() {
        struct BadBoot;
        impl GaryPlugin for BadBoot {
            type State = u32;
            type Event = Never;
            type Timer = Never;
            const ID: &'static str = "test.bad-boot";
            const NAME: &'static str = "Bad Boot";
            const CAPABILITIES: &'static [CapabilityName] = &[];
            const SUBSCRIBES: &'static [TopicCapability] = &[];
            const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

            fn init() -> (u32, Vec<Effect<Never>>) {
                (99, Vec::new())
            }
            fn check_invariants(state: &u32) -> Result<(), InvariantViolation> {
                if *state > 10 {
                    return Err(InvariantViolation::new("BadBoot", "state > 10"));
                }
                Ok(())
            }
            fn step(s: u32, _: Input<Never, Never>, _: &Topics) -> (u32, Vec<Effect<Never>>) {
                (s, Vec::new())
            }
            fn render(_: &u32, _: Surface, _: &Topics, _: &mut Ui<Never>) {}
        }

        let err = match Runtime::<BadBoot>::new() {
            Ok(_) => panic!("boot invariant failure must reject Runtime::new()"),
            Err(err) => err,
        };
        assert!(matches!(err, RuntimeError::Invariant(_)));
        assert!(err.to_string().contains("state > 10"));
    }

    #[test]
    fn step_invariant_failure_rolls_back_state_and_topics() {
        struct GuardedPlugin;
        impl GaryPlugin for GuardedPlugin {
            type State = u32;
            type Event = u32;
            type Timer = Never;
            const ID: &'static str = "test.guarded";
            const NAME: &'static str = "Guarded";
            const CAPABILITIES: &'static [CapabilityName] = &[];
            const SUBSCRIBES: &'static [TopicCapability] = &[CLOCK_TOPIC];
            const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

            fn init() -> (u32, Vec<Effect<Never>>) {
                (0, Vec::new())
            }
            fn check_invariants(state: &u32) -> Result<(), InvariantViolation> {
                if *state > 10 {
                    return Err(InvariantViolation::new("Guarded", "counter exceeded 10"));
                }
                Ok(())
            }
            fn step(s: u32, input: Input<u32, Never>, _: &Topics) -> (u32, Vec<Effect<Never>>) {
                match input {
                    Input::Action(v) => (v, Vec::new()),
                    Input::Topic(_) => (99, Vec::new()),
                    Input::MediaKey(_) | Input::Surface(_) | Input::AsyncCompleted { .. } => {
                        (s, Vec::new())
                    }
                    Input::TimerFired(never) => match never {},
                }
            }
            fn render(_: &u32, _: Surface, _: &Topics, _: &mut Ui<u32>) {}
        }

        let (mut rt, _) = Runtime::<GuardedPlugin>::new().expect("valid boot");
        rt.dispatch(Input::Action(7)).expect("valid step");
        assert_eq!(*rt.state(), 7);

        let err = rt.dispatch(Input::Action(42)).expect_err("must reject");
        assert!(matches!(err, RuntimeError::Invariant(_)));
        assert_eq!(*rt.state(), 7);

        let clock = TopicPayload::Clock(ClockSnapshot {
            unix: 1,
            hour: 12,
            minute: 0,
            second: 0,
            text: Arc::from("12:00"),
            formatted: Arc::from("12:00"),
        });
        let err = rt
            .dispatch(Input::Topic(clock))
            .expect_err("topic step must fail");
        assert!(matches!(err, RuntimeError::Invariant(_)));
        assert_eq!(*rt.state(), 7);
        assert!(
            rt.topics().clock.is_none(),
            "topics cache must roll back too"
        );
    }

    #[test]
    fn undeclared_capability_and_surface_fail_with_runtime_error() {
        #[derive(Clone, Debug)]
        enum Ev {
            Wifi,
            OpenPanel,
        }

        struct RestrictedPlugin;
        impl GaryPlugin for RestrictedPlugin {
            type State = ();
            type Event = Ev;
            type Timer = Never;
            const ID: &'static str = "test.restricted";
            const NAME: &'static str = "Restricted";
            const CAPABILITIES: &'static [CapabilityName] = &[];
            const SUBSCRIBES: &'static [TopicCapability] = &[];
            const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

            fn init() -> ((), Vec<Effect<Never>>) {
                ((), Vec::new())
            }
            fn check_invariants(_: &()) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn step((): (), input: Input<Ev, Never>, _: &Topics) -> ((), Vec<Effect<Never>>) {
                match input {
                    Input::Action(Ev::Wifi) => ((), vec![Effect::WifiScan(RequestId(1))]),
                    Input::Action(Ev::OpenPanel) => {
                        ((), vec![Effect::SurfaceSummon(Surface::Panel)])
                    }
                    Input::Topic(_)
                    | Input::MediaKey(_)
                    | Input::Surface(_)
                    | Input::AsyncCompleted { .. } => ((), Vec::new()),
                    Input::TimerFired(never) => match never {},
                }
            }
            fn render(_: &(), _: Surface, _: &Topics, _: &mut Ui<Ev>) {}
        }

        let (mut rt, _) = Runtime::<RestrictedPlugin>::new().expect("boot");
        assert_eq!(
            rt.dispatch(Input::Action(Ev::Wifi)),
            Err(RuntimeError::UndeclaredCapability(CapabilityName::WiFi))
        );
        assert_eq!(
            rt.dispatch(Input::Action(Ev::OpenPanel)),
            Err(RuntimeError::UndeclaredSurface(Surface::Panel))
        );
        assert_eq!(
            rt.render(Surface::Panel),
            Err(RuntimeError::UndeclaredSurface(Surface::Panel))
        );

        let mut host = MockHost::new();
        assert_eq!(
            host.ingest(vec![HostEffect::WifiScan(RequestId(2))]),
            Err(RuntimeError::UndeclaredCapability(CapabilityName::WiFi))
        );
    }

    #[test]
    fn rearming_timer_cancels_old_token_and_drops_stale_fire() {
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
        enum Key {
            Debounce,
        }
        #[derive(Clone, Debug)]
        enum Ev {
            Arm(u64),
            Cancel,
        }

        struct TimerPlugin;
        impl GaryPlugin for TimerPlugin {
            type State = Vec<Key>;
            type Event = Ev;
            type Timer = Key;
            const ID: &'static str = "test.timer";
            const NAME: &'static str = "Timer";
            const CAPABILITIES: &'static [CapabilityName] = &[];
            const SUBSCRIBES: &'static [TopicCapability] = &[];
            const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

            fn init() -> (Vec<Key>, Vec<Effect<Key>>) {
                (Vec::new(), Vec::new())
            }
            fn check_invariants(_: &Vec<Key>) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn step(
                mut fired: Vec<Key>,
                input: Input<Ev, Key>,
                _: &Topics,
            ) -> (Vec<Key>, Vec<Effect<Key>>) {
                match input {
                    Input::Action(Ev::Arm(ms)) => (
                        fired,
                        vec![Effect::TimerSet {
                            key: Key::Debounce,
                            delay: Millis::from_clamped(ms),
                        }],
                    ),
                    Input::Action(Ev::Cancel) => (fired, vec![Effect::TimerCancel(Key::Debounce)]),
                    Input::TimerFired(key) => {
                        fired.push(key);
                        (fired, Vec::new())
                    }
                    Input::Topic(_)
                    | Input::MediaKey(_)
                    | Input::Surface(_)
                    | Input::AsyncCompleted { .. } => (fired, Vec::new()),
                }
            }
            fn render(_: &Vec<Key>, _: Surface, _: &Topics, _: &mut Ui<Ev>) {}
        }

        let (mut rt, _) = Runtime::<TimerPlugin>::new().expect("boot");
        let first = rt.dispatch(Input::Action(Ev::Arm(100))).expect("arm 1");
        assert_eq!(
            first,
            vec![HostEffect::TimerSet {
                token: 1,
                delay: Millis::from_clamped(100),
            }]
        );

        let second = rt.dispatch(Input::Action(Ev::Arm(250))).expect("arm 2");
        assert_eq!(
            second,
            vec![
                HostEffect::TimerCancel(1),
                HostEffect::TimerSet {
                    token: 2,
                    delay: Millis::from_clamped(250),
                },
            ]
        );
        rt.check_invariants().expect("invariants");

        assert!(rt.dispatch_timer(1).expect("stale ignored").is_empty());
        assert!(rt.state().is_empty());

        assert!(rt.dispatch_timer(2).expect("active fires").is_empty());
        assert_eq!(rt.state(), &vec![Key::Debounce]);
        assert!(rt.dispatch_timer(2).expect("already fired").is_empty());

        let third = rt.dispatch(Input::Action(Ev::Arm(50))).expect("arm 3");
        assert!(matches!(
            third.as_slice(),
            [HostEffect::TimerSet { token: 3, .. }]
        ));
        assert_eq!(
            rt.dispatch(Input::Action(Ev::Cancel)).expect("cancel"),
            vec![HostEffect::TimerCancel(3)]
        );
        assert!(rt.dispatch_timer(3).expect("cancelled ignored").is_empty());
        assert_eq!(rt.state().len(), 1);
    }

    #[test]
    fn mock_host_queues_and_delivers_async_ok_and_err_out_of_order() {
        #[derive(Clone, Debug)]
        enum Ev {
            LoadBoth,
        }

        struct AsyncPlugin;
        impl GaryPlugin for AsyncPlugin {
            type State = Vec<(RequestId, String)>;
            type Event = Ev;
            type Timer = Never;
            const ID: &'static str = "test.async";
            const NAME: &'static str = "Async";
            const CAPABILITIES: &'static [CapabilityName] =
                &[CapabilityName::Audio, CapabilityName::WiFi];
            const SUBSCRIBES: &'static [TopicCapability] = &[];
            const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

            fn init() -> (Vec<(RequestId, String)>, Vec<Effect<Never>>) {
                (Vec::new(), Vec::new())
            }
            fn check_invariants(_: &Vec<(RequestId, String)>) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn step(
                mut log: Vec<(RequestId, String)>,
                input: Input<Ev, Never>,
                _: &Topics,
            ) -> (Vec<(RequestId, String)>, Vec<Effect<Never>>) {
                match input {
                    Input::Action(Ev::LoadBoth) => (
                        log,
                        vec![
                            Effect::AudioLoadAirplay(RequestId(10)),
                            Effect::WifiScan(RequestId(20)),
                        ],
                    ),
                    Input::AsyncCompleted { id, result } => {
                        let note = match result {
                            Ok(AsyncResult::AirplayTargets(t)) => format!("airplay:{}", t.len()),
                            Ok(AsyncResult::WifiScan(w)) => format!("wifi:{}", w.len()),
                            Ok(AsyncResult::Unit) => "unit".to_owned(),
                            Err(msg) => format!("err:{msg}"),
                        };
                        log.push((id, note));
                        (log, Vec::new())
                    }
                    Input::Topic(_) | Input::MediaKey(_) | Input::Surface(_) => (log, Vec::new()),
                    Input::TimerFired(never) => match never {},
                }
            }
            fn render(_: &Vec<(RequestId, String)>, _: Surface, _: &Topics, _: &mut Ui<Ev>) {}
        }

        let mut h = Harness::<AsyncPlugin>::new()
            .with_airplay(vec![AirPlayTarget {
                name: "Studio".to_owned(),
                selected: false,
            }])
            .with_wifi_networks(vec![WifiNetwork {
                ssid: Some("Lab".to_owned()),
                bssid: None,
                rssi: -45,
                noise: -90,
                channel: Some(36),
                secure: true,
                known: true,
            }]);

        h.send(Input::Action(Ev::LoadBoth));
        assert!(h.state().is_empty(), "async must NOT deliver synchronously");
        assert_eq!(
            h.host.pending_async_ids(),
            vec![RequestId(10), RequestId(20)]
        );

        assert!(
            h.complete_async_err(RequestId(20), "timeout")
                .expect("err 20")
        );
        assert!(h.complete_async_ok(RequestId(10)).expect("ok 10"));
        assert!(!h.complete_async_ok(RequestId(10)).expect("already popped"));
        assert_eq!(
            h.state(),
            &vec![
                (RequestId(20), "err:timeout".to_owned()),
                (RequestId(10), "airplay:1".to_owned()),
            ]
        );
        h.check_invariants().expect("invariants");
    }

    #[test]
    fn dyn_plugin_slot_and_manifest_for_work_end_to_end() {
        struct Simple;
        impl GaryPlugin for Simple {
            type State = u32;
            type Event = u32;
            type Timer = Never;
            const ID: &'static str = "gary.simple";
            const NAME: &'static str = "Simple";
            const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Audio];
            const SUBSCRIBES: &'static [TopicCapability] = &[CLOCK_TOPIC];
            const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

            fn init() -> (u32, Vec<Effect<Never>>) {
                (1, vec![Effect::LogInfo("booted".to_owned())])
            }
            fn check_invariants(_: &u32) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn step(s: u32, input: Input<u32, Never>, _: &Topics) -> (u32, Vec<Effect<Never>>) {
                match input {
                    Input::Action(v) => (s.saturating_add(v), Vec::new()),
                    Input::Topic(_)
                    | Input::MediaKey(_)
                    | Input::Surface(_)
                    | Input::AsyncCompleted { .. } => (s, Vec::new()),
                    Input::TimerFired(never) => match never {},
                }
            }
            fn render(_: &u32, surface: Surface, _: &Topics, ui: &mut Ui<u32>) {
                match surface {
                    Surface::MenuBarItem => {
                        ui.menu_bar_item(MenuBarItem::new("Simple").on_press(1), |ui| {
                            ui.symbol(Symbol::new(Icon::Clock));
                        });
                    }
                    Surface::Panel => {
                        ui.panel(280.0, |ui| {
                            ui.slider(Slider::new(Percent::ZERO, "vol").on_change(|_| 2));
                            ui.list_row(ListRow::new("row").on_press(3));
                        });
                    }
                    Surface::Osd => {}
                }
            }
        }

        struct OsdOnly;
        impl GaryPlugin for OsdOnly {
            type State = ();
            type Event = Never;
            type Timer = Never;
            const ID: &'static str = "gary.osd";
            const NAME: &'static str = "Osd";
            const CAPABILITIES: &'static [CapabilityName] = &[];
            const SUBSCRIBES: &'static [TopicCapability] = &[];
            const PRESENCE: PluginPresence = PluginPresence::Osd;

            fn init() -> ((), Vec<Effect<Never>>) {
                ((), Vec::new())
            }
            fn check_invariants(_: &()) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn step((): (), _: Input<Never, Never>, _: &Topics) -> ((), Vec<Effect<Never>>) {
                ((), Vec::new())
            }
            fn render(_: &(), surface: Surface, _: &Topics, ui: &mut Ui<Never>) {
                if surface == Surface::Osd {
                    ui.osd(180.0, |_| {});
                }
            }
        }

        let manifest = manifest_for::<Simple>().expect("manifest");
        manifest.check_invariants().expect("manifest invariants");
        assert_eq!(manifest.id.as_str(), "gary.simple");
        assert!(manifest.has_bar_item);
        assert!(!manifest.is_osd);
        assert_eq!(manifest.surfaces.len(), 1);

        let osd_manifest = manifest_for::<OsdOnly>().expect("osd manifest");
        osd_manifest
            .check_invariants()
            .expect("osd manifest invariants");
        assert!(!osd_manifest.has_bar_item);
        assert!(osd_manifest.is_osd);
        assert_eq!(osd_manifest.surfaces.len(), 1);

        let mut slot: Box<dyn DynPluginSlot> =
            Box::new(Runtime::<Simple>::new_slot().expect("slot"));
        assert_eq!(slot.plugin_id(), "gary.simple");
        assert_eq!(
            slot.take_initial_effects(),
            vec![HostEffect::LogInfo("booted".to_owned())]
        );
        assert!(slot.take_initial_effects().is_empty());

        let bar = slot
            .render(Surface::MenuBarItem)
            .expect("menu bar item")
            .expect("tree");
        let panel = slot.render(Surface::Panel).expect("panel").expect("tree");
        assert_eq!(
            slot.render(Surface::Osd),
            Err(RuntimeError::UndeclaredSurface(Surface::Osd))
        );
        assert!(!bar.nodes.is_empty());
        assert!(!panel.nodes.is_empty());
        let bar_re = slot
            .render(Surface::MenuBarItem)
            .expect("menu bar item 2")
            .expect("tree");
        assert_eq!(bar, bar_re);

        let mut osd_slot = Runtime::<OsdOnly>::new_slot().expect("osd slot");
        let osd = osd_slot.render(Surface::Osd).expect("osd").expect("tree");
        assert!(!osd.nodes.is_empty());
        assert_eq!(
            osd_slot.render(Surface::MenuBarItem),
            Err(RuntimeError::UndeclaredSurface(Surface::MenuBarItem))
        );

        let ev = bar
            .nodes
            .iter()
            .find_map(|n| {
                if let crate::ui::UiNode::MenuBarItem(p) = n {
                    p.on_press.map(UiEvent::Press)
                } else {
                    None
                }
            })
            .expect("menu bar item press");
        assert!(slot.dispatch_ui_event(ev).expect("ui").is_empty());
        slot.check_invariants().expect("slot invariants");
    }

    #[test]
    fn fuzz_plugin_catches_two_step_bug_via_tear_pbt() {
        #[derive(Clone, Debug, PartialEq, Eq)]
        enum Bug {
            Idle,
            Opened,
            Broken,
        }
        struct Buggy;
        impl GaryPlugin for Buggy {
            type State = Bug;
            type Event = Never;
            type Timer = Never;
            const ID: &'static str = "test.buggy";
            const NAME: &'static str = "Buggy";
            const CAPABILITIES: &'static [CapabilityName] = &[];
            const SUBSCRIBES: &'static [TopicCapability] = &[];
            const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

            fn init() -> (Bug, Vec<Effect<Never>>) {
                (Bug::Idle, Vec::new())
            }
            fn check_invariants(state: &Bug) -> Result<(), InvariantViolation> {
                match state {
                    Bug::Idle | Bug::Opened => Ok(()),
                    Bug::Broken => Err(InvariantViolation::new("Buggy", "open then media key")),
                }
            }
            fn step(
                state: Bug,
                input: Input<Never, Never>,
                _: &Topics,
            ) -> (Bug, Vec<Effect<Never>>) {
                let next = match (state, input) {
                    (
                        Bug::Idle | Bug::Opened | Bug::Broken,
                        Input::Surface(SurfaceEvent::Opened(_)),
                    ) => Bug::Opened,
                    (Bug::Opened, Input::MediaKey(MediaKeyEvent { .. })) => Bug::Broken,
                    (s, Input::Surface(SurfaceEvent::Closed(_)))
                    | (s, Input::Topic(_))
                    | (s, Input::AsyncCompleted { .. })
                    | (s @ (Bug::Idle | Bug::Broken), Input::MediaKey(_)) => s,
                    (_, Input::Action(never) | Input::TimerFired(never)) => match never {},
                };
                (next, Vec::new())
            }
            fn render(_: &Bug, _: Surface, _: &Topics, _: &mut Ui<Never>) {}
        }

        let err = fuzz_plugin::<Buggy>(FuzzConfig {
            seed: 42,
            runs: 300,
            max_steps: 16,
        })
        .expect_err("fuzzer must catch Buggy");
        assert!(err.message.contains("open then media key"), "got: {err}");
    }

    #[test]
    fn plugin_presence_never_is_empty_or_combines_menu_bar_item_and_osd() {
        struct MenuBarOnly;
        impl GaryPlugin for MenuBarOnly {
            type State = ();
            type Event = Never;
            type Timer = Never;
            const ID: &'static str = "gary.menu-bar-only";
            const NAME: &'static str = "Menu Bar Only";
            const CAPABILITIES: &'static [CapabilityName] = &[];
            const SUBSCRIBES: &'static [TopicCapability] = &[];
            const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

            fn init() -> ((), Vec<Effect<Never>>) {
                ((), Vec::new())
            }
            fn check_invariants(_: &()) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn step((): (), _: Input<Never, Never>, _: &Topics) -> ((), Vec<Effect<Never>>) {
                ((), Vec::new())
            }
            fn render(_: &(), _: Surface, _: &Topics, _: &mut Ui<Never>) {}
        }

        let menu_bar_manifest = manifest_for::<MenuBarOnly>().expect("menu bar manifest");
        menu_bar_manifest
            .check_invariants()
            .expect("menu bar manifest invariants");
        assert!(menu_bar_manifest.has_bar_item);
        assert!(!menu_bar_manifest.is_osd);
        assert!(menu_bar_manifest.surfaces.is_empty());

        for presence in [
            PluginPresence::MenuBarItem,
            PluginPresence::MenuBarItemWithPanel,
            PluginPresence::Osd,
        ] {
            let surfaces = presence.surfaces();
            assert!(!surfaces.is_empty(), "{presence:?} must declare a surface");
            let has_menu_bar_item = surfaces.contains(&Surface::MenuBarItem);
            let has_osd = surfaces.contains(&Surface::Osd);
            assert!(
                !(has_menu_bar_item && has_osd),
                "{presence:?} must not combine MenuBarItem and Osd"
            );
        }
    }
}
