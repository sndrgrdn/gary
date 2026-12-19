//! The single macOS 27.3 Apple Silicon translation layer ("the mapper") for Gary.
//!
//! Only this crate speaks Apple frameworks, Objective-C, SkyLight, DisplayServices, CoreAudio,
//! IOKit, Vision, and TCC. Every crate above it depends strictly on `gary_types::Platform` and
//! `gary_types::PermissionsPort`.

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
compile_error!("gary-macos targets latest macOS on Apple Silicon (aarch64-apple-darwin) only");

pub mod apps;
pub mod audio;
pub mod audio_taps;
pub mod battery;
pub mod bench_alloc;
pub mod bluetooth;
mod cache;
pub mod calendar;
pub mod clipboard;
pub mod colorpicker;
pub mod display;
mod event_tap;
mod hid_remap;
pub mod hotkeys;
pub mod hyperkey;
pub mod mediakeys;
pub mod nowplaying;
pub mod permissions;
pub mod platform;
pub mod power;
pub mod screen_capture;
pub mod signals;
pub mod spi;
pub mod symbols;
pub mod system;
pub mod telemetry;
pub mod tray;
pub mod vision;
pub mod wake;
pub mod wallpaper;
pub mod wifi;

pub use permissions::MacosPermissions;
pub use platform::MacosPlatform;
