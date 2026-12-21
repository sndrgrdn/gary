//! Hermetic in-memory test harness, mock host, and shrinking invariant fuzzer.

mod fuzz;
mod harness;
mod mock;

pub use fuzz::{FuzzConfig, FuzzFailure, FuzzReport, FuzzStep, fuzz_plugin};
pub use harness::Harness;
pub use mock::MockHost;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        AirplayTarget, AwakeMode, BatteryCell, BatterySnapshot, BrightnessSnapshot, DisplayLevel,
        FocusMode, FocusSnapshot, Icon, LocationPermission, MediaKeyEvent, Millis, NonNegF64,
        NowPlayingCommand, NowPlayingTrack, Percent, PowerSource, SurfaceEvent, TimerToken,
        TopicUpdate, Topics, WifiNetwork, WifiRadioState, WifiSnapshot,
    };
    use crate::effects::{Effect, Effects};
    use crate::plugin::{GaryPlugin, Input, InvariantViolation, Runtime, RuntimeError};
    use crate::testing::fuzz::check_trace;
    use crate::ui::{
        BarPill, ColProps, DragPhase, IconButton, Label, ListRow, PanelTrailing, ProgressTrack,
        Segmented, Slider, StackProps, Symbol, Ui, UiEvent, UiNode, UiTree,
    };
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn percent_contract_holds_for_arbitrary_and_hostile_floats() {
        let g = gens::tuple((
            gens::constant_from([
                -100.0_f32,
                -0.01,
                -0.0,
                0.0,
                0.25,
                0.5,
                0.999,
                1.0,
                1.01,
                100.0,
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
            ]),
            gens::f32_range(-2.0..=2.0),
        ));
        property(g, |_cx, (raw, delta)| {
            let clamped = Percent::clamped(raw);
            prop_assert!(clamped.value().is_finite());
            prop_assert!((0.0..=1.0).contains(&clamped.value()));
            if raw == 0.0 {
                prop_assert_eq!(clamped.value().to_bits(), 0.0_f32.to_bits());
            }

            if raw.is_finite() && (0.0..=1.0).contains(&raw) {
                let p = Percent::new(raw).expect("valid percent");
                let stepped = p.step(delta);
                prop_assert!(stepped.value().is_finite());
                prop_assert!((0.0..=1.0).contains(&stepped.value()));
            } else {
                prop_assert_eq!(Percent::new(raw), None);
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn millis_rejects_zero_and_accepts_positive() {
        property(gens::u64_range(0..=10_000), |_cx, raw| {
            if raw == 0 {
                prop_assert_eq!(Millis::new(raw), None);
                prop_assert_eq!(Millis::from_clamped(raw).value(), 1);
            } else {
                prop_assert_eq!(Millis::new(raw).map(Millis::value), Some(raw));
                prop_assert_eq!(Millis::from_clamped(raw).value(), raw);
            }
        })
        .check();
    }

    #[test]
    fn ui_tree_rejects_empty_accessibility_label() {
        struct BadUi;
        impl GaryPlugin for BadUi {
            type State = ();
            type Event = crate::plugin::Never;
            fn id() -> &'static str {
                "test.bad-ui"
            }
            fn check_invariants(_: &()) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn render(_: &(), _: &str, _: &Topics, ui: &mut Ui<Self::Event>) {
                ui.bar_pill(BarPill::new("   "), |ui| {
                    ui.symbol(Symbol::new(Icon::Clock));
                });
            }
        }

        let mut h = Harness::<BadUi>::new();
        let err = h.try_render("bar").expect_err("empty label must fail");
        assert!(err.to_string().contains("non-empty accessibility label"));
    }

    #[test]
    fn runtime_dispatch_preserves_state_on_invariant_violation() {
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        struct CounterState(u32);

        struct GuardedPlugin;
        impl GaryPlugin for GuardedPlugin {
            type State = CounterState;
            type Event = u32;
            fn id() -> &'static str {
                "test.guarded"
            }
            fn check_invariants(state: &CounterState) -> Result<(), InvariantViolation> {
                if state.0 > 10 {
                    return Err(InvariantViolation("counter exceeded 10".to_owned()));
                }
                Ok(())
            }
            fn on_action(_: CounterState, event: u32, _: &Topics) -> (CounterState, Effects) {
                (CounterState(event), Effects::none())
            }
            fn render(_: &CounterState, _: &str, _: &Topics, _: &mut Ui<u32>) {}
        }

        let mut rt = Runtime::<GuardedPlugin>::new();
        let mut host = MockHost::new();
        rt.dispatch(Input::Action(7), &mut host)
            .expect("valid transition");
        assert_eq!(rt.state(), &CounterState(7));

        let err = rt
            .dispatch(Input::Action(42), &mut host)
            .expect_err("violation must fail");
        assert!(matches!(err, RuntimeError::Invariant(_)));
        assert_eq!(rt.state(), &CounterState(7));
    }

    #[test]
    fn fuzz_shrinker_produces_one_minimal_trace() {
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        enum BugState {
            #[default]
            Idle,
            SawOpen,
            Broken,
        }

        struct BrokenPlugin;
        impl GaryPlugin for BrokenPlugin {
            type State = BugState;
            type Event = ();
            fn id() -> &'static str {
                "test.broken"
            }
            fn check_invariants(state: &BugState) -> Result<(), InvariantViolation> {
                match state {
                    BugState::Idle | BugState::SawOpen => Ok(()),
                    BugState::Broken => {
                        Err(InvariantViolation("opened then received media key".into()))
                    }
                }
            }
            fn on_surface(state: BugState, ev: SurfaceEvent, _: &Topics) -> (BugState, Effects) {
                match ev {
                    SurfaceEvent::Opened(_) => (BugState::SawOpen, Effects::none()),
                    SurfaceEvent::Closed(_) => (state, Effects::none()),
                }
            }
            fn on_media_key(state: BugState, _: MediaKeyEvent, _: &Topics) -> (BugState, Effects) {
                match state {
                    BugState::SawOpen => (BugState::Broken, Effects::none()),
                    BugState::Idle | BugState::Broken => (state, Effects::none()),
                }
            }
            fn render(_: &BugState, _: &str, _: &Topics, _: &mut Ui<()>) {}
        }

        let err = fuzz_plugin::<BrokenPlugin>(FuzzConfig {
            seed: 42,
            runs: 300,
            max_steps: 24,
            surfaces: &["main"],
        })
        .expect_err("fuzzer must catch BrokenPlugin");

        assert_eq!(err.minimized_trace.len(), 2, "expected 2 steps, got {err}");
        assert!(err.error.contains("opened then received media key"));
        assert!(check_trace::<BrokenPlugin>(&err.minimized_trace, &["main"]).is_err());
        for idx in 0..err.minimized_trace.len() {
            let mut reduced = err.minimized_trace.clone();
            reduced.remove(idx);
            assert!(
                check_trace::<BrokenPlugin>(&reduced, &["main"]).is_ok(),
                "removing step {idx} must pass for 1-minimality"
            );
        }
    }

    #[test]
    fn action_ids_are_stable_across_rerenders_and_disjoint_across_surfaces() {
        struct DualSurface;
        impl GaryPlugin for DualSurface {
            type State = ();
            type Event = u8;
            fn id() -> &'static str {
                "test.dual-surface"
            }
            fn check_invariants(_: &()) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn render(_: &(), surface: &str, _: &Topics, ui: &mut Ui<u8>) {
                match surface {
                    "bar" => {
                        ui.bar_pill(BarPill::new("bar").on_press(1).on_middle_press(2), |_| {});
                    }
                    "main" => {
                        ui.popover(304.0, |ui| {
                            ui.slider(Slider::new(Percent::ZERO, "vol").on_change(|_| 3));
                            ui.list_row(ListRow::new("row").on_press(4));
                        });
                    }
                    _ => {}
                }
            }
        }

        let mut rt = Runtime::<DualSurface>::new();
        let bar_first = rt.render("bar").expect("bar 1").expect("tree");
        let main_first = rt.render("main").expect("main 1").expect("tree");
        let bar_second = rt.render("bar").expect("bar 2").expect("tree");
        let main_second = rt.render("main").expect("main 2").expect("tree");

        assert_eq!(bar_first, bar_second);
        assert_eq!(main_first, main_second);
        rt.check_invariants().expect("invariants hold");

        let extract_ids = |events: Vec<UiEvent>| -> Vec<u32> {
            events
                .into_iter()
                .map(|ev| match ev {
                    UiEvent::Press(id)
                    | UiEvent::MiddlePress(id)
                    | UiEvent::Scroll { action: id, .. }
                    | UiEvent::Toggle { action: id, .. }
                    | UiEvent::Change { action: id, .. }
                    | UiEvent::Select { action: id, .. } => id,
                })
                .collect()
        };

        let bar_ids = extract_ids(rt.registered_ui_events("bar"));
        let main_ids = extract_ids(rt.registered_ui_events("main"));
        assert_eq!(bar_ids.len(), 2);
        assert_eq!(main_ids.len(), 2);
        for id in &bar_ids {
            assert!(!main_ids.contains(id));
            assert!(*id >= 1);
        }
    }

    #[test]
    fn ui_tree_validate_rejects_cycles_shared_nodes_and_depth_cap() {
        let chain = |depth: usize| {
            let mut nodes = vec![UiNode::Spacer];
            for parent in 0..depth {
                nodes.push(UiNode::Row(StackProps {
                    gap: 0.0,
                    align: None,
                    justify: None,
                    children: vec![u32::try_from(parent).expect("fits in u32")],
                }));
            }
            UiTree {
                root: u32::try_from(depth).expect("fits in u32"),
                nodes,
            }
        };

        assert!(chain(64).validate().is_ok());
        assert!(
            chain(65)
                .validate()
                .expect_err("depth 65 exceeds cap")
                .contains("depth limit")
        );

        let cycle = UiTree {
            root: 0,
            nodes: vec![UiNode::Row(StackProps {
                gap: 0.0,
                align: None,
                justify: None,
                children: vec![0],
            })],
        };
        assert!(
            cycle
                .validate()
                .expect_err("cycle must fail")
                .contains("cycle")
        );

        let diamond = UiTree {
            root: 3,
            nodes: vec![
                UiNode::Spacer,
                UiNode::Row(StackProps {
                    gap: 0.0,
                    align: None,
                    justify: None,
                    children: vec![0],
                }),
                UiNode::Col(ColProps {
                    gap: 0.0,
                    align: None,
                    justify: None,
                    max_height: None,
                    children: vec![0],
                }),
                UiNode::Row(StackProps {
                    gap: 0.0,
                    align: None,
                    justify: None,
                    children: vec![1, 2],
                }),
            ],
        };
        assert!(
            diamond
                .validate()
                .expect_err("shared DAG node must fail strict tree invariant")
                .contains("shared node")
        );
    }

    #[test]
    fn system_topics_segmented_control_and_mock_effects() {
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        struct State {
            selected: u32,
            scanned: usize,
        }

        #[derive(Clone, Debug, PartialEq, Eq)]
        enum Ev {
            Select(u32),
        }

        struct TopicsPlugin;
        impl GaryPlugin for TopicsPlugin {
            type State = State;
            type Event = Ev;

            fn id() -> &'static str {
                "test.system-topics"
            }

            fn check_invariants(_: &State) -> Result<(), InvariantViolation> {
                Ok(())
            }

            fn render(state: &State, _: &str, _: &Topics, ui: &mut Ui<Ev>) {
                ui.segmented(
                    Segmented::new(["Off", "System", "Display"], state.selected)
                        .on_select(Ev::Select),
                );
            }

            fn on_action(mut state: State, event: Ev, _: &Topics) -> (State, Effects) {
                match event {
                    Ev::Select(idx) => {
                        state.selected = idx;
                        let mode = match idx {
                            1 => AwakeMode::System,
                            2 => AwakeMode::Display,
                            _ => AwakeMode::Off,
                        };
                        (
                            state,
                            Effects::none()
                                .power_set_awake(mode)
                                .wifi_scan()
                                .bluetooth_pair("aa:bb")
                                .now_playing_control(NowPlayingCommand::Toggle)
                                .log_info("updated awake mode"),
                        )
                    }
                }
            }

            fn on_wifi_scanned(mut state: State, networks: Vec<WifiNetwork>) -> (State, Effects) {
                state.scanned = networks.len();
                (state, Effects::none())
            }
        }

        let mut topics = Topics::default();
        topics.apply(TopicUpdate::Battery(BatterySnapshot::Present(
            BatteryCell {
                percent: Percent::clamped(0.8),
                source: PowerSource::Ac,
                charging: true,
            },
        )));
        topics.apply(TopicUpdate::Focus(FocusSnapshot::Available(
            FocusMode::Active("Work".to_owned()),
        )));
        topics.apply(TopicUpdate::NowPlaying(Some(NowPlayingTrack {
            title: "Song".to_owned(),
            artist: None,
            album: None,
            playing: true,
            elapsed_secs: Some(NonNegF64::clamped(12.5)),
            duration_secs: Some(NonNegF64::clamped(200.0)),
            has_artwork: true,
        })));
        topics.apply(TopicUpdate::Wifi(WifiSnapshot {
            radio: WifiRadioState::Disconnected,
            location: LocationPermission::Allowed,
            interface_name: Some("en0".to_owned()),
        }));
        topics.apply(TopicUpdate::PowerAwake(AwakeMode::Display));
        assert!(topics.battery.is_some());
        assert!(topics.focus.is_some());
        assert!(topics.now_playing.is_some());
        assert!(topics.wifi.is_some());
        assert_eq!(topics.power_awake, Some(AwakeMode::Display));

        let mut h = Harness::<TopicsPlugin>::new()
            .with_now_playing(Some(NowPlayingTrack {
                title: "Song".to_owned(),
                artist: None,
                album: None,
                playing: false,
                elapsed_secs: Some(NonNegF64::ZERO),
                duration_secs: Some(NonNegF64::clamped(120.0)),
                has_artwork: false,
            }))
            .with_wifi_networks(vec![WifiNetwork {
                ssid: "Studio".to_owned(),
                bssid: None,
                rssi_dbm: -50,
                noise_dbm: -90,
                channel: Some(36),
                secure: true,
                known: true,
            }]);

        h.select_segmented("main", 2);
        assert_eq!(h.state().selected, 2);
        assert_eq!(h.state().scanned, 1);
        assert_eq!(h.host.power_awake, AwakeMode::Display);
        assert!(h.host.now_playing.as_ref().is_some_and(|t| t.playing));
        assert_eq!(h.host.logs, vec!["INFO: updated awake mode".to_owned()]);
        h.observe(&[
            Effect::PowerSetAwake(AwakeMode::Display),
            Effect::WifiScan,
            Effect::BluetoothPair("aa:bb".to_owned()),
            Effect::NowPlayingControl(NowPlayingCommand::Toggle),
            Effect::LogInfo("updated awake mode".to_owned()),
        ]);
    }

    #[test]
    fn slider_drag_phase_artwork_empty_action_and_async_topics() {
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        struct State {
            changed: Vec<u32>,
            drags: Vec<(u32, DragPhase)>,
            scanned: usize,
            airplay_count: usize,
            retried: usize,
            last_error: Option<String>,
        }

        #[derive(Clone, Debug, PartialEq, Eq)]
        enum Ev {
            Change(Percent),
            Drag(Percent, DragPhase),
            Press,
            Retry,
        }

        struct RichUiPlugin;
        impl GaryPlugin for RichUiPlugin {
            type State = State;
            type Event = Ev;

            fn id() -> &'static str {
                "test.rich-ui"
            }

            fn check_invariants(_: &State) -> Result<(), InvariantViolation> {
                Ok(())
            }

            fn render(_: &State, _: &str, _: &Topics, ui: &mut Ui<Ev>) {
                ui.popover(304.0, |ui| {
                    ui.panel_header_subtitle("Media", "Connected");
                    ui.scroll_col(4.0, 240.0, |ui| {
                        ui.label(Label::new("Long Title").max_width(180.0).truncate());
                        ui.progress_track(ProgressTrack::new(Percent::clamped(0.5)));
                        ui.now_playing_artwork(48.0, Some(8.0));
                        ui.icon_button(
                            IconButton::new(Icon::Play, "Play")
                                .size(32.0)
                                .icon_size(16.0)
                                .round(true)
                                .on_press(Ev::Press),
                        );
                        ui.slider(
                            Slider::new(Percent::clamped(0.5), "change").on_change(Ev::Change),
                        );
                        ui.slider(Slider::new(Percent::clamped(0.5), "drag").on_drag(Ev::Drag));
                        ui.empty_state_with_action(Icon::Refresh, "Offline", "Retry", Ev::Retry);
                    });
                });
            }

            fn on_action(mut state: State, event: Ev, _: &Topics) -> (State, Effects) {
                match event {
                    Ev::Change(v) => state.changed.push((v.value() * 100.0).round() as u32),
                    Ev::Drag(v, p) => state.drags.push(((v.value() * 100.0).round() as u32, p)),
                    Ev::Press => {
                        return (
                            state,
                            Effects::none()
                                .bluetooth_request_access()
                                .wifi_request_location(),
                        );
                    }
                    Ev::Retry => state.retried = state.retried.saturating_add(1),
                }
                (state, Effects::none())
            }

            fn on_airplay_loaded(
                mut state: State,
                targets: Vec<AirplayTarget>,
            ) -> (State, Effects) {
                state.airplay_count = targets.len();
                (state, Effects::none())
            }

            fn on_wifi_scanned(mut state: State, networks: Vec<WifiNetwork>) -> (State, Effects) {
                state.scanned = networks.len();
                (state, Effects::none())
            }

            fn on_effect_failed(mut state: State, message: String) -> (State, Effects) {
                state.last_error = Some(message);
                (state, Effects::none())
            }
        }

        let mut h = Harness::<RichUiPlugin>::new();
        let tree = h.render("main").expect("renders tree");
        assert!(tree.nodes.iter().any(|n| matches!(
            n,
            UiNode::Col(p) if p.max_height == Some(240.0)
        )));
        assert!(tree.nodes.iter().any(|n| matches!(
            n,
            UiNode::Label(p) if p.max_width == Some(180.0) && p.truncate
        )));
        assert!(tree.nodes.iter().any(|n| matches!(
            n,
            UiNode::ProgressTrack(p) if p.width.is_none()
        )));
        assert!(tree.nodes.iter().any(|n| matches!(
            n,
            UiNode::PanelHeader(p)
                if p.title == "Media"
                    && p.trailing == Some(PanelTrailing::Subtitle("Connected".to_owned()))
        )));
        assert!(tree.nodes.iter().any(|n| matches!(
            n,
            UiNode::NowPlayingArtwork(p) if p.size == 48.0 && p.radius == Some(8.0)
        )));
        assert!(tree.nodes.iter().any(|n| matches!(
            n,
            UiNode::IconButton(p) if p.size == Some(32.0) && p.icon_size == Some(16.0) && p.round
        )));

        h.click_icon_button("main", "Play");
        h.observe(&[Effect::BluetoothRequestAccess, Effect::WifiRequestLocation]);

        let retry_action = tree
            .nodes
            .iter()
            .find_map(|n| match n {
                UiNode::EmptyState(p) => p.action.as_ref().map(|a| a.on_action),
                _ => None,
            })
            .expect("empty state action");
        h.dispatch_ui(UiEvent::Press(retry_action));
        assert_eq!(h.state().retried, 1);

        for phase in [
            DragPhase::Start,
            DragPhase::Move,
            DragPhase::Cancel,
            DragPhase::Commit,
        ] {
            h.drag("main", "change", Percent::clamped(0.25), phase);
            h.drag("main", "drag", Percent::clamped(0.75), phase);
        }
        assert_eq!(h.state().changed, vec![25, 25, 25]);
        assert_eq!(
            h.state().drags,
            vec![
                (75, DragPhase::Start),
                (75, DragPhase::Move),
                (75, DragPhase::Cancel),
                (75, DragPhase::Commit),
            ]
        );

        h.send(Input::Topic(TopicUpdate::AirplayTargets(Ok(vec![
            AirplayTarget {
                name: "Office".to_owned(),
                selected: true,
            },
        ]))));
        assert_eq!(h.state().airplay_count, 1);

        h.send(Input::Topic(TopicUpdate::AirplayTargets(Err(
            "airplay failed".to_owned(),
        ))));
        assert_eq!(h.state().last_error.as_deref(), Some("airplay failed"));

        h.send(Input::Topic(TopicUpdate::WifiScan(Ok(vec![WifiNetwork {
            ssid: "Cafe".to_owned(),
            bssid: None,
            rssi_dbm: -60,
            noise_dbm: -90,
            channel: Some(11),
            secure: true,
            known: false,
        }]))));
        assert_eq!(h.state().scanned, 1);

        h.send(Input::Topic(TopicUpdate::WifiScan(Err(
            "scan failed".to_owned()
        ))));
        assert_eq!(h.state().last_error.as_deref(), Some("scan failed"));
    }

    #[test]
    fn harness_timer_fired_removes_active_timer_and_mock_host_infallible_effects_skip_fail() {
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        struct TimerState {
            scheduled: Option<TimerToken>,
            fired: Option<TimerToken>,
            error: Option<String>,
        }

        struct TimerPlugin;
        impl GaryPlugin for TimerPlugin {
            type State = TimerState;
            type Event = ();
            fn id() -> &'static str {
                "test.timer"
            }
            fn check_invariants(_: &TimerState) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn on_action(state: TimerState, (): (), _: &Topics) -> (TimerState, Effects) {
                (
                    state,
                    Effects::none()
                        .surface_summon("osd")
                        .timer_after(Millis::from_clamped(500))
                        .log_warn("ping")
                        .wifi_scan(),
                )
            }
            fn on_timer_scheduled(
                mut state: TimerState,
                token: TimerToken,
            ) -> (TimerState, Effects) {
                state.scheduled = Some(token);
                (state, Effects::none())
            }
            fn on_timer_fired(mut state: TimerState, token: TimerToken) -> (TimerState, Effects) {
                state.fired = Some(token);
                (state, Effects::none())
            }
            fn on_effect_failed(mut state: TimerState, msg: String) -> (TimerState, Effects) {
                state.error = Some(msg);
                (state, Effects::none())
            }
            fn render(_: &TimerState, _: &str, _: &Topics, _: &mut Ui<()>) {}
        }

        let mut h = Harness::<TimerPlugin>::new();
        h.fail_next_effect("wifi offline");
        h.send_action(());
        let tok = h.state().scheduled.expect("timer scheduled");
        assert!(h.host.active_timers.contains(&tok));
        assert_eq!(h.state().error.as_deref(), Some("wifi offline"));
        assert_eq!(h.host.logs, vec!["WARN: ping".to_owned()]);

        h.send(Input::TimerFired(tok));
        assert!(!h.host.active_timers.contains(&tok));
        assert_eq!(h.state().fired, Some(tok));
        h.check_invariants().expect("invariants hold");
    }

    #[test]
    #[should_panic(expected = "no enabled clickable row")]
    fn harness_click_row_rejects_disabled_row() {
        struct DisabledPlugin;
        impl GaryPlugin for DisabledPlugin {
            type State = ();
            type Event = ();
            fn id() -> &'static str {
                "test.disabled-row"
            }
            fn check_invariants(_: &()) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn render(_: &(), _: &str, _: &Topics, ui: &mut Ui<()>) {
                ui.list_row(ListRow::new("Locked").disabled(true).on_press(()));
            }
        }
        let mut h = Harness::<DisabledPlugin>::new();
        h.click_row("main", "Locked");
    }

    #[test]
    #[should_panic(expected = "no enabled segmented control accepting option index 3")]
    fn harness_select_segmented_rejects_out_of_bounds_index() {
        struct SegPlugin;
        impl GaryPlugin for SegPlugin {
            type State = ();
            type Event = u32;
            fn id() -> &'static str {
                "test.seg"
            }
            fn check_invariants(_: &()) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn render(_: &(), _: &str, _: &Topics, ui: &mut Ui<u32>) {
                ui.segmented(Segmented::new(["A", "B"], 0).on_select(|i| i));
            }
        }
        let mut h = Harness::<SegPlugin>::new();
        h.select_segmented("main", 3);
    }

    #[test]
    fn primary_display_prefers_controllable_builtin() {
        let display = |id: &str, builtin: bool, brightness: Option<f32>| DisplayLevel {
            id: id.to_owned(),
            builtin,
            brightness: brightness.map(Percent::clamped),
            control: None,
        };

        let mut topics = Topics {
            brightness: Some(BrightnessSnapshot {
                displays: vec![
                    display("ext-none", false, None),
                    display("builtin-none", true, None),
                    display("ext-ok", false, Some(0.5)),
                    display("builtin-ok", true, Some(0.7)),
                ],
            }),
            ..Topics::default()
        };
        assert_eq!(
            topics.primary_display().map(|d| d.id.as_str()),
            Some("builtin-ok")
        );

        topics.brightness = Some(BrightnessSnapshot {
            displays: vec![
                display("builtin-none", true, None),
                display("ext-ok", false, Some(0.5)),
            ],
        });
        assert_eq!(
            topics.primary_display().map(|d| d.id.as_str()),
            Some("ext-ok")
        );

        topics.brightness = Some(BrightnessSnapshot {
            displays: vec![display("builtin-none", true, None)],
        });
        assert_eq!(topics.primary_display(), None);
    }
}
