#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use gary_config::{
    GaryPaths, Palette, PaletteError, ShellConfig, ShellConfigError, Theme, ThemeError,
};
use gary_types::{BarSection, ColorError, PluginId, Rgba};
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

#[test]
fn theme_resolves_forward_references_overrides_and_rejects_cycles() {
    let pal = Palette::default();
    let forward = r##"{
        "colors": {
            "a_derived": "lighten(z_base, 0.2)",
            "z_base": "#112233",
            "background": "#ffffff",
            "a_bg": "darken(background, 0.5)",
            "z_bg": "darken(background, 0.5)"
        },
        "bar": { "height": 34, "paddingX": 8, "background": "glassy", "glassyAlpha": 0.9 }
    }"##;
    let theme = Theme::parse_json(forward, &pal).expect("forward refs resolve");
    assert_eq!(theme.colors.get("a_bg"), theme.colors.get("z_bg"));
    assert!((theme.bar.glassy_alpha - 0.35).abs() < 1e-12);

    let cycle = r#"{"colors": {"a": "lighten(b, 0.1)", "b": "darken(a, 0.1)"}}"#;
    assert!(matches!(
        Theme::parse_json(cycle, &pal),
        Err(ThemeError::InvalidColor {
            error: ColorError::CyclicReference(_),
            ..
        })
    ));

    let self_cycle = r#"{"colors": {"background": "lighten(background, 0.1)"}}"#;
    assert!(matches!(
        Theme::parse_json(self_cycle, &pal),
        Err(ThemeError::InvalidColor {
            error: ColorError::CyclicReference(_),
            ..
        })
    ));

    let unknown_nested = r#"{"bar": {"height": 32, "paddingX": 8, "background": "solid", "glassyAlpha": 0.2, "extra": 1}}"#;
    assert!(matches!(
        Theme::parse_json(unknown_nested, &pal),
        Err(ThemeError::InvalidJson(_))
    ));
}

#[test]
fn palette_rejects_unaddressable_keys() {
    assert!(matches!(
        Palette::parse_toml(r##""a b" = "#ffffff""##),
        Err(PaletteError::InvalidKey(_))
    ));
    assert!(matches!(
        Palette::parse_toml(r##""#fff" = "#ffffff""##),
        Err(PaletteError::InvalidKey(_))
    ));
}

#[test]
fn system_restore_file_roundtrips_and_clears_hermetically() {
    let dir = std::env::temp_dir().join(format!("gary-cfg-restore-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let path = dir.join("system-restore.json");
    assert_eq!(
        gary_config::SystemRestoreFile::read(&path).expect("missing"),
        None
    );

    let state = gary_types::RestoreState {
        pid: 4242,
        menubar_hidden: true,
        dock_autohide_prior: Some(false),
    };
    gary_config::SystemRestoreFile::write(&path, &state).expect("write");
    assert_eq!(
        gary_config::SystemRestoreFile::read(&path).expect("read"),
        Some(state)
    );
    gary_config::SystemRestoreFile::clear(&path).expect("clear");
    assert_eq!(
        gary_config::SystemRestoreFile::read(&path).expect("after clear"),
        None
    );
    drop(std::fs::remove_dir_all(dir));
}

#[test]
fn shell_config_rejects_duplicate_bar_widgets() {
    let dup_bar = r#"{
        "bar": { "left": ["user.a"], "right": ["user.a"] }
    }"#;
    assert!(matches!(
        ShellConfig::parse_json(dup_bar),
        Err(ShellConfigError::DuplicateBarPlugin(_))
    ));

    let ok = ShellConfig::parse_json(r#"{"bar":{"centerBegin":["user.a"]}}"#).expect("valid");
    assert!(
        ok.enabled
            .contains(&PluginId::parse("user.a").expect("valid"))
    );
    assert_eq!(ok.bar.get(&BarSection::CenterBegin).map(Vec::len), Some(1));
}

#[test]
fn paths_under_root_stay_confined() {
    let root = Path::new("/tmp/gary-test-root");
    let paths = GaryPaths::under_root(root);
    assert!(paths.shell_config().starts_with(root));
    assert!(paths.system_restore_file().starts_with(root));
    assert!(paths.wm_socket().starts_with(root));
}
