#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::time::Duration;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_core::sim::SimHost;
use gary_core::{Effect, Event, Input, Shell, StateHub, Tokens};
use gary_protocol::{ProcessExit, Request, Response};
use gary_types::{
    CapabilityName, DisplayId, DisplayInfo, Instant, Pid, PluginId, Rect, SurfaceAddress,
    SurfaceLayer, Topic, TopicCapability, TopicPayload, WallTime,
};
use tear_pbt::prelude::*;

#[allow(clippy::expect_used)]
fn sample_display(index: usize) -> DisplayInfo {
    DisplayInfo {
        id: DisplayId::parse(format!("display-{index}")).expect("id"),
        index,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: None,
        refresh_rate: 120,
    }
}

#[allow(clippy::expect_used)]
fn manifest(
    id: &str,
    subscribes: &[CapabilityName],
    capabilities: &[CapabilityName],
    has_bar_item: bool,
    is_osd: bool,
    surfaces: &[&str],
) -> PluginManifest {
    PluginManifest::builtin(
        PluginId::parse(id).expect("id"),
        id.to_owned(),
        capabilities.iter().copied().collect(),
        subscribes
            .iter()
            .filter_map(|&c| TopicCapability::try_new(c).map(Topic::Capability))
            .collect(),
        BTreeSet::new(),
        surfaces
            .iter()
            .map(|s| gary_types::SurfaceName::parse(s).expect("surf"))
            .collect(),
        has_bar_item,
        is_osd,
    )
    .expect("valid manifest")
}
#[tear_pbt::test]
fn shell_invariants_lockstep_and_determinism_hold_under_arbitrary_event_streams() {
    let op_gen = gens::tuple((gens::u8_range(0..=9), gens::u64_range(0..=5_000)));
    property(gens::vec(op_gen, 5..=25), |_cx, ops| {
        let pid = Pid::new(4242).expect("pid");
        let d0 = sample_display(0);
        let d1 = sample_display(1);
        let m1 = manifest(
            "user.alpha",
            &[CapabilityName::Clock, CapabilityName::Battery],
            &[],
            true,
            false,
            &["main"],
        );
        let m2 = manifest(
            "user.beta",
            &[CapabilityName::Clock],
            &[],
            false,
            true,
            &["main"],
        );
        let mut cfg = ShellConfig::default();
        cfg.enabled.insert(m1.id.clone());
        cfg.enabled.insert(m2.id.clone());

        let start = Event::Started {
            own_pid: pid,
            displays: vec![d0.clone(), d1.clone()],
            config: cfg,
            theme: Theme::from_palette(&Palette::default()),
            catalog: vec![m1.clone(), m2.clone()],
        };

        let addr_a = SurfaceAddress::main(m1.id.clone());
        let addr_b = SurfaceAddress::main(m2.id.clone());
        let clock_topic =
            Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("t"));

        let run = || -> (Shell, SimHost) {
            let mut shell = Shell::new(pid);
            let mut sim = SimHost::new();
            let _ = sim.drive(&mut shell, start.clone());
            shell.check_invariants().expect("post-start invariants");
            for &(op, dt_ms) in &ops {
                let _ = sim.advance(&mut shell, Duration::from_millis(dt_ms));
                let ev = match op {
                    0 => Event::ShowSurface {
                        address: addr_a.clone(),
                        origin: None,
                        layer: SurfaceLayer::Overlay,
                        focusable: true,
                    },
                    1 => Event::ShowSurface {
                        address: addr_a.clone(),
                        origin: None,
                        layer: SurfaceLayer::Overlay,
                        focusable: false,
                    },
                    2 => Event::HideSurface {
                        address: addr_a.clone(),
                    },
                    3 => Event::ShowSurface {
                        address: addr_b.clone(),
                        origin: None,
                        layer: SurfaceLayer::Top,
                        focusable: true,
                    },
                    4 => Event::ClickOutside,
                    5 => Event::TopEdgeEntered {
                        display: d0.id.clone(),
                        native_menu_bar_shown: false,
                    },
                    6 => Event::MenuBarRevealSampled {
                        display: d0.id.clone(),
                        pointer_in_band: false,
                        native_menu_bar_revealed: false,
                    },
                    7 => Event::TopicPublished {
                        topic: clock_topic.clone(),
                        value: TopicPayload::from(serde_json::json!({ "tick": dt_ms })),
                    },
                    8 => Event::DisplaysChanged {
                        displays: vec![d0.clone()],
                        focused: Some(d0.id.clone()),
                    },
                    _ => Event::DisplaysChanged {
                        displays: vec![d0.clone(), d1.clone()],
                        focused: Some(d1.id.clone()),
                    },
                };
                let _ = sim.drive(&mut shell, ev);
                shell.check_invariants().expect("step invariants");
                assert_eq!(&sim.running_feeds, shell.hub().running_feeds());
            }
            let _ = sim.drive(
                &mut shell,
                Event::ShutdownRequested {
                    exit: ProcessExit::Ok,
                },
            );
            shell.check_invariants().expect("shutdown invariants");
            assert!(sim.armed_timers.is_empty());
            assert!(sim.running_feeds.is_empty());
            (shell, sim)
        };

        let (s1, h1) = run();
        let (s2, h2) = run();
        prop_assert_eq!(s1, s2);
        prop_assert_eq!(h1.running_feeds, h2.running_feeds);
        prop_assert_eq!(h1.mounted_surfaces, h2.mounted_surfaces);
    })
    .check();
}
#[tear_pbt::test]
fn unknown_surface_summon_hide_toggle_always_return_error() {
    property(gens::u8_range(0..=2), |_cx, op| {
        let mut shell = Shell::new(Pid::new(1).expect("pid"));
        let theme = Theme::from_palette(&Palette::default());
        drop(shell.step(Input {
            now: Instant::from_millis(1),
            wall: WallTime::EPOCH,
            event: Event::Started {
                own_pid: Pid::new(1).expect("pid"),
                displays: vec![],
                config: ShellConfig::default(),
                theme,
                catalog: vec![],
            },
        }));

        let target = SurfaceAddress::parse("ghost.plugin:missing").expect("addr");
        let request = match op {
            0 => Request::Summon { target },
            1 => Request::Hide { target },
            _ => Request::Toggle { target },
        };
        let effects = shell.step(Input {
            now: Instant::from_millis(10),
            wall: WallTime::EPOCH,
            event: Event::IpcRequest {
                id: Tokens::new().issue_request().expect("req"),
                request,
            },
        });
        prop_assert!(effects.iter().any(|e| matches!(
            e,
            Effect::IpcReply {
                response: Response::Error { .. },
                ..
            }
        )));
        prop_assert!(!effects.iter().any(|e| matches!(
            e,
            Effect::MountSurface { .. }
                | Effect::ParkSurface { .. }
                | Effect::UnmountSurface { .. }
        )));
        prop_assert!(shell.check_invariants().is_ok());
    })
    .check();
}

#[tear_pbt::test]
fn state_hub_refcount_replay_isolation_and_dedup_invariants() {
    let step_gen = gens::tuple((
        gens::u8_range(0..=5),
        gens::usize_range(0..=1),
        gens::usize_range(0..=1),
        gens::i64_range(0..=3),
    ));
    property(gens::vec(step_gen, 1..=40), |_cx, steps| {
        let mut hub = StateHub::new();
        let plugins = [
            PluginId::parse("user.a").expect("a"),
            PluginId::parse("user.b").expect("b"),
        ];
        let topics = [
            Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("clock")),
            Topic::Capability(TopicCapability::new(CapabilityName::Battery).expect("bat")),
        ];

        for (step, (action, s_idx, t_idx, val_num)) in steps.into_iter().enumerate() {
            let mut effects = Vec::new();
            match action {
                0 => {
                    let wanted: BTreeSet<Topic> = [topics[t_idx].clone()].into_iter().collect();
                    hub.set_subscriptions(&plugins[s_idx], &wanted, &mut effects);
                }
                1 => {
                    hub.unsubscribe_all(&plugins[s_idx], &mut effects);
                }
                2 => {
                    let payload = TopicPayload::from(serde_json::json!({ "v": val_num }));
                    let mut first = Vec::new();
                    hub.publish_live(topics[t_idx].clone(), payload.clone(), &mut first);
                    let mut second = Vec::new();
                    hub.publish_live(topics[t_idx].clone(), payload, &mut second);
                    prop_assert!(
                        second.is_empty(),
                        "step {step}: duplicate publish must deduplicate"
                    );
                    effects = first;
                }
                _ => {
                    let payload = TopicPayload::from(serde_json::json!({ "v": val_num }));
                    hub.publish_live(topics[t_idx].clone(), payload, &mut effects);
                }
            }
            drop(effects);
            prop_assert!(
                hub.check_invariants().is_ok(),
                "StateHub invariant failed at step {step}"
            );
        }
    })
    .check();
}
