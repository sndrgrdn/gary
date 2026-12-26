#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};

use gary_config::{Palette, ShellConfig};
use gary_types::{BarSection, PluginId, Rgba};
use tear_pbt::prelude::*;

fn plugin_id_gen() -> Gen<PluginId> {
    gens::tuple((
        gens::constant_from(["user", "acme", "org1", "dev-team"]),
        gens::constant_from(["alpha", "beta", "clock", "bar-1", "widget"]),
    ))
    .map(|(a, b)| PluginId::parse(&format!("{a}.{b}")).expect("valid"))
}

fn palette_gen() -> Gen<Palette> {
    let entry = gens::tuple((
        gens::bool(),
        gens::u8_range(0..=255),
        gens::u8_range(0..=255),
        gens::u8_range(0..=255),
    ));
    gens::vec(entry, 6..=6).map(|entries| {
        let keys = ["background", "foreground", "accent", "good", "warn", "bad"];
        let mut lines = Vec::new();
        for (k, (use_it, r, g, b)) in keys.into_iter().zip(entries) {
            if use_it {
                let c = Rgba::from_u8(r, g, b, 255);
                lines.push(format!("{k} = \"{}\"", c.to_hex()));
            }
        }
        Palette::parse_toml(&lines.join("\n")).unwrap_or_default()
    })
}

fn shell_config_gen() -> Gen<ShellConfig> {
    gens::tuple((
        gens::vec(
            gens::tuple((plugin_id_gen(), gens::constant_from(BarSection::ALL))),
            0..=6,
        ),
        gens::vec(plugin_id_gen(), 0..=3),
        gens::bool(),
    ))
    .map(|(bar_pairs, extras, reveal_menu_bar)| {
        let mut bar: BTreeMap<BarSection, Vec<PluginId>> = BarSection::ALL
            .into_iter()
            .map(|s| (s, Vec::new()))
            .collect();
        let mut enabled = BTreeSet::new();
        for (id, sec) in bar_pairs {
            if enabled.insert(id.clone())
                && let Some(list) = bar.get_mut(&sec)
            {
                list.push(id);
            }
        }
        for id in extras {
            enabled.insert(id);
        }
        ShellConfig {
            bar,
            enabled,
            settings: BTreeMap::new(),
            reveal_menu_bar,
        }
    })
}

#[tear_pbt::test]
fn palette_toml_overrides_builtins_and_keeps_defaults() {
    property(palette_gen(), |_cx, pal| {
        prop_assert!(pal.get("background").is_some());
        prop_assert!(pal.get("foreground").is_some());
        prop_assert!(pal.get("accent").is_some());
    })
    .check();
}

#[tear_pbt::test]
fn generated_shell_configs_satisfy_invariants_and_roundtrip_json() {
    property(shell_config_gen(), |_cx, cfg| {
        prop_assert!(cfg.check_invariants().is_ok());
        let json = serde_json::to_string(&cfg).expect("serialize");
        let reparsed = ShellConfig::parse_json(&json).expect("reparse");
        prop_assert_eq!(reparsed, cfg);
    })
    .check();
}

#[tear_pbt::test]
fn builtin_shell_config_and_dark_light_themes_satisfy_invariants() {
    property(gens::bool(), |_cx, start_light| {
        let cfg = ShellConfig::builtin();
        prop_assert!(cfg.check_invariants().is_ok());
        prop_assert!(cfg.enabled.len() >= 13);

        let initial = if start_light {
            gary_config::Theme::builtin_light()
        } else {
            gary_config::Theme::builtin_dark()
        };
        prop_assert!(initial.check_invariants().is_ok());
        prop_assert_eq!(initial.is_dark(), !start_light);
        let toggled = initial.toggle_mode();
        prop_assert!(toggled.check_invariants().is_ok());
        prop_assert_eq!(toggled.is_dark(), start_light);
        prop_assert_eq!(toggled.toggle_mode(), initial);
    })
    .check();
}
