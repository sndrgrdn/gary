#![forbid(unsafe_code)]

use std::time::Duration;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_core::sim::SimHost;
use gary_core::{
    Effect, Event, ReplayState, Shell, ShellPhase, SlotPhase, Supervisor, SupervisorAction,
    SupervisorState, Tokens,
};
use gary_protocol::{ProcessExit, Request};
use gary_types::{
    BarBackground, CapabilityName, DisplayId, DisplayInfo, DockEdge, Instant, Pid, PluginKind,
    PluginOrigin, Rect, Rgba, SlotKey, SurfaceAddress, SurfaceLayer, Topic, TopicCapability,
    generators as tg,
};
use hegel::{TestCase, generators as gs};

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
fn manifest(id: &str, json_body: &str) -> PluginManifest {
    let raw = format!(r#"{{"schemaVersion":2,"id":"{id}",{json_body}}}"#);
    PluginManifest::parse_json(&raw, PluginOrigin::User).expect("valid test manifest")
}

#[test]
fn adversarial_regressions_focus_vm_loaded_replay_claims_and_shutdown_cleanliness() {
    let pid = Pid::new(1000).expect("pid");
    let mut shell = Shell::new(pid, true);
    let mut sim = SimHost::new();

    let clock = manifest(
        "user.clock",
        r#""kinds":["bar-widget","menu"],"entryPoints":{"bar-widget":"clock.tsx","menu":"menu.tsx"},"subscribes":["clock"]"#,
    );
    let mut cfg = ShellConfig::default();
    cfg.enabled.insert(clock.id.clone());

    let mut theme = Theme::from_palette(&Palette::default());
    theme.bar.background = BarBackground::None;

    let d0 = sample_display(0);
    let start_effects = sim.drive(
        &mut shell,
        Event::Started {
            own_pid: pid,
            drives_system: true,
            displays: vec![d0.clone()],
            config: cfg.clone(),
            theme: theme.clone(),
            catalog: vec![clock.clone()],
        },
    );
    shell.check_invariants().expect("invariants");

    let bw_slot = SlotKey::new(clock.id.clone(), PluginKind::BarWidget);
    let vm1 = start_effects
        .iter()
        .find_map(|e| match e {
            Effect::StartVm { slot, vm, .. } if slot == &bw_slot => Some(*vm),
            _ => None,
        })
        .expect("vm1");

    let _ = sim.drive(
        &mut shell,
        Event::VmLoaded {
            slot: bw_slot.clone(),
            vm: vm1,
        },
    );
    let dup = sim.drive(
        &mut shell,
        Event::VmLoaded {
            slot: bw_slot.clone(),
            vm: vm1,
        },
    );
    assert!(
        !dup.iter()
            .any(|e| matches!(e, Effect::StopVm { vm, .. } if *vm == vm1))
    );
    assert!(
        sim.running_vms
            .get(&bw_slot)
            .is_some_and(|s| s.contains(&vm1))
    );

    let bogus = SlotKey::new(
        gary_types::PluginId::parse("user.ghost").expect("id"),
        PluginKind::Service,
    );
    let mut toks = Tokens::new();
    let _ = sim.drive(
        &mut shell,
        Event::VmLoaded {
            slot: bogus,
            vm: toks.issue_vm(),
        },
    );
    shell.check_invariants().expect("ghost VmLoaded invariant");

    let addr = SurfaceAddress::main(clock.id.clone());
    let _ = sim.drive(
        &mut shell,
        Event::ShowSurface {
            address: addr.clone(),
            origin: None,
            layer: SurfaceLayer::Overlay,
            focusable: true,
        },
    );
    let _ = sim.drive(
        &mut shell,
        Event::ShowSurface {
            address: addr.clone(),
            origin: None,
            layer: SurfaceLayer::Overlay,
            focusable: false,
        },
    );
    shell
        .check_invariants()
        .expect("focusable toggle invariant");

    let req_id = toks.issue_request();
    let _ = sim.drive(
        &mut shell,
        Event::IpcRequest {
            id: req_id,
            request: Request::Replay {
                jsonl: r#"{"atMs":0,"topic":"clock","value":{"t":1}}"#.to_owned(),
                plugin: None,
                span_ms: 100,
            },
        },
    );
    assert_eq!(shell.hub().replay_state(), &ReplayState::Idle);
    assert_eq!(&sim.running_feeds, shell.hub().running_feeds());

    let _ = sim.drive(
        &mut shell,
        Event::ClaimMenuBarHide {
            owner: bw_slot.clone(),
        },
    );
    assert!(sim.menubar_hidden);
    let _ = sim.drive(
        &mut shell,
        Event::TopEdgeEntered {
            display: d0.id.clone(),
            native_menu_bar_shown: false,
        },
    );
    assert!(shell.reveal().is_empty());

    for _ in 0..5 {
        let _ = sim.drive(&mut shell, Event::WallpaperChanged);
    }
    let bar_timers = sim
        .armed_timers
        .keys()
        .filter(|t| matches!(t.kind, gary_core::TimerKind::BarContrastResample(_)))
        .count();
    assert_eq!(bar_timers, 1);

    let _ = sim.drive(
        &mut shell,
        Event::ShutdownRequested {
            exit: ProcessExit::Ok,
        },
    );
    assert_eq!(shell.phase(), ShellPhase::ShuttingDown);
    assert!(sim.running_vms.is_empty());
    assert!(sim.mounted_surfaces.is_empty());
    assert!(sim.parked_surfaces.is_empty());
    assert!(sim.running_feeds.is_empty());
    assert!(sim.armed_timers.is_empty());
    assert!(!sim.menubar_hidden);
    assert!(sim.dock_reserve.is_none());
    assert!(!sim.restore_persisted);
    shell.check_invariants().expect("post-shutdown invariants");
}

#[test]
fn supervisor_terminal_state_is_absorbing() {
    let mut sup = Supervisor::new();
    assert_eq!(
        sup.on_child_exit(1, Instant::from_millis(10)),
        SupervisorAction::NoOp
    );
    assert_eq!(sup.start(), SupervisorAction::SpawnChild);
    for i in 0..4 {
        assert!(matches!(
            sup.on_child_exit(1, Instant::from_millis(100 + i * 10)),
            SupervisorAction::WaitAndSpawn(_)
        ));
        assert_eq!(sup.on_pause_elapsed(), Some(SupervisorAction::SpawnChild));
    }
    assert_eq!(
        sup.on_child_exit(1, Instant::from_millis(200)),
        SupervisorAction::RestoreDesktopAndExit(ProcessExit::Error)
    );
    assert_eq!(sup.state(), SupervisorState::Terminated(ProcessExit::Error));
    assert_eq!(
        sup.on_child_exit(76, Instant::from_millis(300)),
        SupervisorAction::Exit(ProcessExit::Error)
    );
    assert_eq!(sup.start(), SupervisorAction::Exit(ProcessExit::Error));
    assert_eq!(sup.state(), SupervisorState::Terminated(ProcessExit::Error));
    sup.check_invariants().expect("invariants");
}

#[hegel::test]
fn shell_invariants_lockstep_and_determinism_hold_under_arbitrary_event_streams(tc: TestCase) {
    let pid = Pid::new(4242).expect("pid");
    let drives_system = tc.draw(gs::booleans());
    let d0 = tc.draw(tg::display_infos(0));
    let d1 = tc.draw(tg::display_infos(1));
    let m1 = manifest(
        "user.alpha",
        r#""kinds":["bar-widget","menu"],"entryPoints":{"bar-widget":"w.tsx","menu":"m.tsx"},"subscribes":["clock","battery"]"#,
    );
    let m2 = manifest(
        "user.beta",
        r#""kinds":["service","overlay"],"entryPoints":{"service":"s.ts","overlay":"o.tsx"},"subscribes":["clock"]"#,
    );
    let mut cfg = ShellConfig::default();
    cfg.enabled.insert(m1.id.clone());
    cfg.enabled.insert(m2.id.clone());

    let start = Event::Started {
        own_pid: pid,
        drives_system,
        displays: vec![d0.clone(), d1.clone()],
        config: cfg,
        theme: Theme::from_palette(&Palette::default()),
        catalog: vec![m1.clone(), m2.clone()],
    };

    let steps = tc.draw(gs::integers::<usize>().min_value(5).max_value(25));
    let mut ops = Vec::with_capacity(steps);
    let slot_a = SlotKey::new(m1.id.clone(), PluginKind::BarWidget);
    let slot_b = SlotKey::new(m2.id.clone(), PluginKind::Service);
    let addr_a = SurfaceAddress::main(m1.id.clone());
    let addr_b = SurfaceAddress::main(m2.id.clone());
    let clock_topic = Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("t"));

    for _ in 0..steps {
        let op = tc.draw(gs::integers::<u8>().min_value(0).max_value(13));
        let dt_ms = tc.draw(gs::integers::<u64>().min_value(0).max_value(5_000));
        ops.push((op, dt_ms));
    }

    let run = || -> (Shell, SimHost) {
        let mut shell = Shell::new(pid, drives_system);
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
                4 => Event::ClickOutside {
                    at: gary_types::Point::ZERO,
                },
                5 => Event::ClaimMenuBarHide {
                    owner: slot_a.clone(),
                },
                6 => Event::ReleaseMenuBarHide {
                    owner: slot_a.clone(),
                },
                7 => Event::TopEdgeEntered {
                    display: d0.id.clone(),
                    native_menu_bar_shown: false,
                },
                8 => Event::MenuBarRevealSampled {
                    display: d0.id.clone(),
                    pointer_in_band: false,
                    native_menu_bar_revealed: false,
                },
                9 => Event::TopicPublished {
                    topic: clock_topic.clone(),
                    value: std::sync::Arc::new(serde_json::json!({ "tick": dt_ms })),
                },
                10 => Event::ClaimDockReserve {
                    owner: slot_b.clone(),
                    edge: DockEdge::Bottom,
                    size: 48.0,
                },
                11 => Event::ReleaseDockReserve {
                    owner: slot_b.clone(),
                },
                12 => Event::DisplaysChanged {
                    displays: vec![d0.clone()],
                    focused: Some(d0.id.clone()),
                },
                _ => {
                    if let Some(SlotPhase::Loading { vm }) =
                        shell.slots().get(&slot_a).map(|r| &r.phase)
                    {
                        Event::VmLoaded {
                            slot: slot_a.clone(),
                            vm: *vm,
                        }
                    } else {
                        Event::WallpaperChanged
                    }
                }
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
        assert!(sim.running_vms.is_empty());
        assert!(sim.running_feeds.is_empty());
        (shell, sim)
    };

    let (s1, h1) = run();
    let (s2, h2) = run();
    assert_eq!(s1, s2);
    assert_eq!(h1.running_feeds, h2.running_feeds);
    assert_eq!(h1.menubar_hidden, h2.menubar_hidden);
    assert_eq!(h1.mounted_surfaces, h2.mounted_surfaces);
}

#[test]
fn clear_bar_contrast_clears_on_mode_change_and_reveal_uses_logical_aside_flag() {
    let pid = Pid::new(3000).expect("pid");
    let mut shell = Shell::new(pid, true);
    let mut sim = SimHost::new();

    let wifi = manifest(
        "user.wifi",
        r#""kinds":["bar-widget"],"entryPoints":{"bar-widget":"wifi.tsx"},"uses":["wifi"]"#,
    );
    let mut cfg = ShellConfig::default();
    cfg.enabled.insert(wifi.id.clone());
    let mut theme = Theme::from_palette(&Palette::default());
    theme.bar.background = BarBackground::None;

    let d0 = sample_display(0);
    let _ = sim.drive(
        &mut shell,
        Event::Started {
            own_pid: pid,
            drives_system: true,
            displays: vec![d0.clone()],
            config: cfg.clone(),
            theme: theme.clone(),
            catalog: vec![wifi.clone()],
        },
    );

    let _ = sim.drive(
        &mut shell,
        Event::WallpaperBandSampled {
            display: d0.id.clone(),
            average: Rgba::from_u8(20, 20, 24, 255),
        },
    );
    assert!(sim.bar_contrast.get(&d0.id).and_then(|c| *c).is_some());

    let _ = sim.drive(
        &mut shell,
        Event::TopEdgeEntered {
            display: d0.id.clone(),
            native_menu_bar_shown: false,
        },
    );
    assert_eq!(sim.bar_aside.get(&d0.id), Some(&true));
    let _ = sim.drive(
        &mut shell,
        Event::MenuBarRevealSampled {
            display: d0.id.clone(),
            pointer_in_band: false,
            native_menu_bar_revealed: false,
        },
    );
    assert_eq!(sim.bar_aside.get(&d0.id), Some(&false));

    theme.bar.background = BarBackground::Solid;
    let _ = sim.drive(
        &mut shell,
        Event::ConfigReloaded {
            config: cfg,
            theme,
            catalog: vec![wifi],
        },
    );
    assert_eq!(sim.bar_contrast.get(&d0.id), Some(&None));

    sim.now = Instant::from_nanos(u64::MAX - 500_000_000);
    let _ = sim.advance_bounded(&mut shell, Duration::MAX, 32);
    shell.check_invariants().expect("invariants");
}

#[test]
fn trace_request_does_not_self_echo() {
    let pid = Pid::new(5000).expect("pid");
    let mut shell = Shell::new(pid, false);
    let mut sim = SimHost::new();
    let mut toks = Tokens::new();
    let theme = Theme::from_palette(&Palette::default());
    let _ = sim.drive(
        &mut shell,
        Event::Started {
            own_pid: pid,
            drives_system: false,
            displays: vec![],
            config: ShellConfig::default(),
            theme,
            catalog: vec![],
        },
    );

    let id1 = toks.issue_request();
    let _ = sim.drive(
        &mut shell,
        Event::IpcRequest {
            id: id1,
            request: Request::Trace { cursor: 0 },
        },
    );
    let first = sim.ipc_replies.get(&id1).cloned();
    let id2 = toks.issue_request();
    let _ = sim.drive(
        &mut shell,
        Event::IpcRequest {
            id: id2,
            request: Request::Trace { cursor: 0 },
        },
    );
    assert_eq!(
        sim.ipc_replies.get(&id2),
        first.as_ref(),
        "Trace request must not record a new trace entry about itself"
    );
}

#[hegel::test]
fn unknown_surface_summon_hide_toggle_always_return_error(tc: hegel::TestCase) {
    use gary_config::{Palette, ShellConfig, Theme};
    use gary_core::{Effect, Event, Input, Shell};
    use gary_protocol::{Request, Response};
    use gary_types::{Instant, Pid, SurfaceAddress, WallTime};
    let mut shell = Shell::new(Pid::new(1).expect("pid"), false);
    let theme = Theme::from_palette(&Palette::default());
    drop(shell.step(Input {
        now: Instant::from_millis(1),
        wall: WallTime::EPOCH,
        event: Event::Started {
            own_pid: Pid::new(1).expect("pid"),
            drives_system: false,
            displays: vec![],
            config: ShellConfig::default(),
            theme,
            catalog: vec![],
        },
    }));

    let op = tc.draw(
        hegel::generators::integers::<u8>()
            .min_value(0)
            .max_value(2),
    );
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
            id: gary_core::Tokens::new().issue_request(),
            request,
        },
    });
    assert!(effects.iter().any(|e| matches!(
        e,
        Effect::IpcReply {
            response: Response::Error { .. },
            ..
        }
    )));
    assert!(!effects.iter().any(|e| matches!(
        e,
        Effect::MountSurface { .. } | Effect::ParkSurface { .. } | Effect::UnmountSurface { .. }
    )));
    assert!(shell.check_invariants().is_ok());
}

#[hegel::test]
fn state_hub_refcount_replay_isolation_and_dedup_invariants(tc: hegel::TestCase) {
    use gary_core::StateHub;
    use gary_types::{CapabilityName, PluginId, PluginKind, SlotKey, Topic, TopicCapability};
    use std::collections::BTreeSet;
    let mut hub = StateHub::new();
    let slots = [
        SlotKey::new(PluginId::parse("user.a").expect("a"), PluginKind::Service),
        SlotKey::new(PluginId::parse("user.b").expect("b"), PluginKind::BarWidget),
    ];
    let topics = [
        Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("clock")),
        Topic::Capability(TopicCapability::new(CapabilityName::Battery).expect("bat")),
    ];

    let steps = tc.draw(
        hegel::generators::integers::<usize>()
            .min_value(1)
            .max_value(40),
    );
    for step in 0..steps {
        let action = tc.draw(
            hegel::generators::integers::<u8>()
                .min_value(0)
                .max_value(5),
        );
        let s_idx = tc.draw(
            hegel::generators::integers::<usize>()
                .min_value(0)
                .max_value(1),
        );
        let t_idx = tc.draw(
            hegel::generators::integers::<usize>()
                .min_value(0)
                .max_value(1),
        );
        let val_num = tc.draw(
            hegel::generators::integers::<i64>()
                .min_value(0)
                .max_value(3),
        );
        match action {
            0 => {
                let wanted: BTreeSet<Topic> = [topics[t_idx].clone()].into_iter().collect();
                drop(hub.set_subscriptions(&slots[s_idx], &wanted));
            }
            1 => {
                drop(hub.unsubscribe_all(&slots[s_idx]));
            }
            2 => {
                let payload = std::sync::Arc::new(serde_json::json!({ "v": val_num }));
                let eff1 = hub.publish_live(topics[t_idx].clone(), std::sync::Arc::clone(&payload));
                // Immediate duplicate publish must emit 0 DeliverTopic effects!
                let eff2 = hub.publish_live(topics[t_idx].clone(), payload);
                assert!(
                    eff2.is_empty(),
                    "step {step}: duplicate publish must deduplicate"
                );
                drop(eff1);
            }
            3 => {
                let replay_topics: BTreeSet<Topic> = [topics[t_idx].clone()].into_iter().collect();
                let scoped = if s_idx == 0 {
                    None
                } else {
                    Some(slots[1].plugin.clone())
                };
                drop(hub.begin_replay(replay_topics, scoped));
            }
            4 => {
                let payload = std::sync::Arc::new(serde_json::json!({ "replay": val_num }));
                drop(hub.publish_replay(topics[t_idx].clone(), payload));
            }
            _ => {
                drop(hub.end_replay());
            }
        }
        assert!(
            hub.check_invariants().is_ok(),
            "StateHub invariant failed at step {step}"
        );
    }
}

#[derive(Default)]
struct ShellModel {
    shell: Option<gary_core::Shell>,
    now_ms: u64,
    tokens: gary_core::Tokens,
}

#[allow(clippy::expect_used)]
#[hegel::state_machine]
impl ShellModel {
    fn ensure_started(&mut self) -> &mut gary_core::Shell {
        self.shell.get_or_insert_with(|| {
            use gary_config::{Palette, ShellConfig, Theme};
            use gary_core::{Event, Input, Shell};
            use gary_types::{DisplayId, DisplayInfo, Instant, Pid, Rect, WallTime};

            let mut sh = Shell::new(Pid::new(100).expect("pid"), true);
            let display = DisplayInfo {
                id: DisplayId::parse("cg-1").expect("disp"),
                index: 0,
                frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
                band: 38.0,
                notch: None,
                refresh_rate: 120,
            };
            drop(sh.step(Input {
                now: Instant::from_millis(1),
                wall: WallTime::EPOCH,
                event: Event::Started {
                    own_pid: Pid::new(100).expect("pid"),
                    drives_system: true,
                    displays: vec![display],
                    config: ShellConfig::default(),
                    theme: Theme::from_palette(&Palette::default()),
                    catalog: vec![],
                },
            }));
            self.now_ms = 10;
            sh
        })
    }

    #[rule]
    fn ping(&mut self, _tc: hegel::TestCase) {
        let id = self.tokens.issue_request();
        self.now_ms += 5;
        let now = gary_types::Instant::from_millis(self.now_ms);
        let sh = self.ensure_started();
        let effects = sh.step(gary_core::Input {
            now,
            wall: gary_types::WallTime::EPOCH,
            event: gary_core::Event::IpcRequest {
                id,
                request: gary_protocol::Request::Ping,
            },
        });
        assert!(effects.iter().any(|e| matches!(
            e,
            gary_core::Effect::IpcReply {
                response: gary_protocol::Response::Ok { .. },
                ..
            }
        )));
    }

    #[rule]
    fn claim_and_release_menubar(&mut self, tc: hegel::TestCase) {
        let claim = tc.draw(hegel::generators::booleans());
        let owner = gary_types::SlotKey::new(
            gary_types::PluginId::parse("user.bar").expect("id"),
            gary_types::PluginKind::Service,
        );
        self.now_ms += 5;
        let now = gary_types::Instant::from_millis(self.now_ms);
        let sh = self.ensure_started();
        let ev = if claim {
            gary_core::Event::ClaimMenuBarHide { owner }
        } else {
            gary_core::Event::ReleaseMenuBarHide { owner }
        };
        drop(sh.step(gary_core::Input {
            now,
            wall: gary_types::WallTime::EPOCH,
            event: ev,
        }));
    }

    #[rule]
    fn claim_and_release_dock(&mut self, tc: hegel::TestCase) {
        let claim = tc.draw(hegel::generators::booleans());
        let owner = gary_types::SlotKey::new(
            gary_types::PluginId::parse("user.dock").expect("id"),
            gary_types::PluginKind::Service,
        );
        self.now_ms += 5;
        let now = gary_types::Instant::from_millis(self.now_ms);
        let sh = self.ensure_started();
        let ev = if claim {
            gary_core::Event::ClaimDockReserve {
                owner,
                edge: gary_types::DockEdge::Bottom,
                size: 48.0,
            }
        } else {
            gary_core::Event::ReleaseDockReserve { owner }
        };
        drop(sh.step(gary_core::Input {
            now,
            wall: gary_types::WallTime::EPOCH,
            event: ev,
        }));
    }

    #[rule]
    fn top_edge_reveal_cycle(&mut self, tc: hegel::TestCase) {
        let enter = tc.draw(hegel::generators::booleans());
        let display = gary_types::DisplayId::parse("cg-1").expect("disp");
        self.now_ms += 50;
        let now = gary_types::Instant::from_millis(self.now_ms);
        let sh = self.ensure_started();
        let ev = if enter {
            gary_core::Event::TopEdgeEntered {
                display,
                native_menu_bar_shown: true,
            }
        } else {
            gary_core::Event::MenuBarRevealSampled {
                display,
                pointer_in_band: false,
                native_menu_bar_revealed: false,
            }
        };
        drop(sh.step(gary_core::Input {
            now,
            wall: gary_types::WallTime::EPOCH,
            event: ev,
        }));
    }

    #[invariant(always_run)]
    fn shell_invariants_hold(&self, _tc: hegel::TestCase) {
        if let Some(ref sh) = self.shell {
            assert!(sh.check_invariants().is_ok());
        }
    }
}

#[hegel::test]
fn shell_state_machine_preserves_invariants(tc: hegel::TestCase) {
    hegel::stateful::machine(ShellModel::default()).run(tc);
}
