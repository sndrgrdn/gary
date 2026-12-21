//! Unified SF Symbol / Lucide stroke SVG table and bounded Rune rasterizer for typed WIT icons.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gary_types::{InvariantViolation, ensure};
use rune::{Color, El, Pixels, SurfaceFit, SvgRasterOptions, el, svg_rgba_with_options};

use crate::lower::SymbolResolver;
use crate::slot::gary::plugin::ui;

const ICON_CACHE_LIMIT: usize = 256;
const ICON_COUNT: usize = 44;
const MIN_ICON_SIZE: f32 = 4.0;
const MAX_ICON_SIZE: f32 = 128.0;
const DEFAULT_ICON_SIZE: f32 = 14.0;
const MIN_RASTER_PX: u32 = 16;
const MAX_RASTER_PX: u32 = 256;

type IconCacheKey = (u8, u32);

thread_local! {
    static ICON_CACHE: RefCell<IconCache> = const { RefCell::new(IconCache::new()) };
}

struct IconSpec {
    id: u8,
    sf_symbol: Option<&'static str>,
    svg_body: &'static str,
}

const fn icon_spec(icon: ui::Icon) -> IconSpec {
    match icon {
        ui::Icon::SpeakerSlash => IconSpec {
            id: 0,
            sf_symbol: Some("speaker.slash.fill"),
            svg_body: r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><line x1="22" y1="9" x2="16" y2="15"/><line x1="16" y1="9" x2="22" y2="15"/>"#,
        },
        ui::Icon::SpeakerWave1 => IconSpec {
            id: 1,
            sf_symbol: Some("speaker.wave.1.fill"),
            svg_body: r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/>"#,
        },
        ui::Icon::SpeakerWave2 => IconSpec {
            id: 2,
            sf_symbol: Some("speaker.wave.2.fill"),
            svg_body: r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M14.8 9.2a4 4 0 0 1 0 5.6"/><path d="M17.8 6.8a7.5 7.5 0 0 1 0 10.4"/>"#,
        },
        ui::Icon::SpeakerWave3 => IconSpec {
            id: 3,
            sf_symbol: Some("speaker.wave.3.fill"),
            svg_body: r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M14.5 9.5a3.5 3.5 0 0 1 0 5"/><path d="M17.2 7.2a6.8 6.8 0 0 1 0 9.6"/><path d="M19.8 4.8a10 10 0 0 1 0 14.4"/>"#,
        },
        ui::Icon::Headphones => IconSpec {
            id: 4,
            sf_symbol: Some("headphones"),
            svg_body: r#"<path d="M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 18 0v7a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3"/>"#,
        },
        ui::Icon::AirplayAudio => IconSpec {
            id: 5,
            sf_symbol: Some("airplayaudio"),
            svg_body: r#"<path d="M5 17H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2h-1"/><path d="m12 15 5 6H7l5-6Z"/>"#,
        },
        ui::Icon::BluetoothWave => IconSpec {
            id: 6,
            sf_symbol: None,
            svg_body: r#"<path d="m7 7 10 10-5 5V2l5 5L7 17"/>"#,
        },
        ui::Icon::Display => IconSpec {
            id: 7,
            sf_symbol: Some("display"),
            svg_body: r#"<rect x="2" y="3" width="20" height="14" rx="2"/><line x1="8" y1="21" x2="16" y2="21"/><line x1="12" y1="17" x2="12" y2="21"/>"#,
        },
        ui::Icon::Iphone => IconSpec {
            id: 8,
            sf_symbol: Some("iphone"),
            svg_body: r#"<rect x="6" y="2" width="12" height="20" rx="2"/><line x1="12" y1="18" x2="12.01" y2="18"/>"#,
        },
        ui::Icon::Mic => IconSpec {
            id: 9,
            sf_symbol: Some("mic.fill"),
            svg_body: r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" y1="19" x2="12" y2="22"/>"#,
        },
        ui::Icon::HifiSpeaker => IconSpec {
            id: 10,
            sf_symbol: Some("hifispeaker.fill"),
            svg_body: r#"<rect x="4" y="2" width="16" height="20" rx="2"/><circle cx="12" cy="14" r="4"/><line x1="12" y1="6" x2="12.01" y2="6"/>"#,
        },
        ui::Icon::Checkmark => IconSpec {
            id: 11,
            sf_symbol: Some("checkmark"),
            svg_body: r#"<path d="M20 6 9 17l-5-5"/>"#,
        },
        ui::Icon::SunMax => IconSpec {
            id: 12,
            sf_symbol: Some("sun.max.fill"),
            svg_body: r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>"#,
        },
        ui::Icon::SunMin => IconSpec {
            id: 13,
            sf_symbol: Some("sun.min.fill"),
            svg_body: r#"<circle cx="12" cy="12" r="5"/>"#,
        },
        ui::Icon::Clock => IconSpec {
            id: 14,
            sf_symbol: Some("clock"),
            svg_body: r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#,
        },
        ui::Icon::Wifi => IconSpec {
            id: 15,
            sf_symbol: Some("wifi"),
            svg_body: r#"<path d="M5 12.55a11 11 0 0 1 14.08 0"/><path d="M1.42 9a16 16 0 0 1 21.16 0"/><path d="M8.53 16.11a6 6 0 0 1 6.95 0"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#,
        },
        ui::Icon::BatteryFull => IconSpec {
            id: 16,
            sf_symbol: Some("battery.100"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="10" height="4"/>"#,
        },
        ui::Icon::Warning => IconSpec {
            id: 17,
            sf_symbol: Some("exclamationmark.triangle.fill"),
            svg_body: r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/>"#,
        },
        ui::Icon::Settings => IconSpec {
            id: 18,
            sf_symbol: Some("gearshape"),
            svg_body: r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3"/><path d="M12 19v3"/><path d="M4.22 4.22l2.12 2.12"/><path d="M17.66 17.66l2.12 2.12"/><path d="M2 12h3"/><path d="M19 12h3"/><path d="M4.22 19.78l2.12-2.12"/><path d="M17.66 6.34l2.12-2.12"/>"#,
        },
        ui::Icon::AntennaSlash => IconSpec {
            id: 19,
            sf_symbol: None,
            svg_body: r#"<path d="m17 17-5 5V12l-5 5"/><path d="m2 2 20 20"/><path d="M14.5 9.5 17 7l-5-5v4.5"/>"#,
        },
        ui::Icon::Keyboard => IconSpec {
            id: 20,
            sf_symbol: Some("keyboard"),
            svg_body: r#"<rect x="2" y="5" width="20" height="14" rx="2"/><line x1="6" y1="9" x2="6.01" y2="9"/><line x1="10" y1="9" x2="10.01" y2="9"/><line x1="14" y1="9" x2="14.01" y2="9"/><line x1="18" y1="9" x2="18.01" y2="9"/><line x1="7" y1="15" x2="17" y2="15"/>"#,
        },
        ui::Icon::Mouse => IconSpec {
            id: 21,
            sf_symbol: Some("computermouse"),
            svg_body: r#"<rect x="6" y="3" width="12" height="18" rx="6"/><line x1="12" y1="7" x2="12" y2="11"/>"#,
        },
        ui::Icon::Watch => IconSpec {
            id: 22,
            sf_symbol: Some("applewatch"),
            svg_body: r#"<rect x="6" y="6" width="12" height="12" rx="3"/><path d="M9 6V3h6v3"/><path d="M9 18v3h6v-3"/>"#,
        },
        ui::Icon::Ipad => IconSpec {
            id: 23,
            sf_symbol: Some("ipad"),
            svg_body: r#"<rect x="4" y="2" width="16" height="20" rx="2"/><line x1="12" y1="18" x2="12.01" y2="18"/>"#,
        },
        ui::Icon::LockShield => IconSpec {
            id: 24,
            sf_symbol: Some("lock.shield"),
            svg_body: r#"<path d="M12 2 4 5v6c0 5 3.4 9.7 8 11 4.6-1.3 8-6 8-11V5l-8-3Z"/><rect x="9" y="11" width="6" height="4" rx="1"/><path d="M10 11V9a2 2 0 1 1 4 0v2"/>"#,
        },
        ui::Icon::WifiSlash => IconSpec {
            id: 25,
            sf_symbol: Some("wifi.slash"),
            svg_body: r#"<line x1="2" y1="2" x2="22" y2="22"/><path d="M8.53 16.11a6 6 0 0 1 6.95 0"/><path d="M5 12.55a11 11 0 0 1 5.17-2.69"/><path d="M16.72 11.06a11 11 0 0 1 2.28 1.49"/><path d="M1.42 9a16 16 0 0 1 4.7-2.88"/><path d="M10.71 5.05A16 16 0 0 1 22.58 9"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#,
        },
        ui::Icon::WifiWarning => IconSpec {
            id: 26,
            sf_symbol: Some("wifi.exclamationmark"),
            svg_body: r#"<path d="M5 12.55a11 11 0 0 1 14.08 0"/><path d="M1.42 9a16 16 0 0 1 21.16 0"/><line x1="12" y1="12" x2="12" y2="16"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#,
        },
        ui::Icon::Refresh => IconSpec {
            id: 27,
            sf_symbol: Some("arrow.clockwise"),
            svg_body: r#"<path d="M21 12a9 9 0 1 1-2.64-6.36"/><polyline points="21 3 21 9 15 9"/>"#,
        },
        ui::Icon::MusicNote => IconSpec {
            id: 28,
            sf_symbol: Some("music.note"),
            svg_body: r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#,
        },
        ui::Icon::Play => IconSpec {
            id: 29,
            sf_symbol: Some("play.fill"),
            svg_body: r#"<polygon points="6 4 20 12 6 20 6 4"/>"#,
        },
        ui::Icon::Pause => IconSpec {
            id: 30,
            sf_symbol: Some("pause.fill"),
            svg_body: r#"<rect x="6" y="4" width="4" height="16" rx="1"/><rect x="14" y="4" width="4" height="16" rx="1"/>"#,
        },
        ui::Icon::Forward => IconSpec {
            id: 31,
            sf_symbol: Some("forward.fill"),
            svg_body: r#"<polygon points="4 5 13 12 4 19 4 5"/><polygon points="13 5 22 12 13 19 13 5"/>"#,
        },
        ui::Icon::Backward => IconSpec {
            id: 32,
            sf_symbol: Some("backward.fill"),
            svg_body: r#"<polygon points="20 5 11 12 20 19 20 5"/><polygon points="11 5 2 12 11 19 11 5"/>"#,
        },
        ui::Icon::Battery75 => IconSpec {
            id: 33,
            sf_symbol: Some("battery.75"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="7.5" height="4"/>"#,
        },
        ui::Icon::Battery50 => IconSpec {
            id: 34,
            sf_symbol: Some("battery.50"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="5" height="4"/>"#,
        },
        ui::Icon::Battery25 => IconSpec {
            id: 35,
            sf_symbol: Some("battery.25"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="2.5" height="4"/>"#,
        },
        ui::Icon::Battery0 => IconSpec {
            id: 36,
            sf_symbol: Some("battery.0"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/>"#,
        },
        ui::Icon::BatteryCharging => IconSpec {
            id: 37,
            sf_symbol: Some("battery.100.bolt"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><polyline points="11 9 8.5 12 11.5 12 9 15"/>"#,
        },
        ui::Icon::Bolt => IconSpec {
            id: 38,
            sf_symbol: Some("bolt.fill"),
            svg_body: r#"<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>"#,
        },
        ui::Icon::Moon => IconSpec {
            id: 39,
            sf_symbol: Some("moon.fill"),
            svg_body: r#"<path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79Z"/>"#,
        },
        ui::Icon::CupSaucer => IconSpec {
            id: 40,
            sf_symbol: Some("cup.and.saucer.fill"),
            svg_body: r#"<path d="M17 8h1a4 4 0 0 1 0 8h-1"/><path d="M3 8h14v9a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V8Z"/>"#,
        },
        ui::Icon::Lock => IconSpec {
            id: 41,
            sf_symbol: Some("lock.fill"),
            svg_body: r#"<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#,
        },
        ui::Icon::Power => IconSpec {
            id: 42,
            sf_symbol: Some("power"),
            svg_body: r#"<path d="M18.36 6.64a9 9 0 1 1-12.73 0"/><line x1="12" y1="2" x2="12" y2="12"/>"#,
        },
        ui::Icon::RotateCcw => IconSpec {
            id: 43,
            sf_symbol: Some("arrow.counterclockwise"),
            svg_body: r#"<path d="M3 12a9 9 0 1 0 2.64-6.36"/><polyline points="3 3 3 9 9 9"/>"#,
        },
    }
}

fn clamp_icon_size(size: f32) -> f32 {
    if size.is_finite() {
        size.clamp(MIN_ICON_SIZE, MAX_ICON_SIZE)
    } else {
        DEFAULT_ICON_SIZE
    }
}

fn raster_px(size: f32) -> u32 {
    (size * 2.0)
        .round()
        .clamp(MIN_RASTER_PX as f32, MAX_RASTER_PX as f32) as u32
}

fn symbol_dimensions(size: f32, pixel_size: (u32, u32)) -> (f32, f32) {
    let (iw, ih) = pixel_size;
    if iw > 0 && ih > 0 {
        let aspect = (iw as f32 / ih as f32).clamp(0.25, 4.0);
        (size * aspect, size)
    } else {
        (size, size)
    }
}

fn build_svg(body: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##
    )
}

/// Bounded raster cache for fallback Lucide stroke SVG icons.
#[derive(Default)]
pub struct IconCache {
    entries: BTreeMap<IconCacheKey, Pixels>,
}

impl IconCache {
    /// Creates an empty icon cache.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// Returns the number of cached icon rasters.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true when the cache has no cached rasters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Removes all cached rasters.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Verifies icon cache size, key range, and raster pixel invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(self.entries.len() <= ICON_CACHE_LIMIT, "IconCache", || {
            format!("entries {} > {ICON_CACHE_LIMIT}", self.entries.len())
        })?;
        for (&(id, px), pixels) in &self.entries {
            ensure(
                usize::from(id) < ICON_COUNT && (MIN_RASTER_PX..=MAX_RASTER_PX).contains(&px),
                "IconCache",
                || format!("invalid icon cache key ({id}, {px})"),
            )?;
            let (w, h) = pixels.size();
            ensure(
                w > 0 && h > 0 && w <= MAX_RASTER_PX && h <= MAX_RASTER_PX,
                "IconCache",
                || format!("invalid icon raster size {w}x{h} for key ({id}, {px})"),
            )?;
        }
        Ok(())
    }
}

/// Renders a typed WIT [`ui::Icon`] into a Rune [`El`] using an explicit [`IconCache`].
#[must_use]
pub fn render_icon_with_cache(
    cache: &mut IconCache,
    icon: ui::Icon,
    size: f32,
    color: Color,
    symbols: Option<&SymbolResolver>,
) -> El {
    let size = clamp_icon_size(size);
    let spec = icon_spec(icon);

    if let Some(resolver) = symbols
        && let Some(name) = spec.sf_symbol
        && let Some(img) = resolver(name, size)
    {
        let pixels = img.pixels();
        let (w, h) = symbol_dimensions(size, pixels.size());
        return el()
            .size(w, h)
            .shrink_by(0.0)
            .pixels_fit(pixels, SurfaceFit::Fit)
            .pixels_tint(color);
    }

    let px = raster_px(size);
    let key = (spec.id, px);
    if let Some(pixels) = cache.entries.get(&key) {
        return el()
            .size(size, size)
            .shrink_by(0.0)
            .pixels_fit(pixels, SurfaceFit::Fit)
            .pixels_tint(color);
    }

    let svg = build_svg(spec.svg_body);
    let opts = SvgRasterOptions::new(px);
    match svg_rgba_with_options(svg.as_bytes(), &opts) {
        Ok((w, h, rgba)) => {
            let pixels = Pixels::from_rgba(w, h, rgba);
            if cache.entries.len() >= ICON_CACHE_LIMIT {
                cache.entries.clear();
            }
            cache.entries.insert(key, pixels.clone());
            el().size(size, size)
                .shrink_by(0.0)
                .pixels_fit(&pixels, SurfaceFit::Fit)
                .pixels_tint(color)
        }
        Err(_) => el()
            .size((size * 0.6).max(4.0), (size * 0.6).max(4.0))
            .radius(size * 0.3)
            .fill(color),
    }
}

pub(crate) fn render_icon(
    icon: ui::Icon,
    size: f32,
    color: Color,
    symbols: Option<&SymbolResolver>,
) -> El {
    ICON_CACHE
        .with(|cache| render_icon_with_cache(&mut cache.borrow_mut(), icon, size, color, symbols))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use rune::{Cx, Env, ImageCache, Runtime};
    use tear_pbt::prelude::*;

    use super::*;

    const ALL_ICONS: [ui::Icon; ICON_COUNT] = [
        ui::Icon::SpeakerSlash,
        ui::Icon::SpeakerWave1,
        ui::Icon::SpeakerWave2,
        ui::Icon::SpeakerWave3,
        ui::Icon::Headphones,
        ui::Icon::AirplayAudio,
        ui::Icon::BluetoothWave,
        ui::Icon::Display,
        ui::Icon::Iphone,
        ui::Icon::Mic,
        ui::Icon::HifiSpeaker,
        ui::Icon::Checkmark,
        ui::Icon::SunMax,
        ui::Icon::SunMin,
        ui::Icon::Clock,
        ui::Icon::Wifi,
        ui::Icon::BatteryFull,
        ui::Icon::Warning,
        ui::Icon::Settings,
        ui::Icon::AntennaSlash,
        ui::Icon::Keyboard,
        ui::Icon::Mouse,
        ui::Icon::Watch,
        ui::Icon::Ipad,
        ui::Icon::LockShield,
        ui::Icon::WifiSlash,
        ui::Icon::WifiWarning,
        ui::Icon::Refresh,
        ui::Icon::MusicNote,
        ui::Icon::Play,
        ui::Icon::Pause,
        ui::Icon::Forward,
        ui::Icon::Backward,
        ui::Icon::Battery75,
        ui::Icon::Battery50,
        ui::Icon::Battery25,
        ui::Icon::Battery0,
        ui::Icon::BatteryCharging,
        ui::Icon::Bolt,
        ui::Icon::Moon,
        ui::Icon::CupSaucer,
        ui::Icon::Lock,
        ui::Icon::Power,
        ui::Icon::RotateCcw,
    ];

    #[test]
    fn all_icons_have_unique_ids_and_distinct_speaker_waves() {
        let mut ids = BTreeSet::new();
        for icon in ALL_ICONS {
            let spec = icon_spec(icon);
            assert!(ids.insert(spec.id), "duplicate icon id {}", spec.id);
            let svg = build_svg(spec.svg_body);
            let (w, h, rgba) = svg_rgba_with_options(svg.as_bytes(), &SvgRasterOptions::new(32))
                .expect("every icon SVG must rasterize cleanly");
            assert_eq!((w, h), (32, 32));
            assert_eq!(rgba.len(), (w * h * 4) as usize);
        }
        assert_eq!(ids.len(), ICON_COUNT);

        let wave2 = icon_spec(ui::Icon::SpeakerWave2);
        let wave3 = icon_spec(ui::Icon::SpeakerWave3);
        assert_ne!(wave2.id, wave3.id);
        assert_ne!(wave2.svg_body, wave3.svg_body);
    }

    #[test]
    fn sf_symbol_preserves_natural_aspect_ratio() {
        let img_cache = ImageCache::new(Arc::new(|| {}));
        let wide_rgba = vec![255u8; 48 * 24 * 4];
        let wide_img = img_cache.rgba(48, 24, wide_rgba);
        wide_img.wait().expect("decode 48x24 raster");
        let resolver: SymbolResolver = Arc::new(move |_name, _size| Some(wide_img.clone()));

        let mut cache = IconCache::new();
        let icon_el = render_icon_with_cache(
            &mut cache,
            ui::Icon::BatteryFull,
            14.0,
            Color::WHITE,
            Some(&resolver),
        );
        assert!(
            cache.is_empty(),
            "SF Symbol path should not populate SVG cache"
        );

        let mut rt = Runtime::new(
            icon_el,
            |s: &El, _: &mut Cx<El>| rune::row().child(s.clone()),
            (200.0, 100.0),
            Env::new(true, 1.0),
        );
        let _ = rt.step_headless(0.0);
        let rect = rt.elements()[1].rect;
        assert!(
            (rect[2] - 28.0).abs() < 0.5 && (rect[3] - 14.0).abs() < 0.5,
            "expected 28x14 aspect-preserving rect, got {rect:?}"
        );
    }

    #[tear_pbt::test]
    fn render_icon_handles_all_variants_and_hostile_sizes_safely() {
        let img_cache = ImageCache::new(Arc::new(|| {}));
        let wide_img = img_cache.rgba(40, 20, vec![255u8; 40 * 20 * 4]);
        wide_img.wait().expect("decode wide symbol");
        let wide_resolver: SymbolResolver = Arc::new(move |_name, _size| Some(wide_img.clone()));
        let empty_resolver: SymbolResolver = Arc::new(|_name, _size| None);

        let g = gens::tuple((
            gens::usize_range(0..=(ICON_COUNT - 1)),
            gens::constant_from([
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
                -100.0,
                -0.0,
                0.0,
                1.0,
                4.0,
                14.0,
                24.0,
                128.0,
                9999.0,
            ]),
            gens::u8_range(0..=2),
            gens::u8_range(0..=255),
        ));
        property(g, |_cx, (icon_idx, size, resolver_mode, alpha)| {
            let icon = ALL_ICONS[icon_idx];
            let color = Color::srgba_u8(255, 255, 255, alpha);
            let symbols = match resolver_mode {
                0 => None,
                1 => Some(&empty_resolver),
                _ => Some(&wide_resolver),
            };
            let mut cache = IconCache::new();
            let _el = render_icon_with_cache(&mut cache, icon, size, color, symbols);
            prop_assert!(cache.check_invariants().is_ok());

            let clamped = clamp_icon_size(size);
            prop_assert!((MIN_ICON_SIZE..=MAX_ICON_SIZE).contains(&clamped));
            let px = raster_px(clamped);
            prop_assert!((MIN_RASTER_PX..=MAX_RASTER_PX).contains(&px));

            let (w, h) = symbol_dimensions(clamped, (40, 20));
            prop_assert!((w - clamped * 2.0).abs() < 1e-3 && (h - clamped).abs() < 1e-3);
        })
        .check();
    }
}
