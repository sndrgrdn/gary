//! Lucide-style stroke SVG definitions and Rune rasterizer for typed WIT icons.

use std::cell::RefCell;
use std::collections::BTreeMap;

use rune::{Color, El, Pixels, SurfaceFit, SvgRasterOptions, el, svg_rgba_with_options};

use crate::lower::SymbolResolver;
use crate::slot::gary::plugin::ui;

const ICON_CACHE_LIMIT: usize = 256;

type IconCacheKey = (u8, u32, [u8; 3]);

thread_local! {
    static ICON_CACHE: RefCell<BTreeMap<IconCacheKey, Pixels>> =
        const { RefCell::new(BTreeMap::new()) };
}

fn linear_channel_to_srgb_u8(c: f32) -> u8 {
    let c = crate::clamp_unit(c);
    let s = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn color_to_srgb_rgb(color: Color) -> [u8; 3] {
    [
        linear_channel_to_srgb_u8(color.r),
        linear_channel_to_srgb_u8(color.g),
        linear_channel_to_srgb_u8(color.b),
    ]
}

const fn icon_cache_key(icon: ui::Icon) -> u8 {
    match icon {
        ui::Icon::SpeakerSlash => 0,
        ui::Icon::SpeakerWave1 => 1,
        ui::Icon::SpeakerWave2 | ui::Icon::SpeakerWave3 => 2,
        ui::Icon::Headphones => 3,
        ui::Icon::AirplayAudio => 4,
        ui::Icon::BluetoothWave => 5,
        ui::Icon::Display => 6,
        ui::Icon::Iphone => 7,
        ui::Icon::Mic => 8,
        ui::Icon::HifiSpeaker => 9,
        ui::Icon::Checkmark => 10,
        ui::Icon::SunMax => 11,
        ui::Icon::SunMin => 12,
        ui::Icon::Clock => 13,
        ui::Icon::Wifi => 14,
        ui::Icon::BatteryFull => 15,
        ui::Icon::Warning => 16,
        ui::Icon::Settings => 17,
        ui::Icon::AntennaSlash => 18,
        ui::Icon::Keyboard => 19,
        ui::Icon::Mouse => 20,
        ui::Icon::Watch => 21,
        ui::Icon::Ipad => 22,
        ui::Icon::LockShield => 23,
        ui::Icon::WifiSlash => 24,
        ui::Icon::WifiWarning => 25,
        ui::Icon::Refresh => 26,
        ui::Icon::MusicNote => 27,
        ui::Icon::Play => 28,
        ui::Icon::Pause => 29,
        ui::Icon::Forward => 30,
        ui::Icon::Backward => 31,
        ui::Icon::Battery75 => 32,
        ui::Icon::Battery50 => 33,
        ui::Icon::Battery25 => 34,
        ui::Icon::Battery0 => 35,
        ui::Icon::BatteryCharging => 36,
        ui::Icon::Bolt => 37,
        ui::Icon::Moon => 38,
        ui::Icon::CupSaucer => 39,
        ui::Icon::Lock => 40,
        ui::Icon::Power => 41,
        ui::Icon::RotateCcw => 42,
    }
}

fn sf_symbol_name(icon: ui::Icon) -> &'static str {
    match icon {
        ui::Icon::SpeakerSlash => "speaker.slash.fill",
        ui::Icon::SpeakerWave1 => "speaker.wave.1.fill",
        ui::Icon::SpeakerWave2 => "speaker.wave.2.fill",
        ui::Icon::SpeakerWave3 => "speaker.wave.3.fill",
        ui::Icon::Headphones => "headphones",
        ui::Icon::AirplayAudio => "airplayaudio",
        ui::Icon::BluetoothWave => "dot.radiowaves.left.and.right",
        ui::Icon::Display => "display",
        ui::Icon::Iphone => "iphone",
        ui::Icon::Mic => "mic.fill",
        ui::Icon::HifiSpeaker => "hifispeaker.fill",
        ui::Icon::Checkmark => "checkmark",
        ui::Icon::SunMax => "sun.max.fill",
        ui::Icon::SunMin => "sun.min.fill",
        ui::Icon::Clock => "clock",
        ui::Icon::Wifi => "wifi",
        ui::Icon::BatteryFull => "battery.100",
        ui::Icon::Warning => "exclamationmark.triangle.fill",
        ui::Icon::Settings => "gearshape",
        ui::Icon::AntennaSlash => "antenna.radiowaves.left.and.right.slash",
        ui::Icon::Keyboard => "keyboard",
        ui::Icon::Mouse => "computermouse",
        ui::Icon::Watch => "applewatch",
        ui::Icon::Ipad => "ipad",
        ui::Icon::LockShield => "lock.shield",
        ui::Icon::WifiSlash => "wifi.slash",
        ui::Icon::WifiWarning => "wifi.exclamationmark",
        ui::Icon::Refresh => "arrow.clockwise",
        ui::Icon::MusicNote => "music.note",
        ui::Icon::Play => "play.fill",
        ui::Icon::Pause => "pause.fill",
        ui::Icon::Forward => "forward.fill",
        ui::Icon::Backward => "backward.fill",
        ui::Icon::Battery75 => "battery.75",
        ui::Icon::Battery50 => "battery.50",
        ui::Icon::Battery25 => "battery.25",
        ui::Icon::Battery0 => "battery.0",
        ui::Icon::BatteryCharging => "battery.100.bolt",
        ui::Icon::Bolt => "bolt.fill",
        ui::Icon::Moon => "moon.fill",
        ui::Icon::CupSaucer => "cup.and.saucer.fill",
        ui::Icon::Lock => "lock.fill",
        ui::Icon::Power => "power",
        ui::Icon::RotateCcw => "arrow.counterclockwise",
    }
}

fn icon_svg_body(icon: ui::Icon) -> &'static str {
    match icon {
        ui::Icon::SpeakerSlash => {
            r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><line x1="22" y1="9" x2="16" y2="15"/><line x1="16" y1="9" x2="22" y2="15"/>"#
        }
        ui::Icon::SpeakerWave1 => {
            r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/>"#
        }
        ui::Icon::SpeakerWave2 | ui::Icon::SpeakerWave3 => {
            r#"<path d="M11 5 6 9H2v6h4l5 4V5Z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/><path d="M19.07 4.93a10 10 0 0 1 0 14.14"/>"#
        }
        ui::Icon::Headphones => {
            r#"<path d="M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 18 0v7a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3"/>"#
        }
        ui::Icon::AirplayAudio => {
            r#"<path d="M5 17H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2h-1"/><path d="m12 15 5 6H7l5-6Z"/>"#
        }
        ui::Icon::BluetoothWave => r#"<path d="m7 7 10 10-5 5V2l5 5L7 17"/>"#,
        ui::Icon::Display => {
            r#"<rect x="2" y="3" width="20" height="14" rx="2"/><line x1="8" y1="21" x2="16" y2="21"/><line x1="12" y1="17" x2="12" y2="21"/>"#
        }
        ui::Icon::Iphone => {
            r#"<rect x="6" y="2" width="12" height="20" rx="2"/><line x1="12" y1="18" x2="12.01" y2="18"/>"#
        }
        ui::Icon::Mic => {
            r#"<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" y1="19" x2="12" y2="22"/>"#
        }
        ui::Icon::HifiSpeaker => {
            r#"<rect x="4" y="2" width="16" height="20" rx="2"/><circle cx="12" cy="14" r="4"/><line x1="12" y1="6" x2="12.01" y2="6"/>"#
        }
        ui::Icon::Checkmark => r#"<path d="M20 6 9 17l-5-5"/>"#,
        ui::Icon::SunMax => {
            r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>"#
        }
        ui::Icon::SunMin => r#"<circle cx="12" cy="12" r="5"/>"#,
        ui::Icon::Clock => r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#,
        ui::Icon::Wifi => {
            r#"<path d="M5 12.55a11 11 0 0 1 14.08 0"/><path d="M1.42 9a16 16 0 0 1 21.16 0"/><path d="M8.53 16.11a6 6 0 0 1 6.95 0"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#
        }
        ui::Icon::BatteryFull => {
            r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="10" height="4"/>"#
        }
        ui::Icon::Warning => {
            r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/>"#
        }
        ui::Icon::Settings => {
            r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3"/><path d="M12 19v3"/><path d="M4.22 4.22l2.12 2.12"/><path d="M17.66 17.66l2.12 2.12"/><path d="M2 12h3"/><path d="M19 12h3"/><path d="M4.22 19.78l2.12-2.12"/><path d="M17.66 6.34l2.12-2.12"/>"#
        }
        ui::Icon::AntennaSlash => {
            r#"<path d="M4.9 4.9 19.1 19.1"/><path d="M16.24 7.76a6 6 0 0 1 0 8.49"/><path d="M7.76 16.24a6 6 0 0 1 0-8.49"/><circle cx="12" cy="12" r="1"/>"#
        }
        ui::Icon::Keyboard => {
            r#"<rect x="2" y="5" width="20" height="14" rx="2"/><line x1="6" y1="9" x2="6.01" y2="9"/><line x1="10" y1="9" x2="10.01" y2="9"/><line x1="14" y1="9" x2="14.01" y2="9"/><line x1="18" y1="9" x2="18.01" y2="9"/><line x1="7" y1="15" x2="17" y2="15"/>"#
        }
        ui::Icon::Mouse => {
            r#"<rect x="6" y="3" width="12" height="18" rx="6"/><line x1="12" y1="7" x2="12" y2="11"/>"#
        }
        ui::Icon::Watch => {
            r#"<rect x="6" y="6" width="12" height="12" rx="3"/><path d="M9 6V3h6v3"/><path d="M9 18v3h6v-3"/>"#
        }
        ui::Icon::Ipad => {
            r#"<rect x="4" y="2" width="16" height="20" rx="2"/><line x1="12" y1="18" x2="12.01" y2="18"/>"#
        }
        ui::Icon::LockShield => {
            r#"<path d="M12 2 4 5v6c0 5 3.4 9.7 8 11 4.6-1.3 8-6 8-11V5l-8-3Z"/><rect x="9" y="11" width="6" height="4" rx="1"/><path d="M10 11V9a2 2 0 1 1 4 0v2"/>"#
        }
        ui::Icon::WifiSlash => {
            r#"<line x1="2" y1="2" x2="22" y2="22"/><path d="M8.53 16.11a6 6 0 0 1 6.95 0"/><path d="M5 12.55a11 11 0 0 1 5.17-2.69"/><path d="M16.72 11.06a11 11 0 0 1 2.28 1.49"/><path d="M1.42 9a16 16 0 0 1 4.7-2.88"/><path d="M10.71 5.05A16 16 0 0 1 22.58 9"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#
        }
        ui::Icon::WifiWarning => {
            r#"<path d="M5 12.55a11 11 0 0 1 14.08 0"/><path d="M1.42 9a16 16 0 0 1 21.16 0"/><line x1="12" y1="12" x2="12" y2="16"/><line x1="12" y1="20" x2="12.01" y2="20"/>"#
        }
        ui::Icon::Refresh => {
            r#"<path d="M21 12a9 9 0 1 1-2.64-6.36"/><polyline points="21 3 21 9 15 9"/>"#
        }
        ui::Icon::MusicNote => {
            r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#
        }
        ui::Icon::Play => r#"<polygon points="6 4 20 12 6 20 6 4"/>"#,
        ui::Icon::Pause => {
            r#"<rect x="6" y="4" width="4" height="16" rx="1"/><rect x="14" y="4" width="4" height="16" rx="1"/>"#
        }
        ui::Icon::Forward => {
            r#"<polygon points="4 5 13 12 4 19 4 5"/><polygon points="13 5 22 12 13 19 13 5"/>"#
        }
        ui::Icon::Backward => {
            r#"<polygon points="20 5 11 12 20 19 20 5"/><polygon points="11 5 2 12 11 19 11 5"/>"#
        }
        ui::Icon::Battery75 => {
            r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="7.5" height="4"/>"#
        }
        ui::Icon::Battery50 => {
            r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="5" height="4"/>"#
        }
        ui::Icon::Battery25 => {
            r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><rect x="5" y="10" width="2.5" height="4"/>"#
        }
        ui::Icon::Battery0 => {
            r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/>"#
        }
        ui::Icon::BatteryCharging => {
            r#"<rect x="2" y="7" width="16" height="10" rx="2"/><line x1="22" y1="11" x2="22" y2="13"/><polyline points="11 9 8.5 12 11.5 12 9 15"/>"#
        }
        ui::Icon::Bolt => r#"<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/>"#,
        ui::Icon::Moon => r#"<path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79Z"/>"#,
        ui::Icon::CupSaucer => {
            r#"<path d="M17 8h1a4 4 0 0 1 0 8h-1"/><path d="M3 8h14v9a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V8Z"/>"#
        }
        ui::Icon::Lock => {
            r#"<rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#
        }
        ui::Icon::Power => {
            r#"<path d="M18.36 6.64a9 9 0 1 1-12.73 0"/><line x1="12" y1="2" x2="12" y2="12"/>"#
        }
        ui::Icon::RotateCcw => {
            r#"<path d="M3 12a9 9 0 1 0 2.64-6.36"/><polyline points="3 3 3 9 9 9"/>"#
        }
    }
}

pub(crate) fn render_icon(
    icon: ui::Icon,
    size: f32,
    color: Color,
    symbols: Option<&SymbolResolver>,
) -> El {
    if let Some(resolver) = symbols
        && let Some(img) = resolver(sf_symbol_name(icon), size)
    {
        return el()
            .size(size, size)
            .shrink_by(0.0)
            .pixels_fit(img.pixels(), SurfaceFit::Fit)
            .pixels_tint(color);
    }

    let rgb = color_to_srgb_rgb(color);
    let px = (size * 2.0).round().max(16.0) as u32;
    let key = (icon_cache_key(icon), px, rgb);
    let cached = ICON_CACHE.with(|cache| cache.borrow().get(&key).cloned());
    if let Some(pixels) = cached {
        return el()
            .size(size, size)
            .shrink_by(0.0)
            .pixels_fit(&pixels, SurfaceFit::Fit);
    }

    let hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
    let body = icon_svg_body(icon);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="{hex}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    );
    let opts = SvgRasterOptions::new(px);
    match svg_rgba_with_options(svg.as_bytes(), &opts) {
        Ok((w, h, rgba)) => {
            let pixels = Pixels::from_rgba(w, h, rgba);
            ICON_CACHE.with(|cache| {
                let mut map = cache.borrow_mut();
                if map.len() >= ICON_CACHE_LIMIT {
                    map.clear();
                }
                map.insert(key, pixels.clone());
            });
            el().size(size, size)
                .shrink_by(0.0)
                .pixels_fit(&pixels, SurfaceFit::Fit)
        }
        Err(_) => el()
            .size((size * 0.6).max(4.0), (size * 0.6).max(4.0))
            .radius(size * 0.3)
            .fill(color),
    }
}
