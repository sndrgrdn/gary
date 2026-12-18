#![allow(unsafe_code)]

//! Dynamic `dlsym` private macOS SPI table (SkyLight, ApplicationServices, DisplayServices,
//! IOKit AVService, CoreDisplay, IOBluetooth, TCC).
//!
//! All symbols are resolved lazily and checked for null so OS changes degrade gracefully without
//! link failures or panics.

use std::ffi::{CString, c_int, c_void};

/// Status report for one private macOS symbol inspected by `gary doctor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolStatus {
    pub library: &'static str,
    pub symbol: &'static str,
    pub feature: &'static str,
    pub resolved: bool,
}

const PRIVATE_SYMBOLS: &[(&str, &str, &str)] = &[
    (
        "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight",
        "SLSMainConnectionID",
        "menubar hide and dock reserve",
    ),
    (
        "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight",
        "SLSSetMenuBarInsetAndAlpha",
        "menubar hide",
    ),
    (
        "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight",
        "SLSGetDockRectWithOrientation",
        "dock reserve",
    ),
    (
        "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight",
        "SLSSetDockRectWithOrientation",
        "dock reserve",
    ),
    (
        "/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices",
        "CoreDockGetAutoHideEnabled",
        "dock hide",
    ),
    (
        "/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices",
        "CoreDockSetAutoHideEnabled",
        "dock hide",
    ),
    (
        "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight",
        "SLWindowListCreateImageFromArray",
        "tray icons",
    ),
    (
        "/System/Library/Frameworks/IOBluetooth.framework/IOBluetooth",
        "IOBluetoothPreferenceSetControllerPowerState",
        "bluetooth power",
    ),
    (
        "/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices",
        "DisplayServicesGetBrightness",
        "built-in brightness",
    ),
    (
        "/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices",
        "DisplayServicesSetBrightness",
        "built-in brightness",
    ),
    (
        "/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices",
        "DisplayServicesRegisterForBrightnessChangeNotifications",
        "brightness notifications",
    ),
    (
        "/System/Library/Frameworks/IOKit.framework/IOKit",
        "IOAVServiceCreateWithService",
        "external DDC brightness",
    ),
    (
        "/System/Library/Frameworks/IOKit.framework/IOKit",
        "IOAVServiceReadI2C",
        "external DDC brightness",
    ),
    (
        "/System/Library/Frameworks/IOKit.framework/IOKit",
        "IOAVServiceWriteI2C",
        "external DDC brightness",
    ),
    (
        "/System/Library/Frameworks/CoreDisplay.framework/CoreDisplay",
        "CoreDisplay_DisplayCreateInfoDictionary",
        "external display info",
    ),
    (
        "/System/Library/PrivateFrameworks/TCC.framework/TCC",
        "TCCAccessPreflight",
        "audio capture TCC status",
    ),
    (
        "/System/Library/PrivateFrameworks/TCC.framework/TCC",
        "TCCAccessRequest",
        "audio capture TCC prompt",
    ),
];

fn lookup_raw(library: &str, symbol: &str) -> Option<*mut c_void> {
    let lib_c = CString::new(library).ok()?;
    let sym_c = CString::new(symbol).ok()?;
    // SAFETY: Valid NUL-terminated C strings passed to `dlopen`/`dlsym`; `RTLD_LAZY` only loads the
    // Mach-O image without executing any capability mutations.
    let handle = unsafe { libc::dlopen(lib_c.as_ptr(), libc::RTLD_LAZY) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: `handle` is non-null from `dlopen`; `sym_c` is NUL-terminated.
    let ptr = unsafe { libc::dlsym(handle, sym_c.as_ptr()) };
    if ptr.is_null() { None } else { Some(ptr) }
}

/// Read-only probe checking availability of all 17 private macOS SPI symbols.
#[must_use]
pub fn probe_private_symbols() -> Vec<SymbolStatus> {
    PRIVATE_SYMBOLS
        .iter()
        .map(|&(library, symbol, feature)| SymbolStatus {
            library,
            symbol,
            feature,
            resolved: lookup_raw(library, symbol).is_some(),
        })
        .collect()
}

/// Reads the built-in display brightness (`0.0..=1.0`) for `display_id` via `DisplayServices`.
#[must_use]
pub fn get_builtin_brightness(display_id: u32) -> Option<f32> {
    let ptr = lookup_raw(
        "/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices",
        "DisplayServicesGetBrightness",
    )?;
    // SAFETY: `DisplayServicesGetBrightness` has C ABI `int (uint32_t display, float *brightness)`.
    let func: unsafe extern "C" fn(u32, *mut f32) -> c_int = unsafe { std::mem::transmute(ptr) };
    let mut level = 0.0_f32;
    // SAFETY: `level` is a valid aligned `f32` out-pointer.
    let status = unsafe { func(display_id, &raw mut level) };
    (status == 0 && level.is_finite()).then(|| level.clamp(0.0, 1.0))
}

/// Sets built-in display brightness (`0.0..=1.0`) via `DisplayServices`.
pub fn set_builtin_brightness(display_id: u32, level: f32) -> bool {
    let Some(ptr) = lookup_raw(
        "/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices",
        "DisplayServicesSetBrightness",
    ) else {
        return false;
    };
    // SAFETY: `DisplayServicesSetBrightness` has C ABI `int (uint32_t display, float brightness)`.
    let func: unsafe extern "C" fn(u32, f32) -> c_int = unsafe { std::mem::transmute(ptr) };
    // SAFETY: Clamped finite float passed by value to DisplayServices SPI.
    unsafe { func(display_id, level.clamp(0.0, 1.0)) == 0 }
}

/// Reads current Dock auto-hide state via `CoreDockGetAutoHideEnabled`.
#[must_use]
pub fn get_dock_autohide() -> Option<bool> {
    let ptr = lookup_raw(
        "/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices",
        "CoreDockGetAutoHideEnabled",
    )?;
    // SAFETY: `CoreDockGetAutoHideEnabled` has C ABI `bool ()`.
    let func: unsafe extern "C" fn() -> bool = unsafe { std::mem::transmute(ptr) };
    // SAFETY: Read-only query returning a C bool.
    Some(unsafe { func() })
}

/// Sets Dock auto-hide state via `CoreDockSetAutoHideEnabled`.
pub fn set_dock_autohide(enabled: bool) -> bool {
    let Some(ptr) = lookup_raw(
        "/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices",
        "CoreDockSetAutoHideEnabled",
    ) else {
        return false;
    };
    // SAFETY: `CoreDockSetAutoHideEnabled` has C ABI `void (bool)`.
    let func: unsafe extern "C" fn(bool) = unsafe { std::mem::transmute(ptr) };
    // SAFETY: Invokes CoreDock SPI with boolean flag.
    unsafe { func(enabled) };
    true
}

/// Applies or restores SkyLight menu-bar alpha/inset (`hidden = true` hides the macOS menu bar).
pub fn set_menubar_hidden(hidden: bool) -> bool {
    let Some(conn_ptr) = lookup_raw(
        "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight",
        "SLSMainConnectionID",
    ) else {
        return false;
    };
    let Some(set_ptr) = lookup_raw(
        "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight",
        "SLSSetMenuBarInsetAndAlpha",
    ) else {
        return false;
    };
    // SAFETY: `SLSMainConnectionID` has C ABI `int ()`.
    let main_conn: unsafe extern "C" fn() -> c_int = unsafe { std::mem::transmute(conn_ptr) };
    // SAFETY: `SLSSetMenuBarInsetAndAlpha` has C ABI `int (int cid, double inset, double offset, float alpha)`.
    let set_alpha: unsafe extern "C" fn(c_int, f64, f64, f32) -> c_int =
        unsafe { std::mem::transmute(set_ptr) };
    // SAFETY: `cid` comes directly from `SLSMainConnectionID`; parameters are finite scalars.
    let cid = unsafe { main_conn() };
    let (offset, alpha) = if hidden { (1.0, 0.0) } else { (0.0, 1.0) };
    // SAFETY: Calling SkyLight menu-bar inset/alpha SPI with valid connection id.
    unsafe { set_alpha(cid, 0.0, offset, alpha) == 0 }
}

/// Read-only `TCCAccessPreflight` query (`0` = granted, `1` = denied, `2` = unknown).
#[must_use]
pub fn tcc_preflight(service_name: &str) -> Option<c_int> {
    use objc2_core_foundation::CFString;

    let ptr = lookup_raw(
        "/System/Library/PrivateFrameworks/TCC.framework/TCC",
        "TCCAccessPreflight",
    )?;
    // SAFETY: `TCCAccessPreflight` has C ABI `int (CFStringRef service, CFDictionaryRef options)`.
    let func: unsafe extern "C" fn(*const c_void, *const c_void) -> c_int =
        unsafe { std::mem::transmute(ptr) };
    let cf = CFString::from_str(service_name);
    let raw_ptr: *const CFString = &*cf;
    // SAFETY: `cf` is a valid retained `CFString` alive across the synchronous read-only call;
    // `options` is permitted to be NULL.
    Some(unsafe { func(raw_ptr.cast(), std::ptr::null()) })
}
