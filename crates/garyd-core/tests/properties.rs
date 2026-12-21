#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use gary_config::{Palette, Theme};
use gary_types::Hotkey;
use garyd_core::{BusTopic, ClientId, DaemonCore, DaemonEvent, HotkeyBinding, KeysConfig};
use tear_pbt::prelude::*;

fn test_theme() -> Theme {
    Theme::from_palette(&Palette::default())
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
