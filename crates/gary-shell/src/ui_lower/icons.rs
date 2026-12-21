//! SF Symbol lookup table and bounded raster cache for the two custom SDK SVG icons.

use std::collections::BTreeMap;

use gary_plugin_sdk::Icon;
use gary_types::{InvariantViolation, ensure};
use rune::{Color, El, Pixels, SurfaceFit, SvgRasterOptions, el, svg_rgba_with_options};

use super::SymbolResolver;
use super::sparkline::SparklineCache;

const ICON_CACHE_LIMIT: usize = 256;
pub(crate) const MIN_ICON_SIZE: f32 = 4.0;
pub(crate) const MAX_ICON_SIZE: f32 = 128.0;
pub(crate) const DEFAULT_ICON_SIZE: f32 = 14.0;
pub(super) const MIN_RASTER_PX: u32 = 16;
const MAX_RASTER_PX: u32 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum CustomSvgIcon {
    BluetoothWave,
    AntennaSlash,
}

impl CustomSvgIcon {
    const fn svg_body(self) -> &'static str {
        match self {
            Self::BluetoothWave => r#"<path d="m7 7 10 10-5 5V2l5 5L7 17"/>"#,
            Self::AntennaSlash => {
                r#"<path d="m17 17-5 5V12l-5 5"/><path d="m2 2 20 20"/><path d="M14.5 9.5 17 7l-5-5v4.5"/>"#
            }
        }
    }
}

type IconCacheKey = (CustomSvgIcon, u32);

const fn sf_symbol(icon: Icon) -> Option<&'static str> {
    match icon {
        Icon::SpeakerSlash => Some("speaker.slash.fill"),
        Icon::SpeakerWave1 => Some("speaker.wave.1.fill"),
        Icon::SpeakerWave2 => Some("speaker.wave.2.fill"),
        Icon::SpeakerWave3 => Some("speaker.wave.3.fill"),
        Icon::Headphones => Some("headphones"),
        Icon::AirplayAudio => Some("airplayaudio"),
        Icon::BluetoothWave => None,
        Icon::Display => Some("display"),
        Icon::Iphone => Some("iphone"),
        Icon::Mic => Some("mic.fill"),
        Icon::HifiSpeaker => Some("hifispeaker.fill"),
        Icon::Checkmark => Some("checkmark"),
        Icon::SunMax => Some("sun.max.fill"),
        Icon::SunMin => Some("sun.min.fill"),
        Icon::Clock => Some("clock"),
        Icon::Wifi => Some("wifi"),
        Icon::BatteryFull => Some("battery.100"),
        Icon::Warning => Some("exclamationmark.triangle.fill"),
        Icon::Settings => Some("gearshape"),
        Icon::AntennaSlash => None,
        Icon::Keyboard => Some("keyboard"),
        Icon::Mouse => Some("computermouse"),
        Icon::Watch => Some("applewatch"),
        Icon::Ipad => Some("ipad"),
        Icon::LockShield => Some("lock.shield"),
        Icon::WifiSlash => Some("wifi.slash"),
        Icon::WifiWarning => Some("wifi.exclamationmark"),
        Icon::Refresh => Some("arrow.clockwise"),
        Icon::MusicNote => Some("music.note"),
        Icon::Play => Some("play.fill"),
        Icon::Pause => Some("pause.fill"),
        Icon::Forward => Some("forward.fill"),
        Icon::Backward => Some("backward.fill"),
        Icon::Battery75 => Some("battery.75"),
        Icon::Battery50 => Some("battery.50"),
        Icon::Battery25 => Some("battery.25"),
        Icon::Battery0 => Some("battery.0"),
        Icon::BatteryCharging => Some("battery.100.bolt"),
        Icon::Bolt => Some("bolt.fill"),
        Icon::Moon => Some("moon.fill"),
        Icon::CupSaucer => Some("cup.and.saucer.fill"),
        Icon::Lock => Some("lock.fill"),
        Icon::Power => Some("power"),
        Icon::RotateCcw => Some("arrow.counterclockwise"),
        Icon::Cat => Some("cat.fill"),
        Icon::Dot => None,
        Icon::Cloud => Some("cloud.fill"),
        Icon::CloudSun => Some("cloud.sun.fill"),
        Icon::CloudRain => Some("cloud.rain.fill"),
        Icon::CloudSnow => Some("cloud.snow.fill"),
        Icon::CloudBolt => Some("cloud.bolt.fill"),
        Icon::CloudFog => Some("cloud.fog.fill"),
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

/// Bounded raster cache for custom SVG icons (`BluetoothWave`, `AntennaSlash`) and sparklines.
#[derive(Default)]
pub struct IconCache {
    entries: BTreeMap<IconCacheKey, Pixels>,
    pub(super) sparklines: SparklineCache,
}

impl IconCache {
    /// Creates an empty icon cache.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            sparklines: SparklineCache::new(),
        }
    }

    /// Returns the number of cached custom SVG icon rasters.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true when the cache has no cached custom SVG icon rasters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Removes all cached icon and sparkline rasters.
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
                (MIN_RASTER_PX..=MAX_RASTER_PX).contains(&px),
                "IconCache",
                || format!("invalid icon cache key ({id:?}, {px})"),
            )?;
            let (w, h) = pixels.size();
            ensure(
                w > 0 && h > 0 && w <= MAX_RASTER_PX && h <= MAX_RASTER_PX,
                "IconCache",
                || format!("invalid icon raster size {w}x{h} for key ({id:?}, {px})"),
            )?;
        }
        self.sparklines.check_invariants()
    }
}

pub(super) fn tinted_pixels(w: f32, h: f32, pixels: &Pixels, color: Color) -> El {
    el().size(w, h)
        .shrink_by(0.0)
        .pixels_fit(pixels, SurfaceFit::Fit)
        .pixels_tint(color)
}

fn render_custom_svg(cache: &mut IconCache, custom: CustomSvgIcon, size: f32, color: Color) -> El {
    let px = raster_px(size);
    let key = (custom, px);
    if let Some(pixels) = cache.entries.get(&key) {
        return tinted_pixels(size, size, pixels, color);
    }

    let svg = build_svg(custom.svg_body());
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

/// Renders a typed SDK [`Icon`] into a Rune [`El`] using native SF Symbols or [`IconCache`].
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

    match icon {
        Icon::BluetoothWave => {
            return render_custom_svg(cache, CustomSvgIcon::BluetoothWave, size, color);
        }
        Icon::AntennaSlash => {
            return render_custom_svg(cache, CustomSvgIcon::AntennaSlash, size, color);
        }
        _ => {}
    }

    if let Some(resolver) = symbols
        && let Some(name) = sf_symbol(icon)
        && let Some(img) = resolver(name, size)
    {
        let pixels = img.pixels();
        let (w, h) = symbol_dimensions(size, pixels.size());
        return tinted_pixels(w, h, pixels, color);
    }

    el().size(size, size).shrink_by(0.0)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::ImageCache;
    use tear_pbt::prelude::*;

    use super::*;

    const ALL_ICONS: [Icon; 52] = [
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
            gens::usize_range(0..=(ALL_ICONS.len() - 1)),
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

            let is_custom = matches!(icon, Icon::BluetoothWave | Icon::AntennaSlash);
            prop_assert_eq!(sf_symbol(icon).is_some(), !is_custom && icon != Icon::Dot);
            prop_assert_eq!(cache.len(), usize::from(is_custom));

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
