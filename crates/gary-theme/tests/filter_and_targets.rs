#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_theme::{
    ExternalTargetPaths, PICKER_WIDTH, TargetSyncWorker, ThemeBackgroundState, ThemePickerEffect,
    ThemePickerEvent, ThemePickerState, builtin_palettes, filter_catalog, handle_overlay_key,
    helium_theme_color, load_catalog_from_dirs, parse_chromium_theme_color, render_ghostty_theme,
    render_theme_picker, rex_theme_file_path, select_background_for_theme,
};
use gary_ui::{OverlayKey, ThemeTokens};
use rune::{Cx, El, Env, Runtime};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "gary-theme-polish-{}-{label}-{seq}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

type ViewBuilder = Box<dyn Fn(&mut Cx<ViewState>) -> El>;

struct ViewState {
    build: ViewBuilder,
}

fn render_view(state: &ViewState, cx: &mut Cx<ViewState>) -> El {
    (state.build)(cx)
}

#[test]
fn filter_catalog_ranks_prefix_substring_subsequence_and_mode() {
    let catalog = builtin_palettes();

    let all = filter_catalog(&catalog, "   ");
    assert_eq!(all.len(), catalog.len());

    let light: Vec<&str> = filter_catalog(&catalog, "light")
        .into_iter()
        .map(|(_, p)| p.id.as_str())
        .collect();
    assert!(light.contains(&"paper-light"));
    assert!(light.contains(&"catppuccin-latte"));
    assert!(!light.contains(&"tokyo-night"));

    let cat_dark: Vec<&str> = filter_catalog(&catalog, "cat dark")
        .into_iter()
        .map(|(_, p)| p.id.as_str())
        .collect();
    assert_eq!(cat_dark, vec!["catppuccin-mocha"]);

    let subseq: Vec<&str> = filter_catalog(&catalog, "tknt")
        .into_iter()
        .map(|(_, p)| p.id.as_str())
        .collect();
    assert!(subseq.contains(&"tokyo-night"));

    assert!(filter_catalog(&catalog, "zzzz-no-such-theme").is_empty());
}

#[test]
fn query_changed_previews_top_match_and_escape_clears_before_closing() {
    let catalog = builtin_palettes();
    let mut state = ThemePickerState::new("tokyo-night");
    assert!(state.step(ThemePickerEvent::Open, &catalog).is_empty());

    let fx = handle_overlay_key(&mut state, OverlayKey::Text("paper".to_owned()), &catalog);
    let paper = catalog.iter().find(|p| p.id == "paper-light").unwrap();
    assert_eq!(fx, vec![ThemePickerEffect::SendPreview(paper.to_theme())]);
    assert_eq!(state.query(), "paper");
    assert!(state.is_previewing());

    let empty_fx = handle_overlay_key(&mut state, OverlayKey::Text("zzz".to_owned()), &catalog);
    assert_eq!(empty_fx, vec![ThemePickerEffect::SendRevert]);
    assert!(!state.is_previewing());
    assert!(state.is_open());

    let cleared = handle_overlay_key(&mut state, OverlayKey::Escape, &catalog);
    assert!(cleared.is_empty());
    assert_eq!(state.query(), "");
    assert!(state.is_open());

    let closed = handle_overlay_key(&mut state, OverlayKey::Escape, &catalog);
    assert!(closed.is_empty());
    assert!(!state.is_open());
}

#[test]
fn headless_rune_layout_renders_filter_query_and_empty_match() {
    let catalog = builtin_palettes();
    let tokens = ThemeTokens::from_theme(&catalog[0].to_theme());

    let filtered_state = ThemePickerState::Previewing {
        active_id: "tokyo-night".to_owned(),
        query: "light".to_owned(),
        selected: 0,
    };
    let cat_clone = catalog.clone();
    let mut rt = Runtime::new(
        ViewState {
            build: Box::new(move |_| render_theme_picker(&filtered_state, &cat_clone, &tokens)),
        },
        render_view,
        (PICKER_WIDTH + 20.0, 480.0),
        Env::new(true, 2.0),
    );
    rt.transparent = true;
    let _ = rt.step_headless(0.0);
    rt.settle_all();
    assert!(rt.overflow_warnings().is_empty());
    let elems = rt.elements().to_vec();
    assert!(elems.iter().any(|e| e.text.as_deref() == Some("light")));
    assert!(elems.iter().any(|e| e.text.as_deref() == Some("2/7")));

    let no_match_state = ThemePickerState::Open {
        active_id: "tokyo-night".to_owned(),
        query: "zzz".to_owned(),
        selected: 0,
    };
    let mut rt2 = Runtime::new(
        ViewState {
            build: Box::new(move |_| render_theme_picker(&no_match_state, &catalog, &tokens)),
        },
        render_view,
        (PICKER_WIDTH + 20.0, 480.0),
        Env::new(true, 2.0),
    );
    rt2.transparent = true;
    let _ = rt2.step_headless(0.0);
    rt2.settle_all();
    assert!(rt2.overflow_warnings().is_empty());
    let elems2 = rt2.elements().to_vec();
    assert!(
        elems2
            .iter()
            .any(|e| e.text.as_deref() == Some("No matching themes"))
    );
}

#[test]
fn external_targets_stage_rex_16_color_palette_wallpaper_state_and_helium_color() {
    let root = temp_dir("ext-targets");
    let bundle = root.join("pristine").join("sample-v2");
    let bg_dir = bundle.join("backgrounds");
    fs::create_dir_all(&bg_dir).expect("bg dir");
    fs::write(
        bundle.join("colors.toml"),
        "mode = \"dark\"\nbackground = \"#101218\"\nforeground = \"#d8dee9\"\naccent = \"#88c0d0\"\nred = \"#bf616a\"\nbright_red = \"#d07079\"\n",
    )
    .expect("colors");
    fs::write(bundle.join("chromium.theme"), "16, 18, 24\n").expect("chromium.theme");
    fs::write(bg_dir.join("2-second.webp"), b"b").expect("bg2");
    fs::write(bg_dir.join("1-first.webp"), b"a").expect("bg1");
    fs::write(bg_dir.join("notes.txt"), b"skip").expect("txt");

    let catalog = load_catalog_from_dirs(&[root.join("pristine").as_path()]);
    let sample = catalog
        .iter()
        .find(|p| p.id == "sample-v2")
        .expect("sample");
    assert_eq!(sample.backgrounds.len(), 2);
    assert!(sample.backgrounds[0].ends_with("1-first.webp"));
    assert_eq!(sample.chromium_theme_color.as_deref(), Some("#101218"));
    assert_eq!(helium_theme_color(sample), "#101218");
    assert_eq!(
        parse_chromium_theme_color("255, 0, 16"),
        Some("#ff0010".to_owned())
    );
    assert_eq!(parse_chromium_theme_color("300, 0, 0"), None);

    let ghostty = render_ghostty_theme(sample);
    assert!(ghostty.contains("palette = 1=#bf616a"));
    assert!(ghostty.contains("palette = 9=#d07079"));
    assert!(ghostty.contains("palette = 15="));

    let rex_dir = root.join("rex");
    assert_eq!(
        rex_theme_file_path(&rex_dir, sample),
        rex_dir.join("Omarchy Sample V2")
    );

    let mut bg_state = ThemeBackgroundState::default();
    let first = select_background_for_theme(&mut bg_state, sample).expect("first bg");
    assert!(first.ends_with("1-first.webp"));
    let second = select_background_for_theme(&mut bg_state, sample).expect("second bg");
    assert!(second.ends_with("2-second.webp"));
    let wrapped = select_background_for_theme(&mut bg_state, sample).expect("wrapped bg");
    assert!(wrapped.ends_with("1-first.webp"));

    let state_path = root.join("state.json");
    let worker = TargetSyncWorker::spawn(
        ExternalTargetPaths {
            rex_dir: Some(rex_dir.clone()),
            state_path: Some(state_path.clone()),
            ..ExternalTargetPaths::default()
        },
        false,
    )
    .expect("spawn worker");
    assert!(worker.submit(sample.clone()));
    drop(worker);

    assert!(rex_dir.join("Omarchy Sample V2").is_file());
    let persisted: ThemeBackgroundState =
        serde_json::from_str(&fs::read_to_string(&state_path).expect("state json"))
            .expect("parse state");
    assert_eq!(persisted.theme.as_deref(), Some("sample-v2"));
    assert_eq!(persisted.backgrounds.get("sample-v2").copied(), Some(0));

    drop(fs::remove_dir_all(&root));
}
