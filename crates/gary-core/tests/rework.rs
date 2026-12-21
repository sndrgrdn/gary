#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeSet;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_core::sim::SimHost;
use gary_core::{Effect, Event, Shell};
use gary_types::{
    DisplayInfo, MediaKey, Pid, PluginId, Rect, SurfaceAddress, SurfaceLayer, SurfaceName,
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

fn manifest(
    id: &str,
    media_keys: &[MediaKey],
    surfaces: &[&str],
    has_bar_item: bool,
    is_osd: bool,
) -> PluginManifest {
    PluginManifest::builtin(
        PluginId::parse(id).expect("id"),
        id.to_owned(),
        BTreeSet::new(),
        BTreeSet::new(),
        media_keys.iter().copied().collect(),
        surfaces
            .iter()
            .map(|s| SurfaceName::parse(s).expect("surf"))
            .collect(),
        has_bar_item,
        is_osd,
    )
    .expect("valid manifest")
}
#[tear_pbt::test]
fn show_surface_geometry_gating_never_mounts_on_rejected_inputs() {
    let geometry = gens::tuple((
        gens::u8_range(0..=2),
        gens::i64_range(-80..=80),
        gens::i64_range(-80..=80),
    ));
    property(geometry, |_cx, (mode, x, y)| {
        let pid = Pid::new(7100).expect("pid");
        let overlay = manifest("user.overlay", &[], &["main"], false, true);
        let mut config = ShellConfig::default();
        config.enabled.insert(overlay.id.clone());
        let address = SurfaceAddress::main(overlay.id.clone());
        let displays = if mode == 0 {
            vec![]
        } else {
            vec![sample_display(0)]
        };
        let mut shell = Shell::new(pid);
        let mut sim = SimHost::new();
        let _ = sim.drive(
            &mut shell,
            Event::Started {
                own_pid: pid,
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
                    .any(|effect| matches!(effect, Effect::MountSurface { .. }))
            );
        } else {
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
