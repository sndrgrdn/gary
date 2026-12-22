#![allow(unsafe_code)]

//! Cached `OnceLock<SpiTable>` dynamic `dlsym` macOS 27.3 framework & SPI table.
//!
//! Resolves every system framework handle and symbol at most once per process (zero per-call
//! `CString` allocation, zero `dlopen` handle leak, `u8` C `Boolean` ABI soundness, and RAII
//! `CFRetained` wrappers on all CoreFoundation return values).

use std::collections::BTreeMap;
use std::ffi::{CString, c_int, c_void};
use std::sync::OnceLock;

use gary_types::{CapabilityProbe, DockEdge, Rect};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString, CGPoint, CGRect, CGSize};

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
type FnCgPreflightPost = unsafe extern "C" fn() -> u8;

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

macro_rules! spi_symbols {
    ($(
        $vis:vis $field:ident : $ty:ty => ($lib:expr, $sym:literal)
    ),+ $(,)?) => {
        pub(crate) struct SpiTable {
            $(
                $vis $field: Option<$ty>,
            )+
            probes: Vec<CapabilityProbe>,
        }

        impl SpiTable {
            fn resolve(
                handles: &mut BTreeMap<&'static str, Option<*mut c_void>>,
                probes: Vec<CapabilityProbe>,
            ) -> Self {
                // SAFETY: Each `transmute` binds a verified system framework symbol pointer to its exact
                // macOS 27.3 C ABI signature, called at most once during `OnceLock` initialization.
                unsafe {
                    Self {
                        $(
                            $field: dlsym_cached(handles, $lib, $sym)
                                .map(|p| std::mem::transmute::<*mut c_void, $ty>(p)),
                        )+
                        probes,
                    }
                }
            }
        }
    };
}

spi_symbols! {
    sls_main_conn: FnMainConn => (SKYLIGHT, "SLSMainConnectionID"),
    sls_set_menubar: FnSetMenuBar => (SKYLIGHT, "SLSSetMenuBarInsetAndAlpha"),
    sls_get_dock_rect: FnGetDockRect => (SKYLIGHT, "SLSGetDockRectWithOrientation"),
    sls_set_dock_rect: FnSetDockRect => (SKYLIGHT, "SLSSetDockRectWithOrientation"),
    core_dock_get_autohide: FnGetDockAutoHide => (APP_SERVICES, "CoreDockGetAutoHideEnabled"),
    core_dock_set_autohide: FnSetDockAutoHide => (APP_SERVICES, "CoreDockSetAutoHideEnabled"),
    display_get_brightness: FnGetBrightness => (DISPLAY_SERVICES, "DisplayServicesGetBrightness"),
    display_set_brightness: FnSetBrightness => (DISPLAY_SERVICES, "DisplayServicesSetBrightness"),
    bt_get_power: FnGetBluetoothPower => (IO_BLUETOOTH, "IOBluetoothPreferenceGetControllerPowerState"),
    bt_set_power: FnSetBluetoothPower => (IO_BLUETOOTH, "IOBluetoothPreferenceSetControllerPowerState"),
    tcc_preflight: FnTccPreflight => (TCC, "TCCAccessPreflight"),
    ax_trusted: FnAxTrusted => (APP_SERVICES, "AXIsProcessTrusted"),
    ax_trusted_opts: FnAxTrustedOpts => (APP_SERVICES, "AXIsProcessTrustedWithOptions"),
    cg_preflight_post: FnCgPreflightPost => (CORE_GRAPHICS, "CGPreflightPostEventAccess"),

    pub(crate) iopm_find: FnIopmFind => (IOKIT, "IOPMFindPowerManagement"),
    pub(crate) iopm_sleep: FnIopmSleep => (IOKIT, "IOPMSleepSystem"),
    pub(crate) io_close: FnIoClose => (IOKIT, "IOServiceClose"),
    pub(crate) iopm_assert_create: FnIopmAssertCreate => (IOKIT, "IOPMAssertionCreateWithName"),
    pub(crate) iopm_assert_release: FnIopmAssertRelease => (IOKIT, "IOPMAssertionRelease"),
    pub(crate) iops_copy_info: FnIopsCopyInfo => (IOKIT, "IOPSCopyPowerSourcesInfo"),
    pub(crate) iops_copy_list: FnIopsCopyList => (IOKIT, "IOPSCopyPowerSourcesList"),
    pub(crate) iops_get_desc: FnIopsGetDesc => (IOKIT, "IOPSGetPowerSourceDescription"),
    pub(crate) iops_get_source: FnIopsGetSource => (IOKIT, "IOPSGetProvidingPowerSourceType"),
    pub(crate) audio_get_size: FnAudioGetSize => (CORE_AUDIO, "AudioObjectGetPropertyDataSize"),
    pub(crate) audio_get_data: FnAudioGetData => (CORE_AUDIO, "AudioObjectGetPropertyData"),
    pub(crate) audio_set_data: FnAudioSetData => (CORE_AUDIO, "AudioObjectSetPropertyData"),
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
    (TCC, "TCCAccessPreflight", "tcc-preflight"),
];

/// Opens a macOS framework or dynamic library with `RTLD_LAZY`, returning null on failure.
pub(crate) fn dlopen_framework(path: &str) -> *mut c_void {
    let Ok(cpath) = CString::new(path) else {
        return std::ptr::null_mut();
    };
    // SAFETY: `cpath` is NUL-terminated; system frameworks stay resident for process lifetime.
    unsafe { libc::dlopen(cpath.as_ptr(), libc::RTLD_LAZY) }
}

/// Resolves `name` from `handle` (or `RTLD_DEFAULT` when `handle` is null) as function pointer `F`.
///
/// # Safety
/// Caller must ensure `F` matches the exact C ABI signature of `name` and `handle` is either null
/// (`RTLD_DEFAULT`) or a valid handle returned by `dlopen`.
pub(crate) unsafe fn dlsym_fn<F: Copy>(handle: *mut c_void, name: &str) -> Option<F> {
    let cname = CString::new(name).ok()?;
    let target = if handle.is_null() {
        libc::RTLD_DEFAULT
    } else {
        handle
    };
    // SAFETY: Caller supplies a valid handle or `RTLD_DEFAULT` and `cname` is NUL-terminated.
    let ptr = unsafe { libc::dlsym(target, cname.as_ptr()) };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `F` matches the exact C ABI signature of `name`.
    Some(unsafe { std::mem::transmute_copy::<*mut c_void, F>(&ptr) })
}

fn dlsym_cached(
    handles: &mut BTreeMap<&'static str, Option<*mut c_void>>,
    library: &'static str,
    symbol: &str,
) -> Option<*mut c_void> {
    let handle = *handles.entry(library).or_insert_with(|| {
        let h = dlopen_framework(library);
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
        let mut handles: BTreeMap<&'static str, Option<*mut c_void>> = BTreeMap::new();
        let probes = PROBE_LIST
            .iter()
            .map(|&(lib, sym, feature)| CapabilityProbe {
                feature: feature.to_owned(),
                available: dlsym_cached(&mut handles, lib, sym).is_some(),
            })
            .collect();

        SpiTable::resolve(&mut handles, probes)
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
    let (Some(main_conn), Some(set_rect)) = (table().sls_main_conn, table().sls_set_dock_rect)
    else {
        return false;
    };
    let _ = set_dock_autohide(true);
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

pub(crate) fn has_bluetooth_usage_description() -> bool {
    static HAS_KEY: OnceLock<bool> = OnceLock::new();
    *HAS_KEY.get_or_init(|| {
        let Some(cls) = objc2::runtime::AnyClass::get(c"NSBundle") else {
            return false;
        };
        let key = objc2_foundation::NSString::from_str("NSBluetoothAlwaysUsageDescription");
        // SAFETY: Standard read-only Foundation lookup on the process main bundle.
        unsafe {
            let bundle: *const objc2::runtime::AnyObject = objc2::msg_send![cls, mainBundle];
            if bundle.is_null() {
                return false;
            }
            let val: *const objc2::runtime::AnyObject =
                objc2::msg_send![bundle, objectForInfoDictionaryKey: &*key];
            !val.is_null()
        }
    })
}

#[must_use]
pub fn get_bluetooth_power() -> Option<bool> {
    if !has_bluetooth_usage_description() {
        return None;
    }
    let func = table().bt_get_power?;
    // SAFETY: Read-only query returning 0 (off) or 1 (on); Info.plist key verified above.
    Some(unsafe { func() != 0 })
}

pub fn set_bluetooth_power(enabled: bool) -> bool {
    if !has_bluetooth_usage_description() {
        return false;
    }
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
pub fn cg_preflight_post_event() -> bool {
    table().cg_preflight_post.is_some_and(|func| {
        // SAFETY: Read-only CoreGraphics post-event preflight query returning C `Boolean` (`u8`).
        unsafe { func() != 0 }
    })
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

type FnLsGetCurrentAsn = unsafe extern "C" fn() -> *const c_void;
type FnLsAppCheckIn = unsafe extern "C" fn(c_int, *const c_void) -> *const c_void;
type FnLsSetAppInfoItem = unsafe extern "C" fn(
    c_int,
    *const c_void,
    *const c_void,
    *const c_void,
    *mut *const c_void,
) -> i32;

struct LsDisplayApi {
    get_current_asn: FnLsGetCurrentAsn,
    app_check_in: FnLsAppCheckIn,
    set_app_info_item: FnLsSetAppInfoItem,
    display_name_key: *const c_void,
}

// SAFETY: Every field is either an immutable system framework function pointer or an immortal
// CoreFoundation key constant exported by ApplicationServices.
unsafe impl Send for LsDisplayApi {}
// SAFETY: Function pointers and immortal CFString key constants are safely shared across threads.
unsafe impl Sync for LsDisplayApi {}

fn ls_display_api() -> Option<&'static LsDisplayApi> {
    static LS_DISPLAY: OnceLock<Option<LsDisplayApi>> = OnceLock::new();
    LS_DISPLAY
        .get_or_init(|| {
            let handle = dlopen_framework(APP_SERVICES);
            if handle.is_null() {
                return None;
            }
            // SAFETY: Exact macOS 27.3 ApplicationServices LaunchServices SPI signatures.
            unsafe {
                let get_current_asn =
                    dlsym_fn::<FnLsGetCurrentAsn>(handle, "_LSGetCurrentApplicationASN")?;
                let app_check_in = dlsym_fn::<FnLsAppCheckIn>(handle, "_LSApplicationCheckIn")?;
                let set_app_info_item =
                    dlsym_fn::<FnLsSetAppInfoItem>(handle, "_LSSetApplicationInformationItem")?;
                let key_sym = libc::dlsym(handle, c"_kLSDisplayNameKey".as_ptr());
                if key_sym.is_null() {
                    return None;
                }
                let display_name_key = key_sym.cast::<*const c_void>().read();
                if display_name_key.is_null() {
                    return None;
                }
                Some(LsDisplayApi {
                    get_current_asn,
                    app_check_in,
                    set_app_info_item,
                    display_name_key,
                })
            }
        })
        .as_ref()
}

fn build_ls_checkin_dict(name: &str) -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSString;

    let bundle_cls = AnyClass::get(c"NSBundle")?;
    let mut_dict_cls = AnyClass::get(c"NSMutableDictionary")?;
    // SAFETY: Standard Foundation lookups and dictionary mutations; returned objects are retained
    // immediately into `Retained<AnyObject>`.
    unsafe {
        let dict: Retained<AnyObject> = {
            let bundle: *const AnyObject = objc2::msg_send![bundle_cls, mainBundle];
            let info: *const AnyObject = if bundle.is_null() {
                std::ptr::null()
            } else {
                objc2::msg_send![bundle, infoDictionary]
            };
            if info.is_null() {
                let empty: *mut AnyObject = objc2::msg_send![mut_dict_cls, dictionary];
                Retained::retain(empty)?
            } else {
                let copy: *mut AnyObject = objc2::msg_send![info, mutableCopy];
                Retained::from_raw(copy)?
            }
        };
        let ui_key = NSString::from_str("LSUIElement");
        let ui_val = CFBoolean::new(true);
        let ui_val_obj: *const AnyObject = (&raw const *ui_val).cast();
        let _: () = objc2::msg_send![&*dict, setObject: ui_val_obj, forKey: &*ui_key];

        let cf_name = NSString::from_str(name);
        let bundle_name_key = NSString::from_str("CFBundleName");
        let display_name_key = NSString::from_str("CFBundleDisplayName");
        let _: () = objc2::msg_send![&*dict, setObject: &*cf_name, forKey: &*bundle_name_key];
        let _: () = objc2::msg_send![&*dict, setObject: &*cf_name, forKey: &*display_name_key];
        Some(dict)
    }
}

/// Sets this process's LaunchServices display name (used by Activity Monitor).
///
/// Checks the process in as a `UIElement` when it has not yet registered with LaunchServices,
/// keeping the host bundle identifier and avoiding a Dock icon. Returns `false` if the name is
/// empty/whitespace or if the SPI is unavailable.
pub fn set_process_display_name(name: &str) -> bool {
    const K_LS_DEFAULT_SESSION_ID: c_int = -2;

    if name.trim().is_empty() {
        return false;
    }
    let Some(api) = ls_display_api() else {
        return false;
    };
    let cf_name = CFString::from_str(name);
    let cf_name_ptr: *const c_void = (&raw const *cf_name).cast();

    // SAFETY: `api` holds validated ApplicationServices SPI pointers and `cf_name` outlives both
    // synchronous calls.
    unsafe {
        let asn = (api.get_current_asn)();
        if !asn.is_null()
            && (api.set_app_info_item)(
                K_LS_DEFAULT_SESSION_ID,
                asn,
                api.display_name_key,
                cf_name_ptr,
                std::ptr::null_mut(),
            ) == 0
        {
            return true;
        }
        let Some(info_dict) = build_ls_checkin_dict(name) else {
            return false;
        };
        let _ = (api.app_check_in)(
            K_LS_DEFAULT_SESSION_ID,
            objc2::rc::Retained::as_ptr(&info_dict).cast(),
        );
        let asn = (api.get_current_asn)();
        if asn.is_null() {
            return false;
        }
        (api.set_app_info_item)(
            K_LS_DEFAULT_SESSION_ID,
            asn,
            api.display_name_key,
            cf_name_ptr,
            std::ptr::null_mut(),
        ) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::set_process_display_name;
    use tear_pbt::{gens, prop_assert, property};

    #[tear_pbt::test]
    fn blank_process_display_names_are_rejected() {
        property(gens::constant_from(["", " ", "   \t\n"]), |_cx, name| {
            prop_assert!(!set_process_display_name(name));
        })
        .check();
    }
}
