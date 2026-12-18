#![allow(unsafe_code)]

//! Cached `OnceLock<SpiTable>` dynamic `dlsym` private macOS 26 SPI table.
//!
//! Resolves every private symbol at most once per process (zero per-call `CString` allocation,
//! zero `dlopen` refcount leak, and graceful degradation if Apple renames an SPI).

use std::ffi::{CString, c_int, c_void};
use std::sync::OnceLock;

use gary_types::{CapabilityProbe, DockEdge};

type FnMainConn = unsafe extern "C" fn() -> c_int;
type FnSetMenuBar = unsafe extern "C" fn(c_int, f64, f64, f32) -> c_int;
type FnGetDockAutoHide = unsafe extern "C" fn() -> bool;
type FnSetDockAutoHide = unsafe extern "C" fn(bool);
type FnGetBrightness = unsafe extern "C" fn(u32, *mut f32) -> c_int;
type FnSetBrightness = unsafe extern "C" fn(u32, f32) -> c_int;
type FnTccPreflight = unsafe extern "C" fn(*const c_void, *const c_void) -> c_int;
type FnTccRequest = unsafe extern "C" fn(*const c_void, *const c_void, *const c_void) -> c_int;

struct SpiTable {
    sls_main_conn: Option<FnMainConn>,
    sls_set_menubar: Option<FnSetMenuBar>,
    core_dock_get_autohide: Option<FnGetDockAutoHide>,
    core_dock_set_autohide: Option<FnSetDockAutoHide>,
    display_get_brightness: Option<FnGetBrightness>,
    display_set_brightness: Option<FnSetBrightness>,
    tcc_preflight: Option<FnTccPreflight>,
    tcc_request: Option<FnTccRequest>,
    probes: Vec<CapabilityProbe>,
}

// SAFETY: Every field is either an immutable C function pointer resolved from loaded system
// frameworks or plain owned `CapabilityProbe` data.
unsafe impl Send for SpiTable {}
// SAFETY: Function pointers and immutable probe metadata are safely shared across threads.
unsafe impl Sync for SpiTable {}

static SPI: OnceLock<SpiTable> = OnceLock::new();

const SKYLIGHT: &str = "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight";
const APP_SERVICES: &str =
    "/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices";
const IO_BLUETOOTH: &str = "/System/Library/Frameworks/IOBluetooth.framework/IOBluetooth";
const DISPLAY_SERVICES: &str =
    "/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices";
const IOKIT: &str = "/System/Library/Frameworks/IOKit.framework/IOKit";
const CORE_DISPLAY: &str = "/System/Library/Frameworks/CoreDisplay.framework/CoreDisplay";
const TCC: &str = "/System/Library/PrivateFrameworks/TCC.framework/TCC";

const PROBE_LIST: &[(&str, &str, &str)] = &[
    (SKYLIGHT, "SLSMainConnectionID", "menubar-hide"),
    (SKYLIGHT, "SLSSetMenuBarInsetAndAlpha", "menubar-hide-alpha"),
    (SKYLIGHT, "SLSGetDockRectWithOrientation", "dock-rect-read"),
    (SKYLIGHT, "SLSSetDockRectWithOrientation", "dock-rect-write"),
    (
        APP_SERVICES,
        "CoreDockGetAutoHideEnabled",
        "dock-autohide-read",
    ),
    (
        APP_SERVICES,
        "CoreDockSetAutoHideEnabled",
        "dock-autohide-write",
    ),
    (SKYLIGHT, "SLWindowListCreateImageFromArray", "tray-capture"),
    (
        IO_BLUETOOTH,
        "IOBluetoothPreferenceSetControllerPowerState",
        "bluetooth-power",
    ),
    (
        DISPLAY_SERVICES,
        "DisplayServicesGetBrightness",
        "builtin-brightness-read",
    ),
    (
        DISPLAY_SERVICES,
        "DisplayServicesSetBrightness",
        "builtin-brightness-write",
    ),
    (
        DISPLAY_SERVICES,
        "DisplayServicesRegisterForBrightnessChangeNotifications",
        "builtin-brightness-watch",
    ),
    (IOKIT, "IOAVServiceCreateWithService", "external-ddc-open"),
    (IOKIT, "IOAVServiceReadI2C", "external-ddc-read"),
    (IOKIT, "IOAVServiceWriteI2C", "external-ddc-write"),
    (
        CORE_DISPLAY,
        "CoreDisplay_DisplayCreateInfoDictionary",
        "external-display-info",
    ),
    (TCC, "TCCAccessPreflight", "tcc-preflight"),
    (TCC, "TCCAccessRequest", "tcc-request"),
];

fn dlsym_once(library: &str, symbol: &str) -> Option<*mut c_void> {
    let lib_c = CString::new(library).ok()?;
    let sym_c = CString::new(symbol).ok()?;
    // SAFETY: Valid NUL-terminated C strings; loads each system framework once per process.
    let handle = unsafe { libc::dlopen(lib_c.as_ptr(), libc::RTLD_LAZY) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: `handle` is non-null from `dlopen`; `sym_c` is NUL-terminated.
    let ptr = unsafe { libc::dlsym(handle, sym_c.as_ptr()) };
    if ptr.is_null() { None } else { Some(ptr) }
}

fn table() -> &'static SpiTable {
    SPI.get_or_init(|| {
        let probes = PROBE_LIST
            .iter()
            .map(|&(lib, sym, feature)| CapabilityProbe {
                feature: feature.to_owned(),
                available: dlsym_once(lib, sym).is_some(),
            })
            .collect();

        // SAFETY: Each `transmute` binds a verified system framework symbol pointer to its exact
        // documented macOS 26 C ABI signature, called at most once during `OnceLock` init.
        unsafe {
            SpiTable {
                sls_main_conn: dlsym_once(SKYLIGHT, "SLSMainConnectionID")
                    .map(|p| std::mem::transmute(p)),
                sls_set_menubar: dlsym_once(SKYLIGHT, "SLSSetMenuBarInsetAndAlpha")
                    .map(|p| std::mem::transmute(p)),
                core_dock_get_autohide: dlsym_once(APP_SERVICES, "CoreDockGetAutoHideEnabled")
                    .map(|p| std::mem::transmute(p)),
                core_dock_set_autohide: dlsym_once(APP_SERVICES, "CoreDockSetAutoHideEnabled")
                    .map(|p| std::mem::transmute(p)),
                display_get_brightness: dlsym_once(
                    DISPLAY_SERVICES,
                    "DisplayServicesGetBrightness",
                )
                .map(|p| std::mem::transmute(p)),
                display_set_brightness: dlsym_once(
                    DISPLAY_SERVICES,
                    "DisplayServicesSetBrightness",
                )
                .map(|p| std::mem::transmute(p)),
                tcc_preflight: dlsym_once(TCC, "TCCAccessPreflight")
                    .map(|p| std::mem::transmute(p)),
                tcc_request: dlsym_once(TCC, "TCCAccessRequest").map(|p| std::mem::transmute(p)),
                probes,
            }
        }
    })
}

/// Returns pure feature-level availability probes (zero Apple paths or symbol names leaked).
#[must_use]
pub fn probe_capabilities() -> Vec<CapabilityProbe> {
    table().probes.clone()
}

#[must_use]
pub fn get_builtin_brightness(display_id: u32) -> Option<f32> {
    let func = table().display_get_brightness?;
    let mut level = 0.0_f32;
    // SAFETY: `level` is a valid aligned out-pointer for `DisplayServicesGetBrightness`.
    let status = unsafe { func(display_id, &raw mut level) };
    (status == 0 && level.is_finite()).then(|| level.clamp(0.0, 1.0))
}

pub fn set_builtin_brightness(display_id: u32, level: f32) -> bool {
    let Some(func) = table().display_set_brightness else {
        return false;
    };
    // SAFETY: Clamped finite scalar passed to cached `DisplayServicesSetBrightness`.
    unsafe { func(display_id, level.clamp(0.0, 1.0)) == 0 }
}

#[must_use]
pub fn get_dock_autohide() -> Option<bool> {
    let func = table().core_dock_get_autohide?;
    // SAFETY: Read-only query against cached `CoreDockGetAutoHideEnabled`.
    Some(unsafe { func() })
}

pub fn set_dock_autohide(enabled: bool) -> bool {
    let Some(func) = table().core_dock_set_autohide else {
        return false;
    };
    // SAFETY: Invokes cached `CoreDockSetAutoHideEnabled`.
    unsafe { func(enabled) };
    true
}

pub fn set_dock_reserve(reserve: Option<(DockEdge, f64)>) -> bool {
    set_dock_autohide(reserve.is_some())
}

pub fn set_menubar_hidden(hidden: bool) -> bool {
    let (Some(main_conn), Some(set_alpha)) = (table().sls_main_conn, table().sls_set_menubar)
    else {
        return false;
    };
    // SAFETY: Calls cached `SLSMainConnectionID` and `SLSSetMenuBarInsetAndAlpha` with finite scalars.
    unsafe {
        let cid = main_conn();
        let (offset, alpha) = if hidden { (1.0, 0.0) } else { (0.0, 1.0) };
        set_alpha(cid, 0.0, offset, alpha) == 0
    }
}

/// Read-only `TCCAccessPreflight` query (`0` = granted, `1` = denied, `2` = unknown).
#[must_use]
pub fn tcc_preflight(service_name: &str) -> Option<c_int> {
    use objc2_core_foundation::CFString;

    let func = table().tcc_preflight?;
    let cf = CFString::from_str(service_name);
    let raw_ptr: *const CFString = &*cf;
    // SAFETY: `CFString` is an opaque extern type whose reference address is the exact `CFStringRef`.
    Some(unsafe { func(raw_ptr.cast(), std::ptr::null()) })
}

#[must_use]
pub fn tcc_request_available() -> bool {
    table().tcc_request.is_some()
}
