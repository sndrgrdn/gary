#![allow(unsafe_code)]

//! Cached `OnceLock<SpiTable>` dynamic `dlsym` macOS 27.3 framework & SPI table.
//!
//! Resolves every system framework handle and symbol at most once per process (zero per-call
//! `CString` allocation, zero `dlopen` handle leak, `u8` C `Boolean` ABI soundness, and RAII
//! `CFRetained` wrappers on all CoreFoundation return values).

use std::collections::HashMap;
use std::ffi::{CString, c_int, c_void};
use std::ptr::NonNull;
use std::sync::OnceLock;

use gary_types::{CapabilityProbe, DockEdge, Rect};
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct AudioObjectPropertyAddress {
    pub selector: u32,
    pub scope: u32,
    pub element: u32,
}

type FnMainConn = unsafe extern "C" fn() -> c_int;
type FnSetMenuBar = unsafe extern "C" fn(c_int, f64, f64, f32) -> c_int;
type FnGetDockRect = unsafe extern "C" fn(c_int, *mut CGRect, *mut c_int, *mut c_int) -> c_int;
type FnSetDockRect = unsafe extern "C" fn(c_int, CGRect, c_int, c_int) -> c_int;
type FnGetDockAutoHide = unsafe extern "C" fn() -> u8;
type FnSetDockAutoHide = unsafe extern "C" fn(u8);
type FnGetBrightness = unsafe extern "C" fn(u32, *mut f32) -> c_int;
type FnSetBrightness = unsafe extern "C" fn(u32, f32) -> c_int;
type FnGetBluetoothPower = unsafe extern "C" fn() -> c_int;
type FnSetBluetoothPower = unsafe extern "C" fn(c_int);
type FnTccPreflight = unsafe extern "C" fn(*const c_void, *const c_void) -> c_int;
type FnAxTrusted = unsafe extern "C" fn() -> u8;
type FnAxTrustedOpts = unsafe extern "C" fn(*const c_void) -> u8;
type FnCgPreflightScreen = unsafe extern "C" fn() -> u8;
type FnCgRequestScreen = unsafe extern "C" fn() -> u8;
type FnCgPreflightPost = unsafe extern "C" fn() -> u8;
type FnCgSessionDict = unsafe extern "C" fn() -> *const c_void;
type FnScStoreCreate = unsafe extern "C" fn(
    *const c_void,
    *const c_void,
    *const c_void,
    *const c_void,
) -> *const c_void;
type FnScStoreCopyValue = unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void;
type FnIopmFind = unsafe extern "C" fn(u32) -> u32;
type FnIopmSleep = unsafe extern "C" fn(u32) -> c_int;
type FnIoClose = unsafe extern "C" fn(u32) -> c_int;
type FnIopmAssertCreate =
    unsafe extern "C" fn(*const c_void, u32, *const c_void, *mut u32) -> c_int;
type FnIopmAssertRelease = unsafe extern "C" fn(u32) -> c_int;
type FnIopsCopyInfo = unsafe extern "C" fn() -> *const c_void;
type FnIopsCopyList = unsafe extern "C" fn(*const c_void) -> *const c_void;
type FnIopsGetDesc = unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void;
type FnIopsGetSource = unsafe extern "C" fn(*const c_void) -> *const c_void;
type FnAudioGetSize = unsafe extern "C" fn(
    u32,
    *const AudioObjectPropertyAddress,
    u32,
    *const c_void,
    *mut u32,
) -> i32;
type FnAudioGetData = unsafe extern "C" fn(
    u32,
    *const AudioObjectPropertyAddress,
    u32,
    *const c_void,
    *mut u32,
    *mut c_void,
) -> i32;
type FnAudioSetData = unsafe extern "C" fn(
    u32,
    *const AudioObjectPropertyAddress,
    u32,
    *const c_void,
    u32,
    *const c_void,
) -> i32;

pub(crate) struct SpiTable {
    sls_main_conn: Option<FnMainConn>,
    sls_set_menubar: Option<FnSetMenuBar>,
    sls_get_dock_rect: Option<FnGetDockRect>,
    sls_set_dock_rect: Option<FnSetDockRect>,
    core_dock_get_autohide: Option<FnGetDockAutoHide>,
    core_dock_set_autohide: Option<FnSetDockAutoHide>,
    display_get_brightness: Option<FnGetBrightness>,
    display_set_brightness: Option<FnSetBrightness>,
    bt_get_power: Option<FnGetBluetoothPower>,
    bt_set_power: Option<FnSetBluetoothPower>,
    tcc_preflight: Option<FnTccPreflight>,
    ax_trusted: Option<FnAxTrusted>,
    ax_trusted_opts: Option<FnAxTrustedOpts>,
    cg_preflight_screen: Option<FnCgPreflightScreen>,
    cg_request_screen: Option<FnCgRequestScreen>,
    cg_preflight_post: Option<FnCgPreflightPost>,
    cg_session_dict: Option<FnCgSessionDict>,
    pub(crate) sc_store_create: Option<FnScStoreCreate>,
    pub(crate) sc_store_copy_value: Option<FnScStoreCopyValue>,
    pub(crate) iopm_find: Option<FnIopmFind>,
    pub(crate) iopm_sleep: Option<FnIopmSleep>,
    pub(crate) io_close: Option<FnIoClose>,
    pub(crate) iopm_assert_create: Option<FnIopmAssertCreate>,
    pub(crate) iopm_assert_release: Option<FnIopmAssertRelease>,
    pub(crate) iops_copy_info: Option<FnIopsCopyInfo>,
    pub(crate) iops_copy_list: Option<FnIopsCopyList>,
    pub(crate) iops_get_desc: Option<FnIopsGetDesc>,
    pub(crate) iops_get_source: Option<FnIopsGetSource>,
    pub(crate) audio_get_size: Option<FnAudioGetSize>,
    pub(crate) audio_get_data: Option<FnAudioGetData>,
    pub(crate) audio_set_data: Option<FnAudioSetData>,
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
const CORE_GRAPHICS: &str = "/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics";
const CORE_AUDIO: &str = "/System/Library/Frameworks/CoreAudio.framework/CoreAudio";
const IO_BLUETOOTH: &str = "/System/Library/Frameworks/IOBluetooth.framework/IOBluetooth";
const DISPLAY_SERVICES: &str =
    "/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices";
const IOKIT: &str = "/System/Library/Frameworks/IOKit.framework/IOKit";
const CORE_DISPLAY: &str = "/System/Library/Frameworks/CoreDisplay.framework/CoreDisplay";
const SYSTEM_CONFIG: &str =
    "/System/Library/Frameworks/SystemConfiguration.framework/SystemConfiguration";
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

fn dlsym_cached(
    handles: &mut HashMap<&'static str, Option<*mut c_void>>,
    library: &'static str,
    symbol: &str,
) -> Option<*mut c_void> {
    let handle = *handles.entry(library).or_insert_with(|| {
        let lib_c = CString::new(library).ok()?;
        // SAFETY: Valid NUL-terminated C string; opens each system framework at most once per process.
        let h = unsafe { libc::dlopen(lib_c.as_ptr(), libc::RTLD_LAZY) };
        (!h.is_null()).then_some(h)
    });
    let h = handle?;
    let sym_c = CString::new(symbol).ok()?;
    // SAFETY: `h` is a valid non-null handle from `dlopen`; `sym_c` is NUL-terminated.
    let ptr = unsafe { libc::dlsym(h, sym_c.as_ptr()) };
    (!ptr.is_null()).then_some(ptr)
}

pub(crate) fn table() -> &'static SpiTable {
    SPI.get_or_init(|| {
        let mut handles: HashMap<&'static str, Option<*mut c_void>> = HashMap::new();
        let probes = PROBE_LIST
            .iter()
            .map(|&(lib, sym, feature)| CapabilityProbe {
                feature: feature.to_owned(),
                available: dlsym_cached(&mut handles, lib, sym).is_some(),
            })
            .collect();

        // SAFETY: Each `transmute` binds a verified system framework symbol pointer to its exact
        // macOS 27.3 C ABI signature, called at most once during `OnceLock` initialization.
        unsafe {
            SpiTable {
                sls_main_conn: dlsym_cached(&mut handles, SKYLIGHT, "SLSMainConnectionID")
                    .map(|p| std::mem::transmute(p)),
                sls_set_menubar: dlsym_cached(&mut handles, SKYLIGHT, "SLSSetMenuBarInsetAndAlpha")
                    .map(|p| std::mem::transmute(p)),
                sls_get_dock_rect: dlsym_cached(
                    &mut handles,
                    SKYLIGHT,
                    "SLSGetDockRectWithOrientation",
                )
                .map(|p| std::mem::transmute(p)),
                sls_set_dock_rect: dlsym_cached(
                    &mut handles,
                    SKYLIGHT,
                    "SLSSetDockRectWithOrientation",
                )
                .map(|p| std::mem::transmute(p)),
                core_dock_get_autohide: dlsym_cached(
                    &mut handles,
                    APP_SERVICES,
                    "CoreDockGetAutoHideEnabled",
                )
                .map(|p| std::mem::transmute(p)),
                core_dock_set_autohide: dlsym_cached(
                    &mut handles,
                    APP_SERVICES,
                    "CoreDockSetAutoHideEnabled",
                )
                .map(|p| std::mem::transmute(p)),
                display_get_brightness: dlsym_cached(
                    &mut handles,
                    DISPLAY_SERVICES,
                    "DisplayServicesGetBrightness",
                )
                .map(|p| std::mem::transmute(p)),
                display_set_brightness: dlsym_cached(
                    &mut handles,
                    DISPLAY_SERVICES,
                    "DisplayServicesSetBrightness",
                )
                .map(|p| std::mem::transmute(p)),
                bt_get_power: dlsym_cached(
                    &mut handles,
                    IO_BLUETOOTH,
                    "IOBluetoothPreferenceGetControllerPowerState",
                )
                .map(|p| std::mem::transmute(p)),
                bt_set_power: dlsym_cached(
                    &mut handles,
                    IO_BLUETOOTH,
                    "IOBluetoothPreferenceSetControllerPowerState",
                )
                .map(|p| std::mem::transmute(p)),
                tcc_preflight: dlsym_cached(&mut handles, TCC, "TCCAccessPreflight")
                    .map(|p| std::mem::transmute(p)),
                ax_trusted: dlsym_cached(&mut handles, APP_SERVICES, "AXIsProcessTrusted")
                    .map(|p| std::mem::transmute(p)),
                ax_trusted_opts: dlsym_cached(
                    &mut handles,
                    APP_SERVICES,
                    "AXIsProcessTrustedWithOptions",
                )
                .map(|p| std::mem::transmute(p)),
                cg_preflight_screen: dlsym_cached(
                    &mut handles,
                    CORE_GRAPHICS,
                    "CGPreflightScreenCaptureAccess",
                )
                .map(|p| std::mem::transmute(p)),
                cg_request_screen: dlsym_cached(
                    &mut handles,
                    CORE_GRAPHICS,
                    "CGRequestScreenCaptureAccess",
                )
                .map(|p| std::mem::transmute(p)),
                cg_preflight_post: dlsym_cached(
                    &mut handles,
                    CORE_GRAPHICS,
                    "CGPreflightPostEventAccess",
                )
                .map(|p| std::mem::transmute(p)),
                cg_session_dict: dlsym_cached(
                    &mut handles,
                    CORE_GRAPHICS,
                    "CGSessionCopyCurrentDictionary",
                )
                .map(|p| std::mem::transmute(p)),
                sc_store_create: dlsym_cached(&mut handles, SYSTEM_CONFIG, "SCDynamicStoreCreate")
                    .map(|p| std::mem::transmute(p)),
                sc_store_copy_value: dlsym_cached(
                    &mut handles,
                    SYSTEM_CONFIG,
                    "SCDynamicStoreCopyValue",
                )
                .map(|p| std::mem::transmute(p)),
                iopm_find: dlsym_cached(&mut handles, IOKIT, "IOPMFindPowerManagement")
                    .map(|p| std::mem::transmute(p)),
                iopm_sleep: dlsym_cached(&mut handles, IOKIT, "IOPMSleepSystem")
                    .map(|p| std::mem::transmute(p)),
                io_close: dlsym_cached(&mut handles, IOKIT, "IOServiceClose")
                    .map(|p| std::mem::transmute(p)),
                iopm_assert_create: dlsym_cached(
                    &mut handles,
                    IOKIT,
                    "IOPMAssertionCreateWithName",
                )
                .map(|p| std::mem::transmute(p)),
                iopm_assert_release: dlsym_cached(&mut handles, IOKIT, "IOPMAssertionRelease")
                    .map(|p| std::mem::transmute(p)),
                iops_copy_info: dlsym_cached(&mut handles, IOKIT, "IOPSCopyPowerSourcesInfo")
                    .map(|p| std::mem::transmute(p)),
                iops_copy_list: dlsym_cached(&mut handles, IOKIT, "IOPSCopyPowerSourcesList")
                    .map(|p| std::mem::transmute(p)),
                iops_get_desc: dlsym_cached(&mut handles, IOKIT, "IOPSGetPowerSourceDescription")
                    .map(|p| std::mem::transmute(p)),
                iops_get_source: dlsym_cached(
                    &mut handles,
                    IOKIT,
                    "IOPSGetProvidingPowerSourceType",
                )
                .map(|p| std::mem::transmute(p)),
                audio_get_size: dlsym_cached(
                    &mut handles,
                    CORE_AUDIO,
                    "AudioObjectGetPropertyDataSize",
                )
                .map(|p| std::mem::transmute(p)),
                audio_get_data: dlsym_cached(
                    &mut handles,
                    CORE_AUDIO,
                    "AudioObjectGetPropertyData",
                )
                .map(|p| std::mem::transmute(p)),
                audio_set_data: dlsym_cached(
                    &mut handles,
                    CORE_AUDIO,
                    "AudioObjectSetPropertyData",
                )
                .map(|p| std::mem::transmute(p)),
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
    if !level.is_finite() {
        return false;
    }
    let Some(func) = table().display_set_brightness else {
        return false;
    };
    // SAFETY: Clamped finite scalar passed to cached `DisplayServicesSetBrightness`.
    unsafe { func(display_id, level.clamp(0.0, 1.0)) == 0 }
}

#[must_use]
pub fn get_dock_autohide() -> Option<bool> {
    let func = table().core_dock_get_autohide?;
    // SAFETY: Read-only query returning C `Boolean` (`u8`, `0` or non-zero).
    Some(unsafe { func() != 0 })
}

pub fn set_dock_autohide(enabled: bool) -> bool {
    let Some(func) = table().core_dock_set_autohide else {
        return false;
    };
    // SAFETY: Invokes cached `CoreDockSetAutoHideEnabled` with C `Boolean` (`0` or `1`).
    unsafe { func(u8::from(enabled)) };
    true
}

#[must_use]
pub fn get_dock_rect() -> Option<(Rect, i32, i32)> {
    let main_conn = table().sls_main_conn?;
    let get_rect = table().sls_get_dock_rect?;
    let mut rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0));
    let mut reason: c_int = 0;
    let mut orientation: c_int = 0;
    // SAFETY: Valid aligned out-pointers passed to 4-arg `SLSGetDockRectWithOrientation`.
    let ok = unsafe {
        let cid = main_conn();
        get_rect(cid, &raw mut rect, &raw mut reason, &raw mut orientation) == 0
    };
    ok.then(|| {
        (
            Rect::new(
                rect.origin.x,
                rect.origin.y,
                rect.size.width.max(0.0),
                rect.size.height.max(0.0),
            ),
            reason,
            orientation,
        )
    })
}

/// Reserves Dock edge space via SkyLight `SLSSetDockRectWithOrientation`.
/// Releasing (`None`) does NOT overwrite Dock auto-hide so the caller can restore user preference.
pub fn set_dock_reserve(reserve: Option<(DockEdge, f64)>) -> bool {
    let Some((edge, size)) = reserve else {
        return true;
    };
    if !size.is_finite() || size <= 0.0 {
        return false;
    }
    let _ = set_dock_autohide(true);
    let (Some(main_conn), Some(set_rect)) = (table().sls_main_conn, table().sls_set_dock_rect)
    else {
        return true;
    };
    let main_bounds = crate::display::snapshot_displays()
        .into_iter()
        .next()
        .map(|d| d.frame)
        .unwrap_or(Rect::new(0.0, 0.0, 1512.0, 982.0));
    let (cg_rect, orientation) = match edge {
        DockEdge::Bottom => (
            CGRect::new(
                CGPoint::new(
                    main_bounds.origin.x,
                    main_bounds.origin.y + main_bounds.size.height - size,
                ),
                CGSize::new(main_bounds.size.width, size),
            ),
            2,
        ),
        DockEdge::Left => (
            CGRect::new(
                CGPoint::new(main_bounds.origin.x, main_bounds.origin.y),
                CGSize::new(size, main_bounds.size.height),
            ),
            3,
        ),
        DockEdge::Right => (
            CGRect::new(
                CGPoint::new(
                    main_bounds.origin.x + main_bounds.size.width - size,
                    main_bounds.origin.y,
                ),
                CGSize::new(size, main_bounds.size.height),
            ),
            4,
        ),
    };
    let reason = get_dock_rect().map_or(0, |(_, r, _)| r);
    // SAFETY: Calls cached `SLSMainConnectionID` and 4-arg `SLSSetDockRectWithOrientation`.
    unsafe { set_rect(main_conn(), cg_rect, reason, orientation) == 0 }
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

#[must_use]
pub fn get_bluetooth_power() -> Option<bool> {
    let func = table().bt_get_power?;
    // SAFETY: Read-only query returning 0 (off) or 1 (on).
    Some(unsafe { func() != 0 })
}

pub fn set_bluetooth_power(enabled: bool) -> bool {
    let Some(func) = table().bt_set_power else {
        return false;
    };
    // SAFETY: Invokes cached `IOBluetoothPreferenceSetControllerPowerState` with 0 or 1.
    unsafe { func(c_int::from(enabled)) };
    true
}

#[must_use]
pub fn ax_is_trusted() -> Option<bool> {
    let func = table().ax_trusted?;
    // SAFETY: Read-only Accessibility trust check returning C `Boolean` (`u8`).
    Some(unsafe { func() != 0 })
}

#[must_use]
pub fn ax_request_trust_prompt() -> Option<bool> {
    let func = table().ax_trusted_opts?;
    let key = CFString::from_str("AXTrustedCheckOptionPrompt");
    let val = CFBoolean::new(true);
    let dict = CFDictionary::from_slices(&[&*key], &[val]);
    let raw: *const CFDictionary<CFString, CFBoolean> = &*dict;
    // SAFETY: `CFDictionary` reference address is the exact `CFDictionaryRef` expected by AX.
    Some(unsafe { func(raw.cast()) != 0 })
}

#[must_use]
pub fn cg_preflight_screen_capture() -> Option<bool> {
    let func = table().cg_preflight_screen?;
    // SAFETY: Read-only Screen Recording preflight check returning C `Boolean` (`u8`).
    Some(unsafe { func() != 0 })
}

#[must_use]
pub fn cg_request_screen_capture() -> Option<bool> {
    let func = table().cg_request_screen?;
    // SAFETY: Triggers native macOS Screen Recording prompt returning C `Boolean` (`u8`).
    Some(unsafe { func() != 0 })
}

#[must_use]
pub fn cg_preflight_post_event() -> bool {
    table().cg_preflight_post.is_some_and(|func| {
        // SAFETY: Read-only CoreGraphics post-event preflight query returning C `Boolean` (`u8`).
        unsafe { func() != 0 }
    })
}

/// Safe RAII wrapper over `CGSessionCopyCurrentDictionary` (`+1` retained `CFDictionary`).
#[must_use]
pub fn cg_session_copy_dict() -> Option<CFRetained<CFDictionary<CFString, CFType>>> {
    let func = table().cg_session_dict?;
    // SAFETY: Read-only query returning a `+1` retained `CFDictionaryRef` (or null).
    let ptr = unsafe { func() };
    let nn = NonNull::new(ptr.cast_mut())?;
    // SAFETY: Non-null `+1` retained `CFDictionary` wrapped immediately in `CFRetained`.
    Some(unsafe { CFRetained::from_raw(nn.cast()) })
}

/// Read-only `TCCAccessPreflight` query (`0` = granted, `1` = denied, `2` = unknown).
#[must_use]
pub fn tcc_preflight(service_name: &str) -> Option<c_int> {
    let func = table().tcc_preflight?;
    let cf = CFString::from_str(service_name);
    let raw_ptr: *const CFString = &*cf;
    // SAFETY: `CFString` is an opaque extern type whose reference address is the exact `CFStringRef`.
    Some(unsafe { func(raw_ptr.cast(), std::ptr::null()) })
}
