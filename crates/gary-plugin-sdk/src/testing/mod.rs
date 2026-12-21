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
        AwakeMode, BatteryCell, BatterySnapshot, BrightnessSnapshot, DisplayLevel, FocusMode,
        FocusSnapshot, Icon, LocationPermission, MediaKeyEvent, Millis, NowPlayingCommand,
        NowPlayingTrack, Percent, PowerSource, SurfaceEvent, TopicUpdate, Topics, WifiNetwork,
        WifiRadioState, WifiSnapshot,
    };
    use crate::effects::{Effect, Effects};
    use crate::plugin::{GaryPlugin, InvariantViolation};
    use crate::ui::{BarPill, Segmented, StackProps, Ui, UiNode, UiTree};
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
            fn render(_: &(), _: &str, _: &crate::domain::Topics, ui: &mut Ui<Self::Event>) {
                ui.bar_pill(BarPill::new("   "), |ui| {
                    ui.symbol(crate::ui::Symbol::new(Icon::Clock));
                });
            }
        }

        let mut h = Harness::<BadUi>::new();
        let err = h.try_render("bar").expect_err("empty label must fail");
        assert!(err.to_string().contains("non-empty accessibility label"));
    }

    #[test]
    fn fuzz_shrinker_minimizes_two_step_bug() {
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
            fn on_surface(
                state: BugState,
                ev: SurfaceEvent,
                _: &crate::domain::Topics,
            ) -> (BugState, Effects) {
                match ev {
                    SurfaceEvent::Opened(_) => (BugState::SawOpen, Effects::none()),
                    SurfaceEvent::Closed(_) => (state, Effects::none()),
                }
            }
            fn on_media_key(
                state: BugState,
                _: MediaKeyEvent,
                _: &crate::domain::Topics,
            ) -> (BugState, Effects) {
                match state {
                    BugState::SawOpen => (BugState::Broken, Effects::none()),
                    BugState::Idle | BugState::Broken => (state, Effects::none()),
                }
            }
            fn render(_: &BugState, _: &str, _: &crate::domain::Topics, _: &mut Ui<()>) {}
        }

        let err = fuzz_plugin::<BrokenPlugin>(FuzzConfig {
            seed: 42,
            runs: 300,
            max_steps: 24,
            surfaces: &["main"],
        })
        .expect_err("fuzzer must catch BrokenPlugin");

        assert!(
            err.minimized_trace.len() <= 3,
            "expected <= 3 steps, got {err}"
        );
        assert!(err.error.contains("opened then received media key"));
    }

    #[test]
    fn alloc_action_wraps_past_zero() {
        let mut ui = Ui::<()>::new(u32::MAX);
        ui.bar_pill(
            BarPill::new("pill").on_press(()).on_middle_press(()),
            |_| {},
        );
        let (_, actions, next_id) = ui.finish();
        assert_eq!(next_id, 2);
        let ids: Vec<u32> = actions
            .registered_events()
            .into_iter()
            .map(|ev| match ev {
                crate::ui::UiEvent::Press(id)
                | crate::ui::UiEvent::MiddlePress(id)
                | crate::ui::UiEvent::Scroll { action: id, .. }
                | crate::ui::UiEvent::Toggle { action: id, .. }
                | crate::ui::UiEvent::Change { action: id, .. }
                | crate::ui::UiEvent::Select { action: id, .. } => id,
            })
            .collect();
        assert!(ids.contains(&u32::MAX));
        assert!(ids.contains(&1));
        assert!(!ids.contains(&0));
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

    #[test]
    fn ui_tree_validate_handles_cycles_diamonds_and_depth_cap() {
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
                UiNode::Col(StackProps {
                    gap: 0.0,
                    align: None,
                    justify: None,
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
        assert!(diamond.validate().is_ok());
    }

    #[test]
    fn wave1_topics_segmented_and_mock_effects() {
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        struct State {
            selected: u32,
            scanned: usize,
        }

        #[derive(Clone, Debug, PartialEq, Eq)]
        enum Ev {
            Select(u32),
        }

        struct Wave1Plugin;
        impl GaryPlugin for Wave1Plugin {
            type State = State;
            type Event = Ev;

            fn id() -> &'static str {
                "test.wave1"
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
                                .now_playing_control(NowPlayingCommand::Toggle),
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
            elapsed_secs: Some(12.5),
            duration_secs: Some(200.0),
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

        let mut h = Harness::<Wave1Plugin>::new()
            .with_now_playing(Some(NowPlayingTrack {
                title: "Song".to_owned(),
                artist: None,
                album: None,
                playing: false,
                elapsed_secs: Some(0.0),
                duration_secs: Some(120.0),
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
        h.observe(&[
            Effect::PowerSetAwake(AwakeMode::Display),
            Effect::WifiScan,
            Effect::BluetoothPair("aa:bb".to_owned()),
            Effect::NowPlayingControl(NowPlayingCommand::Toggle),
        ]);
    }
}
