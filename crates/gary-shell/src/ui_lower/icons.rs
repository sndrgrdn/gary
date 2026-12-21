//! Unified SF Symbol / Lucide stroke SVG table and bounded Rune rasterizer for typed SDK icons.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use gary_plugin_sdk::Icon;
use gary_types::{InvariantViolation, ensure};
use rune::{Color, El, Pixels, SurfaceFit, SvgRasterOptions, el, svg_rgba_with_options};

use super::SymbolResolver;

const ICON_CACHE_LIMIT: usize = 256;
const SPARKLINE_CACHE_LIMIT: usize = 32;
const ICON_COUNT: usize = 52;
pub(crate) const MIN_ICON_SIZE: f32 = 4.0;
pub(crate) const MAX_ICON_SIZE: f32 = 128.0;
pub(crate) const DEFAULT_ICON_SIZE: f32 = 14.0;
const MIN_RASTER_PX: u32 = 16;
const MAX_RASTER_PX: u32 = 256;
const MIN_SPARKLINE_W: f32 = 16.0;
const MAX_SPARKLINE_W: f32 = 640.0;
const MIN_SPARKLINE_H: f32 = 12.0;
const MAX_SPARKLINE_H: f32 = 256.0;
const MAX_SPARKLINE_RASTER_PX: u32 = 1280;

type IconCacheKey = (u8, u32);
type SparklineCacheKey = (u64, usize, u32, u32);

struct IconSpec {
    id: u8,
    sf_symbol: Option<&'static str>,
    svg_body: &'static str,
}

const fn icon_spec(icon: Icon) -> IconSpec {
    match icon {
        Icon::SpeakerSlash => IconSpec {
            id: 0,
            sf_symbol: Some("speaker.slash.fill"),
            svg_body: r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><line x1="22" y1="9" x2="16" y2="15"/><line x1="16" y1="9" x2="22" y2="15"/>"#,
        },
        Icon::SpeakerWave1 => IconSpec {
            id: 1,
            sf_symbol: Some("speaker.wave.1.fill"),
            svg_body: r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/>"#,
        },
        Icon::SpeakerWave2 => IconSpec {
            id: 2,
            sf_symbol: Some("speaker.wave.2.fill"),
            svg_body: r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M14.8 9.2a4 4 0 0 1 0 5.6"/><path d="M17.8 6.8a7.5 7.5 0 0 1 0 10.4"/>"#,
        },
        Icon::SpeakerWave3 => IconSpec {
            id: 3,
            sf_symbol: Some("speaker.wave.3.fill"),
            svg_body: r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M14.5 9.5a3.5 3.5 0 0 1 0 5"/><path d="M17.2 7.2a6.8 6.8 0 0 1 0 9.6"/><path d="M19.8 4.8a10 10 0 0 1 0 14.4"/>"#,
        },
        Icon::Headphones => IconSpec {
            id: 4,
            sf_symbol: Some("headphones"),
            svg_body: r#"<path d="M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 18 0v7a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3"/>"#,
        },
        Icon::AirplayAudio => IconSpec {
            id: 5,
            sf_symbol: Some("airplayaudio"),
            svg_body: r#"<path d="M5 17H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2h-1"/><path d="m12 15 5 6H7l5-6Z"/>"#,
        },
        Icon::BluetoothWave => IconSpec {
            id: 6,
            sf_symbol: None,
            svg_body: r#"<path d="m7 7 10 10-5 5V2l5 5L7 17"/>"#,
        },
        Icon::Display => IconSpec {
            id: 7,
            sf_symbol: Some("display"),
            svg_body: r#"<rect x="2" y="3" width="20" height="14" rx="2"/><line x1="8" y1="21" x2="16" y2="21"/><line x1="12" y1="17" x2="12" y2="21"/>"#,
        },
        Icon::Iphone => IconSpec {
            id: 8,
            sf_symbol: Some("iphone"),
            svg_body: r#"<rect x="6" y="2" width="12" height="20" rx="2"/><line x1="12" y1="18" x2="12.01" y2="18"/>"#,
        },
        Icon::Mic => IconSpec {
            id: 9,
            sf_symbol: Some("mic.fill"),
            svg_body: r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" y1="19" x2="12" y2="22"/>"#,
        },
        Icon::HifiSpeaker => IconSpec {
            id: 10,
            sf_symbol: Some("hifispeaker.fill"),
            svg_body: r#"<rect x="4" y="2" width="16" height="20" rx="2"/><circle cx="12" cy="14" r="4"/><line x1="12" y1="6" x2="12.01" y2="6"/>"#,
        },
        Icon::Checkmark => IconSpec {
            id: 11,
            sf_symbol: Some("checkmark"),
            svg_body: r#"<path d="M20 6 9 17l-5-5"/>"#,
        },
        Icon::SunMax => IconSpec {
            id: 12,
            sf_symbol: Some("sun.max.fill"),
            svg_body: r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>"#,
        },
        Icon::SunMin => IconSpec {
            id: 13,
            sf_symbol: Some("sun.min.fill"),
            svg_body: r#"<circle cx="12" cy="12" r="5"/>"#,
        },
        Icon::Clock => IconSpec {
            id: 14,
            sf_symbol: Some("clock"),
            svg_body: r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#,
        },
        Icon::Wifi => IconSpec {
            id: 15,
            sf_symbol: Some("wifi"),
            svg_body: r#"<path d="M5 12.55a11 11 0 0 1 14.08 0"/><path d="M1.42 9a16 16 0 0 1 21.16 0"/><path d="M8.53 16.11a6 6 0 0 1 6.95 0"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#,
        },
        Icon::BatteryFull => IconSpec {
            id: 16,
            sf_symbol: Some("battery.100"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="10" height="4"/>"#,
        },
        Icon::Warning => IconSpec {
            id: 17,
            sf_symbol: Some("exclamationmark.triangle.fill"),
            svg_body: r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/>"#,
        },
        Icon::Settings => IconSpec {
            id: 18,
            sf_symbol: Some("gearshape"),
            svg_body: r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3"/><path d="M12 19v3"/><path d="M4.22 4.22l2.12 2.12"/><path d="M17.66 17.66l2.12 2.12"/><path d="M2 12h3"/><path d="M19 12h3"/><path d="M4.22 19.78l2.12-2.12"/><path d="M17.66 6.34l2.12-2.12"/>"#,
        },
        Icon::AntennaSlash => IconSpec {
            id: 19,
            sf_symbol: None,
            svg_body: r#"<path d="m17 17-5 5V12l-5 5"/><path d="m2 2 20 20"/><path d="M14.5 9.5 17 7l-5-5v4.5"/>"#,
        },
        Icon::Keyboard => IconSpec {
            id: 20,
            sf_symbol: Some("keyboard"),
            svg_body: r#"<rect x="2" y="5" width="20" height="14" rx="2"/><line x1="6" y1="9" x2="6.01" y2="9"/><line x1="10" y1="9" x2="10.01" y2="9"/><line x1="14" y1="9" x2="14.01" y2="9"/><line x1="18" y1="9" x2="18.01" y2="9"/><line x1="7" y1="15" x2="17" y2="15"/>"#,
        },
        Icon::Mouse => IconSpec {
            id: 21,
            sf_symbol: Some("computermouse"),
            svg_body: r#"<rect x="6" y="3" width="12" height="18" rx="6"/><line x1="12" y1="7" x2="12" y2="11"/>"#,
        },
        Icon::Watch => IconSpec {
            id: 22,
            sf_symbol: Some("applewatch"),
            svg_body: r#"<rect x="6" y="6" width="12" height="12" rx="3"/><path d="M9 6V3h6v3"/><path d="M9 18v3h6v-3"/>"#,
        },
        Icon::Ipad => IconSpec {
            id: 23,
            sf_symbol: Some("ipad"),
            svg_body: r#"<rect x="4" y="2" width="16" height="20" rx="2"/><line x1="12" y1="18" x2="12.01" y2="18"/>"#,
        },
        Icon::LockShield => IconSpec {
            id: 24,
            sf_symbol: Some("lock.shield"),
            svg_body: r#"<path d="M12 2 4 5v6c0 5 3.4 9.7 8 11 4.6-1.3 8-6 8-11V5l-8-3Z"/><rect x="9" y="11" width="6" height="4" rx="1"/><path d="M10 11V9a2 2 0 1 1 4 0v2"/>"#,
        },
        Icon::WifiSlash => IconSpec {
            id: 25,
            sf_symbol: Some("wifi.slash"),
            svg_body: r#"<line x1="2" y1="2" x2="22" y2="22"/><path d="M8.53 16.11a6 6 0 0 1 6.95 0"/><path d="M5 12.55a11 11 0 0 1 5.17-2.69"/><path d="M16.72 11.06a11 11 0 0 1 2.28 1.49"/><path d="M1.42 9a16 16 0 0 1 4.7-2.88"/><path d="M10.71 5.05A16 16 0 0 1 22.58 9"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#,
        },
        Icon::WifiWarning => IconSpec {
            id: 26,
            sf_symbol: Some("wifi.exclamationmark"),
            svg_body: r#"<path d="M5 12.55a11 11 0 0 1 14.08 0"/><path d="M1.42 9a16 16 0 0 1 21.16 0"/><line x1="12" y1="12" x2="12" y2="16"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#,
        },
        Icon::Refresh => IconSpec {
            id: 27,
            sf_symbol: Some("arrow.clockwise"),
            svg_body: r#"<path d="M21 12a9 9 0 1 1-2.64-6.36"/><polyline points="21 3 21 9 15 9"/>"#,
        },
        Icon::MusicNote => IconSpec {
            id: 28,
            sf_symbol: Some("music.note"),
            svg_body: r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#,
        },
        Icon::Play => IconSpec {
            id: 29,
            sf_symbol: Some("play.fill"),
            svg_body: r#"<polygon points="6 4 20 12 6 20 6 4"/>"#,
        },
        Icon::Pause => IconSpec {
            id: 30,
            sf_symbol: Some("pause.fill"),
            svg_body: r#"<rect x="6" y="4" width="4" height="16" rx="1"/><rect x="14" y="4" width="4" height="16" rx="1"/>"#,
        },
        Icon::Forward => IconSpec {
            id: 31,
            sf_symbol: Some("forward.fill"),
            svg_body: r#"<polygon points="4 5 13 12 4 19 4 5"/><polygon points="13 5 22 12 13 19 13 5"/>"#,
        },
        Icon::Backward => IconSpec {
            id: 32,
            sf_symbol: Some("backward.fill"),
            svg_body: r#"<polygon points="20 5 11 12 20 19 20 5"/><polygon points="11 5 2 12 11 19 11 5"/>"#,
        },
        Icon::Battery75 => IconSpec {
            id: 33,
            sf_symbol: Some("battery.75"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="7.5" height="4"/>"#,
        },
        Icon::Battery50 => IconSpec {
            id: 34,
            sf_symbol: Some("battery.50"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="5" height="4"/>"#,
        },
        Icon::Battery25 => IconSpec {
            id: 35,
            sf_symbol: Some("battery.25"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="2.5" height="4"/>"#,
        },
        Icon::Battery0 => IconSpec {
            id: 36,
            sf_symbol: Some("battery.0"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/>"#,
        },
        Icon::BatteryCharging => IconSpec {
            id: 37,
            sf_symbol: Some("battery.100.bolt"),
            svg_body: r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><polyline points="11 9 8.5 12 11.5 12 9 15"/>"#,
        },
        Icon::Bolt => IconSpec {
            id: 38,
            sf_symbol: Some("bolt.fill"),
            svg_body: r#"<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>"#,
        },
        Icon::Moon => IconSpec {
            id: 39,
            sf_symbol: Some("moon.fill"),
            svg_body: r#"<path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79Z"/>"#,
        },
        Icon::CupSaucer => IconSpec {
            id: 40,
            sf_symbol: Some("cup.and.saucer.fill"),
            svg_body: r#"<path d="M17 8h1a4 4 0 0 1 0 8h-1"/><path d="M3 8h14v9a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V8Z"/>"#,
        },
        Icon::Lock => IconSpec {
            id: 41,
            sf_symbol: Some("lock.fill"),
            svg_body: r#"<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#,
        },
        Icon::Power => IconSpec {
            id: 42,
            sf_symbol: Some("power"),
            svg_body: r#"<path d="M18.36 6.64a9 9 0 1 1-12.73 0"/><line x1="12" y1="2" x2="12" y2="12"/>"#,
        },
        Icon::RotateCcw => IconSpec {
            id: 43,
            sf_symbol: Some("arrow.counterclockwise"),
            svg_body: r#"<path d="M3 12a9 9 0 1 0 2.64-6.36"/><polyline points="3 3 3 9 9 9"/>"#,
        },
        Icon::Cat => IconSpec {
            id: 44,
            sf_symbol: Some("cat.fill"),
            svg_body: r#"<path d="M12 5c.67 0 1.35.09 2 .26 1.78-2 5.03-2.84 6.42-2.26 1.4.58-.42 7-.42 7 .57 1.07 1 2.24 1 3.44C21 17.9 16.97 21 12 21s-9-3-9-7.56c0-1.25.5-2.4 1-3.44 0 0-1.89-6.42-.5-7 1.39-.58 4.72.23 6.5 2.23A9.04 9.04 0 0 1 12 5Z"/><path d="M8 14v.5"/><path d="M16 14v.5"/><path d="M11.25 16.25h1.5L12 17l-.75-.75Z"/>"#,
        },
        Icon::Dot => IconSpec {
            id: 45,
            sf_symbol: None,
            svg_body: r##"<circle cx="12" cy="12" r="10" fill="#ffffff" stroke="none"/>"##,
        },
        Icon::Cloud => IconSpec {
            id: 46,
            sf_symbol: Some("cloud.fill"),
            svg_body: r#"<path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"/>"#,
        },
        Icon::CloudSun => IconSpec {
            id: 47,
            sf_symbol: Some("cloud.sun.fill"),
            svg_body: r#"<path d="M12 2v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="M20 12h2"/><path d="m19.07 4.93-1.41 1.41"/><path d="M15.947 12.65a4 4 0 0 0-5.925-4.128"/><path d="M13 22H7a5 5 0 1 1 4.9-6H13a3 3 0 0 1 0 6Z"/>"#,
        },
        Icon::CloudRain => IconSpec {
            id: 48,
            sf_symbol: Some("cloud.rain.fill"),
            svg_body: r#"<path d="M4 14.899A7 7 0 1 1 15.71 8h1.79a4.5 4.5 0 0 1 2.5 8.242"/><path d="M16 14v6"/><path d="M8 14v6"/><path d="M12 16v6"/>"#,
        },
        Icon::CloudSnow => IconSpec {
            id: 49,
            sf_symbol: Some("cloud.snow.fill"),
            svg_body: r#"<path d="M4 14.899A7 7 0 1 1 15.71 8h1.79a4.5 4.5 0 0 1 2.5 8.242"/><path d="M8 15h.01"/><path d="M8 19h.01"/><path d="M12 17h.01"/><path d="M12 21h.01"/><path d="M16 15h.01"/><path d="M16 19h.01"/>"#,
        },
        Icon::CloudBolt => IconSpec {
            id: 50,
            sf_symbol: Some("cloud.bolt.fill"),
            svg_body: r#"<path d="M6 16.326A7 7 0 1 1 15.71 8h1.79a4.5 4.5 0 0 1 .5 8.973"/><path d="m13 12-3 5h4l-3 5"/>"#,
        },
        Icon::CloudFog => IconSpec {
            id: 51,
            sf_symbol: Some("cloud.fog.fill"),
            svg_body: r#"<path d="M4 14.899A7 7 0 1 1 15.71 8h1.79a4.5 4.5 0 0 1 2.5 8.242"/><path d="M16 17H7"/><path d="M17 21H9"/>"#,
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

/// Bounded raster cache for fallback Lucide stroke SVG icons and sparkline curves.
#[derive(Default)]
pub struct IconCache {
    entries: BTreeMap<IconCacheKey, Pixels>,
    sparklines: BTreeMap<SparklineCacheKey, Pixels>,
}

impl IconCache {
    /// Creates an empty icon cache.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            sparklines: BTreeMap::new(),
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
        self.sparklines.clear();
    }

    /// Verifies icon and sparkline cache size, key range, and raster pixel invariants.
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
        ensure(
            self.sparklines.len() <= SPARKLINE_CACHE_LIMIT,
            "IconCache",
            || {
                format!(
                    "sparklines {} > {SPARKLINE_CACHE_LIMIT}",
                    self.sparklines.len()
                )
            },
        )?;
        for (&(_, _, w_px, h_px), pixels) in &self.sparklines {
            ensure(
                w_px > 0
                    && h_px > 0
                    && w_px <= MAX_SPARKLINE_RASTER_PX
                    && h_px <= MAX_SPARKLINE_RASTER_PX,
                "IconCache",
                || format!("invalid sparkline cache key size {w_px}x{h_px}"),
            )?;
            let (w, h) = pixels.size();
            ensure(
                w > 0 && h > 0 && w <= MAX_SPARKLINE_RASTER_PX && h <= MAX_SPARKLINE_RASTER_PX,
                "IconCache",
                || format!("invalid sparkline raster size {w}x{h}"),
            )?;
        }
        Ok(())
    }
}

fn tinted_pixels(w: f32, h: f32, pixels: &Pixels, color: Color) -> El {
    el().size(w, h)
        .shrink_by(0.0)
        .pixels_fit(pixels, SurfaceFit::Fit)
        .pixels_tint(color)
}

/// Renders a typed SDK [`Icon`] into a Rune [`El`] using an explicit [`IconCache`].
#[must_use]
pub fn render_icon_with_cache(
    cache: &mut IconCache,
    icon: Icon,
    size: f32,
    color: Color,
    symbols: Option<&SymbolResolver>,
) -> El {
    let size = clamp_icon_size(size);
    if icon == Icon::Dot {
        return el()
            .size(size, size)
            .shrink_by(0.0)
            .radius(size * 0.5)
            .fill(color);
    }
    let spec = icon_spec(icon);

    if let Some(resolver) = symbols
        && let Some(name) = spec.sf_symbol
        && let Some(img) = resolver(name, size)
    {
        let pixels = img.pixels();
        let (w, h) = symbol_dimensions(size, pixels.size());
        return tinted_pixels(w, h, pixels, color);
    }

    let px = raster_px(size);
    let key = (spec.id, px);
    if let Some(pixels) = cache.entries.get(&key) {
        return tinted_pixels(size, size, pixels, color);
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
            tinted_pixels(size, size, &pixels, color)
        }
        Err(_) => el()
            .size((size * 0.6).max(4.0), (size * 0.6).max(4.0))
            .radius(size * 0.3)
            .fill(color),
    }
}

fn clamp_sparkline_size(width: f32, height: f32) -> (f32, f32) {
    let w = if width.is_finite() {
        width.clamp(MIN_SPARKLINE_W, MAX_SPARKLINE_W)
    } else {
        268.0
    };
    let h = if height.is_finite() {
        height.clamp(MIN_SPARKLINE_H, MAX_SPARKLINE_H)
    } else {
        68.0
    };
    (w, h)
}

fn hash_sparkline_values(values: &[f32]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &v in values {
        let bits = if !v.is_finite() {
            0x7fc0_0000u32
        } else if v == 0.0 {
            0.0f32.to_bits()
        } else {
            v.to_bits()
        };
        for byte in bits.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

fn build_sparkline_svg(values: &[f32], w: f32, h: f32) -> Option<String> {
    let finite: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.len() < 2 {
        return None;
    }
    let mut min_v = finite[0];
    let mut max_v = finite[0];
    for &v in &finite[1..] {
        if v < min_v {
            min_v = v;
        }
        if v > max_v {
            max_v = v;
        }
    }
    let pad_x = 4.0f32;
    let pad_y = 6.0f32;
    let plot_w = (w - pad_x * 2.0).max(1.0);
    let plot_h = (h - pad_y * 2.0).max(1.0);
    let span = max_v - min_v;
    let denom = (finite.len() - 1) as f32;
    let pts: Vec<(f32, f32)> = finite
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let x = pad_x + plot_w * (i as f32 / denom);
            let y = if span.abs() < 1e-4 {
                h * 0.5
            } else {
                pad_y + plot_h * (1.0 - (v - min_v) / span)
            };
            (x, y)
        })
        .collect();

    let mut path = String::with_capacity(pts.len() * 42);
    write!(path, "M {:.2} {:.2}", pts[0].0, pts[0].1).ok()?;
    for i in 0..(pts.len() - 1) {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(pts.len() - 1)];
        let lo_y = p1.1.min(p2.1);
        let hi_y = p1.1.max(p2.1);
        let c1x = p1.0 + (p2.0 - p0.0) / 6.0;
        let c1y = (p1.1 + (p2.1 - p0.1) / 6.0).clamp(lo_y, hi_y);
        let c2x = p2.0 - (p3.0 - p1.0) / 6.0;
        let c2y = (p2.1 - (p3.1 - p1.1) / 6.0).clamp(lo_y, hi_y);
        write!(
            path,
            " C {:.2} {:.2}, {:.2} {:.2}, {:.2} {:.2}",
            c1x, c1y, c2x, c2y, p2.0, p2.1
        )
        .ok()?;
    }

    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.0} {h:.0}" fill="none"><path d="{path}" stroke="#ffffff" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
    ))
}

/// Renders a smooth cubic-bezier sparkline into a Retina-crisp cached Rune [`El`].
#[must_use]
pub fn render_sparkline_with_cache(
    cache: &mut IconCache,
    values: &[f32],
    width: f32,
    height: f32,
    color: Color,
) -> El {
    let (w, h) = clamp_sparkline_size(width, height);
    let w_px = (w * 2.0)
        .round()
        .clamp(MIN_RASTER_PX as f32, MAX_SPARKLINE_RASTER_PX as f32) as u32;
    let h_px = (h * 2.0)
        .round()
        .clamp(MIN_RASTER_PX as f32, MAX_SPARKLINE_RASTER_PX as f32) as u32;
    let key = (hash_sparkline_values(values), values.len(), w_px, h_px);
    if let Some(pixels) = cache.sparklines.get(&key) {
        return tinted_pixels(w, h, pixels, color);
    }
    let Some(svg) = build_sparkline_svg(values, w, h) else {
        return el().size(w, h).shrink_by(0.0);
    };
    let max_side = w_px.max(h_px);
    let opts = SvgRasterOptions::new(max_side);
    match svg_rgba_with_options(svg.as_bytes(), &opts) {
        Ok((rw, rh, rgba)) => {
            let pixels = Pixels::from_rgba(rw, rh, rgba);
            if cache.sparklines.len() >= SPARKLINE_CACHE_LIMIT {
                cache.sparklines.clear();
            }
            cache.sparklines.insert(key, pixels.clone());
            tinted_pixels(w, h, &pixels, color)
        }
        Err(_) => el().size(w, h).shrink_by(0.0),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::ImageCache;
    use tear_pbt::prelude::*;

    use super::*;

    const ALL_ICONS: [Icon; ICON_COUNT] = [
        Icon::SpeakerSlash,
        Icon::SpeakerWave1,
        Icon::SpeakerWave2,
        Icon::SpeakerWave3,
        Icon::Headphones,
        Icon::AirplayAudio,
        Icon::BluetoothWave,
        Icon::Display,
        Icon::Iphone,
        Icon::Mic,
        Icon::HifiSpeaker,
        Icon::Checkmark,
        Icon::SunMax,
        Icon::SunMin,
        Icon::Clock,
        Icon::Wifi,
        Icon::BatteryFull,
        Icon::Warning,
        Icon::Settings,
        Icon::AntennaSlash,
        Icon::Keyboard,
        Icon::Mouse,
        Icon::Watch,
        Icon::Ipad,
        Icon::LockShield,
        Icon::WifiSlash,
        Icon::WifiWarning,
        Icon::Refresh,
        Icon::MusicNote,
        Icon::Play,
        Icon::Pause,
        Icon::Forward,
        Icon::Backward,
        Icon::Battery75,
        Icon::Battery50,
        Icon::Battery25,
        Icon::Battery0,
        Icon::BatteryCharging,
        Icon::Bolt,
        Icon::Moon,
        Icon::CupSaucer,
        Icon::Lock,
        Icon::Power,
        Icon::RotateCcw,
        Icon::Cat,
        Icon::Dot,
        Icon::Cloud,
        Icon::CloudSun,
        Icon::CloudRain,
        Icon::CloudSnow,
        Icon::CloudBolt,
        Icon::CloudFog,
    ];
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

    #[tear_pbt::test]
    fn render_sparkline_handles_hostile_floats_and_caches_safely() {
        let hostile = gens::constant_from([
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -40.0,
            -0.0,
            0.0,
            6.5,
            7.0,
            1e5,
        ]);
        let g = gens::tuple((gens::vec(hostile.clone(), 0..=8), hostile.clone(), hostile));
        property(g, |_cx, (values, w, h)| {
            let mut cache = IconCache::new();
            let color = Color::srgba_u8(255, 255, 255, 220);
            let _el = render_sparkline_with_cache(&mut cache, &values, w, h, color);
            let _el2 = render_sparkline_with_cache(&mut cache, &values, w, h, color);
            prop_assert!(cache.check_invariants().is_ok());
            let finite_count = values.iter().filter(|v| v.is_finite()).count();
            if finite_count < 2 {
                prop_assert!(cache.sparklines.is_empty());
            } else {
                prop_assert_eq!(cache.sparklines.len(), 1);
            }
        })
        .check();
    }
}
