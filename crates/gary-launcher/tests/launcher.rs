//! Unit, property (`tear-pbt`), headless Rune layout, and latency tests for `gary-launcher`.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use gary_config::{BarTheme, FontTheme, Palette, RadiusTheme, SpacingTheme, Theme};
use gary_launcher::{
    AppEntry, DEFAULT_HALF_LIFE_SECS, FrecencyStore, LAUNCHER_WIDTH, LauncherEffect, LauncherEvent,
    LauncherPhase, LauncherState, TOGGLE_ACTION, evaluate, fuzzy_score, handle_bus_message,
    rank_apps, render_launcher, scan_app_dirs,
};
use gary_types::{Hotkey, Rgba};
use gary_ui::ThemeTokens;
use garyd_core::BusMessage;
use rune::{Cx, El, ElementInfo, Env, Runtime};
use tear_pbt::{gens, prop_assert, property};

fn make_app(name: &str) -> AppEntry {
    let path = PathBuf::from(format!("/Applications/{name}.app"));
    AppEntry {
        id: path.to_string_lossy().into_owned(),
        name: name.to_owned(),
        path,
        keywords: Vec::new(),
    }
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
        apps.push(make_app(&name));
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
}

fn render_view(state: &ViewState, _cx: &mut Cx<ViewState>) -> El {
    render_launcher(&state.launcher, &state.tokens)
}

fn render_headless(
    launcher: LauncherState,
    theme: &Theme,
) -> (Vec<ElementInfo>, Vec<String>, ThemeTokens) {
    let tokens = ThemeTokens::from_theme(theme);
    let mut rt = Runtime::new(
        ViewState { launcher, tokens },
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

    // Out-of-order earlier timestamp does not panic or produce negative decay.
    assert!((store.score("app.a", 9_000) - 1.0).abs() < 1e-9);
    assert!(store.check_invariants().is_ok());

    let apps = vec![make_app("Zeta"), make_app("Alpha"), make_app("Beta")];
    let mut frecency = FrecencyStore::new(DEFAULT_HALF_LIFE_SECS);
    frecency.record_launch(&apps[0].id, 1_000);

    // Empty query ranks by frecency descending, then lexicographical name ascending.
    let ranked = rank_apps("", &apps, &frecency, 1_000);
    let names: Vec<&str> = ranked.iter().map(|r| r.entry.name.as_str()).collect();
    assert_eq!(names, vec!["Zeta", "Alpha", "Beta"]);
}

#[test]
fn calculator_arithmetic_and_unit_conversions() {
    assert_eq!(
        evaluate("2 + 3 * 4").map(|r| r.value),
        Some("14".to_owned())
    );
    assert_eq!(
        evaluate("(2 + 3) * 4").map(|r| r.value),
        Some("20".to_owned())
    );
    assert_eq!(evaluate("2 ^ 10").map(|r| r.value), Some("1024".to_owned()));
    assert_eq!(evaluate("-5 + 12").map(|r| r.value), Some("7".to_owned()));
    assert_eq!(evaluate("10 % 3").map(|r| r.value), Some("1".to_owned()));
    assert_eq!(
        evaluate("200 * 15%").map(|r| r.value),
        Some("30".to_owned())
    );
    assert_eq!(
        evaluate("0.1 + 0.2").map(|r| r.value),
        Some("0.3".to_owned())
    );
    assert_eq!(evaluate("8 / 2").map(|r| r.value), Some("4".to_owned()));

    // Division and modulo by zero return None without panicking.
    assert_eq!(evaluate("1 / 0"), None);
    assert_eq!(evaluate("10 % 0"), None);
    assert_eq!(evaluate("42"), None);
    assert_eq!(evaluate("Safari"), None);
    assert_eq!(
        evaluate(&format!("{}1{}", "(".repeat(80), ")".repeat(80))),
        None
    );

    // Length, mass, and temperature conversions.
    assert_eq!(
        evaluate("2.54 cm to in").map(|r| r.value),
        Some("1 in".to_owned())
    );
    assert_eq!(
        evaluate("1 ft in in").map(|r| r.value),
        Some("12 in".to_owned())
    );
    assert_eq!(
        evaluate("1000 m to km").map(|r| r.value),
        Some("1 km".to_owned())
    );
    assert_eq!(
        evaluate("1 mi to m").map(|r| r.value),
        Some("1609.344 m".to_owned())
    );
    assert_eq!(
        evaluate("1 kg to g").map(|r| r.value),
        Some("1000 g".to_owned())
    );
    assert_eq!(
        evaluate("1 lb to oz").map(|r| r.value),
        Some("16 oz".to_owned())
    );
    assert_eq!(
        evaluate("100 c to f").map(|r| r.value),
        Some("212 °F".to_owned())
    );
    assert_eq!(
        evaluate("32 f to c").map(|r| r.value),
        Some("0 °C".to_owned())
    );
    assert_eq!(
        evaluate("0 c to k").map(|r| r.value),
        Some("273.15 K".to_owned())
    );
    assert_eq!(
        evaluate("-40 c to f").map(|r| r.value),
        Some("-40 °F".to_owned())
    );
    // Cross-category conversion rejected cleanly.
    assert_eq!(evaluate("10 kg to cm"), None);
}

#[test]
fn scan_app_dirs_finds_bundles_deterministically_in_temp_dir() {
    let root = std::env::temp_dir().join(format!("gary-launcher-scan-test-{}", std::process::id()));
    if root.exists() {
        fs::remove_dir_all(&root).expect("clean stale temp dir");
    }
    fs::create_dir_all(root.join("Safari.app")).expect("create Safari.app");
    fs::create_dir_all(root.join("Alpha.app")).expect("create Alpha.app");
    fs::create_dir_all(root.join("Utilities/Terminal.app")).expect("create Utilities/Terminal.app");
    fs::write(root.join("NotAnApp.txt"), b"hello").expect("write txt");
    fs::write(root.join("Fake.app"), b"not a directory").expect("write fake app file");

    let apps = scan_app_dirs(&[root.clone(), root.clone()]);
    fs::remove_dir_all(&root).expect("cleanup temp dir");

    let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["Alpha", "Safari", "Terminal"]);
    let terminal = apps
        .iter()
        .find(|a| a.name == "Terminal")
        .expect("terminal");
    assert!(terminal.keywords.contains(&"utilities".to_owned()));
}

#[test]
fn state_machine_transitions_and_bus_routing() {
    let apps = vec![make_app("Safari"), make_app("Terminal"), make_app("Xcode")];
    let mut state = LauncherState::new(apps);
    assert!(!state.is_open());

    // Open immediately.
    let effects = state.step(LauncherEvent::Toggle, 100);
    assert_eq!(effects, vec![LauncherEffect::ShowWindow]);
    assert!(state.is_open());
    assert!(state.check_invariants().is_ok());

    // ArrowUp from 0 wraps to last item (index 2).
    assert!(state.step(LauncherEvent::ArrowUp, 101).is_empty());
    assert!(matches!(
        state.phase(),
        LauncherPhase::Open { selected: 2, .. }
    ));

    // ArrowDown from last wraps to 0.
    assert!(state.step(LauncherEvent::ArrowDown, 102).is_empty());
    assert!(matches!(
        state.phase(),
        LauncherPhase::Open { selected: 0, .. }
    ));

    // Activate launches selected app, records frecency, and hides immediately.
    let effects = state.step(LauncherEvent::Activate, 103);
    assert_eq!(
        effects,
        vec![
            LauncherEffect::LaunchApp {
                target: PathBuf::from("/Applications/Safari.app"),
            },
            LauncherEffect::HideWindow,
        ]
    );
    assert!(!state.is_open());
    assert!(state.frecency().score("/Applications/Safari.app", 103) >= 1.0);

    // Calculator query + Activate copies result and hides.
    assert_eq!(
        state.step(LauncherEvent::Open, 200),
        vec![LauncherEffect::ShowWindow]
    );
    assert!(
        state
            .step(LauncherEvent::QueryChanged("6 * 7".to_owned()), 201)
            .is_empty()
    );
    let effects = state.step(LauncherEvent::Activate, 202);
    assert_eq!(
        effects,
        vec![
            LauncherEffect::CopyText {
                text: "42".to_owned(),
            },
            LauncherEffect::HideWindow,
        ]
    );
    assert!(!state.is_open());

    // Bus message routing for hotkey, action, and theme updates.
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
    assert_eq!(fx, vec![LauncherEffect::ShowWindow]);
    assert!(state.is_open());

    let fx = handle_bus_message(
        &mut state,
        &mut tokens,
        BusMessage::Action {
            action: TOGGLE_ACTION.to_owned(),
        },
        301,
    );
    assert_eq!(fx, vec![LauncherEffect::HideWindow]);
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
        "a",
        "(5 + 5) * 3",
    ];
    let step_gen = gens::tuple((
        gens::u64_range(0..=8),
        gens::usize_range(0..=7),
        gens::u64_range(0..=1_000),
    ));

    property(gens::vec(step_gen, 1..=60), |_cx, steps| {
        let mut state = LauncherState::new(synthetic_apps(20));
        let mut now = 1_000_u64;

        for (op, q_idx, dt) in steps {
            now = now.saturating_add(dt);
            let event = match op {
                0 => LauncherEvent::Toggle,
                1 => LauncherEvent::Open,
                2 => LauncherEvent::Escape,
                3 => LauncherEvent::Dismiss,
                4 => LauncherEvent::QueryChanged(query_pool[q_idx].to_owned()),
                5 => LauncherEvent::ArrowUp,
                6 => LauncherEvent::ArrowDown,
                7 => LauncherEvent::Activate,
                _ => LauncherEvent::CatalogUpdated(synthetic_apps(q_idx * 3)),
            };
            drop(state.step(event, now));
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
    assert_eq!(
        state.step(LauncherEvent::Open, 1_000),
        vec![LauncherEffect::ShowWindow]
    );
    assert!(
        state
            .step(LauncherEvent::QueryChanged("2 + 2".to_owned()), 1_001)
            .is_empty()
    );

    let (elements, warnings, tokens) = render_headless(state, theme);
    assert_eq!(tokens.is_dark, dark);
    assert!(
        warnings.is_empty(),
        "expected zero overflow warnings (dark={dark}), got: {warnings:?}"
    );

    let search = find_by_key(&elements, "launcher.search");
    let search_icon = find_by_key(&elements, "launcher.search.icon");
    let calc_section = find_by_text(&elements, "Calculator");
    let calc_row = find_by_key(&elements, "launcher.calc.row");
    let calc_val = find_by_text(&elements, "4");

    assert_near(search.map(|e| e.rect[3]), 52.0, "search bar height");
    assert_near(search_icon.map(|e| e.rect[0]), 16.0, "search icon x");
    assert_near(
        calc_section.map(|e| e.rect[0]),
        16.0,
        "calc section label x",
    );
    assert_near(calc_row.map(|e| e.rect[3]), 30.0, "calc row height");
    assert_eq!(calc_val.and_then(|e| e.text_color), Some(tokens.fg));

    // Also verify Applications section with empty query and placeholder text.
    let mut app_state = LauncherState::new(vec![
        make_app("Safari"),
        make_app("Terminal"),
        make_app("Xcode"),
    ]);
    assert_eq!(
        app_state.step(LauncherEvent::Open, 1_000),
        vec![LauncherEffect::ShowWindow]
    );
    let (elements, warnings, tokens) = render_headless(app_state, theme);
    assert!(
        warnings.is_empty(),
        "expected zero overflow warnings on app list (dark={dark}), got: {warnings:?}"
    );
    let apps_section = find_by_text(&elements, "Applications");
    let first_row = find_by_key(&elements, "launcher.app.0");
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
    assert_near(first_label.map(|e| e.rect[0]), 16.0, "app row label x");
    assert_eq!(first_label.and_then(|e| e.text_color), Some(tokens.fg));
}

#[test]
fn headless_launcher_renders_cleanly_in_dark_and_light_themes() {
    assert_launcher_layout(&dark_theme(), true);
    assert_launcher_layout(&light_theme(), false);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "measuring p95 keystroke-to-rank+render latency against the Phase 2 < 2 ms gate"
)]
fn keystroke_to_rank_and_render_latency_is_under_2ms_p95() {
    let apps = synthetic_apps(100);
    let mut state = LauncherState::new(apps);
    assert_eq!(
        state.step(LauncherEvent::Open, 1_000),
        vec![LauncherEffect::ShowWindow]
    );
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

    // Warm up allocator / caches.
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

#[test]
fn overlay_key_routing_edits_query_navigates_copies_and_dismisses() {
    use gary_launcher::{ResultItem, handle_overlay_key};
    use gary_ui::OverlayKey;

    let mut state = LauncherState::new(synthetic_apps(5));
    drop(state.step(LauncherEvent::Open, 1_000));

    for ch in "2+3".chars() {
        assert!(handle_overlay_key(&mut state, OverlayKey::Char(ch), 1_001).is_empty());
    }
    assert!(matches!(
        state.phase(),
        LauncherPhase::Open { query, results, .. }
            if query == "2+3" && matches!(results.first(), Some(ResultItem::Calc(c)) if c.value == "5")
    ));

    let copy_effects = handle_overlay_key(&mut state, OverlayKey::Copy, 1_002);
    assert_eq!(
        copy_effects,
        vec![
            LauncherEffect::CopyText {
                text: "5".to_owned(),
            },
            LauncherEffect::HideWindow,
        ]
    );
    assert!(!state.is_open());

    drop(state.step(LauncherEvent::Open, 1_003));
    assert!(handle_overlay_key(&mut state, OverlayKey::Char('s'), 1_004).is_empty());
    assert!(handle_overlay_key(&mut state, OverlayKey::Char('a'), 1_005).is_empty());
    assert!(handle_overlay_key(&mut state, OverlayKey::Backspace, 1_006).is_empty());
    assert!(matches!(
        state.phase(),
        LauncherPhase::Open { query, .. } if query == "s"
    ));

    assert!(handle_overlay_key(&mut state, OverlayKey::Down, 1_007).is_empty());
    assert!(handle_overlay_key(&mut state, OverlayKey::Up, 1_008).is_empty());

    let esc_effects = handle_overlay_key(&mut state, OverlayKey::Escape, 1_009);
    assert_eq!(esc_effects, vec![LauncherEffect::HideWindow]);
    assert!(!state.is_open());
}
