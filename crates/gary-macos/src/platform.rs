//! Single macOS 27 Apple Silicon implementation of [`gary_types::Platform`].

use gary_types::{
    DiagnosticsSnapshot, DisplayId, DisplayInfo, DockEdge, MediaKey, PermissionsPort, Platform,
    RasterImage, SurfaceLayer, SystemSnapshot,
};

use crate::permissions::MacosPermissions;
use crate::{clipboard, display, spi, symbols, system, vision};

/// The single macOS 27 translation adapter ("the mapper") implementing [`Platform`].
#[derive(Debug, Default)]
pub struct MacosPlatform {
    permissions: MacosPermissions,
}

impl MacosPlatform {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            permissions: MacosPermissions::new(),
        }
    }

    /// Maps a macOS `NX_KEYTYPE_*` hardware media key code to Gary's pure [`MediaKey`].
    #[must_use]
    pub const fn media_key_from_nx_code(code: u32) -> Option<MediaKey> {
        match code {
            0 => Some(MediaKey::VolumeUp),
            1 => Some(MediaKey::VolumeDown),
            2 => Some(MediaKey::BrightnessUp),
            3 => Some(MediaKey::BrightnessDown),
            7 => Some(MediaKey::Mute),
            16 => Some(MediaKey::Play),
            17 | 19 => Some(MediaKey::Next),
            18 | 20 => Some(MediaKey::Previous),
            21 => Some(MediaKey::IlluminationUp),
            22 => Some(MediaKey::IlluminationDown),
            _ => None,
        }
    }

    fn parse_cg_display_id(display: Option<&DisplayId>) -> u32 {
        display
            .and_then(|id| id.as_str().strip_prefix("cg-"))
            .and_then(|num| num.parse::<u32>().ok())
            .unwrap_or_else(display::main_display_cg_id)
    }
}

impl Platform for MacosPlatform {
    fn permissions(&self) -> &dyn PermissionsPort {
        &self.permissions
    }

    fn window_level(&self, layer: SurfaceLayer) -> isize {
        match layer {
            SurfaceLayer::Desktop => -2_147_483_623,
            SurfaceLayer::Below => -1,
            SurfaceLayer::Normal => 0,
            SurfaceLayer::Top => 24,
            SurfaceLayer::Overlay => 25,
            SurfaceLayer::Notch => 26,
        }
    }

    fn snapshot_displays(&self) -> Vec<DisplayInfo> {
        display::snapshot_displays()
    }

    fn read_clipboard_text(&self) -> Option<String> {
        clipboard::read_text()
    }

    fn write_clipboard_text(&self, text: &str) -> bool {
        clipboard::write_text(text)
    }

    fn get_brightness(&self, display: Option<&DisplayId>) -> Option<f32> {
        spi::get_builtin_brightness(Self::parse_cg_display_id(display))
    }

    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool {
        spi::set_builtin_brightness(Self::parse_cg_display_id(display), level)
    }

    fn set_menubar_hidden(&self, hidden: bool) -> bool {
        spi::set_menubar_hidden(hidden)
    }

    fn get_dock_autohide(&self) -> Option<bool> {
        spi::get_dock_autohide()
    }

    fn set_dock_autohide(&self, enabled: bool) -> bool {
        spi::set_dock_autohide(enabled)
    }

    fn set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool {
        spi::set_dock_reserve(reserve)
    }

    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
        symbols::rasterize_sf_symbol(name, point_size, scale)
    }

    fn system_snapshot(&self) -> SystemSnapshot {
        system::system_snapshot()
    }

    fn diagnostics(&self) -> DiagnosticsSnapshot {
        DiagnosticsSnapshot {
            features: spi::probe_capabilities(),
            vision_available: vision::vision_requests_available(),
            symbols_available: symbols::rasterize_sf_symbol("battery.100", 14.0, 2).is_some(),
            display_count: display::snapshot_displays().len(),
        }
    }
}
