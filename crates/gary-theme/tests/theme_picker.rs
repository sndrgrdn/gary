#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use gary_client::{ClientSupervisor, GaryClient, SupervisorConfig, SupervisorEvent};
use gary_config::{Palette, Theme};
use gary_theme::{
    ExternalTargetPaths, PICKER_WIDTH, TOGGLE_ACTION, TargetSyncWorker, ThemePickerEffect,
    ThemePickerEvent, ThemePickerState, apply_target_writes, builtin_palettes, dispatch_effects,
    handle_bus_message, handle_overlay_key, load_catalog, load_catalog_from_dirs, macos_dark_mode,
    match_palette_id, render_ghostty_theme, render_neovim_lua, render_target_writes,
    render_theme_picker, render_theme_picker_interactive, row_key, send_theme_effect,
    write_file_atomic,
};
use gary_types::{Hotkey, HyperKeySpec, Rgba};
use gary_ui::{OverlayKey, ThemeTokens};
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
    assert!(builtins.len() >= 6);
    assert!(builtins.iter().any(|p| p.is_dark));
    assert!(builtins.iter().any(|p| !p.is_dark));

    let ids: BTreeSet<&str> = builtins.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids.len(), builtins.len());
    for id in [
        "tokyo-night",
        "catppuccin-mocha",
        "rose-pine",
        "nord",
        "gruvbox-dark",
        "paper-light",
    ] {
        assert!(ids.contains(id));
    }
}

#[test]
fn load_catalog_merges_flat_and_subdir_colors_with_user_precedence() {
    let pristine = make_temp_dir("pristine");
    let user = make_temp_dir("user");

    let kanagawa = pristine.join("kanagawa-dragon-v2");
    fs::create_dir_all(&kanagawa).expect("create kanagawa dir");
    fs::write(
        kanagawa.join("colors.toml"),
        "background = \"#181616\"\nforeground = \"#c5c9c5\"\naccent = \"#8ba4b0\"\n",
    )
    .expect("write kanagawa");

    let shared_subdir = pristine.join("amber_dusk");
    fs::create_dir_all(&shared_subdir).expect("create amber dir");
    fs::write(
        shared_subdir.join("colors.toml"),
        "background = \"#1b1410\"\nforeground = \"#f5e6d3\"\naccent = \"#112233\"\n",
    )
    .expect("write pristine amber");

    fs::write(
        user.join("zebra-mist.toml"),
        "background = \"#f4f4f8\"\nforeground = \"#1d1e26\"\naccent = \"#3b6ea5\"\n",
    )
    .expect("write zebra");
    fs::write(
        user.join("amber_dusk.toml"),
        "background = \"#1b1410\"\nforeground = \"#f5e6d3\"\naccent = \"#e08e45\"\n",
    )
    .expect("write user amber override");
    fs::write(
        user.join("nord.toml"),
        "background = \"#2e3440\"\nforeground = \"#eceff4\"\naccent = \"#ff00aa\"\n",
    )
    .expect("write nord override");
    fs::write(user.join("broken.toml"), "background = not-a-color\n").expect("write broken");
    fs::write(user.join("README.txt"), "ignore me").expect("write txt");
    let empty_subdir = user.join("no-colors");
    fs::create_dir_all(&empty_subdir).expect("create empty subdir");

    let catalog = load_catalog_from_dirs(&[&pristine, &user]);
    let builtin_len = builtin_palettes().len();
    assert_eq!(catalog.len(), builtin_len + 3);

    let nord = catalog.iter().find(|p| p.id == "nord").expect("nord");
    assert_eq!(
        nord.palette.get("accent"),
        Some(Rgba::from_u8(0xff, 0x00, 0xaa, 0xff))
    );
    let amber = catalog
        .iter()
        .find(|p| p.id == "amber-dusk")
        .expect("amber-dusk");
    assert_eq!(
        amber.palette.get("accent"),
        Some(Rgba::from_u8(0xe0, 0x8e, 0x45, 0xff))
    );

    let added: Vec<(&str, &str, bool)> = catalog[builtin_len..]
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str(), p.is_dark))
        .collect();
    assert_eq!(
        added,
        vec![
            ("amber-dusk", "Amber Dusk", true),
            ("kanagawa-dragon-v2", "Kanagawa Dragon V2", true),
            ("zebra-mist", "Zebra Mist", false),
        ]
    );

    let single = load_catalog(Some(&user));
    assert_eq!(single.len(), builtin_len + 2);

    drop(fs::remove_dir_all(&pristine));
    drop(fs::remove_dir_all(&user));
}

#[test]
fn match_palette_id_handles_exact_core_and_unknown_themes() {
    let catalog = builtin_palettes();
    let nord = catalog.iter().find(|p| p.id == "nord").expect("nord");
    assert_eq!(match_palette_id(&nord.to_theme(), &catalog), Some("nord"));

    let mut extended = nord.to_theme();
    extended
        .colors
        .insert("extra".to_owned(), Rgba::from_u8(0x12, 0x34, 0x56, 0xff));
    assert_eq!(match_palette_id(&extended, &catalog), Some("nord"));

    let custom = Theme::from_palette(&Palette::parse_toml("background = \"#010203\"\n").unwrap());
    assert_eq!(match_palette_id(&custom, &catalog), None);
}

#[test]
fn discover_defaults_only_enables_existing_parent_dirs() {
    let root = make_temp_dir("defaults");
    let home = root.join("home");
    let support = root.join("support");
    fs::create_dir_all(&home).expect("home");
    fs::create_dir_all(&support).expect("support");

    let empty = ExternalTargetPaths::discover_defaults(&home, &support);
    assert_eq!(empty.ghostty, None);
    assert_eq!(empty.neovim, None);

    fs::create_dir_all(home.join(".config").join("ghostty")).expect("ghostty dir");
    fs::create_dir_all(home.join(".config").join("nvim")).expect("nvim dir");
    let xdg = ExternalTargetPaths::discover_defaults(&home, &support);
    assert_eq!(xdg.ghostty, Some(home.join(".config/ghostty/themes/gary")));
    assert_eq!(
        xdg.neovim,
        Some(home.join(".config/nvim/lua/gary-theme.lua"))
    );

    let current = support.join("theme").join("current");
    fs::create_dir_all(&current).expect("support current dir");
    let managed = ExternalTargetPaths::discover_defaults(&home, &support);
    assert_eq!(managed.ghostty, Some(current.join("ghostty.conf")));
    assert_eq!(managed.neovim, Some(current.join("neovim.lua")));

    drop(fs::remove_dir_all(&root));
}

#[test]
fn external_target_renderers_and_background_worker_apply_latest_write() {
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
    assert_eq!(ghostty, render_ghostty_theme(dark));

    let nvim = render_neovim_lua(light);
    assert!(nvim.contains("vim.o.background = \"light\""));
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
    apply_target_writes(&writes).expect("apply writes");
    assert_eq!(fs::read_to_string(&ghostty_path).unwrap(), ghostty);

    write_file_atomic(&neovim_path, &nvim).expect("atomic replace");
    assert_eq!(fs::read_to_string(&neovim_path).unwrap(), nvim);

    let worker = TargetSyncWorker::spawn(paths, false).expect("spawn worker");
    assert!(worker.submit(dark.clone()));
    assert!(worker.submit(light.clone()));
    drop(worker);

    assert_eq!(
        fs::read_to_string(&ghostty_path).expect("worker ghostty"),
        render_ghostty_theme(light)
    );
    assert_eq!(
        fs::read_to_string(&neovim_path).expect("worker neovim"),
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
fn state_machine_explicit_states_revert_on_active_and_click_routing() {
    let catalog = builtin_palettes();
    let mut state = ThemePickerState::new("tokyo-night");
    assert!(state.check_invariants(&catalog).is_ok());
    assert!(state.step(ThemePickerEvent::ArrowDown, &catalog).is_empty());

    assert!(state.step(ThemePickerEvent::Open, &catalog).is_empty());
    assert_eq!(
        state,
        ThemePickerState::Open {
            active_id: "tokyo-night".to_owned(),
            selected: 0,
        }
    );

    assert!(state.step(ThemePickerEvent::Cancel, &catalog).is_empty());
    assert_eq!(state, ThemePickerState::new("tokyo-night"));

    assert!(state.step(ThemePickerEvent::Toggle, &catalog).is_empty());
    assert_eq!(
        state.step(ThemePickerEvent::ArrowDown, &catalog),
        vec![ThemePickerEffect::SendPreview(catalog[1].to_theme())]
    );
    assert_eq!(
        state,
        ThemePickerState::Previewing {
            active_id: "tokyo-night".to_owned(),
            selected: 1,
        }
    );
    assert_eq!(
        state.step(ThemePickerEvent::ArrowUp, &catalog),
        vec![ThemePickerEffect::SendRevert]
    );
    assert_eq!(
        state,
        ThemePickerState::Open {
            active_id: "tokyo-night".to_owned(),
            selected: 0,
        }
    );

    assert_eq!(
        state.step(ThemePickerEvent::Click(2), &catalog),
        vec![ThemePickerEffect::SendPreview(catalog[2].to_theme())]
    );
    assert_eq!(
        state,
        ThemePickerState::Previewing {
            active_id: "tokyo-night".to_owned(),
            selected: 2,
        }
    );
    assert_eq!(
        state.step(ThemePickerEvent::Click(2), &catalog),
        vec![
            ThemePickerEffect::SendCommit(catalog[2].to_theme()),
            ThemePickerEffect::SyncExternalTargets(catalog[2].clone()),
        ]
    );
    assert_eq!(state, ThemePickerState::new(catalog[2].id.clone()));

    assert!(state.step(ThemePickerEvent::Open, &catalog).is_empty());
    assert!(!state.step(ThemePickerEvent::ArrowDown, &catalog).is_empty());
    assert!(state.is_previewing());
    assert!(
        state
            .step(ThemePickerEvent::Disconnect, &catalog)
            .is_empty()
    );
    assert_eq!(state, ThemePickerState::new(catalog[2].id.clone()));
    assert!(state.check_invariants(&catalog).is_ok());
}

#[tear_pbt::test]
fn random_picker_sequences_preserve_invariants_and_revert_after_preview() {
    let catalog = builtin_palettes();
    let op_gen = gens::u64_range(0..=8);
    property(gens::vec(op_gen, 1..=80), |_cx, ops| {
        let mut state = ThemePickerState::new("tokyo-night");
        for op in ops {
            let was_previewing = state.is_previewing();
            let active_before = state.active_id().to_owned();
            let event = match op {
                0 => ThemePickerEvent::Open,
                1 => ThemePickerEvent::Toggle,
                2 => ThemePickerEvent::ArrowDown,
                3 => ThemePickerEvent::ArrowUp,
                4 => ThemePickerEvent::Confirm,
                5 => ThemePickerEvent::Cancel,
                6 => ThemePickerEvent::Click(1),
                7 => ThemePickerEvent::Committed(catalog[1].id.clone()),
                _ => ThemePickerEvent::Disconnect,
            };
            let is_cancel = matches!(event, ThemePickerEvent::Cancel);
            let is_disconnect = matches!(event, ThemePickerEvent::Disconnect);
            let effects = state.step(event, &catalog);
            prop_assert!(state.check_invariants(&catalog).is_ok());
            if is_cancel {
                if was_previewing {
                    prop_assert_eq!(effects, vec![ThemePickerEffect::SendRevert]);
                } else {
                    prop_assert!(effects.is_empty());
                }
                prop_assert_eq!(state.active_id(), active_before.as_str());
            } else if is_disconnect {
                prop_assert!(effects.is_empty());
                prop_assert!(!state.is_open());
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
fn headless_rune_layout_scrolls_many_themes_and_wires_press_handlers() {
    let base = builtin_palettes();
    for (palette_id, expected_dark) in [("tokyo-night", true), ("paper-light", false)] {
        let palette = base.iter().find(|p| p.id == palette_id).unwrap().clone();
        let tokens = ThemeTokens::from_theme(&palette.to_theme());
        let state = ThemePickerState::Previewing {
            active_id: palette.id.clone(),
            selected: if palette_id == "tokyo-night" { 1 } else { 0 },
        };
        let cat_clone = base.clone();
        let (elements, warnings) =
            render_headless((PICKER_WIDTH + 20.0, 480.0), expected_dark, move |_| {
                render_theme_picker(&state, &cat_clone, &tokens)
            });

        assert!(warnings.is_empty(), "{palette_id} warnings: {warnings:?}");
        assert!(elements.iter().any(|e| e.text.as_deref() == Some("Theme")));
        assert!(elements.iter().any(|e| e.text.as_deref() == Some("✓")));
        assert!(
            elements
                .iter()
                .any(|e| e.text.as_deref() == Some("Previewing"))
        );
    }

    let mut many = Vec::with_capacity(50);
    for i in 0..50 {
        let mut entry = base[i % base.len()].clone();
        entry.id = format!("theme-{i:02}");
        entry.name = format!("Theme {i:02}");
        many.push(entry);
    }
    let tokens = ThemeTokens::from_theme(&many[0].to_theme());
    let state = ThemePickerState::Open {
        active_id: many[0].id.clone(),
        selected: 25,
    };
    let clicked = Arc::new(Mutex::new(Vec::new()));
    let clicked_cb = Arc::clone(&clicked);
    let many_clone = many.clone();
    let mut rt = Runtime::new(
        ViewState {
            build: Box::new(move |_| {
                let cb_log = Arc::clone(&clicked_cb);
                render_theme_picker_interactive(&state, &many_clone, &tokens, move |idx| {
                    if let Ok(mut g) = cb_log.lock() {
                        g.push(idx);
                    }
                })
            }),
        },
        render_view,
        (PICKER_WIDTH + 20.0, 520.0),
        Env::new(true, 2.0),
    );
    rt.transparent = true;
    let _ = rt.step_headless(0.0);
    rt.settle_all();
    let warnings: Vec<String> = rt
        .overflow_warnings()
        .into_iter()
        .map(|w| w.message)
        .collect();
    let elements = rt.elements().to_vec();
    assert!(warnings.is_empty(), "50-theme warnings: {warnings:?}");
    let target_key = row_key("theme-25");
    assert!(
        elements
            .iter()
            .any(|e| e.key.as_deref() == Some(target_key.as_str())),
        "expected stable row key {target_key}"
    );
    let scroll_el = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("theme.list.scroll"))
        .expect("scroll viewport present");
    assert!(
        scroll_el.rect[3] <= 360.5,
        "scroll viewport must stay bounded, got {}",
        scroll_el.rect[3]
    );
    rt.click(&row_key("theme-02"));
    assert_eq!(*clicked.lock().unwrap(), vec![2]);

    let tokens = ThemeTokens::from_theme(&many[0].to_theme());
    let empty_open = ThemePickerState::Open {
        active_id: String::new(),
        selected: 0,
    };
    let (elements, warnings) = render_headless((PICKER_WIDTH + 20.0, 240.0), true, move |_| {
        render_theme_picker(&empty_open, &[], &tokens)
    });
    assert!(warnings.is_empty(), "empty warnings: {warnings:?}");
    assert!(
        elements
            .iter()
            .any(|e| e.text.as_deref() == Some("No themes available"))
    );
}

#[test]
fn bus_message_syncs_active_id_and_guards_preview_tokens() {
    let catalog = builtin_palettes();
    let mut state = ThemePickerState::new("tokyo-night");
    let mut tokens = ThemeTokens::from_theme(&catalog[0].to_theme());

    let light = catalog
        .iter()
        .find(|p| p.id == "paper-light")
        .expect("paper-light");
    assert!(
        handle_bus_message(
            &mut state,
            &mut tokens,
            BusMessage::Theme {
                theme: light.to_theme(),
                preview: false,
            },
            &catalog,
        )
        .is_empty()
    );
    assert_eq!(state.active_id(), "paper-light");
    assert!(!tokens.is_dark);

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
    let light_idx = catalog.iter().position(|p| p.id == "paper-light").unwrap();
    assert_eq!(
        state,
        ThemePickerState::Open {
            active_id: "paper-light".to_owned(),
            selected: light_idx,
        }
    );

    let preview_fx = handle_overlay_key(&mut state, OverlayKey::Down, &catalog);
    let next_idx = (light_idx + 1) % catalog.len();
    assert_eq!(
        preview_fx,
        vec![ThemePickerEffect::SendPreview(catalog[next_idx].to_theme())]
    );
    tokens = ThemeTokens::from_theme(&catalog[next_idx].to_theme());
    assert!(!tokens.is_dark);

    assert!(
        handle_bus_message(
            &mut state,
            &mut tokens,
            BusMessage::Theme {
                theme: catalog[0].to_theme(),
                preview: true,
            },
            &catalog,
        )
        .is_empty()
    );
    assert!(
        !tokens.is_dark,
        "preview echo must not clobber local preview tokens"
    );

    assert!(
        handle_bus_message(
            &mut state,
            &mut tokens,
            BusMessage::Theme {
                theme: catalog[next_idx].to_theme(),
                preview: false,
            },
            &catalog,
        )
        .is_empty()
    );
    assert_eq!(
        state,
        ThemePickerState::Open {
            active_id: catalog[next_idx].id.clone(),
            selected: next_idx,
        }
    );

    assert!(
        handle_bus_message(
            &mut state,
            &mut tokens,
            BusMessage::Error {
                message: "simulated error".to_owned(),
            },
            &catalog,
        )
        .is_empty()
    );
}

#[test]
fn unmatched_committed_theme_clears_active_id_and_allows_previewing_first_entry() {
    let catalog = builtin_palettes();
    let mut state = ThemePickerState::new(&catalog[0].id);
    let mut tokens = ThemeTokens::from_theme(&catalog[0].to_theme());
    let custom = Theme::from_palette(&Palette::parse_toml("background = \"#010203\"\n").unwrap());

    assert!(
        handle_bus_message(
            &mut state,
            &mut tokens,
            BusMessage::Theme {
                theme: custom,
                preview: false,
            },
            &catalog,
        )
        .is_empty()
    );
    assert_eq!(state.active_id(), "");
    assert!(state.check_invariants(&catalog).is_ok());

    assert!(state.step(ThemePickerEvent::Open, &catalog).is_empty());
    assert_eq!(
        state,
        ThemePickerState::Open {
            active_id: String::new(),
            selected: 0,
        }
    );
    let last_idx = catalog.len() - 1;
    assert_eq!(
        state.step(ThemePickerEvent::ArrowUp, &catalog),
        vec![ThemePickerEffect::SendPreview(catalog[last_idx].to_theme())]
    );
    assert!(state.check_invariants(&catalog).is_ok());
    assert_eq!(
        state.step(ThemePickerEvent::ArrowDown, &catalog),
        vec![ThemePickerEffect::SendPreview(catalog[0].to_theme())]
    );
    assert_eq!(
        state,
        ThemePickerState::Previewing {
            active_id: String::new(),
            selected: 0,
        }
    );
    assert!(state.check_invariants(&catalog).is_ok());
}

fn assert_theme_colors_eq(actual: &Theme, expected: &Theme) {
    assert_eq!(actual.colors.len(), expected.colors.len());
    for (k, exp) in &expected.colors {
        let got = actual.colors.get(k).expect("expected color key present");
        assert_eq!(got.to_hex(), exp.to_hex(), "color mismatch for token {k}");
    }
}

fn expect_theme_msg(msg: Option<BusMessage>, expected: &Theme, expected_preview: bool) {
    assert!(matches!(msg, Some(BusMessage::Theme { .. })));
    if let Some(BusMessage::Theme { theme, preview }) = msg {
        assert_eq!(preview, expected_preview);
        assert_theme_colors_eq(&theme, expected);
    }
}

#[allow(clippy::disallowed_methods)]
#[test]
fn supervisor_stays_alive_across_garyd_disconnect_and_reconnect() {
    let dir = make_temp_dir("supervisor");
    let sock = dir.join("garyd.sock");
    let catalog = builtin_palettes();
    let initial = catalog[0].to_theme();
    let sink = Arc::new(RecordingSink::default());

    let (ev_tx, ev_rx) = mpsc::channel::<SupervisorEvent>();
    let cfg = SupervisorConfig::new(sock.clone(), "gary-theme")
        .with_subscriptions(vec![BusTopic::Theme, BusTopic::Actions]);
    let mut supervisor = ClientSupervisor::connect_or_start(cfg, move |ev| {
        drop(ev_tx.send(ev));
    });
    assert!(!supervisor.is_connected());

    let handle1 = start_daemon(
        sock.clone(),
        initial.clone(),
        KeysConfig::default(),
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start garyd 1");

    let wait_until = |pred: &mut dyn FnMut(&SupervisorEvent) -> bool| -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(ev) = ev_rx.recv_timeout(Duration::from_millis(200))
                && pred(&ev)
            {
                return true;
            }
        }
        false
    };

    let mut saw_connected = false;
    let mut saw_initial_theme = false;
    assert!(wait_until(&mut |ev| {
        match ev {
            SupervisorEvent::Connected { .. } => saw_connected = true,
            SupervisorEvent::Message(BusMessage::Theme { preview: false, .. }) => {
                saw_initial_theme = true;
            }
            _ => {}
        }
        saw_connected && saw_initial_theme
    }));

    let sender = supervisor.sender();
    send_theme_effect(
        &ThemePickerEffect::SendPreview(catalog[1].to_theme()),
        &sender,
    )
    .expect("send preview");
    send_theme_effect(&ThemePickerEffect::SendRevert, &sender).expect("send revert");

    handle1.shutdown();
    assert!(wait_until(&mut |ev| matches!(
        ev,
        SupervisorEvent::Disconnected
    )));

    let handle2 = start_daemon(
        sock.clone(),
        catalog[2].to_theme(),
        KeysConfig::default(),
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start garyd 2");

    assert!(wait_until(&mut |ev| matches!(
        ev,
        SupervisorEvent::Connected { .. }
    )));
    send_theme_effect(
        &ThemePickerEffect::SendCommit(catalog[3].to_theme()),
        &sender,
    )
    .expect("commit after reconnect");
    assert!(wait_until(&mut |ev| match ev {
        SupervisorEvent::Message(BusMessage::Theme {
            theme,
            preview: false,
        }) => match_palette_id(theme, &catalog) == Some(catalog[3].id.as_str()),
        _ => false,
    }));

    supervisor.stop();
    handle2.shutdown();
    assert!(
        sink.persisted
            .lock()
            .unwrap()
            .iter()
            .any(|t| match_palette_id(t, &catalog) == Some(catalog[3].id.as_str()))
    );
    drop(fs::remove_dir_all(&dir));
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
    .expect("start garyd");

    let mut bar = GaryClient::connect(&sock, "gary-bar").expect("connect bar");
    bar.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    bar.set_subscriptions(vec![BusTopic::Theme]).unwrap();
    expect_theme_msg(bar.read_message().unwrap(), &committed, false);

    let mut theme_client = GaryClient::connect(&sock, "gary-theme").expect("connect theme");
    theme_client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    theme_client
        .set_subscriptions(vec![BusTopic::Theme, BusTopic::Actions])
        .unwrap();
    let _ = theme_client.read_message().unwrap();

    let ghostty_path = dir.join("ghostty.conf");
    let neovim_path = dir.join("theme.lua");
    let target_paths = ExternalTargetPaths {
        ghostty: Some(ghostty_path.clone()),
        neovim: Some(neovim_path.clone()),
    };
    let mut picker = ThemePickerState::new(initial_palette.id.clone());

    bar.emit_action(TOGGLE_ACTION).expect("emit toggle");
    assert_eq!(
        theme_client.read_message().unwrap(),
        Some(BusMessage::Action {
            action: TOGGLE_ACTION.to_owned(),
        })
    );
    assert!(picker.step(ThemePickerEvent::Toggle, &catalog).is_empty());

    let preview_fx = picker.step(ThemePickerEvent::ArrowDown, &catalog);
    #[allow(clippy::disallowed_methods)]
    let t0 = Instant::now();
    dispatch_effects(&preview_fx, Some(&mut theme_client), &target_paths).expect("send preview");
    let bar_preview = bar.read_message().expect("bar receives preview");
    let preview_ms = t0.elapsed().as_secs_f64() * 1_000.0;
    expect_theme_msg(bar_preview, &catalog[1].to_theme(), true);
    assert!(preview_ms < 8.0, "preview exceeded 8 ms: {preview_ms:.3}");
    assert!(!ghostty_path.exists());
    assert!(!neovim_path.exists());
    let _ = theme_client.read_message().unwrap();

    let cancel_fx = picker.step(ThemePickerEvent::Cancel, &catalog);
    dispatch_effects(&cancel_fx, Some(&mut theme_client), &target_paths).expect("send revert");
    expect_theme_msg(bar.read_message().unwrap(), &committed, false);
    let _ = theme_client.read_message().unwrap();

    assert!(picker.step(ThemePickerEvent::Open, &catalog).is_empty());
    let preview_fx2 = picker.step(ThemePickerEvent::ArrowDown, &catalog);
    dispatch_effects(&preview_fx2, Some(&mut theme_client), &target_paths).expect("preview 2");
    expect_theme_msg(bar.read_message().unwrap(), &catalog[1].to_theme(), true);
    drop(theme_client);
    expect_theme_msg(bar.read_message().unwrap(), &committed, false);

    let mut theme_client2 = GaryClient::connect(&sock, "gary-theme").expect("reconnect theme");
    let light_idx = catalog.iter().position(|p| p.id == "paper-light").unwrap();
    let mut picker2 = ThemePickerState::Previewing {
        active_id: initial_palette.id.clone(),
        selected: light_idx,
    };
    let confirm_fx = picker2.step(ThemePickerEvent::Confirm, &catalog);
    dispatch_effects(&confirm_fx, Some(&mut theme_client2), &target_paths).expect("commit");
    expect_theme_msg(
        bar.read_message().unwrap(),
        &catalog[light_idx].to_theme(),
        false,
    );
    assert!(ghostty_path.exists());
    assert!(neovim_path.exists());

    drop(theme_client2);
    drop(bar);
    handle.shutdown();
    assert_eq!(sink.persisted.lock().unwrap().len(), 1);
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn target_renderers_sanitize_comments_and_escape_lua_strings() {
    let mut malicious = builtin_palettes().into_iter().next().unwrap();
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
            .any(|line| line.starts_with("command ="))
    );

    let neovim = render_neovim_lua(&malicious);
    let neovim_lines: Vec<&str> = neovim.lines().collect();
    assert_eq!(
        neovim_lines.first().copied(),
        Some("-- Generated by gary-theme (Evilcommand = pwn\"quote\"\\end)")
    );
    assert!(neovim.contains(r#"id = "bad\nid\r\t\"\\\000","#));
    assert!(neovim.contains(r#"name = "Evil\ncommand = pwn\r\t\"quote\"\\end\007","#));
}

#[test]
fn confirm_with_shrunk_or_empty_catalog_after_preview_emits_send_revert() {
    let catalog = builtin_palettes();
    let mut state = ThemePickerState::new(&catalog[0].id);
    assert!(state.step(ThemePickerEvent::Open, &catalog).is_empty());
    assert_eq!(
        state.step(ThemePickerEvent::ArrowDown, &catalog),
        vec![ThemePickerEffect::SendPreview(catalog[1].to_theme())]
    );
    assert_eq!(
        state.step(ThemePickerEvent::Confirm, &catalog[..1]),
        vec![ThemePickerEffect::SendRevert]
    );
    assert_eq!(state, ThemePickerState::new(&catalog[0].id));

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
    assert_eq!(
        state_empty.step(ThemePickerEvent::Confirm, &[]),
        vec![ThemePickerEffect::SendRevert]
    );
    assert_eq!(state_empty, ThemePickerState::new(&catalog[0].id));
}

#[test]
fn target_sync_worker_isolates_per_target_write_failures() {
    let dir = make_temp_dir("target-isolation");
    let blocker = dir.join("not-a-dir");
    fs::write(&blocker, "blocker").expect("create blocking file");
    let ghostty_path = blocker.join("ghostty.conf");
    let neovim_path = dir.join("neovim.lua");

    let palette = builtin_palettes().into_iter().next().unwrap();
    let targets = ExternalTargetPaths {
        ghostty: Some(ghostty_path.clone()),
        neovim: Some(neovim_path.clone()),
    };

    let worker = TargetSyncWorker::spawn(targets, false).expect("spawn worker");
    assert!(worker.submit(palette.clone()));
    drop(worker);

    assert!(!ghostty_path.exists());
    let lua = fs::read_to_string(&neovim_path).expect("neovim target should still be written");
    assert!(lua.contains(&format!("id = \"{}\"", palette.id)));
    drop(fs::remove_dir_all(&dir));
}
