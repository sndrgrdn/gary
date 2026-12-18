//! Single pure-Rust platform translation boundary (`Platform`) between Gary and macOS.
//!
//! Only `crates/gary-macos` implements [`Platform`] against macOS 26 Apple Silicon APIs. Every
//! crate above it (`gary-core`, `gary-script`, `gary-caps`, `gary-shell`, `gary`) programs strictly
//! against these pure-Rust types and traits, so OS breakage touches only one mapper crate.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::geometry::{DisplayInfo, SurfaceLayer};
use crate::id::DisplayId;
use crate::permissions::PermissionsPort;

/// Validated screen edge for Dock space reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockEdge {
    Bottom,
    Left,
    Right,
}

impl DockEdge {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bottom" => Some(Self::Bottom),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

impl fmt::Display for DockEdge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Premultiplied RGBA8 bitmap returned by symbol/icon rasterization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Read-only system health snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemSnapshot {
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub cpu_count: usize,
}

/// Persisted crash-recovery snapshot of OS desktop state claimed by Gary.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreState {
    pub pid: i32,
    pub menubar_hidden: bool,
    pub dock_autohide_prior: Option<bool>,
}

/// Pure feature-level probe result (no Apple framework paths or private symbol names leak out).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityProbe {
    pub feature: String,
    pub available: bool,
}

/// Platform health snapshot reported by `gary doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsSnapshot {
    pub features: Vec<CapabilityProbe>,
    pub vision_available: bool,
    pub symbols_available: bool,
    pub display_count: usize,
}

/// Single translation trait ("the mapper") between macOS 26 and Gary's pure-Rust stack.
pub trait Platform: Send + Sync + 'static {
    /// Returns Gary's dedicated flat permissions layer.
    fn permissions(&self) -> &dyn PermissionsPort;

    /// Maps a logical [`SurfaceLayer`] to the host windowing Z-level integer.
    fn window_level(&self, layer: SurfaceLayer) -> isize;

    /// Enumerates all currently active displays with primary display at index `0`.
    fn snapshot_displays(&self) -> Vec<DisplayInfo>;

    /// Reads the current plain-text string from the system clipboard.
    fn read_clipboard_text(&self) -> Option<String>;

    /// Replaces the system clipboard plain-text contents.
    fn write_clipboard_text(&self, text: &str) -> bool;

    /// Reads display brightness (`0.0..=1.0`) for `display` (or primary display if `None`).
    fn get_brightness(&self, display: Option<&DisplayId>) -> Option<f32>;

    /// Sets display brightness (`0.0..=1.0`) for `display` (or primary display if `None`).
    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool;

    /// Hides or restores the native menu bar.
    fn set_menubar_hidden(&self, hidden: bool) -> bool;

    /// Reads whether the native Dock auto-hides.
    fn get_dock_autohide(&self) -> Option<bool>;

    /// Sets native Dock auto-hide state.
    fn set_dock_autohide(&self, enabled: bool) -> bool;

    /// Reserves or releases space on a Dock edge.
    fn set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool;

    /// Rasterizes a named vector symbol (SF Symbol on macOS) into premultiplied RGBA8 pixels.
    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage>;

    /// Samples read-only CPU load averages and logical core count.
    fn system_snapshot(&self) -> SystemSnapshot;

    /// Runs read-only diagnostics without mutating host state.
    fn diagnostics(&self) -> DiagnosticsSnapshot;
}

/// Deterministic in-memory [`Platform`] + [`PermissionsPort`] for hermetic tests.
#[cfg(any(test, feature = "test-support"))]
pub mod fake {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use crate::geometry::{DisplayInfo, SurfaceLayer};
    use crate::id::DisplayId;
    use crate::permissions::{Permission, PermissionState, PermissionsPort};
    use crate::platform::{
        CapabilityProbe, DiagnosticsSnapshot, DockEdge, Platform, RasterImage, SystemSnapshot,
    };

    /// Recorded host mutation observed on [`FakePlatform`].
    #[derive(Debug, Clone, PartialEq)]
    pub enum FakeMutation {
        WriteClipboard(String),
        SetBrightness(Option<DisplayId>, f32),
        SetMenuBarHidden(bool),
        SetDockAutoHide(bool),
        SetDockReserve(Option<(DockEdge, f64)>),
        RequestPermission(Permission),
        OpenSettings(Option<Permission>),
    }

    struct Inner {
        displays: Vec<DisplayInfo>,
        clipboard: Option<String>,
        brightness: f32,
        menubar_hidden: bool,
        dock_autohide: bool,
        dock_reserve: Option<(DockEdge, f64)>,
        permissions: BTreeMap<Permission, PermissionState>,
        auto_grant_on_request: bool,
        mutations: Vec<FakeMutation>,
    }

    /// Hermetic in-memory fake implementing both [`Platform`] and [`PermissionsPort`].
    pub struct FakePlatform {
        inner: Mutex<Inner>,
    }

    impl Default for FakePlatform {
        fn default() -> Self {
            Self::new()
        }
    }

    impl FakePlatform {
        #[must_use]
        pub fn new() -> Self {
            let mut permissions = BTreeMap::new();
            for p in Permission::ALL {
                permissions.insert(p, PermissionState::NotDetermined);
            }
            Self {
                inner: Mutex::new(Inner {
                    displays: Vec::new(),
                    clipboard: None,
                    brightness: 0.75,
                    menubar_hidden: false,
                    dock_autohide: false,
                    dock_reserve: None,
                    permissions,
                    auto_grant_on_request: true,
                    mutations: Vec::new(),
                }),
            }
        }

        pub fn set_displays(&self, displays: Vec<DisplayInfo>) {
            if let Ok(mut g) = self.inner.lock() {
                g.displays = displays;
            }
        }

        pub fn set_permission(&self, perm: Permission, state: PermissionState) {
            if let Ok(mut g) = self.inner.lock() {
                g.permissions.insert(perm, state);
            }
        }

        pub fn set_dock_autohide_initial(&self, enabled: bool) {
            if let Ok(mut g) = self.inner.lock() {
                g.dock_autohide = enabled;
            }
        }

        #[must_use]
        pub fn take_mutations(&self) -> Vec<FakeMutation> {
            self.inner
                .lock()
                .map(|mut g| std::mem::take(&mut g.mutations))
                .unwrap_or_default()
        }
    }

    impl PermissionsPort for FakePlatform {
        fn check(&self, perm: Permission) -> PermissionState {
            self.inner
                .lock()
                .ok()
                .and_then(|g| g.permissions.get(&perm).copied())
                .unwrap_or(PermissionState::NotDetermined)
        }

        fn request(&self, perm: Permission) -> PermissionState {
            if let Ok(mut g) = self.inner.lock() {
                g.mutations.push(FakeMutation::RequestPermission(perm));
                if g.auto_grant_on_request {
                    g.permissions.insert(perm, PermissionState::Granted);
                    return PermissionState::Granted;
                }
                return g
                    .permissions
                    .get(&perm)
                    .copied()
                    .unwrap_or(PermissionState::Denied);
            }
            PermissionState::Unavailable
        }

        fn open_settings(&self, perm: Option<Permission>) -> bool {
            if let Ok(mut g) = self.inner.lock() {
                g.mutations.push(FakeMutation::OpenSettings(perm));
            }
            true
        }
    }

    impl Platform for FakePlatform {
        fn permissions(&self) -> &dyn PermissionsPort {
            self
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
            self.inner
                .lock()
                .map(|g| g.displays.clone())
                .unwrap_or_default()
        }

        fn read_clipboard_text(&self) -> Option<String> {
            self.inner.lock().ok().and_then(|g| g.clipboard.clone())
        }

        fn write_clipboard_text(&self, text: &str) -> bool {
            if let Ok(mut g) = self.inner.lock() {
                g.clipboard = Some(text.to_owned());
                g.mutations
                    .push(FakeMutation::WriteClipboard(text.to_owned()));
                return true;
            }
            false
        }

        fn get_brightness(&self, _display: Option<&DisplayId>) -> Option<f32> {
            self.inner.lock().ok().map(|g| g.brightness)
        }

        fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool {
            if let Ok(mut g) = self.inner.lock() {
                let clamped = level.clamp(0.0, 1.0);
                g.brightness = clamped;
                g.mutations
                    .push(FakeMutation::SetBrightness(display.cloned(), clamped));
                return true;
            }
            false
        }

        fn set_menubar_hidden(&self, hidden: bool) -> bool {
            if let Ok(mut g) = self.inner.lock() {
                g.menubar_hidden = hidden;
                g.mutations.push(FakeMutation::SetMenuBarHidden(hidden));
                return true;
            }
            false
        }

        fn get_dock_autohide(&self) -> Option<bool> {
            self.inner.lock().ok().map(|g| g.dock_autohide)
        }

        fn set_dock_autohide(&self, enabled: bool) -> bool {
            if let Ok(mut g) = self.inner.lock() {
                g.dock_autohide = enabled;
                g.mutations.push(FakeMutation::SetDockAutoHide(enabled));
                return true;
            }
            false
        }

        fn set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool {
            if let Ok(mut g) = self.inner.lock() {
                g.dock_reserve = reserve;
                g.mutations.push(FakeMutation::SetDockReserve(reserve));
                return true;
            }
            false
        }

        fn rasterize_symbol(
            &self,
            name: &str,
            point_size: f64,
            scale: usize,
        ) -> Option<RasterImage> {
            if name.is_empty() || !point_size.is_finite() || point_size <= 0.0 || scale == 0 {
                return None;
            }
            let side = ((point_size * scale as f64).ceil() as u32).clamp(1, 128);
            Some(RasterImage {
                width: side,
                height: side,
                rgba: vec![255u8; (side * side * 4) as usize],
            })
        }

        fn system_snapshot(&self) -> SystemSnapshot {
            SystemSnapshot {
                load_1m: 0.5,
                load_5m: 0.4,
                load_15m: 0.3,
                cpu_count: 8,
            }
        }

        fn diagnostics(&self) -> DiagnosticsSnapshot {
            let count = self.inner.lock().map(|g| g.displays.len()).unwrap_or(0);
            DiagnosticsSnapshot {
                features: vec![CapabilityProbe {
                    feature: "fake-platform".to_owned(),
                    available: true,
                }],
                vision_available: true,
                symbols_available: true,
                display_count: count,
            }
        }
    }
}
