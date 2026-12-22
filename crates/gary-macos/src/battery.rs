#![allow(unsafe_code)]

//! Read-only IOKit power-source battery reader (`IOPSCopyPowerSourcesInfo`).

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::time::Duration;

use gary_types::{BatterySnapshot, CapabilityName};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFRunLoop, CFRunLoopSource, CFString,
    CFType, kCFRunLoopCommonModes,
};

use crate::cache::TtlCache;
use crate::spi;

static BATTERY_CACHE: TtlCache<BatterySnapshot> = TtlCache::new(Duration::from_secs(2));
static BATTERY_SOURCE_REGISTERED: OnceLock<bool> = OnceLock::new();

type FnIopsNotificationCreateRunLoopSource =
    unsafe extern "C" fn(unsafe extern "C" fn(*mut c_void), *mut c_void) -> *mut c_void;

unsafe extern "C" fn on_power_source_change(_ctx: *mut c_void) {
    BATTERY_CACHE.invalidate();
    crate::feed_wake::notify(CapabilityName::Battery);
}

/// Registers `IOPSNotificationCreateRunLoopSource` on the main `CFRunLoop` once (`0 Hz` idle).
pub(crate) fn ensure_listener() {
    let _ = BATTERY_SOURCE_REGISTERED.get_or_init(|| {
        let handle = spi::dlopen_framework("/System/Library/Frameworks/IOKit.framework/IOKit");
        if handle.is_null() {
            return false;
        }
        // SAFETY: Symbol signature matches `IOKit/ps/IOPowerSources.h`.
        let create: Option<FnIopsNotificationCreateRunLoopSource> =
            unsafe { spi::dlsym_fn(handle, "IOPSNotificationCreateRunLoopSource") };
        let Some(create_fn) = create else {
            return false;
        };
        let Some(main_rl) = CFRunLoop::main() else {
            return false;
        };
        // SAFETY: Valid C callback and null context; returns a `+1` retained `CFRunLoopSourceRef`.
        let raw = unsafe { create_fn(on_power_source_change, std::ptr::null_mut()) };
        let Some(nn) = NonNull::new(raw) else {
            return false;
        };
        // SAFETY: Wrapped immediately in `CFRetained<CFRunLoopSource>` and retained by `main_rl`.
        let source: CFRetained<CFRunLoopSource> = unsafe { CFRetained::from_raw(nn.cast()) };
        // SAFETY: `kCFRunLoopCommonModes` is a static system mode constant.
        unsafe {
            main_rl.add_source(Some(&source), kCFRunLoopCommonModes);
        }
        main_rl.wake_up();
        true
    });
}

/// Reads internal battery percentage, charging state, and power source via IOKit.
#[must_use]
pub fn battery_snapshot() -> BatterySnapshot {
    BATTERY_CACHE
        .get_or_refresh(read_battery_native)
        .as_ref()
        .clone()
}

fn read_battery_native() -> BatterySnapshot {
    let t = spi::table();
    let (Some(copy_info), Some(copy_list), Some(get_desc), Some(get_source)) = (
        t.iops_copy_info,
        t.iops_copy_list,
        t.iops_get_desc,
        t.iops_get_source,
    ) else {
        return BatterySnapshot::default();
    };

    // SAFETY: `IOPSCopyPowerSourcesInfo` returns a `+1` retained `CFTypeRef` (or null).
    let info_raw = unsafe { copy_info() };
    let Some(info_nn) = NonNull::new(info_raw.cast_mut()) else {
        return BatterySnapshot::default();
    };
    // SAFETY: Balanced ownership wrapped immediately in `CFRetained<CFType>`.
    let _info: CFRetained<CFType> = unsafe { CFRetained::from_raw(info_nn.cast()) };

    // SAFETY: `IOPSGetProvidingPowerSourceType` returns a borrowed `CFStringRef` (or null).
    let src_raw = unsafe { get_source(info_raw) };
    let source = if let Some(nn) = NonNull::new(src_raw.cast_mut()) {
        // SAFETY: Borrowed non-null `CFStringRef` valid while `info` is alive.
        let s: &CFString = unsafe { nn.cast::<CFString>().as_ref() };
        if s.to_string().contains("Battery") {
            "battery".to_owned()
        } else {
            "ac".to_owned()
        }
    } else {
        "ac".to_owned()
    };

    // SAFETY: `IOPSCopyPowerSourcesList` returns a `+1` retained `CFArrayRef` (or null).
    let list_raw = unsafe { copy_list(info_raw) };
    let Some(list_nn) = NonNull::new(list_raw.cast_mut()) else {
        return BatterySnapshot {
            present: false,
            percent: None,
            charging: false,
            source,
        };
    };
    // SAFETY: Balanced ownership wrapped immediately in `CFRetained<CFArray>`.
    let list: CFRetained<CFArray> = unsafe { CFRetained::from_raw(list_nn.cast()) };
    let count = list.count();
    let k_cur = CFString::from_str("Current Capacity");
    let k_max = CFString::from_str("Max Capacity");
    let k_chg = CFString::from_str("Is Charging");

    for idx in 0..count {
        // SAFETY: `idx` is within `0..count`.
        let elem = unsafe { list.value_at_index(idx) };
        if elem.is_null() {
            continue;
        }
        // SAFETY: Returns borrowed `CFDictionaryRef` owned by `info`.
        let desc_raw = unsafe { get_desc(info_raw, elem) };
        let Some(desc_nn) = NonNull::new(desc_raw.cast_mut()) else {
            continue;
        };
        // SAFETY: Borrowed `CFDictionary` valid while `info` is alive.
        let desc: &CFDictionary<CFString, CFType> = unsafe { desc_nn.cast().as_ref() };

        let cur = desc
            .get(&k_cur)
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_f64());
        let max = desc
            .get(&k_max)
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_f64());
        let charging = desc
            .get(&k_chg)
            .and_then(|v| v.downcast::<CFBoolean>().ok())
            .is_some_and(|b| b.value());

        if let (Some(c), Some(m)) = (cur, max)
            && m > 0.0
        {
            return BatterySnapshot {
                present: true,
                percent: Some(((c / m) * 100.0).clamp(0.0, 100.0)),
                charging,
                source,
            };
        }
    }

    BatterySnapshot {
        present: false,
        percent: None,
        charging: false,
        source,
    }
}
