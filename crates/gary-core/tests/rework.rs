#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeSet;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_core::sim::SimHost;
use gary_core::{Effect, Event, Shell, SlotPhase};
use gary_types::{
    DisplayInfo, MediaKey, Modifiers, Pid, PluginKind, PluginOrigin, Rect, SlotKey, SurfaceAddress,
    SurfaceLayer,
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
    let loaded = sim.drive(
        &mut shell,
        Event::VmLoaded {
            slot: slot.clone(),
            vm,
        },
    );
    let volume_up: BTreeSet<MediaKey> = [MediaKey::VolumeUp].into_iter().collect();
    assert!(loaded.iter().any(|effect| matches!(
        effect,
        Effect::SyncMediaKeys { keys } if keys == &volume_up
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

    let stopped = sim.drive(
        &mut shell,
        Event::ConfigReloaded {
            config: ShellConfig::default(),
            theme,
            catalog: vec![service],
        },
    );
    assert!(stopped.iter().any(|effect| matches!(
        effect,
        Effect::SyncMediaKeys { keys } if keys.is_empty()
    )));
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
