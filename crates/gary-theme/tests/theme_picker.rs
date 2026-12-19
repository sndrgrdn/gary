#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gary_client::GaryClient;
use gary_config::Theme;
use gary_theme::{
    ExternalTargetPaths, PICKER_WIDTH, TOGGLE_ACTION, ThemePickerEffect, ThemePickerEvent,
    ThemePickerState, apply_target_writes, builtin_palettes, dispatch_effects, load_catalog,
    macos_dark_mode, render_ghostty_theme, render_neovim_lua, render_target_writes,
    render_theme_picker, write_file_atomic,
};
use gary_types::{Hotkey, HyperKeySpec, Rgba};
use gary_ui::ThemeTokens;
use garyd::{DaemonEffectsSink, start_daemon};
use garyd_core::{BusMessage, BusTopic, KeysConfig};
use rune::{Cx, El, ElementInfo, Env, Runtime};
use tear_pbt::prelude::*;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

#[allow(clippy::disallowed_methods)]
fn make_temp_dir(label: &str) -> PathBuf {
    let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "gary-theme-test-{}-{label}-{seq}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[derive(Default)]
struct RecordingSink {
    persisted: Mutex<Vec<Theme>>,
}

impl DaemonEffectsSink for RecordingSink {
    fn sync_hyperkey(&self, _spec: Option<HyperKeySpec>) -> Result<(), String> {
        Ok(())
    }
    fn sync_hotkeys(&self, _hotkeys: &BTreeSet<Hotkey>) -> Result<(), String> {
        Ok(())
    }
    fn activate_app(&self, _target: &str) {}
    fn persist_theme(&self, theme: &Theme) {
        if let Ok(mut guard) = self.persisted.lock() {
            guard.push(theme.clone());
        }
    }
}

#[test]
fn builtin_catalog_has_dark_and_light_presets() {
    let builtins = builtin_palettes();
    assert!(
        builtins.len() >= 6,
        "expected at least 6 built-in palettes, got {}",
        builtins.len()
    );
    assert!(builtins.iter().any(|p| p.is_dark));
    assert!(builtins.iter().any(|p| !p.is_dark));

    let ids: BTreeSet<&str> = builtins.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids.len(), builtins.len(), "built-in ids must be unique");
    assert!(ids.contains("tokyo-night"));
    assert!(ids.contains("catppuccin-mocha"));
    assert!(ids.contains("rose-pine"));
    assert!(ids.contains("nord"));
    assert!(ids.contains("gruvbox-dark"));
    assert!(ids.contains("paper-light"));
}

#[test]
fn load_catalog_merges_user_toml_deterministically_and_skips_invalid() {
    let dir = make_temp_dir("catalog");
    fs::write(
        dir.join("zebra-mist.toml"),
        "background = \"#f4f4f8\"\nforeground = \"#1d1e26\"\naccent = \"#3b6ea5\"\n",
    )
    .expect("write zebra");
    fs::write(
        dir.join("amber_dusk.toml"),
        "background = \"#1b1410\"\nforeground = \"#f5e6d3\"\naccent = \"#e08e45\"\n",
    )
    .expect("write amber");
    // Override existing built-in nord with a custom accent
    fs::write(
        dir.join("nord.toml"),
        "background = \"#2e3440\"\nforeground = \"#eceff4\"\naccent = \"#ff00aa\"\n",
    )
    .expect("write nord override");
    // Invalid TOML and non-TOML files must be skipped cleanly
    fs::write(dir.join("broken.toml"), "background = not-a-color\n").expect("write broken");
    fs::write(dir.join("README.txt"), "ignore me").expect("write txt");

    let catalog = load_catalog(Some(&dir));
    let builtin_len = builtin_palettes().len();
    assert_eq!(catalog.len(), builtin_len + 2);

    let nord = catalog
        .iter()
        .find(|p| p.id == "nord")
        .expect("nord present");
    assert_eq!(
        nord.palette.get("accent"),
        Some(Rgba::from_u8(0xff, 0x00, 0xaa, 0xff))
    );

    let added: Vec<(&str, &str, bool)> = catalog[builtin_len..]
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str(), p.is_dark))
        .collect();
    assert_eq!(
        added,
        vec![
            ("amber-dusk", "Amber Dusk", true),
            ("zebra-mist", "Zebra Mist", false),
        ]
    );

    drop(fs::remove_dir_all(&dir));
}

#[test]
fn external_target_renderers_and_atomic_write_are_deterministic() {
    let catalog = builtin_palettes();
    let dark = catalog
        .iter()
        .find(|p| p.id == "tokyo-night")
        .expect("tokyo-night");
    let light = catalog
        .iter()
        .find(|p| p.id == "paper-light")
        .expect("paper-light");

    assert!(macos_dark_mode(dark));
    assert!(!macos_dark_mode(light));

    let ghostty = render_ghostty_theme(dark);
    assert!(ghostty.contains("background = #1a1b26"));
    assert!(ghostty.contains("foreground = #c0caf5"));
    assert!(ghostty.contains("cursor-color = #7aa2f7"));
    assert_eq!(ghostty, render_ghostty_theme(dark));

    let nvim = render_neovim_lua(light);
    assert!(nvim.contains("vim.o.background = \"light\""));
    assert!(nvim.contains("bg = \"#f5f4f0\""));
    assert!(nvim.contains("id = \"paper-light\""));
    assert_eq!(nvim, render_neovim_lua(light));

    let dir = make_temp_dir("targets");
    let ghostty_path = dir.join("ghostty").join("gary-theme");
    let neovim_path = dir.join("nvim").join("gary-theme.lua");
    let paths = ExternalTargetPaths {
        ghostty: Some(ghostty_path.clone()),
        neovim: Some(neovim_path.clone()),
    };

    let writes = render_target_writes(dark, &paths);
    assert_eq!(writes.len(), 2);
    apply_target_writes(&writes).expect("apply writes");

    assert_eq!(
        fs::read_to_string(&ghostty_path).expect("read ghostty"),
        ghostty
    );
    assert_eq!(
        fs::read_to_string(&neovim_path).expect("read neovim"),
        render_neovim_lua(dark)
    );

    // Overwrite atomically and verify no leftover temp files remain
    write_file_atomic(&neovim_path, &nvim).expect("atomic replace");
    assert_eq!(
        fs::read_to_string(&neovim_path).expect("read replaced neovim"),
        nvim
    );
    let nvim_entries: Vec<String> = fs::read_dir(dir.join("nvim"))
        .expect("read nvim dir")
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    assert_eq!(nvim_entries, vec!["gary-theme.lua".to_owned()]);

    drop(fs::remove_dir_all(&dir));
}

#[test]
fn state_machine_transitions_preview_confirm_and_cancel() {
    let catalog = builtin_palettes();
    let mut state = ThemePickerState::new("tokyo-night");
    assert!(state.check_invariants(&catalog).is_ok());

    // Arrows while hidden do nothing
    assert!(state.step(ThemePickerEvent::ArrowDown, &catalog).is_empty());

    // Open selects active_id without previewing yet
    assert!(state.step(ThemePickerEvent::Open, &catalog).is_empty());
    assert_eq!(
        state,
        ThemePickerState::Open {
            active_id: "tokyo-night".to_owned(),
            selected: 0,
            previewing: false,
        }
    );

    // Cancel before any preview does not emit SendRevert
    assert!(state.step(ThemePickerEvent::Cancel, &catalog).is_empty());
    assert_eq!(
        state,
        ThemePickerState::Hidden {
            active_id: "tokyo-night".to_owned(),
        }
    );

    // Open, arrow down -> SendPreview; cancel -> SendRevert and preserves active_id
    assert!(state.step(ThemePickerEvent::Toggle, &catalog).is_empty());
    let fx_down = state.step(ThemePickerEvent::ArrowDown, &catalog);
    assert_eq!(
        fx_down,
        vec![ThemePickerEffect::SendPreview(catalog[1].to_theme())]
    );
    let fx_cancel = state.step(ThemePickerEvent::Cancel, &catalog);
    assert_eq!(fx_cancel, vec![ThemePickerEffect::SendRevert]);
    assert_eq!(state.active_id(), "tokyo-night");

    // Open, arrow up wraps to last entry, confirm emits SendCommit + SyncExternalTargets
    assert!(state.step(ThemePickerEvent::Open, &catalog).is_empty());
    let fx_up = state.step(ThemePickerEvent::ArrowUp, &catalog);
    let last = catalog.last().expect("non-empty catalog");
    assert_eq!(fx_up, vec![ThemePickerEffect::SendPreview(last.to_theme())]);

    let fx_confirm = state.step(ThemePickerEvent::Confirm, &catalog);
    assert_eq!(
        fx_confirm,
        vec![
            ThemePickerEffect::SendCommit(last.to_theme()),
            ThemePickerEffect::SyncExternalTargets(last.clone()),
        ]
    );
    assert_eq!(
        state,
        ThemePickerState::Hidden {
            active_id: last.id.clone(),
        }
    );
    assert!(state.check_invariants(&catalog).is_ok());
}

#[tear_pbt::test]
fn random_picker_sequences_preserve_invariants_and_revert_after_preview() {
    let catalog = builtin_palettes();
    let op_gen = gens::u64_range(0..=5);
    property(gens::vec(op_gen, 1..=60), |_cx, ops| {
        let mut state = ThemePickerState::new("tokyo-night");
        for op in ops {
            let was_previewing = matches!(
                state,
                ThemePickerState::Open {
                    previewing: true,
                    ..
                }
            );
            let active_before = state.active_id().to_owned();
            let event = match op {
                0 => ThemePickerEvent::Open,
                1 => ThemePickerEvent::Toggle,
                2 => ThemePickerEvent::ArrowDown,
                3 => ThemePickerEvent::ArrowUp,
                4 => ThemePickerEvent::Confirm,
                _ => ThemePickerEvent::Cancel,
            };
            let is_cancel = matches!(event, ThemePickerEvent::Cancel);
            let effects = state.step(event, &catalog);
            prop_assert!(state.check_invariants(&catalog).is_ok());
            if is_cancel {
                if was_previewing {
                    prop_assert_eq!(effects, vec![ThemePickerEffect::SendRevert]);
                } else {
                    prop_assert!(effects.is_empty());
                }
                prop_assert_eq!(state.active_id(), active_before.as_str());
            }
        }
    })
    .run()
    .expect("picker state machine invariants must hold across random event sequences");
}

type ViewBuilder = Box<dyn Fn(&mut Cx<ViewState>) -> El>;

struct ViewState {
    build: ViewBuilder,
}

fn render_view(state: &ViewState, cx: &mut Cx<ViewState>) -> El {
    (state.build)(cx)
}

fn render_headless(
    logical_size: (f32, f32),
    dark: bool,
    build: impl Fn(&mut Cx<ViewState>) -> El + 'static,
) -> (Vec<ElementInfo>, Vec<String>) {
    let mut rt = Runtime::new(
        ViewState {
            build: Box::new(build),
        },
        render_view,
        logical_size,
        Env::new(dark, 2.0),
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
    (elements, warnings)
}

#[test]
fn headless_rune_layout_renders_dark_and_light_with_zero_overflow() {
    let catalog = builtin_palettes();
    for (palette_id, expected_dark) in [("tokyo-night", true), ("paper-light", false)] {
        let palette = catalog
            .iter()
            .find(|p| p.id == palette_id)
            .expect("palette exists")
            .clone();
        let tokens = ThemeTokens::from_theme(&palette.to_theme());
        assert_eq!(tokens.is_dark, expected_dark);

        let state = ThemePickerState::Open {
            active_id: palette.id.clone(),
            selected: 1,
            previewing: true,
        };
        let cat_clone = catalog.clone();
        let (elements, warnings) =
            render_headless((PICKER_WIDTH + 20.0, 420.0), expected_dark, move |_| {
                render_theme_picker(&state, &cat_clone, &tokens)
            });

        assert!(
            warnings.is_empty(),
            "expected zero overflow warnings for {palette_id}, got: {warnings:?}"
        );
        assert!(elements.iter().any(|e| e.text.as_deref() == Some("Theme")));
        assert!(
            elements
                .iter()
                .any(|e| e.text.as_deref() == Some("Tokyo Night"))
        );
        assert!(
            elements
                .iter()
                .any(|e| e.text.as_deref() == Some("Paper Light"))
        );
        assert!(elements.iter().any(|e| e.text.as_deref() == Some("Dark")));
        assert!(elements.iter().any(|e| e.text.as_deref() == Some("Light")));
        assert!(elements.iter().any(|e| e.text.as_deref() == Some("✓")));
        assert!(
            elements
                .iter()
                .any(|e| e.text.as_deref() == Some("Preview"))
        );
        assert!(elements.iter().any(|e| e.text.as_deref() == Some("Apply")));
        assert!(elements.iter().any(|e| e.text.as_deref() == Some("Revert")));
    }

    // Empty catalog renders empty_state without overflow
    let tokens = ThemeTokens::from_theme(&catalog[0].to_theme());
    let empty_open = ThemePickerState::Open {
        active_id: String::new(),
        selected: 0,
        previewing: false,
    };
    let (elements, warnings) = render_headless((PICKER_WIDTH + 20.0, 240.0), true, move |_| {
        render_theme_picker(&empty_open, &[], &tokens)
    });
    assert!(warnings.is_empty(), "empty catalog warnings: {warnings:?}");
    assert!(
        elements
            .iter()
            .any(|e| e.text.as_deref() == Some("No themes available"))
    );
}

fn assert_theme_colors_eq(actual: &Theme, expected: &Theme) {
    assert_eq!(actual.colors.len(), expected.colors.len());
    for (k, exp) in &expected.colors {
        let got = actual.colors.get(k).expect("expected color key present");
        assert_eq!(got.to_hex(), exp.to_hex(), "color mismatch for token {k}");
    }
}

fn expect_theme_msg(msg: Option<BusMessage>, expected: &Theme, expected_preview: bool) {
    assert!(
        matches!(msg, Some(BusMessage::Theme { .. })),
        "expected BusMessage::Theme, got {msg:?}"
    );
    if let Some(BusMessage::Theme { theme, preview }) = msg {
        assert_eq!(preview, expected_preview, "preview flag mismatch");
        assert_theme_colors_eq(&theme, expected);
    }
}

#[test]
fn end_to_end_garyd_preview_under_8ms_and_reverts_on_esc_and_disconnect() {
    let dir = make_temp_dir("e2e");
    let sock = dir.join("garyd.sock");
    let catalog = builtin_palettes();
    let initial_palette = &catalog[0];
    let committed = initial_palette.to_theme();

    let sink = Arc::new(RecordingSink::default());
    let handle = start_daemon(
        sock.clone(),
        committed.clone(),
        KeysConfig::default(),
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start in-process garyd");

    // Subscriber stand-in for gary-bar
    let mut bar = GaryClient::connect(&sock, "gary-bar").expect("connect bar");
    bar.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("bar timeout");
    bar.set_subscriptions(vec![BusTopic::Theme])
        .expect("bar sub");
    expect_theme_msg(
        bar.read_message().expect("initial theme replay"),
        &committed,
        false,
    );

    // gary-theme resident client
    let mut theme_client = GaryClient::connect(&sock, "gary-theme").expect("connect theme");
    theme_client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("theme timeout");
    theme_client
        .set_subscriptions(vec![BusTopic::Theme, BusTopic::Actions])
        .expect("theme sub");
    let _ = theme_client.read_message().expect("initial theme replay");

    let ghostty_path = dir.join("ghostty.conf");
    let neovim_path = dir.join("theme.lua");
    let target_paths = ExternalTargetPaths {
        ghostty: Some(ghostty_path.clone()),
        neovim: Some(neovim_path.clone()),
    };
    let mut picker = ThemePickerState::new(initial_palette.id.clone());

    // Trigger gary-theme:toggle via Actions bus
    bar.emit_action(TOGGLE_ACTION).expect("emit toggle");
    assert_eq!(
        theme_client.read_message().expect("read toggle action"),
        Some(BusMessage::Action {
            action: TOGGLE_ACTION.to_owned(),
        })
    );
    let open_fx = picker.step(ThemePickerEvent::Toggle, &catalog);
    assert!(open_fx.is_empty());

    // Measure ArrowDown preview round-trip across garyd (< 8 ms gate, zero disk writes)
    let preview_fx = picker.step(ThemePickerEvent::ArrowDown, &catalog);
    #[allow(clippy::disallowed_methods)]
    let t0 = Instant::now();
    dispatch_effects(&preview_fx, Some(&mut theme_client), &target_paths).expect("send preview");
    let bar_preview = bar.read_message().expect("bar receives preview");
    let preview_ms = t0.elapsed().as_secs_f64() * 1_000.0;
    expect_theme_msg(bar_preview, &catalog[1].to_theme(), true);
    assert!(
        preview_ms < 8.0,
        "preview broadcast round-trip exceeded 8 ms gate: {preview_ms:.3} ms"
    );
    assert!(!ghostty_path.exists(), "preview must not write to disk");
    assert!(!neovim_path.exists(), "preview must not write to disk");
    let _ = theme_client.read_message().expect("drain self preview");

    // Esc (Cancel) emits SendRevert -> bar receives committed theme
    let cancel_fx = picker.step(ThemePickerEvent::Cancel, &catalog);
    assert_eq!(cancel_fx, vec![ThemePickerEffect::SendRevert]);
    dispatch_effects(&cancel_fx, Some(&mut theme_client), &target_paths).expect("send revert");
    expect_theme_msg(
        bar.read_message().expect("bar receives esc revert"),
        &committed,
        false,
    );
    let _ = theme_client.read_message().expect("drain self revert");

    // Re-open, preview another theme, then simulate abrupt client crash/disconnect
    assert!(picker.step(ThemePickerEvent::Open, &catalog).is_empty());
    let preview_fx2 = picker.step(ThemePickerEvent::ArrowDown, &catalog);
    dispatch_effects(&preview_fx2, Some(&mut theme_client), &target_paths).expect("send preview 2");
    expect_theme_msg(
        bar.read_message().expect("bar receives preview 2"),
        &catalog[1].to_theme(),
        true,
    );
    drop(theme_client);
    expect_theme_msg(
        bar.read_message()
            .expect("bar receives auto-revert on crash"),
        &committed,
        false,
    );

    // Reconnect, select Paper Light, and Confirm -> commits theme + syncs external targets
    let mut theme_client2 = GaryClient::connect(&sock, "gary-theme").expect("reconnect theme");
    let light_idx = catalog
        .iter()
        .position(|p| p.id == "paper-light")
        .expect("paper-light index");
    let mut picker2 = ThemePickerState::Open {
        active_id: initial_palette.id.clone(),
        selected: light_idx,
        previewing: true,
    };
    let confirm_fx = picker2.step(ThemePickerEvent::Confirm, &catalog);
    dispatch_effects(&confirm_fx, Some(&mut theme_client2), &target_paths).expect("commit");
    expect_theme_msg(
        bar.read_message()
            .expect("bar receives committed light theme"),
        &catalog[light_idx].to_theme(),
        false,
    );
    assert!(ghostty_path.exists());
    assert!(neovim_path.exists());

    drop(theme_client2);
    drop(bar);
    handle.shutdown();
    assert_eq!(sink.persisted.lock().expect("sink lock").len(), 1);
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn overlay_key_and_bus_routing_preview_commit_and_revert() {
    use gary_theme::{handle_bus_message, handle_overlay_key};
    use gary_ui::OverlayKey;

    let catalog = builtin_palettes();
    let mut state = ThemePickerState::new(&catalog[0].id);
    let mut tokens = ThemeTokens::from_theme(&catalog[0].to_theme());

    // Action toggles picker open
    assert!(
        handle_bus_message(
            &mut state,
            &mut tokens,
            BusMessage::Action {
                action: TOGGLE_ACTION.to_owned(),
            },
            &catalog,
        )
        .is_empty()
    );
    assert!(matches!(state, ThemePickerState::Open { .. }));

    // ArrowDown emits immediate SendPreview
    let preview_fx = handle_overlay_key(&mut state, OverlayKey::Down, &catalog);
    assert_eq!(
        preview_fx,
        vec![ThemePickerEffect::SendPreview(catalog[1].to_theme())]
    );

    // Live BusMessage::Theme repaints picker tokens in sync with the bar
    let light = catalog
        .iter()
        .find(|p| p.id == "paper-light")
        .expect("paper-light builtin");
    assert!(
        handle_bus_message(
            &mut state,
            &mut tokens,
            BusMessage::Theme {
                theme: light.to_theme(),
                preview: true,
            },
            &catalog,
        )
        .is_empty()
    );
    assert!(!tokens.is_dark);

    // Escape emits SendRevert and hides picker
    let cancel_fx = handle_overlay_key(&mut state, OverlayKey::Escape, &catalog);
    assert_eq!(cancel_fx, vec![ThemePickerEffect::SendRevert]);
    assert!(matches!(state, ThemePickerState::Hidden { .. }));

    // Re-open, move down, and Enter commits + syncs external targets
    drop(state.step(ThemePickerEvent::Open, &catalog));
    drop(handle_overlay_key(&mut state, OverlayKey::Down, &catalog));
    let commit_fx = handle_overlay_key(&mut state, OverlayKey::Enter, &catalog);
    assert_eq!(
        commit_fx,
        vec![
            ThemePickerEffect::SendCommit(catalog[1].to_theme()),
            ThemePickerEffect::SyncExternalTargets(catalog[1].clone()),
        ]
    );
    assert!(matches!(state, ThemePickerState::Hidden { .. }));
}

#[test]
fn target_renderers_sanitize_comments_and_escape_lua_strings() {
    let mut malicious = builtin_palettes()
        .into_iter()
        .next()
        .expect("builtin palette");
    malicious.id = "bad\nid\r\t\"\\\0".to_owned();
    malicious.name = "Evil\ncommand = pwn\r\t\"quote\"\\end\x07".to_owned();

    let ghostty = render_ghostty_theme(&malicious);
    let ghostty_lines: Vec<&str> = ghostty.lines().collect();
    assert_eq!(
        ghostty_lines.first().copied(),
        Some("# Generated by gary-theme (Evilcommand = pwn\"quote\"\\end / badid\"\\)")
    );
    assert!(
        !ghostty_lines
            .iter()
            .skip(1)
            .any(|line| line.starts_with("command =")),
        "newline in name must not inject Ghostty directives: {ghostty}"
    );

    let neovim = render_neovim_lua(&malicious);
    let neovim_lines: Vec<&str> = neovim.lines().collect();
    assert_eq!(
        neovim_lines.first().copied(),
        Some("-- Generated by gary-theme (Evilcommand = pwn\"quote\"\\end)")
    );
    assert!(
        neovim.contains(r#"id = "bad\nid\r\t\"\\\000","#),
        "expected escaped Lua id string in:\n{neovim}"
    );
    assert!(
        neovim.contains(r#"name = "Evil\ncommand = pwn\r\t\"quote\"\\end\007","#),
        "expected escaped Lua name string in:\n{neovim}"
    );
    assert!(
        !neovim_lines
            .iter()
            .skip(1)
            .any(|line| line.starts_with("command =")),
        "newline in name must not break out of Lua comment or string: {neovim}"
    );
}

#[test]
fn confirm_with_shrunk_or_empty_catalog_after_preview_emits_send_revert() {
    let catalog = builtin_palettes();
    assert!(catalog.len() >= 2);

    // Shrunk catalog: selected index becomes out-of-bounds while previewing
    let mut state = ThemePickerState::new(&catalog[0].id);
    assert!(state.step(ThemePickerEvent::Open, &catalog).is_empty());
    let preview_fx = state.step(ThemePickerEvent::ArrowDown, &catalog);
    assert_eq!(
        preview_fx,
        vec![ThemePickerEffect::SendPreview(catalog[1].to_theme())]
    );

    let shrunk = &catalog[..1];
    let confirm_fx = state.step(ThemePickerEvent::Confirm, shrunk);
    assert_eq!(confirm_fx, vec![ThemePickerEffect::SendRevert]);
    assert_eq!(
        state,
        ThemePickerState::Hidden {
            active_id: catalog[0].id.clone(),
        }
    );

    // Empty catalog after previewing also emits SendRevert
    let mut state_empty = ThemePickerState::new(&catalog[0].id);
    assert!(
        state_empty
            .step(ThemePickerEvent::Open, &catalog)
            .is_empty()
    );
    assert_eq!(
        state_empty.step(ThemePickerEvent::ArrowDown, &catalog),
        vec![ThemePickerEffect::SendPreview(catalog[1].to_theme())]
    );
    let empty_confirm_fx = state_empty.step(ThemePickerEvent::Confirm, &[]);
    assert_eq!(empty_confirm_fx, vec![ThemePickerEffect::SendRevert]);
    assert_eq!(
        state_empty,
        ThemePickerState::Hidden {
            active_id: catalog[0].id.clone(),
        }
    );
}
