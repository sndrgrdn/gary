#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use gary_config::{
    GaryPaths, ManifestError, PackageSource, Palette, PaletteError, PluginManifest, ShellConfig,
    ShellConfigError, Theme, ThemeError,
};
use gary_types::{
    BarSection, CapabilityName, ColorError, Hotkey, MediaKey, PluginId, PluginKind, PluginOrigin,
    Rgba, SurfaceName, Topic, TopicCapability,
};
use tear_pbt::prelude::*;

fn plugin_id_gen() -> Gen<PluginId> {
    gens::tuple((
        gens::constant_from(["user", "acme", "org1", "dev-team"]),
        gens::constant_from(["alpha", "beta", "clock", "bar-1", "widget"]),
    ))
    .map(|(a, b)| PluginId::parse(&format!("{a}.{b}")).expect("valid"))
}

fn package_source_gen() -> Gen<PackageSource> {
    let git = gens::tuple((
        gens::constant_from(["github.com", "gitlab.com"]),
        gens::constant_from(["sndrgrdn", "anomalyco", "user1"]),
        gens::constant_from(["gary-plugins", "widgets", "desk-pack"]),
        gens::option(gens::constant_from(["main", "v1.0.0", "dev"])),
    ))
    .map(|(h, o, r, rf)| PackageSource::Git {
        repo: format!("{h}/{o}/{r}"),
        reference: rf.map(str::to_owned),
    });

    let npm = gens::tuple((
        gens::constant_from(["gary-clock", "@gary/widgets", "@user/bar-pack"]),
        gens::option(gens::constant_from(["1.0.0", "2.3.4-beta.1", "latest"])),
    ))
    .map(|(n, v)| PackageSource::Npm {
        name: n.to_owned(),
        version: v.map(str::to_owned),
    });

    let path = gens::constant_from(["/tmp/plug-a", "./local/widgets", "my-plugins"])
        .map(|d| PackageSource::Path(d.to_owned()));

    gens::tuple((gens::u8_range(0..=2), git, npm, path)).map(|(tag, g, n, p)| match tag {
        0 => g,
        1 => n,
        _ => p,
    })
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

fn manifest_gen() -> Gen<PluginManifest> {
    let kinds_gen = gens::vec(gens::constant_from(PluginKind::ALL), 1..=3);
    let cap_gen = gens::constant_from(CapabilityName::ALL);
    let ext_gen = gens::constant_from([".ts", ".tsx", ".js", ".jsx", ".wasm"]);
    let mk_gen = gens::option(gens::constant_from(MediaKey::ALL));
    let hk_gen = gens::option(gens::constant_from(["cmd+a", "ctrl+alt+space", "hyper+m"]));
    gens::tuple((
        plugin_id_gen(),
        gens::bool_with_prob(0.15),
        kinds_gen,
        ext_gen,
        cap_gen,
        mk_gen,
        hk_gen,
    ))
    .map(|(mut id, is_builtin, kind_list, ext, cap, mk, hk)| {
        let origin = if id.is_reserved() || is_builtin {
            id = PluginId::builtin("sample").unwrap_or(id);
            PluginOrigin::Builtin
        } else {
            PluginOrigin::User
        };
        let kinds: BTreeSet<PluginKind> = kind_list.into_iter().collect();
        let mut entry_points = BTreeMap::new();
        let mut surfaces = BTreeMap::new();
        let mut uses = BTreeMap::new();
        let mut subscribes = BTreeMap::new();
        for (idx, &kind) in kinds.iter().enumerate() {
            entry_points.insert(kind, format!("{}{ext}", kind.as_str()));
            if kind.is_surface() {
                let mut set = BTreeSet::new();
                if let Ok(parsed) = SurfaceName::parse(&format!("surf-{idx}")) {
                    set.insert(parsed);
                }
                surfaces.insert(kind, set);
            }
            if cap.has_host_service() {
                uses.insert(kind, [cap].into_iter().collect());
            }
            if let Ok(tc) = TopicCapability::new(CapabilityName::Clock) {
                subscribes.insert(kind, [Topic::Capability(tc)].into_iter().collect());
            }
        }
        let mut hotkeys = BTreeMap::new();
        if let Some(raw_hk) = hk
            && let Ok(parsed) = Hotkey::parse(raw_hk)
        {
            hotkeys.insert("toggle".to_owned(), parsed);
        }
        let mut mediakeys = BTreeSet::new();
        if let Some(m) = mk {
            mediakeys.insert(m);
        }
        PluginManifest {
            schema_version: 2,
            id: id.clone(),
            name: id.to_string(),
            origin,
            kinds,
            entry_points,
            uses,
            subscribes,
            surfaces,
            hotkeys,
            mediakeys,
            keep_loaded: BTreeSet::new(),
            default_settings: BTreeMap::new(),
        }
    })
}

fn shell_config_gen() -> Gen<ShellConfig> {
    gens::tuple((
        gens::vec(
            gens::tuple((plugin_id_gen(), gens::constant_from(BarSection::ALL))),
            0..=6,
        ),
        gens::vec(plugin_id_gen(), 0..=3),
        gens::vec(package_source_gen(), 0..=3),
        gens::bool(),
    ))
    .map(|(bar_pairs, extras, raw_pkgs, reveal_menu_bar)| {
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
        let mut packages = Vec::new();
        let mut seen = BTreeSet::new();
        for p in raw_pkgs {
            if seen.insert(p.identity()) {
                packages.push(p);
            }
        }
        ShellConfig {
            bar,
            enabled,
            settings: BTreeMap::new(),
            packages,
            reveal_menu_bar,
        }
    })
}

#[tear_pbt::test]
fn package_source_display_and_json_roundtrip() {
    property(package_source_gen(), |_cx, src| {
        prop_assert_eq!(PackageSource::parse(&src.to_string()), Ok(src.clone()));
        let json = serde_json::to_string(&src).expect("serialize");
        let from_json: PackageSource = serde_json::from_str(&json).expect("deserialize");
        prop_assert_eq!(from_json, src);
    })
    .check();
}

#[tear_pbt::test]
fn package_source_rejects_hostile_inputs() {
    property(
        gens::constant_from([
            "",
            "git:github.com/my org/repo",
            "git:././.",
            "git:github.com/a/b#ref#extra",
            "npm:..",
            "npm:@../..",
            "npm:foo@../../evil",
            "npm:foo@1@2",
            "path:",
            "path:   ",
            "path:/tmp/trailing ",
            "path:/tmp/\0bad",
            "http://example.com",
        ]),
        |_cx, bad| {
            prop_assert!(PackageSource::parse(bad).is_err(), "must reject {bad:?}");
        },
    )
    .check();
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
fn generated_manifests_satisfy_invariants_and_roundtrip_json() {
    property(manifest_gen(), |_cx, manifest| {
        prop_assert!(manifest.check_invariants().is_ok());
        let json = serde_json::to_string(&manifest).expect("serialize");
        let reparsed = PluginManifest::parse_json(&json, manifest.origin).expect("reparse");
        prop_assert_eq!(reparsed, manifest);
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
fn manifest_entry_points_validate_hostile_and_wasm_paths() {
    let cases = gens::constant_from([
        ("plugin.wasm", true, true),
        ("dir/plugin.wasm", true, true),
        ("a/b/c/plugin.wasm", true, true),
        ("dir/plugin.ts.wasm", true, true),
        ("widget.ts", true, false),
        ("widget.tsx", true, false),
        ("dir/widget.tsx", true, false),
        ("widget.js", true, false),
        ("widget.jsx", true, false),
        ("plugin.wasm.ts", true, false),
        ("dir/plugin.wasm.ts", true, false),
        (".wasm.ts", true, false),
        ("..", false, false),
        ("../plugin.wasm", false, true),
        ("dir/../plugin.wasm", false, true),
        ("../widget.tsx", false, false),
        (".", false, false),
        ("./plugin.wasm", false, true),
        ("dir/./plugin.wasm", false, true),
        ("/", false, false),
        ("/plugin.wasm", false, true),
        ("dir//plugin.wasm", false, true),
        ("plugin.wasm/", false, false),
        ("dir\\plugin.wasm", false, true),
        ("..\\plugin.wasm", false, true),
        ("\\plugin.wasm", false, true),
        ("plugin\0.wasm", false, true),
        ("plugin.wasm\0", false, false),
        ("dir/\0/plugin.wasm", false, true),
        ("a\0.ts", false, false),
        ("plugin.WASM", false, false),
        ("dir/plugin.WASM", false, false),
        ("plugin.Wasm", false, false),
        (".wasm", false, true),
        ("dir/.wasm", false, true),
        (".tsx", false, false),
        ("dir/.tsx", false, false),
        (" .wasm", false, true),
        ("   .wasm", false, true),
        ("\t.wasm", false, true),
        ("dir/ .wasm", false, true),
        (" .tsx", false, false),
        ("   /plugin.wasm", false, true),
        ("", false, false),
        ("plugin.rs", false, false),
    ]);
    let origin_gen = gens::constant_from([PluginOrigin::User, PluginOrigin::Builtin]);
    let kind_gen = gens::constant_from(PluginKind::ALL);

    property(
        gens::tuple((cases, origin_gen, kind_gen)),
        |_cx, ((entry, expect_accept, expect_is_wasm), origin, kind)| {
            prop_assert_eq!(
                PluginManifest::is_wasm_entry(entry),
                expect_is_wasm,
                "is_wasm_entry mismatch for {entry:?}"
            );

            let id = match origin {
                PluginOrigin::User => "user.entry",
                PluginOrigin::Builtin => "gary.entry",
            };
            let kind_str = kind.as_str();
            let raw = serde_json::json!({
                "schemaVersion": 2,
                "id": id,
                "kinds": [kind_str],
                "entryPoints": { kind_str: entry }
            })
            .to_string();

            let parsed = PluginManifest::parse_json(&raw, origin);
            if expect_accept {
                let manifest = parsed.expect("valid entry point must parse");
                prop_assert!(manifest.check_invariants().is_ok());
                prop_assert_eq!(
                    manifest.entry_points.get(&kind).map(String::as_str),
                    Some(entry)
                );
            } else {
                prop_assert_eq!(
                    parsed,
                    Err(ManifestError::InvalidEntryPoint(entry.to_owned())),
                    "hostile entry point must be rejected: {entry:?}"
                );
            }
        },
    )
    .check();
}

#[tear_pbt::test]
fn manifest_rejects_non_v2_schema_versions() {
    property(gens::u32_range(0..=10), |_cx, v| {
        assume!(v != 2);
        let raw = format!(
            r#"{{"schemaVersion":{v},"id":"user.clock","kinds":["bar-widget"],"entryPoints":{{"bar-widget":"widget.tsx"}}}}"#
        );
        prop_assert_eq!(
            PluginManifest::parse_json(&raw, PluginOrigin::User),
            Err(ManifestError::UnsupportedSchemaVersion(v))
        );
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
fn manifest_validates_user_reserved_namespace_dotfiles_and_entry_traversal() {
    let reserved = r#"{
        "schemaVersion": 2,
        "id": "gary.clock",
        "kinds": ["bar-widget"],
        "entryPoints": { "bar-widget": "widget.tsx" }
    }"#;
    assert!(matches!(
        PluginManifest::parse_json(reserved, PluginOrigin::User),
        Err(ManifestError::ReservedId(_))
    ));
    let builtin = PluginManifest::parse_json(reserved, PluginOrigin::Builtin).expect("builtin ok");
    builtin.check_invariants().expect("invariants");

    for good_wasm in ["plugin.wasm", "dist/audio.wasm"] {
        let raw = serde_json::json!({
            "schemaVersion": 2,
            "id": "user.wasm",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": good_wasm }
        })
        .to_string();
        let manifest =
            PluginManifest::parse_json(&raw, PluginOrigin::User).expect("valid wasm entry");
        manifest.check_invariants().expect("invariants");
        assert!(PluginManifest::is_wasm_entry(good_wasm));
    }

    for bad_entry in [
        "../escape.tsx",
        ".ts",
        "sub/.tsx",
        " .js",
        "a\0.ts",
        ".wasm",
        "../escape.wasm",
        "sub/.wasm",
    ] {
        let raw = serde_json::json!({
            "schemaVersion": 2,
            "id": "user.evil",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": bad_entry }
        })
        .to_string();
        assert!(
            matches!(
                PluginManifest::parse_json(&raw, PluginOrigin::User),
                Err(ManifestError::InvalidEntryPoint(_))
            ),
            "must reject entry {bad_entry:?}"
        );
    }

    let ws_hk = r#"{
        "schemaVersion": 2,
        "id": "user.hk",
        "kinds": ["service"],
        "entryPoints": { "service": "svc.ts" },
        "hotkeys": { "   ": "cmd+a" }
    }"#;
    assert!(matches!(
        PluginManifest::parse_json(ws_hk, PluginOrigin::User),
        Err(ManifestError::InvalidHotkey { .. })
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
fn manifest_rejects_topic_only_uses() {
    let bad_uses = r#"{
        "schemaVersion": 2,
        "id": "user.bad",
        "kinds": ["bar-widget"],
        "entryPoints": { "bar-widget": "w.tsx" },
        "uses": ["battery"]
    }"#;
    assert!(matches!(
        PluginManifest::parse_json(bad_uses, PluginOrigin::User),
        Err(ManifestError::CapabilityWithoutHostService(_))
    ));
}

#[test]
fn shell_config_rejects_duplicate_bar_widgets_and_packages() {
    let dup_bar = r#"{
        "bar": { "left": ["user.a"], "right": ["user.a"] }
    }"#;
    assert!(matches!(
        ShellConfig::parse_json(dup_bar),
        Err(ShellConfigError::DuplicateBarPlugin(_))
    ));

    let dup_pkg = r#"{
        "packages": ["git:github.com/sndrgrdn/gary-plugins#main", "git:github.com/sndrgrdn/gary-plugins#dev"]
    }"#;
    assert!(matches!(
        ShellConfig::parse_json(dup_pkg),
        Err(ShellConfigError::DuplicatePackage(_))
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
    assert!(paths.packages_dir().starts_with(root));
    assert_eq!(paths.wasm_cache_dir(), root.join("support/cache/wasm"));
    assert!(paths.wasm_cache_dir().starts_with(&paths.support_dir));
    assert!(!paths.wasm_cache_dir().starts_with(&paths.config_dir));
    assert!(paths.system_restore_file().starts_with(root));
}
