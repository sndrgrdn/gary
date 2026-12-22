//! The single macOS 27.3 Apple Silicon translation layer ("the mapper") for Gary.
//!
//! Only this crate speaks Apple frameworks, Objective-C, SkyLight, DisplayServices, CoreAudio,
//! IOKit, Vision, and TCC. Every crate above it depends strictly on `gary_types::Platform` and
//! `gary_types::PermissionsPort`.

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
compile_error!("gary-macos targets latest macOS on Apple Silicon (aarch64-apple-darwin) only");

pub mod airplay;
pub mod apps;
pub mod audio;
pub mod battery;
pub mod bluetooth;
mod cache;
pub mod calendar;
pub mod camera;
pub mod desktop_wallpaper;
pub mod display;
pub mod equalizer;
mod event_tap;
mod feed_wake;
mod hid_remap;
pub mod hyperkey;
pub mod imageio;
pub mod kqueue_watch;
pub mod mediakeys;
pub mod nowplaying;
pub mod permissions;
pub mod platform;
pub mod power;
pub mod signals;
pub mod spi;
pub mod symbols;
pub mod telemetry;
pub mod thumb_cache;
pub mod wake;
pub mod wallpaper;
pub mod wifi;

pub use permissions::MacosPermissions;
pub use platform::MacosPlatform;

/// Asks macOS malloc magazines to release empty large/small pages back to the kernel.
#[allow(unsafe_code)]
pub fn trim_malloc_memory() {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
    }
    // SAFETY: Passing a null zone and `goal = 0` is documented by Darwin's libmalloc to relieve
    // all default malloc zones of all currently reclaimable pages.
    unsafe {
        let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}
