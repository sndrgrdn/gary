#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_core::sim::SimHost;
use gary_core::{Effect, Event, ReplayState, Shell, SlotPhase, StateHub};
use gary_types::{
    CapabilityName, DisplayInfo, Hotkey, MediaKey, Modifiers, Pid, PluginId, PluginKind,
    PluginOrigin, Rect, SlotKey, SurfaceAddress, SurfaceLayer, Topic, TopicCapability,
    TopicPayload,
};
use tear_pbt::prelude::*;

fn sample_display(index: usize) -> DisplayInfo {
    DisplayInfo {
        id: gary_types::DisplayId::parse(format!("display-{index}")).expect("id"),
        index,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: None,
        refresh_rate: 120,
    }
}

fn manifest(id: &str, json_body: &str) -> PluginManifest {
    let raw = format!(r#"{{"schemaVersion":2,"id":"{id}",{json_body}}}"#);
    PluginManifest::parse_json(&raw, PluginOrigin::User).expect("valid test manifest")
}

#[test]
fn back_to_back_replay_nets_feed_transitions_and_suppresses_stale_deliveries() {
    let mut hub = StateHub::new();
    let slot_a = SlotKey::new(PluginId::parse("user.a").expect("a"), PluginKind::Service);
    let slot_b = SlotKey::new(PluginId::parse("user.b").expect("b"), PluginKind::Service);
    let clock = Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("clock"));
    let battery = Topic::Capability(TopicCapability::new(CapabilityName::Battery).expect("bat"));
    let mut effects = Vec::new();

    let clock_subs: BTreeSet<Topic> = [clock.clone()].into_iter().collect();
    hub.set_subscriptions(&slot_a, &clock_subs, &mut effects);
    hub.set_subscriptions(&slot_b, &clock_subs, &mut effects);
    effects.clear();
    hub.publish_live(
        clock.clone(),
        TopicPayload::from(serde_json::json!({ "clock": 1 })),
        &mut effects,
    );
    effects.clear();

    hub.begin_replay(
        clock_subs.clone(),
        Some(slot_a.plugin.clone()),
        &mut effects,
    );
    effects.clear();
    hub.begin_replay(clock_subs.clone(), None, &mut effects);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::DeliverTopic { .. })),
        "scoped->global transition must not emit stale live deliveries"
    );
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::StopTopicFeed(topic) if topic == &clock
    )));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::StartTopicFeed(_)))
    );

    effects.clear();
    hub.begin_replay(clock_subs, None, &mut effects);
    assert!(
        effects.is_empty(),
        "global->global replay on the same topics must be a net no-op"
    );

    let both: BTreeSet<Topic> = [clock.clone(), battery.clone()].into_iter().collect();
    hub.set_subscriptions(&slot_a, &both, &mut effects);
    effects.clear();
    hub.publish_live(
        battery.clone(),
        TopicPayload::from(serde_json::json!({ "battery": 90 })),
        &mut effects,
    );
    effects.clear();
    let battery_subs: BTreeSet<Topic> = [battery.clone()].into_iter().collect();
    hub.begin_replay(battery_subs, None, &mut effects);
    for topic in [&clock, &battery] {
        let started = effects
            .iter()
            .any(|effect| matches!(effect, Effect::StartTopicFeed(t) if t == topic));
        let stopped = effects
            .iter()
            .any(|effect| matches!(effect, Effect::StopTopicFeed(t) if t == topic));
        assert!(
            !(started && stopped),
            "global->global replay must not emit Start+Stop cancellation for {topic}"
        );
    }
    assert!(hub.check_invariants().is_ok());
}

#[tear_pbt::test]
fn replay_transitions_emit_no_suppressed_dispatches_or_feed_cancellations() {
    let action = gens::tuple((
        gens::u8_range(0..=4),
        gens::usize_range(0..=1),
        gens::u8_range(0..=1),
        gens::u8_range(0..=1),
    ));
    property(gens::vec(action, 1..=24), |_cx, steps| {
        let mut hub = StateHub::new();
        let slots = [
            SlotKey::new(PluginId::parse("user.a").expect("a"), PluginKind::Service),
            SlotKey::new(PluginId::parse("user.b").expect("b"), PluginKind::Service),
        ];
        let topics = [
            Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("clock")),
            Topic::Capability(TopicCapability::new(CapabilityName::Battery).expect("bat")),
        ];
        for (kind, slot_idx, topic_idx, scoped_idx) in steps {
            let mut effects = Vec::new();
            let topic = topics[usize::from(topic_idx)].clone();
            let slot = slots[slot_idx].clone();
            match kind {
                0 => {
                    let wanted: BTreeSet<Topic> = [topic.clone()].into_iter().collect();
                    hub.set_subscriptions(&slot, &wanted, &mut effects);
                }
                1 => {
                    hub.publish_live(
                        topic.clone(),
                        TopicPayload::from(serde_json::json!({ "v": kind })),
                        &mut effects,
                    );
                }
                2 => {
                    let replay_topics: BTreeSet<Topic> = [topic.clone()].into_iter().collect();
                    let scoped = if scoped_idx == 0 {
                        None
                    } else {
                        Some(slots[slot_idx].plugin.clone())
                    };
                    hub.begin_replay(replay_topics, scoped, &mut effects);
                    for each in [&topics[0], &topics[1]] {
                        let started = effects
                            .iter()
                            .any(|effect| matches!(effect, Effect::StartTopicFeed(t) if t == each));
                        let stopped = effects
                            .iter()
                            .any(|effect| matches!(effect, Effect::StopTopicFeed(t) if t == each));
                        prop_assert!(!(started && stopped));
                    }
                    for effect in &effects {
                        if let Effect::DeliverTopic {
                            slot: target,
                            topic: delivered,
                            ..
                        } = effect
                        {
                            let suppressed = match hub.replay_state() {
                                ReplayState::Idle => false,
                                ReplayState::Global { topics } => topics.contains(delivered),
                                ReplayState::Scoped { plugin, topics } => {
                                    &target.plugin == plugin && topics.contains(delivered)
                                }
                            };
                            prop_assert!(!suppressed);
                        }
                    }
                }
                3 => {
                    hub.publish_replay(
                        topic,
                        TopicPayload::from(serde_json::json!({ "r": kind })),
                        &mut effects,
                    );
                }
                _ => {
                    hub.end_replay(&mut effects);
                }
            }
            prop_assert!(hub.check_invariants().is_ok());
        }
    })
    .check();
}

#[test]
fn show_surface_without_display_or_with_invalid_rect_never_starts_a_vm() {
    let pid = Pid::new(7000).expect("pid");
    let overlay = manifest(
        "user.overlay",
        r#""kinds":["overlay"],"entryPoints":{"overlay":"o.tsx"}"#,
    );
    let mut config = ShellConfig::default();
    config.enabled.insert(overlay.id.clone());
    let address = SurfaceAddress::main(overlay.id.clone());
    let theme = Theme::from_palette(&Palette::default());

    let mut empty = Shell::new(pid, false);
    let mut sim = SimHost::new();
    let _ = sim.drive(
        &mut empty,
        Event::Started {
            own_pid: pid,
            drives_system: false,
            displays: vec![],
            config: config.clone(),
            theme: theme.clone(),
            catalog: vec![overlay.clone()],
        },
    );
    let effects = sim.drive(
        &mut empty,
        Event::ShowSurface {
            address: address.clone(),
            origin: None,
            layer: SurfaceLayer::Overlay,
            focusable: true,
        },
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::StartVm { .. }))
    );
    assert!(
        empty
            .slots()
            .slots()
            .values()
            .all(|rec| { matches!(rec.phase, SlotPhase::Stopped) })
    );
    assert!(empty.check_invariants().is_ok());

    let mut invalid = Shell::new(pid, false);
    let _ = sim.drive(
        &mut invalid,
        Event::Started {
            own_pid: pid,
            drives_system: false,
            displays: vec![sample_display(0)],
            config,
            theme,
            catalog: vec![overlay],
        },
    );
    let effects = sim.drive(
        &mut invalid,
        Event::ShowSurface {
            address,
            origin: Some(Rect::new(0.0, 0.0, -1.0, 20.0)),
            layer: SurfaceLayer::Overlay,
            focusable: true,
        },
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::StartVm { .. }))
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::MountSurface { .. }))
    );
    assert!(invalid.check_invariants().is_ok());
}

#[test]
fn input_gates_own_running_only_manifest_and_dynamic_hotkeys_with_delta_effects() {
    let pid = Pid::new(8000).expect("pid");
    let service = manifest(
        "user.svc",
        r#""kinds":["service"],"entryPoints":{"service":"s.ts"},"hotkeys":{"open":"cmd+k"},"mediakeys":["volume-up"]"#,
    );
    let mut config = ShellConfig::default();
    config.enabled.insert(service.id.clone());
    let theme = Theme::from_palette(&Palette::default());
    let slot = SlotKey::new(service.id.clone(), PluginKind::Service);
    let cmd_k = Hotkey::parse("cmd+k").expect("cmd+k");
    let cmd_j = Hotkey::parse("cmd+j").expect("cmd+j");
    let cmd_l = Hotkey::parse("cmd+l").expect("cmd+l");
    let cmd_o = Hotkey::parse("cmd+o").expect("cmd+o");

    let mut shell = Shell::new(pid, false);
    let mut sim = SimHost::new();
    let start = sim.drive(
        &mut shell,
        Event::Started {
            own_pid: pid,
            drives_system: false,
            displays: vec![sample_display(0)],
            config: config.clone(),
            theme: theme.clone(),
            catalog: vec![service.clone()],
        },
    );
    let vm = start
        .iter()
        .find_map(|effect| match effect {
            Effect::StartVm {
                slot: target, vm, ..
            } if target == &slot => Some(*vm),
            _ => None,
        })
        .expect("service vm");
    let before_loaded = sim.drive(
        &mut shell,
        Event::RegisterPluginHotkey {
            slot: slot.clone(),
            id: "early".into(),
            hotkey: cmd_j,
        },
    );
    assert!(
        !before_loaded
            .iter()
            .any(|effect| matches!(effect, Effect::RegisterHotkey { .. }))
    );

    let loaded = sim.drive(
        &mut shell,
        Event::VmLoaded {
            slot: slot.clone(),
            vm,
        },
    );
    assert!(loaded.iter().any(|effect| matches!(
        effect,
        Effect::RegisterHotkey { slot: target, id, hotkey }
            if target == &slot && id == "open" && *hotkey == cmd_k
    )));
    let volume_up: BTreeSet<MediaKey> = [MediaKey::VolumeUp].into_iter().collect();
    assert!(loaded.iter().any(|effect| matches!(
        effect,
        Effect::SyncMediaKeys { keys } if keys == &volume_up
    )));

    let pressed = sim.drive(&mut shell, Event::HotkeyPressed { hotkey: cmd_k });
    assert!(pressed.iter().any(|effect| matches!(
        effect,
        Effect::DispatchHotkey { slot: target, id, hotkey }
            if target == &slot && id == "open" && *hotkey == cmd_k
    )));
    let media = sim.drive(
        &mut shell,
        Event::MediaKeyPressed {
            key: MediaKey::VolumeUp,
            down: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        },
    );
    assert!(media.iter().any(|effect| matches!(
        effect,
        Effect::DispatchMediaKey {
            slot: target,
            key: MediaKey::VolumeUp,
            down: true,
            repeat: false,
            modifiers,
        } if target == &slot && *modifiers == Modifiers::SHIFT
    )));

    let dynamic = sim.drive(
        &mut shell,
        Event::RegisterPluginHotkey {
            slot: slot.clone(),
            id: "dynamic".into(),
            hotkey: cmd_j,
        },
    );
    assert!(dynamic.iter().any(|effect| matches!(
        effect,
        Effect::RegisterHotkey { id, hotkey, .. } if id == "dynamic" && *hotkey == cmd_j
    )));
    let newest = sim.drive(
        &mut shell,
        Event::RegisterPluginHotkey {
            slot: slot.clone(),
            id: "dynamic".into(),
            hotkey: cmd_l,
        },
    );
    assert!(newest.iter().any(|effect| matches!(
        effect,
        Effect::RegisterHotkey { id, hotkey, .. } if id == "dynamic" && *hotkey == cmd_l
    )));
    let collision = sim.drive(
        &mut shell,
        Event::RegisterPluginHotkey {
            slot: slot.clone(),
            id: "open".into(),
            hotkey: cmd_o,
        },
    );
    assert!(collision.iter().any(|effect| matches!(
        effect,
        Effect::RegisterHotkey { id, hotkey, .. } if id == "open" && *hotkey == cmd_o
    )));
    let overridden = sim.drive(&mut shell, Event::HotkeyPressed { hotkey: cmd_k });
    assert!(
        !overridden
            .iter()
            .any(|effect| matches!(effect, Effect::DispatchHotkey { .. }))
    );
    let unregister = sim.drive(
        &mut shell,
        Event::UnregisterPluginHotkey {
            slot: slot.clone(),
            id: "open".into(),
        },
    );
    assert!(unregister.iter().any(|effect| matches!(
        effect,
        Effect::RegisterHotkey { id, hotkey, .. } if id == "open" && *hotkey == cmd_k
    )));

    let stopped = sim.drive(
        &mut shell,
        Event::ConfigReloaded {
            config: ShellConfig::default(),
            theme,
            catalog: vec![service],
        },
    );
    for id in ["open", "dynamic"] {
        assert!(stopped.iter().any(|effect| matches!(
            effect,
            Effect::UnregisterHotkey { slot: target, id: got }
                if target == &slot && got == id
        )));
    }
    assert!(stopped.iter().any(|effect| matches!(
        effect,
        Effect::SyncMediaKeys { keys } if keys.is_empty()
    )));
    let ignored = sim.drive(
        &mut shell,
        Event::RegisterPluginHotkey {
            slot: slot.clone(),
            id: "late".into(),
            hotkey: cmd_j,
        },
    );
    assert!(
        !ignored
            .iter()
            .any(|effect| matches!(effect, Effect::RegisterHotkey { .. }))
    );
    assert!(shell.check_invariants().is_ok());
}

#[tear_pbt::test]
fn show_surface_geometry_gating_never_starts_a_vm_on_rejected_inputs() {
    let geometry = gens::tuple((
        gens::u8_range(0..=2),
        gens::i64_range(-80..=80),
        gens::i64_range(-80..=80),
    ));
    property(geometry, |_cx, (mode, x, y)| {
        let pid = Pid::new(7100).expect("pid");
        let overlay = manifest(
            "user.overlay",
            r#""kinds":["overlay"],"entryPoints":{"overlay":"o.tsx"}"#,
        );
        let mut config = ShellConfig::default();
        config.enabled.insert(overlay.id.clone());
        let address = SurfaceAddress::main(overlay.id.clone());
        let displays = if mode == 0 {
            vec![]
        } else {
            vec![sample_display(0)]
        };
        let mut shell = Shell::new(pid, false);
        let mut sim = SimHost::new();
        let _ = sim.drive(
            &mut shell,
            Event::Started {
                own_pid: pid,
                drives_system: false,
                displays,
                config,
                theme: Theme::from_palette(&Palette::default()),
                catalog: vec![overlay],
            },
        );
        let origin = match mode {
            0 => None,
            1 => Some(Rect::new(x as f64, y as f64, -1.0, 10.0)),
            _ => Some(Rect::new(x as f64, y as f64, 100.0, 50.0)),
        };
        let effects = sim.drive(
            &mut shell,
            Event::ShowSurface {
                address,
                origin,
                layer: SurfaceLayer::Overlay,
                focusable: true,
            },
        );
        if mode < 2 {
            prop_assert!(
                !effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::StartVm { .. }))
            );
            prop_assert!(
                !effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::MountSurface { .. }))
            );
        } else {
            prop_assert!(
                effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::StartVm { .. }))
            );
            prop_assert!(
                effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::MountSurface { .. }))
            );
        }
        prop_assert!(shell.check_invariants().is_ok());
    })
    .check();
}

#[tear_pbt::test]
fn input_gate_deltas_track_newest_registration_without_redundant_effects() {
    let op = gens::tuple((
        gens::u8_range(0..=3),
        gens::u8_range(0..=2),
        gens::u8_range(0..=2),
    ));
    property(gens::vec(op, 1..=20), |_cx, ops| {
        let pid = Pid::new(8100).expect("pid");
        let service = manifest(
            "user.svc",
            r#""kinds":["service"],"entryPoints":{"service":"s.ts"},"hotkeys":{"open":"cmd+k"},"mediakeys":["volume-up"]"#,
        );
        let mut config = ShellConfig::default();
        config.enabled.insert(service.id.clone());
        let slot = SlotKey::new(service.id.clone(), PluginKind::Service);
        let mut shell = Shell::new(pid, false);
        let mut sim = SimHost::new();
        let start = sim.drive(
            &mut shell,
            Event::Started {
                own_pid: pid,
                drives_system: false,
                displays: vec![sample_display(0)],
                config,
                theme: Theme::from_palette(&Palette::default()),
                catalog: vec![service],
            },
        );
        let vm = start
            .iter()
            .find_map(|effect| match effect {
                Effect::StartVm { slot: target, vm, .. } if target == &slot => Some(*vm),
                _ => None,
            })
            .expect("service vm");
        let _ = sim.drive(
            &mut shell,
            Event::VmLoaded {
                slot: slot.clone(),
                vm,
            },
        );
        let cmd_k = Hotkey::parse("cmd+k").expect("cmd+k");
        let hotkeys = [
            cmd_k,
            Hotkey::parse("cmd+a").expect("cmd+a"),
            Hotkey::parse("cmd+b").expect("cmd+b"),
        ];
        let ids = ["open", "dynamic-a", "dynamic-b"];
        let mut dynamic: BTreeMap<(SlotKey, String), Hotkey> = BTreeMap::new();
        for (action, id_idx, key_idx) in ops {
            let id = ids[usize::from(id_idx)].to_owned();
            let hotkey = hotkeys[usize::from(key_idx)];
            let before = shell.input_gates().emitted_hotkeys().clone();
            let effects = match action {
                0 | 1 => {
                    dynamic.insert((slot.clone(), id.clone()), hotkey);
                    sim.drive(
                        &mut shell,
                        Event::RegisterPluginHotkey {
                            slot: slot.clone(),
                            id,
                            hotkey,
                        },
                    )
                }
                2 => {
                    dynamic.remove(&(slot.clone(), id.clone()));
                    sim.drive(
                        &mut shell,
                        Event::UnregisterPluginHotkey {
                            slot: slot.clone(),
                            id,
                        },
                    )
                }
                _ => sim.drive(&mut shell, Event::HotkeyPressed { hotkey }),
            };
            let mut expected: BTreeMap<(SlotKey, String), Hotkey> = BTreeMap::new();
            expected.insert((slot.clone(), "open".into()), cmd_k);
            expected.extend(dynamic.clone());
            prop_assert_eq!(shell.input_gates().emitted_hotkeys(), &expected);
            if action < 3 {
                for (key, hotkey) in &expected {
                    let old = before.get(key);
                    let emitted_register = effects.iter().any(|effect| {
                        matches!(
                            effect,
                            Effect::RegisterHotkey { slot: s, id, hotkey: h }
                                if s == &key.0 && id == &key.1 && h == hotkey
                        )
                    });
                    prop_assert_eq!(emitted_register, old != Some(hotkey));
                }
                for (slot_key, id) in before.keys() {
                    if !expected.contains_key(&(slot_key.clone(), id.clone())) {
                        prop_assert!(effects.iter().any(|effect| matches!(
                            effect,
                            Effect::UnregisterHotkey { slot: s, id: got }
                                if s == slot_key && got == id
                        )));
                    }
                }
            }
            prop_assert!(shell.check_invariants().is_ok());
        }
    })
    .check();
}

#[test]
fn theme_applied_updates_theme_and_syncs_bar_height_without_slot_reconciliation() {
    let pid = Pid::new(7200).expect("pid");
    let widget = manifest(
        "user.widget",
        r#""kinds":["bar-widget"],"entryPoints":{"bar-widget":"w.tsx"}"#,
    );
    let mut config = ShellConfig::default();
    config.enabled.insert(widget.id.clone());
    let base_theme = Theme::from_palette(&Palette::default());
    let mut shell = Shell::new(pid, false);
    let mut sim = SimHost::new();
    let _ = sim.drive(
        &mut shell,
        Event::Started {
            own_pid: pid,
            drives_system: false,
            displays: vec![sample_display(0)],
            config: config.clone(),
            theme: base_theme.clone(),
            catalog: vec![widget.clone()],
        },
    );
    assert!(shell.check_invariants().is_ok());

    // Applying the identical theme is a no-op on BarController.
    let same_effects = sim.drive(
        &mut shell,
        Event::ThemeApplied {
            theme: base_theme.clone(),
        },
    );
    assert!(same_effects.is_empty());

    // Changing only bar.height emits SyncBuiltinBar without touching plugin slots or input gates.
    let mut taller = base_theme;
    taller.bar.height = 44.0;
    let height_effects = sim.drive(
        &mut shell,
        Event::ThemeApplied {
            theme: taller.clone(),
        },
    );
    assert_eq!(shell.theme(), &taller);
    assert_eq!(shell.bar().height().to_bits(), 44.0_f64.to_bits());
    assert_eq!(height_effects.len(), 1);
    assert!(matches!(
        &height_effects[0],
        Effect::SyncBuiltinBar { enabled: true, .. }
    ));
    assert!(shell.check_invariants().is_ok());
}
