#![cfg(feature = "test-support")]

use gary_plugin_sdk::effects::{Effect, HostEffect, RedactedString};
use gary_plugin_sdk::plugin::{GaryPlugin, Input, Never, Topics};
use gary_plugin_sdk::scalars::{Millis, NonNegF64, Percent, PluginPresence, RequestId, Surface};
use gary_plugin_sdk::testing::Harness;
use gary_plugin_sdk::ui::{DragPhase, MenuBarItem, Slider, Stack, Switch, Ui, UiEvent, UiNode};
use tear_pbt::prelude::*;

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
            password: Some(RedactedString::new(secret.clone())),
        };
        let host_eff = HostEffect::WifiJoin {
            id: RequestId(7),
            ssid: "CorpWiFi".to_owned(),
            password: Some(RedactedString::new(secret.clone())),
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
        const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

        fn init() -> (Vec<Ev>, Vec<Effect<Never>>) {
            (Vec::new(), Vec::new())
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
            .find_map(&mut |n| {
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
fn surface_roundtrip() {
    for s in Surface::ALL {
        assert_eq!(Surface::parse(s.as_str()), Some(s));
    }
    assert_eq!(Surface::parse("panel"), Some(Surface::Panel));
    assert_eq!(Surface::parse("unknown"), None);
}
