//! Desktop, display, dock, menu bar, wallpaper, tray, raster, and screen-capture fake state.

use std::path::Path;

use crate::color::Rgba;
use crate::geometry::{DisplayInfo, SurfaceLayer};
use crate::id::DisplayId;
use crate::invariant::{InvariantViolation, ensure};
use crate::platform::{
    DockEdge, RasterImage, ScreenArea, ScreenCaptureOptions, ScreenRecordOptions, TrayItem,
    TraySnapshot, WallpaperInfo,
};

use super::{FakeMutation, clamp_unit};

pub(super) struct DesktopState {
    pub(super) displays: Vec<DisplayInfo>,
    pub(super) brightness: f32,
    menubar_hidden: bool,
    pub(super) dock_autohide: bool,
    dock_reserve: Option<(DockEdge, f64)>,
    wallpaper_path: Option<String>,
    pub(super) wallpaper_band_avg: Rgba,
}

impl Default for DesktopState {
    fn default() -> Self {
        Self {
            displays: Vec::new(),
            brightness: 0.75,
            menubar_hidden: false,
            dock_autohide: false,
            dock_reserve: None,
            wallpaper_path: Some("/System/Library/Desktop Pictures/Solid.png".to_owned()),
            wallpaper_band_avg: Rgba::from_u8(24, 24, 28, 255),
        }
    }
}

impl DesktopState {
    pub(super) fn set_brightness(
        &mut self,
        display: Option<&DisplayId>,
        level: f32,
    ) -> FakeMutation {
        let clamped = clamp_unit(level);
        self.brightness = clamped;
        FakeMutation::SetBrightness(display.cloned(), clamped)
    }

    pub(super) fn set_menubar_hidden(&mut self, hidden: bool) -> FakeMutation {
        self.menubar_hidden = hidden;
        FakeMutation::SetMenuBarHidden(hidden)
    }

    pub(super) fn set_dock_autohide(&mut self, enabled: bool) -> FakeMutation {
        self.dock_autohide = enabled;
        FakeMutation::SetDockAutoHide(enabled)
    }

    pub(super) fn set_dock_reserve(&mut self, reserve: Option<(DockEdge, f64)>) -> FakeMutation {
        self.dock_reserve = reserve;
        FakeMutation::SetDockReserve(reserve)
    }

    pub(super) fn wallpapers(&self) -> Vec<WallpaperInfo> {
        vec![WallpaperInfo {
            display: "display-0".to_owned(),
            path: self.wallpaper_path.clone(),
        }]
    }

    pub(super) fn set_wallpaper(
        &mut self,
        path: &str,
        display: Option<&DisplayId>,
    ) -> FakeMutation {
        self.wallpaper_path = Some(path.to_owned());
        FakeMutation::SetWallpaper(path.to_owned(), display.cloned())
    }

    pub(super) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.brightness.is_finite() && (0.0..=1.0).contains(&self.brightness),
            "FakePlatform",
            || format!("brightness {} out of range 0..=1", self.brightness),
        )
    }
}

pub(super) fn window_level(layer: SurfaceLayer) -> isize {
    match layer {
        SurfaceLayer::Desktop => -2_147_483_623,
        SurfaceLayer::Below => -1,
        SurfaceLayer::Normal => 0,
        SurfaceLayer::Top => 24,
        SurfaceLayer::Overlay => 25,
        SurfaceLayer::Notch => 26,
    }
}

pub(super) fn rasterize_symbol(name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
    fake_raster(!name.is_empty(), point_size, scale, 128, 255)
}

pub(super) fn rasterize_app_icon(
    app_path: &Path,
    point_size: f64,
    scale: usize,
) -> Option<RasterImage> {
    fake_raster(
        !app_path.as_os_str().is_empty(),
        point_size,
        scale,
        512,
        200,
    )
}

pub(super) fn tray_snapshot() -> TraySnapshot {
    TraySnapshot {
        available: true,
        reason: None,
        items: vec![TrayItem {
            id: "tray-1".to_owned(),
            app: "com.apple.controlcenter".to_owned(),
            name: "Control Center".to_owned(),
            pid: 100,
            title: Some("Control Center".to_owned()),
            description: None,
            x: 1200.0,
            y: 0.0,
            width: 24.0,
            height: 24.0,
            icon: None,
        }],
    }
}

pub(super) fn screen_select() -> Result<Option<ScreenArea>, String> {
    Ok(Some(ScreenArea::Region {
        x: 10.0,
        y: 20.0,
        width: 200.0,
        height: 150.0,
    }))
}

pub(super) fn prepare_capture(
    area: ScreenArea,
    opts: ScreenCaptureOptions,
) -> Result<(String, FakeMutation), String> {
    area.validate()?;
    let out = opts
        .path
        .clone()
        .unwrap_or_else(|| "/tmp/fake-capture.png".to_owned());
    Ok((out, FakeMutation::ScreenCapture(area, opts)))
}

pub(super) fn prepare_record(
    holder: &str,
    area: ScreenArea,
    path: String,
    opts: ScreenRecordOptions,
) -> Result<(String, FakeMutation), String> {
    area.validate()?;
    let mutation = FakeMutation::ScreenRecord(holder.to_owned(), area, path.clone(), opts);
    Ok((path, mutation))
}

fn fake_raster(
    valid: bool,
    point_size: f64,
    scale: usize,
    max_side: u32,
    shade: u8,
) -> Option<RasterImage> {
    if !valid || !point_size.is_finite() || point_size <= 0.0 || scale == 0 {
        return None;
    }
    let side = ((point_size * scale as f64).ceil() as u32).clamp(1, max_side);
    Some(RasterImage {
        width: side,
        height: side,
        rgba: vec![shade; (side * side * 4) as usize],
    })
}
