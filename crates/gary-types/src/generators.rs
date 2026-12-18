//! Hegel generators for `gary-types`.

use std::num::NonZeroUsize;
use std::time::Duration;

use hegel::{TestCase, generators as gs};

use crate::{
    BarBackground, BarSection, CapabilityName, DisplayId, DisplayInfo, ExclusionMode, Hotkey,
    Instant, KeyName, MediaKey, Modifiers, NotchRange, Permission, PluginId, PluginKind, Point,
    Rect, RestartBudget, Rgba, ScreenSelector, Size, SurfaceAddress, SurfaceBackground,
    SurfaceLayer, SurfaceName, Topic, TopicCapability,
};

fn segment(tc: &TestCase) -> String {
    let first_chars: &[char] = &[
        'a', 'b', 'c', 'd', 'e', 'f', 'g', 'm', 'x', 'z', '0', '1', '9',
    ];
    let rest_chars: &[char] = &[
        'a', 'b', 'c', 'd', 'e', 'f', 'g', 'm', 'x', 'z', '0', '1', '9', '-',
    ];
    let first = tc.draw(gs::sampled_from(first_chars));
    let len = tc.draw(gs::integers::<usize>().min_value(0).max_value(10));
    let mut s = String::with_capacity(len + 1);
    s.push(first);
    for _ in 0..len {
        s.push(tc.draw(gs::sampled_from(rest_chars)));
    }
    s
}

#[hegel::composite]
pub fn plugin_ids(tc: &TestCase) -> PluginId {
    let seg_count = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
    let mut parts = Vec::with_capacity(seg_count);
    for _ in 0..seg_count {
        parts.push(segment(tc));
    }
    let joined = parts.join(".");
    PluginId::parse(&joined).unwrap_or_else(|_| {
        #[expect(clippy::expect_used, reason = "static literal is a valid PluginId")]
        PluginId::parse("user.plugin").expect("valid")
    })
}

#[hegel::composite]
pub fn surface_names(tc: &TestCase) -> SurfaceName {
    if tc.draw(gs::weighted_booleans(0.3)) {
        SurfaceName::main()
    } else {
        let seg = segment(tc);
        SurfaceName::parse(&seg).unwrap_or_else(|_| SurfaceName::main())
    }
}

#[hegel::composite]
pub fn surface_addresses(tc: &TestCase) -> SurfaceAddress {
    SurfaceAddress::new(tc.draw(plugin_ids()), tc.draw(surface_names()))
}

#[hegel::composite]
pub fn plugin_kinds(tc: &TestCase) -> PluginKind {
    tc.draw(gs::sampled_from(&PluginKind::ALL[..]))
}

#[hegel::composite]
pub fn capability_names(tc: &TestCase) -> CapabilityName {
    tc.draw(gs::sampled_from(&CapabilityName::ALL[..]))
}

#[hegel::composite]
pub fn permissions(tc: &TestCase) -> Permission {
    tc.draw(gs::sampled_from(&Permission::ALL[..]))
}

#[hegel::composite]
pub fn topics(tc: &TestCase) -> Topic {
    if tc.draw(gs::booleans()) {
        let topic_caps: Vec<TopicCapability> = CapabilityName::ALL
            .into_iter()
            .filter_map(|c| TopicCapability::new(c).ok())
            .collect();
        Topic::Capability(tc.draw(gs::sampled_from(topic_caps)))
    } else {
        Topic::Plugin(tc.draw(plugin_ids()))
    }
}

#[hegel::composite]
pub fn media_keys(tc: &TestCase) -> MediaKey {
    tc.draw(gs::sampled_from(&MediaKey::ALL[..]))
}

#[hegel::composite]
pub fn hotkeys(tc: &TestCase) -> Hotkey {
    let bits = tc.draw(gs::integers::<u8>().min_value(1).max_value(15));
    let mut mods = Modifiers::NONE;
    if bits & 1 != 0 {
        mods = mods.union(Modifiers::CMD);
    }
    if bits & 2 != 0 {
        mods = mods.union(Modifiers::CTRL);
    }
    if bits & 4 != 0 {
        mods = mods.union(Modifiers::ALT);
    }
    if bits & 8 != 0 {
        mods = mods.union(Modifiers::SHIFT);
    }
    let keys: &[&str] = &[
        "a", "z", "0", "9", "space", "return", "escape", "tab", "f1", "f12", "left", "up",
    ];
    let raw = tc.draw(gs::sampled_from(keys));
    #[expect(clippy::expect_used, reason = "sampled from valid key literals")]
    let key = KeyName::parse(raw).expect("valid key");
    #[expect(
        clippy::expect_used,
        reason = "bits is in 1..=15 so modifiers is non-empty"
    )]
    Hotkey::new(mods, key).expect("non-empty modifiers")
}

#[hegel::composite]
pub fn rgba_colors(tc: &TestCase) -> Rgba {
    let r = tc.draw(gs::integers::<u8>());
    let g = tc.draw(gs::integers::<u8>());
    let b = tc.draw(gs::integers::<u8>());
    let a = tc.draw(gs::integers::<u8>());
    Rgba::from_u8(r, g, b, a)
}

#[hegel::composite]
pub fn display_infos(tc: &TestCase, index: usize) -> DisplayInfo {
    let w = f64::from(tc.draw(gs::integers::<u32>().min_value(800).max_value(5120)));
    let h = f64::from(tc.draw(gs::integers::<u32>().min_value(600).max_value(2880)));
    let band = f64::from(tc.draw(gs::integers::<u32>().min_value(24).max_value(48)));
    let notch = if tc.draw(gs::booleans()) {
        let half = f64::from(tc.draw(gs::integers::<u32>().min_value(60).max_value(140)));
        NotchRange::new((w * 0.5 - half).max(0.0), (w * 0.5 + half).min(w))
    } else {
        None
    };
    #[expect(clippy::expect_used, reason = "non-empty formatted display id")]
    let id = DisplayId::parse(format!("display-{index}")).expect("valid display id");
    DisplayInfo {
        id,
        index,
        frame: Rect {
            origin: Point::ZERO,
            size: Size::new(w, h),
        },
        band,
        notch,
        refresh_rate: tc.draw(gs::sampled_from(&[60u32, 120u32][..])),
    }
}

#[hegel::composite]
pub fn bar_sections(tc: &TestCase) -> BarSection {
    tc.draw(gs::sampled_from(&BarSection::ALL[..]))
}

#[hegel::composite]
pub fn bar_backgrounds(tc: &TestCase) -> BarBackground {
    tc.draw(gs::sampled_from(
        &[
            BarBackground::Solid,
            BarBackground::Glassy,
            BarBackground::None,
        ][..],
    ))
}

#[hegel::composite]
pub fn surface_backgrounds(tc: &TestCase) -> SurfaceBackground {
    tc.draw(gs::sampled_from(
        &[
            SurfaceBackground::Solid,
            SurfaceBackground::None,
            SurfaceBackground::Backdrop,
        ][..],
    ))
}

#[hegel::composite]
pub fn surface_layers(tc: &TestCase) -> SurfaceLayer {
    tc.draw(gs::sampled_from(
        &[
            SurfaceLayer::Desktop,
            SurfaceLayer::Below,
            SurfaceLayer::Normal,
            SurfaceLayer::Top,
            SurfaceLayer::Overlay,
            SurfaceLayer::Notch,
        ][..],
    ))
}

#[hegel::composite]
pub fn screen_selectors(tc: &TestCase) -> ScreenSelector {
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(3)) {
        0 => ScreenSelector::Main,
        1 => ScreenSelector::Focused,
        2 => ScreenSelector::All,
        _ => ScreenSelector::Index(tc.draw(gs::integers::<usize>().min_value(0).max_value(4))),
    }
}

#[hegel::composite]
pub fn exclusion_modes(tc: &TestCase) -> ExclusionMode {
    tc.draw(gs::sampled_from(
        &[ExclusionMode::Normal, ExclusionMode::Ignore][..],
    ))
}

#[hegel::composite]
pub fn restart_budgets(tc: &TestCase) -> RestartBudget {
    let limit = tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
    let secs = tc.draw(gs::integers::<u64>().min_value(0).max_value(120));
    let nz = NonZeroUsize::new(limit).unwrap_or(NonZeroUsize::MIN);
    RestartBudget::new(nz, Duration::from_secs(secs))
}

#[hegel::composite]
pub fn instants(tc: &TestCase) -> Instant {
    Instant::from_millis(tc.draw(gs::integers::<u64>().max_value(10_000_000)))
}
