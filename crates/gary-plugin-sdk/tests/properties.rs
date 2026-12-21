#![cfg(feature = "test-support")]

use std::collections::BTreeSet;
use std::num::NonZeroU64;

use gary_plugin_sdk::domain::{
    AwakeMode, BrightnessSnapshot, DisplayLevel, Icon, Level, Millis, NonNegF64, NowPlayingCommand,
    NowPlayingTrack, Percent, PowerAction, Scope, SurfaceEvent, TimerToken, Topics, WifiConnection,
};
use gary_plugin_sdk::effects::{Effect, Effects};
use gary_plugin_sdk::plugin::{GaryPlugin, InvariantViolation};
use gary_plugin_sdk::testing::{FuzzConfig, Harness, fuzz_plugin};
use gary_plugin_sdk::ui::{
    ArtworkProps, BarPill, BarPillProps, ColProps, DragPhase, EmptyAction, EmptyStateProps,
    IconButtonProps, Label, ListRowProps, MAX_SEGMENTED_OPTIONS, MAX_TREE_DEPTH, MAX_TREE_NODES,
    NodeId, OsdPillProps, PanelHeaderProps, PanelTrailing, PopoverProps, ProgressTrack,
    SegmentedProps, Slider, SliderProps, StackProps, Switch, SwitchProps, Symbol, Ui, UiEvent,
    UiNode, UiTree,
};
use tear_pbt::prelude::*;

fn reference_tree_valid(tree: &UiTree) -> bool {
    if tree.nodes.is_empty() || tree.nodes.len() > MAX_TREE_NODES {
        return false;
    }
    if (tree.root as usize) >= tree.nodes.len() {
        return false;
    }

    let ok_f32 = |v: f32| v.is_finite() && v >= 0.0;
    let ok_opt = |v: Option<f32>| v.is_none_or(ok_f32);
    let ok_opt_pos = |v: Option<f32>| v.is_none_or(|x| x.is_finite() && x > 0.0);

    fn dfs(
        tree: &UiTree,
        id: NodeId,
        depth: usize,
        visited: &mut BTreeSet<NodeId>,
        ok_f32: &impl Fn(f32) -> bool,
        ok_opt: &impl Fn(Option<f32>) -> bool,
        ok_opt_pos: &impl Fn(Option<f32>) -> bool,
    ) -> bool {
        if depth > MAX_TREE_DEPTH {
            return false;
        }
        let Some(node) = tree.nodes.get(id as usize) else {
            return false;
        };
        if !visited.insert(id) {
            return false;
        }
        let next = depth + 1;
        match node {
            UiNode::BarPill(p) => {
                !p.label.trim().is_empty()
                    && ok_opt(p.gap)
                    && ok_opt(p.px)
                    && p.children
                        .iter()
                        .all(|&c| dfs(tree, c, next, visited, ok_f32, ok_opt, ok_opt_pos))
            }
            UiNode::Popover(p) => {
                ok_f32(p.width)
                    && p.children
                        .iter()
                        .all(|&c| dfs(tree, c, next, visited, ok_f32, ok_opt, ok_opt_pos))
            }
            UiNode::OsdPill(p) => {
                ok_f32(p.width)
                    && p.children
                        .iter()
                        .all(|&c| dfs(tree, c, next, visited, ok_f32, ok_opt, ok_opt_pos))
            }
            UiNode::PanelHeader(p) => match p.trailing {
                Some(PanelTrailing::Node(child)) => {
                    dfs(tree, child, next, visited, ok_f32, ok_opt, ok_opt_pos)
                }
                Some(PanelTrailing::Subtitle(_)) | None => true,
            },
            UiNode::ListRow(p) => match p.trailing {
                Some(child) => dfs(tree, child, next, visited, ok_f32, ok_opt, ok_opt_pos),
                None => true,
            },
            UiNode::Slider(p) => !p.label.trim().is_empty(),
            UiNode::ToggleSwitch(p) => !p.label.trim().is_empty(),
            UiNode::IconButton(p) => {
                !p.label.trim().is_empty() && ok_opt(p.size) && ok_opt(p.icon_size)
            }
            UiNode::ProgressTrack(p) => ok_opt(p.width),
            UiNode::EmptyState(p) => p.action.as_ref().is_none_or(|a| !a.label.trim().is_empty()),
            UiNode::Segmented(p) => {
                !p.options.is_empty()
                    && p.options.len() <= MAX_SEGMENTED_OPTIONS
                    && p.options.iter().all(|o| !o.trim().is_empty())
                    && (p.selected as usize) < p.options.len()
            }
            UiNode::NowPlayingArtwork(p) => ok_f32(p.size) && ok_opt(p.radius),
            UiNode::Symbol(p) => ok_opt(p.size),
            UiNode::Label(p) => ok_opt(p.size) && ok_opt(p.width) && ok_opt_pos(p.max_width),
            UiNode::Row(p) => {
                ok_f32(p.gap)
                    && p.children
                        .iter()
                        .all(|&c| dfs(tree, c, next, visited, ok_f32, ok_opt, ok_opt_pos))
            }
            UiNode::Col(p) => {
                ok_f32(p.gap)
                    && ok_opt_pos(p.max_height)
                    && p.children
                        .iter()
                        .all(|&c| dfs(tree, c, next, visited, ok_f32, ok_opt, ok_opt_pos))
            }
            UiNode::SectionLabel(_) | UiNode::Hairline | UiNode::Spacer => true,
        }
    }

    let mut visited = BTreeSet::new();
    dfs(
        tree,
        tree.root,
        0,
        &mut visited,
        &ok_f32,
        &ok_opt,
        &ok_opt_pos,
    )
}

fn hostile_f32_gen() -> Gen<f32> {
    gens::constant_from([
        -10.0_f32,
        -0.01,
        -0.0,
        0.0,
        4.0,
        24.0,
        304.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ])
}

fn label_gen() -> Gen<String> {
    gens::constant_from(["", "   ", "OK", "Volume"]).map(str::to_owned)
}

fn node_gen(max_ref: u32) -> Gen<UiNode> {
    let child_list = gens::vec(gens::u32_range(0..=max_ref), 0..=3);
    gens::one_of([
        gens::tuple((
            label_gen(),
            gens::option(hostile_f32_gen()),
            gens::option(hostile_f32_gen()),
            child_list.clone(),
        ))
        .map(|(label, gap, px, children)| {
            UiNode::BarPill(BarPillProps {
                label,
                active: false,
                gap,
                px,
                on_press: None,
                on_middle_press: None,
                on_scroll: None,
                children,
            })
        }),
        gens::tuple((hostile_f32_gen(), child_list.clone()))
            .map(|(width, children)| UiNode::Popover(PopoverProps { width, children })),
        gens::tuple((hostile_f32_gen(), child_list.clone()))
            .map(|(width, children)| UiNode::OsdPill(OsdPillProps { width, children })),
        gens::option(gens::u32_range(0..=max_ref)).map(|child| {
            UiNode::PanelHeader(PanelHeaderProps {
                title: "Title".to_owned(),
                trailing: child.map(PanelTrailing::Node),
            })
        }),
        gens::option(gens::u32_range(0..=max_ref)).map(|trailing| {
            UiNode::ListRow(ListRowProps {
                label: "Row".to_owned(),
                icon: None,
                icon_tone: None,
                meta: None,
                trailing,
                selected: false,
                disabled: false,
                on_press: None,
            })
        }),
        label_gen().map(|label| {
            UiNode::Slider(SliderProps {
                value: Percent::clamped(0.5),
                label,
                disabled: false,
                tone: None,
                on_change: None,
            })
        }),
        label_gen().map(|label| {
            UiNode::ToggleSwitch(SwitchProps {
                checked: false,
                label,
                disabled: false,
                on_toggle: None,
            })
        }),
        gens::tuple((
            label_gen(),
            gens::option(hostile_f32_gen()),
            gens::option(hostile_f32_gen()),
        ))
        .map(|(label, size, icon_size)| {
            UiNode::IconButton(IconButtonProps {
                icon: Icon::Play,
                label,
                active: false,
                tone: None,
                size,
                icon_size,
                round: false,
                on_press: None,
            })
        }),
        gens::option(hostile_f32_gen()).map(|width| {
            UiNode::ProgressTrack(ProgressTrack {
                value: Percent::clamped(0.5),
                width,
                muted: false,
                tone: None,
            })
        }),
        gens::option(label_gen()).map(|act_label| {
            UiNode::EmptyState(EmptyStateProps {
                icon: Icon::WifiSlash,
                message: "Empty".to_owned(),
                action: act_label.map(|label| EmptyAction {
                    label,
                    on_action: 1,
                }),
            })
        }),
        gens::tuple((gens::vec(label_gen(), 0..=4), gens::u32_range(0..=5))).map(
            |(options, selected)| {
                UiNode::Segmented(SegmentedProps {
                    options,
                    selected,
                    disabled: false,
                    on_select: None,
                })
            },
        ),
        gens::tuple((hostile_f32_gen(), gens::option(hostile_f32_gen())))
            .map(|(size, radius)| UiNode::NowPlayingArtwork(ArtworkProps { size, radius })),
        gens::option(hostile_f32_gen()).map(|size| {
            UiNode::Symbol(Symbol {
                icon: Icon::Clock,
                size,
                tone: None,
            })
        }),
        gens::tuple((
            gens::option(hostile_f32_gen()),
            gens::option(hostile_f32_gen()),
            gens::option(hostile_f32_gen()),
        ))
        .map(|(size, width, max_width)| {
            UiNode::Label(Label {
                text: "hi".to_owned(),
                size,
                weight: None,
                tone: None,
                tabular: false,
                align: None,
                width,
                max_width,
                truncate: false,
            })
        }),
        gens::tuple((hostile_f32_gen(), child_list.clone())).map(|(gap, children)| {
            UiNode::Row(StackProps {
                gap,
                align: None,
                justify: None,
                children,
            })
        }),
        gens::tuple((
            hostile_f32_gen(),
            gens::option(hostile_f32_gen()),
            child_list,
        ))
        .map(|(gap, max_height, children)| {
            UiNode::Col(ColProps {
                gap,
                align: None,
                justify: None,
                max_height,
                children,
            })
        }),
        gens::constant(UiNode::Spacer),
    ])
}

#[tear_pbt::test]
fn ui_tree_validate_matches_reference_oracle() {
    let g = gens::tuple((gens::vec(node_gen(7), 0..=6), gens::u32_range(0..=7)));
    property(g, |_cx, (nodes, root)| {
        let tree = UiTree { nodes, root };
        prop_assert_eq!(tree.validate().is_ok(), reference_tree_valid(&tree));
    })
    .check();
}

#[test]
fn ui_tree_validate_enforces_node_and_segmented_caps() {
    let too_many_nodes = UiTree {
        nodes: vec![UiNode::Spacer; MAX_TREE_NODES + 1],
        root: 0,
    };
    assert!(
        too_many_nodes
            .validate()
            .expect_err("exceeds MAX_TREE_NODES")
            .contains("node count")
    );

    let too_many_options = UiTree {
        nodes: vec![UiNode::Segmented(SegmentedProps {
            options: (0..=MAX_SEGMENTED_OPTIONS)
                .map(|i| format!("opt-{i}"))
                .collect(),
            selected: 0,
            disabled: false,
            on_select: None,
        })],
        root: 0,
    };
    assert!(
        too_many_options
            .validate()
            .expect_err("exceeds MAX_SEGMENTED_OPTIONS")
            .contains("option count")
    );
}

#[tear_pbt::test]
fn timer_token_rejects_zero_and_roundtrips_nonzero() {
    property(gens::u64_range(0..=10_000), |_cx, raw| {
        if raw == 0 {
            prop_assert_eq!(TimerToken::new(raw), None);
        } else {
            let tok = TimerToken::new(raw).expect("non-zero token");
            prop_assert_eq!(tok.get(), raw);
            prop_assert_eq!(tok.to_string(), raw.to_string());
        }
    })
    .check();
}

#[tear_pbt::test]
fn non_neg_f64_contract_and_eq_ord_laws() {
    let hostile = gens::constant_from([
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -100.0,
        -0.001,
        -0.0,
        0.0,
        0.001,
        1.5,
        240.0,
        1e9,
    ]);
    property(
        gens::tuple((hostile.clone(), hostile.clone(), hostile)),
        |_cx, (a, b, c)| {
            let ca = NonNegF64::clamped(a);
            let cb = NonNegF64::clamped(b);
            let cc = NonNegF64::clamped(c);

            prop_assert!(ca.value().is_finite() && ca.value() >= 0.0);
            if a == 0.0 {
                prop_assert_eq!(ca.value().to_bits(), 0.0_f64.to_bits());
            }
            if a.is_finite() && a >= 0.0 {
                let exact = NonNegF64::new(a).expect("valid non-neg f64");
                prop_assert_eq!(exact, ca);
            } else {
                prop_assert_eq!(NonNegF64::new(a), None);
            }

            prop_assert_eq!(ca, ca);
            prop_assert_eq!(ca == cb, cb == ca);
            if ca == cb && cb == cc {
                prop_assert_eq!(ca, cc);
            }
            prop_assert_eq!(ca == cb, ca.cmp(&cb).is_eq());
            prop_assert_eq!(ca.partial_cmp(&cb), Some(ca.cmp(&cb)));
        },
    )
    .check();
}

fn non_neg_gen() -> Gen<NonNegF64> {
    gens::constant_from([-0.0_f64, 0.0, 0.5, 12.25, 866.0]).map(NonNegF64::clamped)
}

fn effect_gen() -> Gen<Effect> {
    gens::one_of([
        gens::constant(Effect::SurfaceToggle("main".to_owned())),
        gens::constant(Effect::SurfaceSummon("osd".to_owned())),
        gens::constant(Effect::SurfaceHide("osd".to_owned())),
        gens::u64_range(1..=10).map(|ms| Effect::TimerAfter(Millis::from_clamped(ms))),
        gens::u64_range(1..=10).map(|t| {
            Effect::TimerCancel(
                TimerToken::new(t).unwrap_or(TimerToken::from_non_zero(NonZeroU64::MIN)),
            )
        }),
        gens::constant_from([0.0_f32, 0.5, 1.0]).map(|v| Effect::AudioSetVolume {
            volume: Percent::clamped(v),
            scope: Scope::Output,
        }),
        non_neg_gen().map(Effect::NowPlayingSeek),
        gens::constant(Effect::NowPlayingControl(NowPlayingCommand::Toggle)),
        gens::tuple((
            gens::string().min_len(1).max_len(8),
            gens::option(gens::string().min_len(1).max_len(16)),
        ))
        .map(|(ssid, password)| Effect::WifiJoin { ssid, password }),
        gens::constant(Effect::PowerSetAwake(AwakeMode::Display)),
        gens::constant(Effect::PowerExecute(PowerAction::Lock)),
        gens::string().max_len(8).map(Effect::LogInfo),
    ])
}

#[tear_pbt::test]
fn effect_track_and_wifi_connection_satisfy_eq_laws_and_redact_passwords() {
    let g = gens::tuple((
        effect_gen(),
        effect_gen(),
        gens::option(non_neg_gen()),
        gens::option(non_neg_gen()),
        gens::string().min_len(4).max_len(16),
    ));
    property(g, |_cx, (e1, e2, d1, d2, secret)| {
        prop_assert_eq!(&e1, &e1);
        prop_assert_eq!(e1 == e2, e2 == e1);

        let t1 = NowPlayingTrack {
            title: "Song".to_owned(),
            artist: Some("Artist".to_owned()),
            album: None,
            playing: true,
            elapsed_secs: d1,
            duration_secs: d2,
            has_artwork: true,
        };
        let t2 = NowPlayingTrack {
            elapsed_secs: d2,
            duration_secs: d1,
            ..t1.clone()
        };
        prop_assert_eq!(&t1, &t1);
        prop_assert_eq!(t1 == t2, t2 == t1);

        let w1 = WifiConnection {
            ssid: Some("Net".to_owned()),
            rssi_dbm: Some(-55),
            transmit_rate_mbps: d1,
        };
        let w2 = WifiConnection {
            transmit_rate_mbps: d2,
            ..w1.clone()
        };
        prop_assert_eq!(&w1, &w1);
        prop_assert_eq!(w1 == w2, w2 == w1);

        let join = Effect::WifiJoin {
            ssid: "CorpWiFi".to_owned(),
            password: Some(secret.clone()),
        };
        let rendered = format!("{join:?}");
        prop_assert!(rendered.contains("CorpWiFi"));
        prop_assert!(rendered.contains("<redacted>"));
        if !"<redacted>".contains(&secret) && !"CorpWiFi".contains(&secret) {
            prop_assert!(!rendered.contains(&secret));
        }
    })
    .check();
}

#[tear_pbt::test]
fn level_helpers_follow_algebraic_contract() {
    let pct_gen =
        gens::constant_from([0.0_f32, 0.004, 0.005, 0.006, 0.5, 1.0]).map(Percent::clamped);
    let level_gen = gens::one_of([
        gens::constant(Level::Unavailable),
        pct_gen.clone().map(Level::Muted),
        pct_gen.map(Level::Active),
    ]);
    property(level_gen, |_cx, level| match level {
        Level::Unavailable => {
            prop_assert!(level.is_muted());
            prop_assert_eq!(level.value(), Percent::ZERO);
            prop_assert_eq!(level.raw_percent(), None);
            prop_assert_eq!(level.readout(), "—");
        }
        Level::Muted(v) => {
            prop_assert!(level.is_muted());
            prop_assert_eq!(level.value(), Percent::ZERO);
            prop_assert_eq!(level.raw_percent(), Some(v));
            prop_assert_eq!(level.readout(), "Muted");
        }
        Level::Active(v) => {
            prop_assert_eq!(level.is_muted(), v.value() <= 0.005);
            prop_assert_eq!(level.value(), v);
            prop_assert_eq!(level.raw_percent(), Some(v));
            prop_assert_eq!(level.readout(), v.pct());
        }
    })
    .check();
}

#[tear_pbt::test]
fn primary_display_prefers_first_controllable_builtin_else_first_controllable() {
    let disp_gen = gens::tuple((
        gens::bool(),
        gens::option(gens::f32_range(0.0..=1.0).map(Percent::clamped)),
    ));
    property(gens::vec(disp_gen, 0..=8), |_cx, specs| {
        let displays: Vec<DisplayLevel> = specs
            .into_iter()
            .enumerate()
            .map(|(i, (builtin, brightness))| DisplayLevel {
                id: format!("disp-{i}"),
                builtin,
                brightness,
                control: None,
            })
            .collect();
        let expected = displays
            .iter()
            .find(|d| d.builtin && d.brightness.is_some())
            .or_else(|| displays.iter().find(|d| d.brightness.is_some()))
            .map(|d| d.id.clone());

        let topics = Topics {
            brightness: Some(BrightnessSnapshot { displays }),
            ..Topics::default()
        };
        prop_assert_eq!(topics.primary_display().map(|d| d.id.clone()), expected);
    })
    .check();
}

#[tear_pbt::test]
fn action_map_resolve_enforces_kind_and_drag_cancel_semantics() {
    #[derive(Clone, Debug, PartialEq)]
    enum Ev {
        Press,
        Middle,
        Scroll(f32),
        Toggle(bool),
        Change(Percent),
        Drag(Percent, DragPhase),
    }

    #[derive(Clone, Debug, Default, PartialEq)]
    struct LogState(Vec<Ev>);

    struct Probe;
    impl GaryPlugin for Probe {
        type State = LogState;
        type Event = Ev;
        fn id() -> &'static str {
            "test.action-map"
        }
        fn check_invariants(_: &LogState) -> Result<(), InvariantViolation> {
            Ok(())
        }
        fn on_action(mut state: LogState, ev: Ev, _: &Topics) -> (LogState, Effects) {
            state.0.push(ev);
            (state, Effects::none())
        }
        fn render(_: &LogState, _: &str, _: &Topics, ui: &mut Ui<Ev>) {
            ui.col_gap(4.0, |ui| {
                ui.bar_pill(
                    BarPill::new("p")
                        .on_press(Ev::Press)
                        .on_middle_press(Ev::Middle)
                        .on_scroll(Ev::Scroll),
                    |_| {},
                );
                ui.toggle_switch(Switch::new(false, "sw").on_toggle(Ev::Toggle));
                ui.slider(Slider::new(Percent::ZERO, "chg").on_change(Ev::Change));
                ui.slider(Slider::new(Percent::ZERO, "drg").on_drag(Ev::Drag));
            });
        }
    }

    let phase_gen = gens::constant_from([
        DragPhase::Start,
        DragPhase::Move,
        DragPhase::Commit,
        DragPhase::Cancel,
    ]);
    let g = gens::tuple((
        gens::f32_range(0.0..=1.0).map(Percent::clamped),
        phase_gen,
        gens::bool(),
    ));

    property(g, |_cx, (val, phase, checked)| {
        let mut h = Harness::<Probe>::new();
        let tree = h.render("main").expect("valid");
        prop_assert_eq!(h.registered_ui_events("main").len(), 6);
        prop_assert!(h.check_invariants().is_ok());

        let toggle_id = tree
            .nodes
            .iter()
            .find_map(|n| match n {
                UiNode::ToggleSwitch(p) => p.on_toggle,
                _ => None,
            })
            .expect("toggle id");

        h.drag("main", "chg", val, phase);
        h.drag("main", "drg", val, phase);
        h.dispatch_ui(UiEvent::Press(toggle_id));
        h.dispatch_ui(UiEvent::Toggle {
            action: toggle_id,
            checked,
        });
        h.dispatch_ui(UiEvent::Press(999));

        let mut expected = Vec::new();
        if phase != DragPhase::Cancel {
            expected.push(Ev::Change(val));
        }
        expected.push(Ev::Drag(val, phase));
        expected.push(Ev::Toggle(checked));
        prop_assert_eq!(&h.state().0, &expected);
        prop_assert!(h.check_invariants().is_ok());
    })
    .check();
}

#[tear_pbt::test]
fn fuzz_shrinker_always_finds_minimal_two_step_counterexample() {
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    enum BugState {
        #[default]
        Closed,
        Open,
        Violated,
    }

    struct TwoStepBug;
    impl GaryPlugin for TwoStepBug {
        type State = BugState;
        type Event = ();
        fn id() -> &'static str {
            "test.two-step"
        }
        fn check_invariants(state: &BugState) -> Result<(), InvariantViolation> {
            if *state == BugState::Violated {
                return Err(InvariantViolation("open then close violated".to_owned()));
            }
            Ok(())
        }
        fn on_surface(state: BugState, ev: SurfaceEvent, _: &Topics) -> (BugState, Effects) {
            match (state, ev) {
                (BugState::Closed, SurfaceEvent::Opened(_)) => (BugState::Open, Effects::none()),
                (BugState::Open, SurfaceEvent::Closed(_)) => (BugState::Violated, Effects::none()),
                (s, _) => (s, Effects::none()),
            }
        }
        fn render(_: &BugState, _: &str, _: &Topics, _: &mut Ui<()>) {}
    }

    property(gens::u64_range(1..=16), |_cx, seed| {
        let failure = fuzz_plugin::<TwoStepBug>(FuzzConfig {
            seed,
            runs: 200,
            max_steps: 20,
            surfaces: &["main"],
        })
        .expect_err("must detect two-step bug");
        prop_assert_eq!(failure.minimized_trace.len(), 2);
        prop_assert!(failure.error.contains("open then close violated"));
    })
    .check();
}
