//! Unit, property (`tear-pbt`), headless Rune layout, and latency tests for `gary-launcher`.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gary_config::{BarTheme, FontTheme, Palette, RadiusTheme, SpacingTheme, Theme};
use gary_launcher::{
    ActivateRowFn, AppEntry, CALC_ROW_KEY, CatalogCache, DEFAULT_HALF_LIFE_SECS,
    DEFAULT_MAX_APP_RESULTS, FrecencyStore, LAUNCHER_WIDTH, LaunchDispatch, LauncherEffect,
    LauncherEvent, LauncherPhase, LauncherState, QuerySelection, TOGGLE_ACTION, app_row_key,
    evaluate, fuzzy_score, handle_bus_message, handle_overlay_key, parse_info_plist_xml,
    plan_or_send_app_launch, rank_apps, render_launcher, render_launcher_interactive,
    scan_app_dirs, scan_app_dirs_cached,
};
use gary_types::{Hotkey, Rgba};
use gary_ui::{OverlayKey, ThemeTokens};
use garyd_core::{BusMessage, BusRequest};
use rune::{Cx, El, ElementInfo, Env, Runtime};
use tear_pbt::{gens, prop_assert, property};

fn make_app(name: &str) -> AppEntry {
    make_app_with_bundle(name, None)
}

fn make_app_with_bundle(name: &str, bundle_id: Option<&str>) -> AppEntry {
    let path = PathBuf::from(format!("/Applications/{name}.app"));
    AppEntry::new(
        name.to_owned(),
        path,
        bundle_id.map(str::to_owned),
        Vec::new(),
    )
}

#[expect(clippy::expect_used, reason = "integration test temp directory helper")]
fn unique_temp_dir(label: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "gary-launcher-{label}-{}-{seq}",
        std::process::id(),
    ));
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("clean stale temp dir");
    }
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn synthetic_apps(count: usize) -> Vec<AppEntry> {
    let prefixes = [
        "Activity", "Audio", "Calendar", "Code", "Console", "Disk", "Finder", "Ghostty", "Google",
        "Mail", "Music", "Notes", "Preview", "Safari", "Slack", "System", "Terminal", "Visual",
        "Xcode", "Zoom",
    ];
    let suffixes = ["App", "Browser", "Editor", "Monitor", "Studio", "Utility"];
    let mut apps = Vec::with_capacity(count);
    for i in 0..count {
        let p = prefixes[i % prefixes.len()];
        let s = suffixes[(i / prefixes.len()) % suffixes.len()];
        let name = format!("{p} {s} {i:02}");
        apps.push(make_app_with_bundle(
            &name,
            Some(&format!("com.test.app{i}")),
        ));
    }
    apps
}

fn dark_theme() -> Theme {
    Theme::from_palette(&Palette::default())
}

fn light_theme() -> Theme {
    let mut colors = BTreeMap::new();
    for (name, rgba) in [
        ("background", Rgba::from_u8(0xf5, 0xf4, 0xf0, 255)),
        ("foreground", Rgba::from_u8(0x1c, 0x1b, 0x19, 255)),
        ("accent", Rgba::from_u8(0x2b, 0x59, 0xc3, 255)),
        ("green", Rgba::from_u8(0x2e, 0x7d, 0x32, 255)),
        ("yellow", Rgba::from_u8(0xb2, 0x6a, 0x00, 255)),
        ("red", Rgba::from_u8(0xc6, 0x28, 0x28, 255)),
    ] {
        colors.insert(name.to_owned(), rgba);
    }
    Theme {
        colors,
        font: FontTheme::default(),
        spacing: SpacingTheme::default(),
        radius: RadiusTheme::default(),
        bar: BarTheme::default(),
    }
}

struct ViewState {
    launcher: LauncherState,
    tokens: ThemeTokens,
    on_activate: Option<ActivateRowFn>,
}

fn render_view(state: &ViewState, _cx: &mut Cx<ViewState>) -> El {
    render_launcher_interactive(&state.launcher, &state.tokens, state.on_activate.as_ref())
}

fn render_headless(
    launcher: LauncherState,
    theme: &Theme,
) -> (Vec<ElementInfo>, Vec<String>, ThemeTokens) {
    let tokens = ThemeTokens::from_theme(theme);
    let mut rt = Runtime::new(
        ViewState {
            launcher,
            tokens,
            on_activate: None,
        },
        render_view,
        (LAUNCHER_WIDTH + 40.0, 520.0),
        Env::new(tokens.is_dark, 2.0),
    );
    rt.transparent = true;
    let _ = rt.step_headless(0.0);
    rt.settle_all();
    let elements = rt.elements().to_vec();
    let warnings = rt
        .overflow_warnings()
        .into_iter()
        .map(|w| w.message)
        .collect();
    (elements, warnings, tokens)
}

fn find_by_key<'a>(elements: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    elements.iter().find(|e| e.key.as_deref() == Some(key))
}

fn find_by_text<'a>(elements: &'a [ElementInfo], content: &str) -> Option<&'a ElementInfo> {
    elements.iter().find(|e| e.text.as_deref() == Some(content))
}

fn assert_near(actual: Option<f32>, expected: f32, context: &str) {
    assert!(actual.is_some(), "{context}: element missing");
    if let Some(value) = actual {
        assert!(
            (value - expected).abs() < 0.05,
            "{context}: expected {expected}, got {value}"
        );
    }
}

#[test]
fn fuzzy_scorer_rewards_prefix_word_boundary_camel_case_and_consecutive() {
    assert_eq!(fuzzy_score("", "Safari"), Some(0));
    assert_eq!(fuzzy_score("xyz", "Safari"), None);

    let prefix = fuzzy_score("term", "Terminal").expect("prefix match");
    let non_prefix = fuzzy_score("term", "iTerm").expect("non-prefix match");
    assert!(
        prefix > non_prefix,
        "prefix {prefix} should beat {non_prefix}"
    );

    let word_boundary = fuzzy_score("gc", "Google Chrome").expect("word boundary");
    let scattered = fuzzy_score("gc", "Magic").expect("scattered");
    assert!(
        word_boundary > scattered,
        "word boundary {word_boundary} should beat {scattered}"
    );

    let camel = fuzzy_score("vs", "VisualStudio").expect("camelCase");
    let plain = fuzzy_score("vs", "Vessels").expect("plain");
    assert!(camel > plain, "camelCase {camel} should beat {plain}");

    let consec = fuzzy_score("abc", "abcdef").expect("consecutive");
    let gapped = fuzzy_score("abc", "axbxcx").expect("gapped");
    assert!(consec > gapped, "consecutive {consec} should beat {gapped}");
}

#[test]
fn frecency_exponential_half_life_and_deterministic_tie_breaking() {
    let mut store = FrecencyStore::new(1_000);
    store.record_launch("app.a", 10_000);
    assert!((store.score("app.a", 10_000) - 1.0).abs() < 1e-9);
    assert!((store.score("app.a", 11_000) - 0.5).abs() < 1e-9);
    assert!((store.score("app.a", 12_000) - 0.25).abs() < 1e-9);
    assert_eq!(store.score("app.missing", 10_000), 0.0);

    assert!((store.score("app.a", 9_000) - 1.0).abs() < 1e-9);
    assert!(store.check_invariants().is_ok());

    let apps = vec![make_app("Zeta"), make_app("Alpha"), make_app("Beta")];
    let mut frecency = FrecencyStore::new(DEFAULT_HALF_LIFE_SECS);
    frecency.record_launch(&apps[0].id, 1_000);

    let ranked = rank_apps("", &apps, &frecency, 1_000);
    let names: Vec<&str> = ranked.iter().map(|r| r.entry.name.as_str()).collect();
    assert_eq!(names, vec!["Zeta", "Alpha", "Beta"]);
}

#[test]
fn frecency_atomic_save_load_round_trip_and_malformed_rejection() {
    let dir = unique_temp_dir("frecency-io");
    let path = dir.join("nested").join("launcher-frecency.json");

    let mut store = FrecencyStore::new(3_600);
    store.record_launch("/Applications/Safari.app", 1_000);
    store.record_launch("/Applications/Safari.app", 4_600);
    store.record_launch("/Applications/Quote\"And\\Slash.app", 5_000);
    store.save_atomic(&path).expect("save atomic");

    let loaded = FrecencyStore::load(&path).expect("load round-trip");
    assert_eq!(loaded.half_life_secs(), 3_600);
    assert!((loaded.score("/Applications/Safari.app", 4_600) - 1.5).abs() < 1e-9);
    assert!((loaded.score("/Applications/Quote\"And\\Slash.app", 5_000) - 1.0).abs() < 1e-9);
    assert!(loaded.check_invariants().is_ok());

    store.record_launch("/Applications/Terminal.app", 6_000);
    store.save_atomic(&path).expect("overwrite atomic");
    let reloaded = FrecencyStore::load(&path).expect("reload");
    assert!((reloaded.score("/Applications/Terminal.app", 6_000) - 1.0).abs() < 1e-9);

    let leftover: Vec<_> = fs::read_dir(path.parent().expect("parent"))
        .expect("read_dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(leftover.is_empty(), "leftover tmp files: {leftover:?}");

    assert!(FrecencyStore::from_json("{not valid").is_err());
    assert!(
        FrecencyStore::from_json(r#"{"halfLifeSecs":0,"records":{}}"#).is_err(),
        "zero half-life must fail invariant check"
    );
    assert!(
        FrecencyStore::from_json(
            r#"{"halfLifeSecs":60,"records":{"a":{"launches":0,"lastUsedSecs":1,"weight":1.0}}}"#
        )
        .is_err(),
        "zero launches must fail invariant check"
    );
    assert!(
        FrecencyStore::from_json(
            r#"{"halfLifeSecs":60,"records":{"a":{"launches":1,"lastUsedSecs":1,"weight":-2.0}}}"#
        )
        .is_err(),
        "negative weight must fail invariant check"
    );
    assert!(
        FrecencyStore::from_json(r#"{"halfLifeSecs":60,"records":{},"extra":1}"#).is_err(),
        "unknown field must be rejected"
    );

    fs::remove_dir_all(&dir).expect("cleanup");
}

#[test]
fn calculator_arithmetic_and_unit_conversions() {
    for (expr, expected) in [
        ("2 + 3 * 4", Some("14")),
        ("(2 + 3) * 4", Some("20")),
        ("2 ^ 10", Some("1024")),
        ("-5 + 12", Some("7")),
        ("10 % 3", Some("1")),
        ("200 * 15%", Some("30")),
        ("0.1 + 0.2", Some("0.3")),
        ("8 / 2", Some("4")),
        ("1 / 0", None),
        ("10 % 0", None),
        ("42", None),
        ("Safari", None),
        ("2.54 cm to in", Some("1 in")),
        ("1 ft in in", Some("12 in")),
        ("1000 m to km", Some("1 km")),
        ("1 mi to m", Some("1609.344 m")),
        ("1 kg to g", Some("1000 g")),
        ("1 lb to oz", Some("16 oz")),
        ("100 c to f", Some("212 °F")),
        ("32 f to c", Some("0 °C")),
        ("0 c to k", Some("273.15 K")),
        ("-40 c to f", Some("-40 °F")),
        ("10 kg to cm", None),
    ] {
        assert_eq!(
            evaluate(expr).map(|r| r.value),
            expected.map(str::to_owned),
            "expr={expr:?}"
        );
    }
    assert_eq!(
        evaluate(&format!("{}1{}", "(".repeat(80), ")".repeat(80))),
        None
    );
}

#[test]
fn info_plist_xml_extracts_display_name_bundle_id_and_ignores_nested_dicts() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleIdentifier</key>
      <string>com.wrong.nested</string>
      <key>CFBundleDisplayName</key>
      <string>Wrong Nested</string>
    </dict>
  </array>
  <key>CFBundleDisplayName</key>
  <string>Foo &amp; Bar</string>
  <key>CFBundleName</key>
  <string>FallbackName</string>
  <key>CFBundleIdentifier</key>
  <string>com.example.foobar</string>
</dict>
</plist>"#;

    let meta = parse_info_plist_xml(xml);
    assert_eq!(meta.display_name.as_deref(), Some("Foo & Bar"));
    assert_eq!(meta.bundle_id.as_deref(), Some("com.example.foobar"));

    let fallback_xml = r#"<plist><dict>
  <key>CFBundleDisplayName</key><string>$(PRODUCT_NAME)</string>
  <key>CFBundleName</key><string>Resolved App</string>
  <key>CFBundleIdentifier</key><string>com.example.resolved</string>
</dict></plist>"#;
    let fallback_meta = parse_info_plist_xml(fallback_xml);
    assert_eq!(fallback_meta.display_name.as_deref(), Some("Resolved App"));
    assert_eq!(
        fallback_meta.bundle_id.as_deref(),
        Some("com.example.resolved")
    );
    assert!(!fallback_meta.is_background);

    let bg_xml = r#"<plist><dict>
  <key>CFBundleIdentifier</key><string>com.apple.dock</string>
  <key>LSUIElement</key><true/>
</dict></plist>"#;
    assert!(parse_info_plist_xml(bg_xml).is_background);
    let bg_str_xml = r#"<plist><dict>
  <key>LSBackgroundOnly</key><string>1</string>
</dict></plist>"#;
    assert!(parse_info_plist_xml(bg_str_xml).is_background);
}

#[test]
fn scan_app_dirs_reads_info_plist_filters_agents_and_preserves_stem_keywords() {
    let root = unique_temp_dir("scan-test");
    let direct_app = root.join("Direct/Finder.app");
    fs::create_dir_all(direct_app.join("Contents")).expect("create Finder.app");
    fs::write(
        direct_app.join("Contents/Info.plist"),
        r#"<plist><dict>
  <key>CFBundleIdentifier</key><string>com.apple.finder</string>
  <key>CFBundleDisplayName</key><string>Finder</string>
</dict></plist>"#,
    )
    .expect("write Finder Info.plist");

    let apps_dir = root.join("Apps");
    fs::create_dir_all(apps_dir.join("Visual Studio Code.app/Contents")).expect("create vscode");
    fs::write(
        apps_dir.join("Visual Studio Code.app/Contents/Info.plist"),
        r#"<plist><dict>
  <key>CFBundleIdentifier</key><string>com.microsoft.VSCode</string>
  <key>CFBundleName</key><string>Code</string>
</dict></plist>"#,
    )
    .expect("write vscode Info.plist");

    fs::create_dir_all(apps_dir.join("Agent.app/Contents")).expect("create Agent.app");
    fs::write(
        apps_dir.join("Agent.app/Contents/Info.plist"),
        r#"<plist><dict>
  <key>CFBundleIdentifier</key><string>com.example.agent</string>
  <key>LSUIElement</key><true/>
</dict></plist>"#,
    )
    .expect("write Agent Info.plist");

    fs::create_dir_all(apps_dir.join("Utilities/Terminal.app")).expect("create Terminal.app");
    fs::create_dir_all(apps_dir.join("Hidden.framework/Inner.app")).expect("create framework");
    fs::create_dir_all(apps_dir.join("Plug.bundle/Inner.app")).expect("create bundle");
    fs::create_dir_all(apps_dir.join("Svc.xpc/Inner.app")).expect("create xpc");
    fs::write(apps_dir.join("NotAnApp.txt"), b"hello").expect("write txt");
    fs::write(apps_dir.join("Fake.app"), b"not a directory").expect("write fake app file");

    let mut cache = CatalogCache::new();
    let roots = vec![apps_dir.clone(), apps_dir.clone(), direct_app.clone()];
    let apps = scan_app_dirs_cached(&roots, &mut cache);
    assert!(cache.contains_key(&apps_dir.join("Visual Studio Code.app")));
    assert!(cache.contains_key(&apps_dir.join("Agent.app")));
    assert!(cache.contains_key(&direct_app));

    let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["Code", "Finder", "Terminal"]);

    let vscode = apps.iter().find(|a| a.name == "Code").expect("vscode");
    assert_eq!(vscode.bundle_id.as_deref(), Some("com.microsoft.VSCode"));
    assert!(
        vscode
            .keywords_lower
            .contains(&"visual studio code".to_owned())
    );
    let empty_frec = FrecencyStore::default();
    assert_eq!(
        rank_apps("visual studio", &apps, &empty_frec, 1_000)
            .first()
            .map(|r| r.entry.name.as_str()),
        Some("Code")
    );
    assert_eq!(
        rank_apps("vscode", &apps, &empty_frec, 1_000)
            .first()
            .map(|r| r.entry.name.as_str()),
        Some("Code")
    );

    let terminal = apps
        .iter()
        .find(|a| a.name == "Terminal")
        .expect("terminal");
    assert!(terminal.keywords_lower.contains(&"utilities".to_owned()));
    assert!(terminal.bundle_id.is_none());

    fs::remove_dir_all(apps_dir.join("Utilities/Terminal.app")).expect("remove terminal");
    let rescanned = scan_app_dirs_cached(&roots, &mut cache);
    assert_eq!(rescanned.len(), 2);
    assert!(!cache.contains_key(&apps_dir.join("Utilities/Terminal.app")));
    assert_eq!(scan_app_dirs(&[direct_app]).len(), 1);
    fs::remove_dir_all(&root).expect("cleanup temp dir");
}

#[test]
fn state_machine_transitions_bus_routing_and_activate_dispatch() {
    let apps = vec![
        make_app_with_bundle("Safari", Some("com.apple.Safari")),
        make_app_with_bundle("Terminal", Some("com.apple.Terminal")),
        make_app("Xcode"),
    ];
    let mut state = LauncherState::new(apps);
    assert!(!state.is_open());

    let effects = state.step(LauncherEvent::Toggle, 100);
    assert_eq!(effects, vec![LauncherEffect::RescanCatalog]);
    assert!(state.is_open());
    assert!(state.check_invariants().is_ok());

    assert!(state.step(LauncherEvent::ArrowUp, 101).is_empty());
    assert!(matches!(
        state.phase(),
        LauncherPhase::Open { selected: 2, .. }
    ));
    assert_eq!(state.selected_row_key().as_deref(), Some("launcher.app.2"));

    assert!(state.step(LauncherEvent::ArrowDown, 102).is_empty());
    assert!(matches!(
        state.phase(),
        LauncherPhase::Open { selected: 0, .. }
    ));
    assert_eq!(state.selected_row_key().as_deref(), Some("launcher.app.0"));

    let effects = state.step(LauncherEvent::Activate, 103);
    assert_eq!(
        effects,
        vec![LauncherEffect::LaunchApp {
            target: PathBuf::from("/Applications/Safari.app"),
            bundle_id: Some("com.apple.Safari".to_owned()),
        }]
    );
    assert!(!state.is_open());
    assert!(state.frecency().score("/Applications/Safari.app", 103) >= 1.0);

    let effects = state.step(LauncherEvent::Open, 150);
    assert_eq!(effects, vec![LauncherEffect::RescanCatalog]);
    let effects = state.step(LauncherEvent::ActivateIndex(1), 151);
    assert_eq!(
        effects,
        vec![LauncherEffect::LaunchApp {
            target: PathBuf::from("/Applications/Terminal.app"),
            bundle_id: Some("com.apple.Terminal".to_owned()),
        }]
    );
    assert!(!state.is_open());

    assert_eq!(
        state.step(LauncherEvent::Open, 200),
        vec![LauncherEffect::RescanCatalog]
    );
    assert!(
        state
            .step(LauncherEvent::QueryChanged("6 * 7".to_owned()), 201)
            .is_empty()
    );
    assert_eq!(state.selected_row_key().as_deref(), Some(CALC_ROW_KEY));
    let effects = state.step(LauncherEvent::Activate, 202);
    assert_eq!(
        effects,
        vec![LauncherEffect::CopyText {
            text: "42".to_owned(),
        }]
    );
    assert!(!state.is_open());

    let mut tokens = ThemeTokens::from_theme(&dark_theme());
    let hk = Hotkey::parse("cmd+space").expect("hotkey");
    let fx = handle_bus_message(
        &mut state,
        &mut tokens,
        BusMessage::Hotkey {
            id: TOGGLE_ACTION.to_owned(),
            hotkey: hk,
        },
        300,
    );
    assert_eq!(fx, vec![LauncherEffect::RescanCatalog]);
    assert!(state.is_open());

    let fx = handle_bus_message(
        &mut state,
        &mut tokens,
        BusMessage::Action {
            action: TOGGLE_ACTION.to_owned(),
        },
        301,
    );
    assert!(fx.is_empty());
    assert!(!state.is_open());

    assert!(
        handle_bus_message(
            &mut state,
            &mut tokens,
            BusMessage::Theme {
                theme: light_theme(),
                preview: true,
            },
            302,
        )
        .is_empty()
    );
    assert!(!tokens.is_dark);

    let safari_path = PathBuf::from("/Applications/Safari.app");
    let mut sent = Vec::new();
    let res = plan_or_send_app_launch(&safari_path, Some("com.apple.Safari"), |req| {
        sent.push(req.clone());
        true
    });
    assert_eq!(
        res,
        LaunchDispatch::BusActivated {
            bundle_id: "com.apple.Safari".to_owned(),
        }
    );
    assert_eq!(
        sent,
        vec![BusRequest::ActivateApp {
            bundle_id: "com.apple.Safari".to_owned(),
        }]
    );

    let fallback_disconnected =
        plan_or_send_app_launch(&safari_path, Some("com.apple.Safari"), |_| false);
    assert_eq!(
        fallback_disconnected,
        LaunchDispatch::OpenFallback {
            target: safari_path.clone(),
        }
    );

    let fallback_no_bundle = plan_or_send_app_launch(&safari_path, None, |_| {
        panic!("must not call bus sender without bundle_id")
    });
    assert_eq!(
        fallback_no_bundle,
        LaunchDispatch::OpenFallback {
            target: safari_path,
        }
    );
}

fn assert_query(state: &LauncherState, expected: &str, sel: QuerySelection) {
    assert!(
        matches!(
            state.phase(),
            LauncherPhase::Open { query, selection, .. }
                if query == expected && *selection == sel
        ),
        "expected query={expected:?} selection={sel:?}, got {:?}",
        state.phase()
    );
}

#[test]
fn escape_clears_query_first_then_closes_and_editing_keys_work() {
    let apps = vec![make_app_with_bundle("Safari", Some("com.apple.Safari"))];
    let mut state = LauncherState::new(apps);
    drop(state.step(LauncherEvent::Open, 1_000));

    assert!(
        handle_overlay_key(
            &mut state,
            OverlayKey::Text("hello world".to_owned()),
            1_001
        )
        .is_empty()
    );
    assert_query(&state, "hello world", QuerySelection::Caret(11));

    assert!(handle_overlay_key(&mut state, OverlayKey::BackspaceWord, 1_002).is_empty());
    assert_query(&state, "hello ", QuerySelection::Caret(6));

    assert!(handle_overlay_key(&mut state, OverlayKey::Home, 1_003).is_empty());
    assert!(handle_overlay_key(&mut state, OverlayKey::Right, 1_004).is_empty());
    assert!(handle_overlay_key(&mut state, OverlayKey::Delete, 1_005).is_empty());
    assert_query(&state, "hllo ", QuerySelection::Caret(1));

    assert!(handle_overlay_key(&mut state, OverlayKey::Char('e'), 1_006).is_empty());
    assert_query(&state, "hello ", QuerySelection::Caret(2));

    assert!(handle_overlay_key(&mut state, OverlayKey::BackspaceLine, 1_007).is_empty());
    assert_query(&state, "llo ", QuerySelection::Caret(0));

    assert!(handle_overlay_key(&mut state, OverlayKey::SelectAll, 1_008).is_empty());
    assert_query(&state, "llo ", QuerySelection::All);
    assert_eq!(
        handle_overlay_key(&mut state, OverlayKey::Copy, 1_009),
        vec![LauncherEffect::CopyText {
            text: "llo ".to_owned()
        }]
    );
    assert!(handle_overlay_key(&mut state, OverlayKey::Text("saf".to_owned()), 1_010).is_empty());
    assert_query(&state, "saf", QuerySelection::Caret(3));

    assert_eq!(
        handle_overlay_key(&mut state, OverlayKey::Copy, 1_011),
        vec![LauncherEffect::CopyText {
            text: "/Applications/Safari.app".to_owned()
        }]
    );
    assert!(state.is_open());

    assert!(handle_overlay_key(&mut state, OverlayKey::Escape, 1_012).is_empty());
    assert!(state.is_open());
    assert_query(&state, "", QuerySelection::Caret(0));

    assert!(handle_overlay_key(&mut state, OverlayKey::Escape, 1_013).is_empty());
    assert!(!state.is_open());

    drop(state.step(LauncherEvent::Open, 1_014));
    drop(handle_overlay_key(
        &mut state,
        OverlayKey::Text("2+3".to_owned()),
        1_015,
    ));
    assert_eq!(
        handle_overlay_key(&mut state, OverlayKey::Copy, 1_016),
        vec![LauncherEffect::CopyText {
            text: "5".to_owned()
        }]
    );
    assert!(state.is_open());
    assert_eq!(
        handle_overlay_key(&mut state, OverlayKey::Cut, 1_017),
        vec![LauncherEffect::CopyText {
            text: "2+3".to_owned()
        }]
    );
    assert_query(&state, "", QuerySelection::Caret(0));
    assert!(state.check_invariants().is_ok());
}

#[test]
fn fuzzy_score_handles_unicode_and_long_candidates() {
    assert!(fuzzy_score("caf", "Café").is_some());
    assert!(fuzzy_score("über", "ÜberApp").is_some());
    assert_eq!(fuzzy_score("xyz", "Café"), None);
    let long = format!("{}TargetApp", "a".repeat(150));
    assert!(fuzzy_score("target", &long).is_some());
    assert_eq!(fuzzy_score("zzz", &long), None);
}

#[test]
fn utf8_multibyte_cursor_editing_never_splits_char_boundaries() {
    let mut state = LauncherState::new(vec![make_app("Café")]);
    drop(state.step(LauncherEvent::Open, 1_000));
    drop(handle_overlay_key(
        &mut state,
        OverlayKey::Text("café 🚀".to_owned()),
        1_001,
    ));
    assert!(state.check_invariants().is_ok());
    drop(handle_overlay_key(&mut state, OverlayKey::Left, 1_002));
    drop(handle_overlay_key(&mut state, OverlayKey::Delete, 1_003));
    assert_query(&state, "café ", QuerySelection::Caret("café ".len()));
    assert!(state.check_invariants().is_ok());
    drop(handle_overlay_key(
        &mut state,
        OverlayKey::BackspaceWord,
        1_004,
    ));
    assert_query(&state, "", QuerySelection::Caret(0));
    drop(handle_overlay_key(
        &mut state,
        OverlayKey::Text("aé".to_owned()),
        1_005,
    ));
    drop(handle_overlay_key(&mut state, OverlayKey::Backspace, 1_006));
    assert_query(&state, "a", QuerySelection::Caret(1));
    assert!(state.check_invariants().is_ok());
}

#[test]
fn long_query_renders_without_overflow_and_keeps_caret_in_bounds() {
    let long_query = "application_search_query_".repeat(8);
    for selection in [
        QuerySelection::Caret(0),
        QuerySelection::Caret(long_query.len() / 2),
        QuerySelection::Caret(long_query.len()),
        QuerySelection::All,
    ] {
        let mut state = LauncherState::new(vec![make_app("Safari")]);
        drop(state.step(LauncherEvent::Open, 1_000));
        drop(state.step(
            LauncherEvent::QueryEdited {
                query: long_query.clone(),
                selection,
            },
            1_001,
        ));
        let (elements, warnings, _) = render_headless(state, &dark_theme());
        assert!(
            warnings.is_empty(),
            "unexpected overflow warnings for {selection:?}: {warnings:?}"
        );
        if let Some(caret) = find_by_key(&elements, "launcher.query.caret") {
            assert!(
                caret.rect[0] >= 0.0 && caret.rect[0] + caret.rect[2] <= LAUNCHER_WIDTH,
                "caret out of bounds for {selection:?}: {:?}",
                caret.rect
            );
        }
    }
}

#[tear_pbt::test]
fn random_launcher_event_sequences_always_preserve_invariants() {
    let query_pool = [
        "",
        "term",
        "2 + 2",
        "100 c to f",
        "1 / 0",
        "zzz_no_match",
        "café",
        "(5 + 5) * 3",
    ];
    let step_gen = gens::tuple((
        gens::u64_range(0..=11),
        gens::usize_range(0..=7),
        gens::u64_range(0..=1_000),
    ));

    property(gens::vec(step_gen, 1..=60), |_cx, steps| {
        let mut state = LauncherState::new(synthetic_apps(40));
        let mut now = 1_000_u64;

        for (op, q_idx, dt) in steps {
            now = now.saturating_add(dt);
            match op {
                0 => drop(state.step(LauncherEvent::Toggle, now)),
                1 => drop(state.step(LauncherEvent::Open, now)),
                2 => drop(state.step(LauncherEvent::Escape, now)),
                3 => drop(state.step(LauncherEvent::Dismiss, now)),
                4 => drop(state.step(
                    LauncherEvent::QueryChanged(query_pool[q_idx].to_owned()),
                    now,
                )),
                5 => drop(state.step(LauncherEvent::ArrowUp, now)),
                6 => drop(state.step(LauncherEvent::ArrowDown, now)),
                7 => drop(state.step(LauncherEvent::Activate, now)),
                8 => drop(state.step(LauncherEvent::ActivateIndex(q_idx), now)),
                9 => drop(handle_overlay_key(
                    &mut state,
                    OverlayKey::BackspaceWord,
                    now,
                )),
                10 => drop(handle_overlay_key(&mut state, OverlayKey::SelectAll, now)),
                _ => drop(state.step(
                    LauncherEvent::CatalogUpdated(synthetic_apps(q_idx * 5)),
                    now,
                )),
            }
            prop_assert!(state.check_invariants().is_ok());
        }
    })
    .check();
}

fn assert_launcher_layout(theme: &Theme, dark: bool) {
    let mut state = LauncherState::new(vec![
        make_app("Safari"),
        make_app("Terminal"),
        make_app("Xcode"),
    ]);
    drop(state.step(LauncherEvent::Open, 1_000));
    drop(state.step(LauncherEvent::QueryChanged("2 + 2".to_owned()), 1_001));

    let (elements, warnings, tokens) = render_headless(state, theme);
    assert_eq!(tokens.is_dark, dark);
    assert!(
        warnings.is_empty(),
        "expected zero overflow warnings (dark={dark}), got: {warnings:?}"
    );

    let search = find_by_key(&elements, "launcher.search");
    let search_icon = find_by_key(&elements, "launcher.search.icon");
    let scroll = find_by_key(&elements, "launcher.results.scroll");
    let calc_section = find_by_text(&elements, "Calculator");
    let calc_row = find_by_key(&elements, CALC_ROW_KEY);
    let calc_val = find_by_text(&elements, "4");

    assert_near(search.map(|e| e.rect[3]), 52.0, "search bar height");
    assert_near(search_icon.map(|e| e.rect[0]), 16.0, "search icon x");
    assert!(scroll.is_some(), "results must be inside scroll viewport");
    assert_near(
        calc_section.map(|e| e.rect[0]),
        16.0,
        "calc section label x",
    );
    assert_near(calc_row.map(|e| e.rect[3]), 30.0, "calc row height");
    assert_eq!(calc_val.and_then(|e| e.text_color), Some(tokens.fg));

    let mut app_state = LauncherState::new(vec![
        make_app("Safari"),
        make_app("Terminal"),
        make_app("Xcode"),
    ]);
    drop(app_state.step(LauncherEvent::Open, 1_000));
    let (elements, warnings, tokens) = render_headless(app_state, theme);
    assert!(
        warnings.is_empty(),
        "expected zero overflow warnings on app list (dark={dark}), got: {warnings:?}"
    );
    let apps_section = find_by_text(&elements, "Applications");
    let first_row = find_by_key(&elements, &app_row_key(0));
    let first_label = find_by_text(&elements, "Safari");
    let placeholder = find_by_key(&elements, "launcher.query.placeholder");

    assert!(
        placeholder.is_some(),
        "placeholder should render when query is empty"
    );
    assert_near(
        apps_section.map(|e| e.rect[0]),
        16.0,
        "apps section label x",
    );
    assert_near(first_row.map(|e| e.rect[3]), 30.0, "app row height");
    assert_near(first_label.map(|e| e.rect[0]), 42.0, "app row label x");
    assert_eq!(first_label.and_then(|e| e.text_color), Some(tokens.fg));
}

#[test]
fn headless_launcher_renders_cleanly_in_dark_and_light_themes() {
    assert_launcher_layout(&dark_theme(), true);
    assert_launcher_layout(&light_theme(), false);
}

#[test]
fn scrollable_results_cap_at_32_and_row_press_activates_clicked_index() {
    let apps = synthetic_apps(45);
    let mut state = LauncherState::new(apps);
    drop(state.step(LauncherEvent::Open, 1_000));

    let LauncherPhase::Open { results, .. } = state.phase() else {
        panic!("expected open phase");
    };
    assert_eq!(results.len(), DEFAULT_MAX_APP_RESULTS);
    assert_eq!(DEFAULT_MAX_APP_RESULTS, 32);

    let clicked = Arc::new(Mutex::new(Vec::new()));
    let clicked_cb = Arc::clone(&clicked);
    let on_activate: ActivateRowFn = Arc::new(move |idx| {
        clicked_cb.lock().expect("clicked lock").push(idx);
    });

    let tokens = ThemeTokens::from_theme(&dark_theme());
    let mut rt = Runtime::new(
        ViewState {
            launcher: state,
            tokens,
            on_activate: Some(on_activate),
        },
        render_view,
        (LAUNCHER_WIDTH + 40.0, 520.0),
        Env::new(tokens.is_dark, 2.0),
    );
    rt.transparent = true;
    let _ = rt.step_headless(0.0);
    rt.settle_all();

    let warnings = rt.overflow_warnings();
    assert!(
        warnings.is_empty(),
        "expected zero overflow warnings with 32 scrollable rows: {warnings:?}"
    );

    let row_key = app_row_key(2);
    let elems = rt.elements();
    let target = find_by_key(&elems, &row_key).expect("row 2 present");
    let cx = target.rect[0] + target.rect[2] * 0.5;
    let cy = target.rect[1] + target.rect[3] * 0.5;
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert_eq!(*clicked.lock().expect("clicked lock"), vec![2]);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "measuring p95 keystroke-to-rank+render latency against the Phase 2 < 2 ms gate"
)]
fn keystroke_to_rank_and_render_latency_is_under_2ms_p95() {
    let apps = synthetic_apps(100);
    let mut state = LauncherState::new(apps);
    drop(state.step(LauncherEvent::Open, 1_000));
    let tokens = ThemeTokens::from_theme(&dark_theme());

    let queries = [
        "t",
        "te",
        "ter",
        "term",
        "gc",
        "vis",
        "code",
        "12 * 34",
        "100 cm to in",
        "app 42",
        "xc",
        "saf",
    ];

    for q in &queries {
        drop(state.step(LauncherEvent::QueryChanged((*q).to_owned()), 1_000));
        let _tree = render_launcher(&state, &tokens);
    }

    let mut samples_us = Vec::with_capacity(120);
    for round in 0..10_u64 {
        for (i, q) in queries.iter().enumerate() {
            let start = std::time::Instant::now();
            let effects = state.step(
                LauncherEvent::QueryChanged((*q).to_owned()),
                2_000 + round * 100 + i as u64,
            );
            std::hint::black_box(effects);
            let tree = render_launcher(&state, &tokens);
            std::hint::black_box(tree);
            samples_us.push(start.elapsed().as_micros());
        }
    }

    samples_us.sort_unstable();
    let p95_idx = (samples_us.len() * 95) / 100;
    let p95_us = samples_us[p95_idx];
    assert!(
        p95_us < 2_000,
        "keystroke-to-rank+render p95 latency was {p95_us} us (budget: < 2000 us)"
    );
}
