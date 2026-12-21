#![cfg(feature = "test-support")]

use std::collections::BTreeSet;

use gary_types::{CapabilityName, InvariantViolation, TopicCapability};

use gary_plugin_sdk::effects::{Effect, HostEffect};
use gary_plugin_sdk::plugin::{GaryPlugin, Input, Never, Topics};
use gary_plugin_sdk::scalars::{
    Icon, Millis, NonNegF64, Percent, PluginPresence, RequestId, Surface,
};
use gary_plugin_sdk::testing::{FuzzConfig, Harness, fuzz_plugin};
use gary_plugin_sdk::ui::{
    ArtworkProps, ColProps, DragPhase, EmptyAction, EmptyStateProps, IconButtonProps, Label,
    ListRowProps, MAX_SEGMENTED_OPTIONS, MAX_TREE_DEPTH, MAX_TREE_NODES, MenuBarItem,
    MenuBarItemProps, NodeId, OsdProps, PanelHeaderProps, PanelProps, PanelTrailing, ProgressTrack,
    SegmentedProps, Slider, SliderProps, Stack, StackProps, Switch, SwitchProps, Symbol, Ui,
    UiEvent, UiNode, UiTree,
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
            UiNode::MenuBarItem(p) => {
                !p.label.trim().is_empty()
                    && ok_opt(p.gap)
                    && ok_opt(p.px)
                    && p.children
                        .iter()
                        .all(|&c| dfs(tree, c, next, visited, ok_f32, ok_opt, ok_opt_pos))
            }
            UiNode::Panel(p) => {
                ok_f32(p.width)
                    && p.children
                        .iter()
                        .all(|&c| dfs(tree, c, next, visited, ok_f32, ok_opt, ok_opt_pos))
            }
            UiNode::Osd(p) => {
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
            UiNode::MenuBarItem(MenuBarItemProps {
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
            .map(|(width, children)| UiNode::Panel(PanelProps { width, children })),
        gens::tuple((hostile_f32_gen(), child_list.clone()))
            .map(|(width, children)| UiNode::Osd(OsdProps { width, children })),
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
fn ui_tree_validate_enforces_caps_and_graph_errors() {
    let too_many_nodes = UiTree {
        nodes: vec![UiNode::Spacer; MAX_TREE_NODES + 1],
        root: 0,
    };
    assert!(
        too_many_nodes
            .validate()
            .unwrap_err()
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
            .unwrap_err()
            .contains("option count")
    );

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
    assert!(chain(65).validate().unwrap_err().contains("depth limit"));

    let cycle = UiTree {
        root: 0,
        nodes: vec![UiNode::Row(StackProps {
            gap: 0.0,
            align: None,
            justify: None,
            children: vec![0],
        })],
    };
    assert!(cycle.validate().unwrap_err().contains("cycle"));
}

#[tear_pbt::test]
fn percent_millis_and_non_neg_f64_contracts() {
    let hostile_f32 = gens::constant_from([
        -100.0_f32,
        -0.0,
        0.0,
        0.25,
        0.5,
        1.0,
        1.5,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ]);
    let hostile_f64 = gens::constant_from([
        -100.0_f64,
        -0.0,
        0.0,
        0.5,
        240.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ]);
    property(
        gens::tuple((hostile_f32, gens::u64_range(0..=1_000), hostile_f64)),
        |_cx, (p_raw, ms_raw, f_raw)| {
            let clamped = Percent::clamped(p_raw);
            prop_assert!(clamped.value().is_finite());
            prop_assert!((0.0..=1.0).contains(&clamped.value()));
            if p_raw == 0.0 {
                prop_assert_eq!(clamped.value().to_bits(), 0.0_f32.to_bits());
            }
            if p_raw.is_finite() && (0.0..=1.0).contains(&p_raw) {
                prop_assert_eq!(Percent::new(p_raw), Some(clamped));
            } else {
                prop_assert_eq!(Percent::new(p_raw), None);
            }

            if ms_raw == 0 {
                prop_assert_eq!(Millis::new(ms_raw), None);
                prop_assert_eq!(Millis::from_clamped(ms_raw).value(), 1);
            } else {
                prop_assert_eq!(Millis::new(ms_raw).map(Millis::value), Some(ms_raw));
            }

            let nn = NonNegF64::clamped(f_raw);
            prop_assert!(nn.value().is_finite() && nn.value() >= 0.0);
            if f_raw == 0.0 {
                prop_assert_eq!(nn.value().to_bits(), 0.0_f64.to_bits());
            }
            if f_raw.is_finite() && f_raw >= 0.0 {
                prop_assert_eq!(NonNegF64::new(f_raw), Some(nn));
            } else {
                prop_assert_eq!(NonNegF64::new(f_raw), None);
            }
        },
    )
    .check();
}

#[tear_pbt::test]
fn wifi_join_debug_redacts_password_for_effect_and_host_effect() {
    property(gens::string().min_len(4).max_len(16), |_cx, secret| {
        let eff: Effect<Never> = Effect::WifiJoin {
            id: RequestId(7),
            ssid: "CorpWiFi".to_owned(),
            password: Some(secret.clone()),
        };
        let host_eff = HostEffect::WifiJoin {
            id: RequestId(7),
            ssid: "CorpWiFi".to_owned(),
            password: Some(secret.clone()),
        };
        for rendered in [format!("{eff:?}"), format!("{host_eff:?}")] {
            prop_assert!(rendered.contains("CorpWiFi"));
            prop_assert!(rendered.contains("<redacted>"));
            if !"<redacted>".contains(&secret) && !"CorpWiFi".contains(&secret) {
                prop_assert!(!rendered.contains(&secret));
            }
        }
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

    struct Probe;
    impl GaryPlugin for Probe {
        type State = Vec<Ev>;
        type Event = Ev;
        type Timer = Never;
        const ID: &'static str = "test.action-map";
        const NAME: &'static str = "ActionMap";
        const CAPABILITIES: &'static [CapabilityName] = &[];
        const SUBSCRIBES: &'static [TopicCapability] = &[];
        const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

        fn init() -> (Vec<Ev>, Vec<Effect<Never>>) {
            (Vec::new(), Vec::new())
        }
        fn check_invariants(_: &Vec<Ev>) -> Result<(), InvariantViolation> {
            Ok(())
        }
        fn step(
            mut state: Vec<Ev>,
            input: Input<Ev, Never>,
            _: &Topics,
        ) -> (Vec<Ev>, Vec<Effect<Never>>) {
            match input {
                Input::Action(ev) => state.push(ev),
                Input::Topic(_)
                | Input::MediaKey(_)
                | Input::Surface(_)
                | Input::AsyncCompleted { .. } => {}
                Input::TimerFired(never) => match never {},
            }
            (state, Vec::new())
        }
        fn render(_: &Vec<Ev>, _: Surface, _: &Topics, ui: &mut Ui<Ev>) {
            ui.col(Stack::gap(4.0), |ui| {
                ui.menu_bar_item(
                    MenuBarItem::new("p")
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
        let tree = h.render(Surface::Panel).expect("valid");
        prop_assert_eq!(h.registered_ui_events(Surface::Panel).len(), 6);

        let toggle_id = tree
            .nodes
            .iter()
            .find_map(|n| {
                if let UiNode::ToggleSwitch(p) = n {
                    p.on_toggle
                } else {
                    None
                }
            })
            .expect("toggle id");

        h.drag(Surface::Panel, "chg", val, phase);
        h.drag(Surface::Panel, "drg", val, phase);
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
        prop_assert_eq!(h.state(), &expected);
        prop_assert!(h.check_invariants().is_ok());
    })
    .check();
}

#[test]
fn surface_roundtrip_and_fuzz_clean_plugin() {
    for s in Surface::ALL {
        assert_eq!(Surface::parse(s.as_str()), Some(s));
    }
    assert_eq!(Surface::parse("panel"), Some(Surface::Panel));
    assert_eq!(Surface::parse("unknown"), None);

    struct Clean;
    impl GaryPlugin for Clean {
        type State = ();
        type Event = Never;
        type Timer = Never;
        const ID: &'static str = "test.clean";
        const NAME: &'static str = "Clean";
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
        fn render(_: &(), _: Surface, _: &Topics, ui: &mut Ui<Never>) {
            ui.menu_bar_item(MenuBarItem::new("Clean"), |ui| {
                ui.symbol(Symbol::new(Icon::Clock));
            });
        }
    }

    let report = fuzz_plugin::<Clean>(FuzzConfig {
        seed: 7,
        runs: 64,
        max_steps: 12,
    })
    .expect("clean plugin passes fuzz");
    assert_eq!(report.runs, 64);
}
