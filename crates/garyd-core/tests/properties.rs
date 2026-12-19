#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use gary_config::{Palette, Theme};
use gary_types::Hotkey;
use garyd_core::{
    BusMessage, BusTopic, ClientId, DaemonCore, DaemonEffect, DaemonEvent, HotkeyBinding,
    KeysConfig, ShortcutAction, ThemeState,
};
use tear_pbt::prelude::*;

fn test_theme() -> Theme {
    Theme::from_palette(&Palette::default())
}

#[test]
fn keys_toml_parses_hyper_and_shortcuts() {
    let raw = r#"
[hyper]
key = "capsLock"
shift = false

[shortcuts]
"hyper+return" = { activate = "com.superlogical.rex" }
"cmd+space" = { emit = "gary-launcher:toggle" }
"#;
    let cfg = KeysConfig::parse_toml(raw).expect("valid keys.toml");
    assert!(cfg.hyper.is_some());
    assert_eq!(cfg.shortcuts.len(), 2);
    let hk_ret = Hotkey::parse("hyper+return").expect("hk");
    assert_eq!(
        cfg.shortcuts.get(&hk_ret),
        Some(&ShortcutAction::Activate("com.superlogical.rex".to_owned()))
    );
    let hk_sp = Hotkey::parse("cmd+space").expect("hk");
    assert_eq!(
        cfg.shortcuts.get(&hk_sp),
        Some(&ShortcutAction::Emit("gary-launcher:toggle".to_owned()))
    );
}

#[test]
fn theme_preview_auto_reverts_when_owner_disconnects() {
    let committed = test_theme();
    let mut preview = test_theme();
    preview.bar.height = 44.0;

    let mut core = DaemonCore::new(committed.clone(), KeysConfig::default());
    let bar = ClientId(1);
    let theme_app = ClientId(2);

    drop(core.step(DaemonEvent::ClientConnected {
        client: bar,
        name: "gary-bar".into(),
    }));
    drop(core.step(DaemonEvent::SetSubscriptions {
        client: bar,
        topics: vec![BusTopic::Theme],
    }));
    drop(core.step(DaemonEvent::ClientConnected {
        client: theme_app,
        name: "gary-theme".into(),
    }));

    let fx = core.step(DaemonEvent::ThemePreview {
        client: theme_app,
        theme: preview.clone(),
    });
    assert!(matches!(
        core.theme_state(),
        ThemeState::Previewing { owner, .. } if *owner == theme_app
    ));
    assert!(fx.contains(&DaemonEffect::SendToClient {
        client: bar,
        message: BusMessage::Theme {
            theme: preview,
            preview: true,
        },
    }));

    let fx = core.step(DaemonEvent::ClientDisconnected { client: theme_app });
    assert!(matches!(core.theme_state(), ThemeState::Committed { .. }));
    assert!(fx.contains(&DaemonEffect::SendToClient {
        client: bar,
        message: BusMessage::Theme {
            theme: committed,
            preview: false,
        },
    }));
    assert!(core.check_invariants().is_ok());
}

#[test]
fn client_disconnect_frees_hotkeys_for_next_client() {
    let mut core = DaemonCore::new(test_theme(), KeysConfig::default());
    let c1 = ClientId(1);
    let c2 = ClientId(2);
    let hk = Hotkey::parse("cmd+space").expect("hk");

    drop(core.step(DaemonEvent::ClientConnected {
        client: c1,
        name: "launcher-1".into(),
    }));
    drop(core.step(DaemonEvent::ClientConnected {
        client: c2,
        name: "launcher-2".into(),
    }));

    drop(core.step(DaemonEvent::SetHotkeys {
        client: c1,
        bindings: vec![HotkeyBinding::new("open", hk)],
    }));
    assert!(core.active_hotkeys().contains(&hk));

    let fx_conflict = core.step(DaemonEvent::SetHotkeys {
        client: c2,
        bindings: vec![HotkeyBinding::new("open", hk)],
    });
    assert!(fx_conflict.iter().any(|e| matches!(
        e,
        DaemonEffect::SendToClient {
            client,
            message: BusMessage::Error { .. }
        } if *client == c2
    )));

    drop(core.step(DaemonEvent::ClientDisconnected { client: c1 }));
    assert!(!core.active_hotkeys().contains(&hk));

    drop(core.step(DaemonEvent::SetHotkeys {
        client: c2,
        bindings: vec![HotkeyBinding::new("open", hk)],
    }));
    let fx_press = core.step(DaemonEvent::HotkeyPressed { hotkey: hk });
    assert_eq!(
        fx_press,
        vec![DaemonEffect::SendToClient {
            client: c2,
            message: BusMessage::Hotkey {
                id: "open".into(),
                hotkey: hk,
            },
        }]
    );
    assert!(core.check_invariants().is_ok());
}

#[tear_pbt::test]
fn random_client_lifecycle_always_preserves_invariants() {
    let hk_pool = [
        Hotkey::parse("cmd+space").expect("hk"),
        Hotkey::parse("hyper+return").expect("hk"),
        Hotkey::parse("hyper+m").expect("hk"),
    ];
    let step_gen = gens::tuple((
        gens::u64_range(1..=4),
        gens::u64_range(0..=7),
        gens::usize_range(0..=2),
        gens::u64_range(24..=48),
    ));
    property(gens::vec(step_gen, 1..=40), |_cx, steps| {
        let mut core = DaemonCore::new(test_theme(), KeysConfig::default());
        for (cid_raw, op, hk_idx, bar_h) in steps {
            let cid = ClientId(cid_raw);
            let event = match op {
                0 => DaemonEvent::ClientConnected {
                    client: cid,
                    name: format!("c{}", cid.0),
                },
                1 => DaemonEvent::ClientDisconnected { client: cid },
                2 => DaemonEvent::SetSubscriptions {
                    client: cid,
                    topics: vec![BusTopic::Theme, BusTopic::Actions],
                },
                3 => DaemonEvent::SetHotkeys {
                    client: cid,
                    bindings: vec![HotkeyBinding::new("b", hk_pool[hk_idx])],
                },
                4 => DaemonEvent::HotkeyPressed {
                    hotkey: hk_pool[hk_idx],
                },
                5 => {
                    let mut t = test_theme();
                    t.bar.height = bar_h as f64;
                    DaemonEvent::ThemePreview {
                        client: cid,
                        theme: t,
                    }
                }
                6 => DaemonEvent::ThemeCommit {
                    client: cid,
                    theme: test_theme(),
                },
                _ => DaemonEvent::ThemeRevert { client: cid },
            };
            drop(core.step(event));
            prop_assert!(core.check_invariants().is_ok());
        }
    })
    .run()
    .expect("invariants must hold across random client lifecycles");
}
