//! Unit, property (`tear-pbt`), and headless Rune tests for cached `.app` icons in `gary-launcher`.

use std::path::PathBuf;
use std::sync::Arc;

use gary_config::{Palette, Theme};
use gary_launcher::{
    AppEntry, AppIconCache, LauncherEvent, LauncherState, render_launcher_with_icons,
};
use gary_types::platform::fake::FakePlatform;
use gary_types::{Platform, RasterImage};
use gary_ui::ThemeTokens;
use rune::{Cx, El, Env, Runtime};
use tear_pbt::{gens, prop_assert, property};

fn make_app(name: &str) -> AppEntry {
    AppEntry::new(
        name.to_owned(),
        PathBuf::from(format!("/Applications/{name}.app")),
        Some(format!("com.test.{}", name.to_lowercase())),
        Vec::new(),
    )
}

fn valid_raster(side: u32, shade: u8) -> RasterImage {
    RasterImage {
        width: side,
        height: side,
        rgba: vec![shade; (side * side * 4) as usize],
    }
}

#[test]
fn icon_cache_enforces_capacity_fifo_eviction_and_negative_caching() {
    let mut cache = AppIconCache::with_capacity(2);
    let a = PathBuf::from("/Applications/A.app");
    let b = PathBuf::from("/Applications/B.app");
    let c = PathBuf::from("/Applications/C.app");

    cache.insert_raster(a.clone(), Some(valid_raster(4, 200)));
    cache.insert_raster(b.clone(), None);
    assert!(cache.get(&a).is_some());
    assert!(cache.contains(&b));
    assert!(cache.get(&b).is_none());
    assert_eq!(cache.len(), 2);
    assert!(cache.check_invariants().is_ok());

    cache.insert_raster(c.clone(), Some(valid_raster(4, 150)));
    assert!(!cache.contains(&a));
    assert!(cache.contains(&b));
    assert!(cache.get(&c).is_some());
    assert_eq!(cache.len(), 2);
    assert!(cache.check_invariants().is_ok());

    let bad = PathBuf::from("/Applications/Bad.app");
    cache.insert_raster(
        bad.clone(),
        Some(RasterImage {
            width: 4,
            height: 4,
            rgba: vec![0; 10],
        }),
    );
    assert!(cache.contains(&bad));
    assert!(cache.get(&bad).is_none());
    assert!(cache.check_invariants().is_ok());

    let mut zero = AppIconCache::with_capacity(0);
    zero.insert_raster(a.clone(), Some(valid_raster(4, 200)));
    assert!(zero.is_empty());
    assert!(zero.check_invariants().is_ok());
}

#[tear_pbt::test]
fn icon_cache_random_inserts_preserve_invariants_and_bound() {
    property(
        gens::vec(gens::tuple((gens::u64_range(0..=5), gens::bool())), 0..=80),
        |_cx, ops| {
            let cap = 3usize;
            let mut cache = AppIconCache::with_capacity(cap);
            for (idx, present) in ops {
                let path = PathBuf::from(format!("/Applications/App{idx}.app"));
                let raster = present.then(|| valid_raster(2, (idx as u8).saturating_mul(40)));
                cache.insert_raster(path, raster);
                prop_assert!(cache.len() <= cap);
                prop_assert!(cache.check_invariants().is_ok());
            }
        },
    )
    .run()
    .expect("AppIconCache invariants must hold across random inserts");
}

struct IconViewState {
    launcher: LauncherState,
    tokens: ThemeTokens,
    icons: Option<Arc<AppIconCache>>,
}

fn render_icon_view(state: &IconViewState, _cx: &mut Cx<IconViewState>) -> El {
    render_launcher_with_icons(&state.launcher, &state.tokens, state.icons.as_deref(), None)
}

#[test]
fn headless_launcher_renders_real_icons_and_falls_back_to_monograms() {
    let apps = vec![make_app("Finder"), make_app("Safari")];
    let platform = FakePlatform::new();
    let mut cache = AppIconCache::new();
    let finder_raster = platform.rasterize_app_icon(&apps[0].path, 18.0, 2);
    assert!(finder_raster.is_some());
    cache.insert_raster(apps[0].path.clone(), finder_raster);
    let cache = Arc::new(cache);

    for dark in [true, false] {
        let mut launcher = LauncherState::new(apps.clone());
        drop(launcher.step(LauncherEvent::Open, 1_000));
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        let tokens = if dark {
            tokens
        } else {
            ThemeTokens {
                is_dark: false,
                ..tokens
            }
        };

        let mut rt_with_icons = Runtime::new(
            IconViewState {
                launcher: launcher.clone(),
                tokens,
                icons: Some(Arc::clone(&cache)),
            },
            render_icon_view,
            (600.0, 520.0),
            Env::new(dark, 2.0),
        );
        rt_with_icons.transparent = true;
        let _ = rt_with_icons.step_headless(0.0);
        rt_with_icons.settle_all();
        assert!(
            rt_with_icons.overflow_warnings().is_empty(),
            "dark={dark} icon warnings: {:?}",
            rt_with_icons.overflow_warnings()
        );
        let elems_with_icons = rt_with_icons.elements().to_vec();
        let texts_with_icons: Vec<&str> = elems_with_icons
            .iter()
            .filter_map(|e| e.text.as_deref())
            .collect();
        assert!(!texts_with_icons.contains(&"F"));
        assert!(texts_with_icons.contains(&"S"));

        let mut rt_fallback = Runtime::new(
            IconViewState {
                launcher,
                tokens,
                icons: None,
            },
            render_icon_view,
            (600.0, 520.0),
            Env::new(dark, 2.0),
        );
        rt_fallback.transparent = true;
        let _ = rt_fallback.step_headless(0.0);
        rt_fallback.settle_all();
        assert!(rt_fallback.overflow_warnings().is_empty());
        let elems_fallback = rt_fallback.elements().to_vec();
        let texts_fallback: Vec<&str> = elems_fallback
            .iter()
            .filter_map(|e| e.text.as_deref())
            .collect();
        assert!(texts_fallback.contains(&"F"));
        assert!(texts_fallback.contains(&"S"));
    }
}
