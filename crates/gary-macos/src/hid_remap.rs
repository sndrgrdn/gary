#![allow(unsafe_code)]

//! IOKit HID keyboard `UserKeyMapping` claim/restore helpers for Caps Lock -> F18 Hyper key.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::OnceLock;

use gary_types::{HyperKeyMapping, HyperKeyTap};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
};

const HID_PAGE_GENERIC_DESKTOP: u32 = 0x01;
const HID_USAGE_GD_KEYBOARD: u32 = 0x06;
const KIO_HID_PARAM_CONNECT_TYPE: u32 = 1;
const KIO_HID_CAPS_LOCK_STATE: i32 = 1;
const KERN_SUCCESS: c_int = 0;

type FnHidClientCreate = unsafe extern "C" fn(*const c_void) -> *const c_void;
type FnHidClientCopyServices = unsafe extern "C" fn(*const c_void) -> *const c_void;
// `IOHIDServiceClientConformsTo` returns `boolean_t` (`c_int`), verified in IOKit headers.
type FnHidServiceConformsTo = unsafe extern "C" fn(*const c_void, u32, u32) -> c_int;
type FnHidServiceGetRegistryId = unsafe extern "C" fn(*const c_void) -> *const c_void;
type FnHidServiceCopyProp = unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void;
type FnHidServiceSetProp = unsafe extern "C" fn(*const c_void, *const c_void, *const c_void) -> u8;
type FnIoServiceMatching = unsafe extern "C" fn(*const c_char) -> *const c_void;
type FnIoServiceGetMatching = unsafe extern "C" fn(u32, *const c_void) -> u32;
type FnIoServiceOpen = unsafe extern "C" fn(u32, u32, u32, *mut u32) -> c_int;
type FnIoServiceClose = unsafe extern "C" fn(u32) -> c_int;
type FnIoObjectRelease = unsafe extern "C" fn(u32) -> c_int;
type FnIoHidGetLockState = unsafe extern "C" fn(u32, i32, *mut u8) -> c_int;
type FnIoHidSetLockState = unsafe extern "C" fn(u32, i32, u8) -> c_int;
type FnMachTaskSelf = unsafe extern "C" fn() -> u32;

struct IoKitHidFns {
    client_create: Option<FnHidClientCreate>,
    copy_services: Option<FnHidClientCopyServices>,
    conforms_to: Option<FnHidServiceConformsTo>,
    get_registry_id: Option<FnHidServiceGetRegistryId>,
    copy_prop: Option<FnHidServiceCopyProp>,
    set_prop: Option<FnHidServiceSetProp>,
    service_matching: Option<FnIoServiceMatching>,
    get_matching: Option<FnIoServiceGetMatching>,
    service_open: Option<FnIoServiceOpen>,
    service_close: Option<FnIoServiceClose>,
    object_release: Option<FnIoObjectRelease>,
    get_lock_state: Option<FnIoHidGetLockState>,
    set_lock_state: Option<FnIoHidSetLockState>,
    mach_task_self_fn: Option<FnMachTaskSelf>,
}

// SAFETY: Resolved function pointers into system dynamic libraries live for process lifetime.
unsafe impl Send for IoKitHidFns {}
// SAFETY: Function pointers are immutable after initialization.
unsafe impl Sync for IoKitHidFns {}

static IOKIT_HID: OnceLock<IoKitHidFns> = OnceLock::new();

fn iokit() -> &'static IoKitHidFns {
    IOKIT_HID.get_or_init(|| {
        let handle =
            crate::spi::dlopen_framework("/System/Library/Frameworks/IOKit.framework/IOKit");
        let sys_handle = crate::spi::dlopen_framework("/usr/lib/libSystem.B.dylib");
        /// # Safety
        /// `T` must be a function pointer matching the exact C ABI signature of `name` in `h`.
        unsafe fn load<T: Copy>(h: *mut c_void, name: &str) -> Option<T> {
            const { assert!(std::mem::size_of::<T>() == std::mem::size_of::<*mut c_void>()) };
            // SAFETY: Caller ensures `T` matches `name` and `h` is checked non-null.
            (!h.is_null())
                .then(|| unsafe { crate::spi::dlsym_fn(h, name) })
                .flatten()
        }
        // SAFETY: Symbol signatures match Apple's IOKit/libSystem C headers.
        unsafe {
            IoKitHidFns {
                client_create: load(handle, "IOHIDEventSystemClientCreateSimpleClient"),
                copy_services: load(handle, "IOHIDEventSystemClientCopyServices"),
                conforms_to: load(handle, "IOHIDServiceClientConformsTo"),
                get_registry_id: load(handle, "IOHIDServiceClientGetRegistryID"),
                copy_prop: load(handle, "IOHIDServiceClientCopyProperty"),
                set_prop: load(handle, "IOHIDServiceClientSetProperty"),
                service_matching: load(handle, "IOServiceMatching"),
                get_matching: load(handle, "IOServiceGetMatchingService"),
                service_open: load(handle, "IOServiceOpen"),
                service_close: load(handle, "IOServiceClose"),
                object_release: load(handle, "IOObjectRelease"),
                get_lock_state: load(handle, "IOHIDGetModifierLockState"),
                set_lock_state: load(handle, "IOHIDSetModifierLockState"),
                mach_task_self_fn: load(sys_handle, "mach_task_self"),
            }
        }
    })
}

fn with_hid_client<R>(f: impl FnOnce(*const c_void, &IoKitHidFns) -> R) -> Option<R> {
    let fns = iokit();
    let create = fns.client_create?;
    // SAFETY: `IOHIDEventSystemClientCreateSimpleClient(NULL)` returns a `+1` retained CF object.
    let raw = unsafe { create(std::ptr::null()) };
    let nn = NonNull::new(raw.cast_mut())?;
    // SAFETY: Immediately wrapped in `CFRetained<CFType>` for deterministic CFRelease on drop.
    let client: CFRetained<CFType> = unsafe { CFRetained::from_raw(nn.cast()) };
    let out = f((&*client as *const CFType).cast(), fns);
    drop(client);
    Some(out)
}

fn keyboard_registry_id(service: *const c_void, fns: &IoKitHidFns) -> String {
    let Some(get_id) = fns.get_registry_id else {
        return format!("{service:p}");
    };
    // SAFETY: `IOHIDServiceClientGetRegistryID` returns a borrowed `CFTypeRef` (`CFNumber`).
    let raw = unsafe { get_id(service) };
    let Some(nn) = NonNull::new(raw.cast_mut()) else {
        return format!("{service:p}");
    };
    // SAFETY: Borrowed `CFType` valid for the lifetime of `service`.
    let obj: &CFType = unsafe { nn.cast().as_ref() };
    if let Ok(num) = obj.downcast_ref::<CFNumber>().ok_or(())
        && let Some(id) = num.as_i64()
    {
        return id.to_string();
    }
    format!("{service:p}")
}

fn read_keyboard_mappings(service: *const c_void, fns: &IoKitHidFns) -> Vec<HyperKeyMapping> {
    let Some(copy_prop) = fns.copy_prop else {
        return Vec::new();
    };
    let prop = CFString::from_str("UserKeyMapping");
    // SAFETY: `IOHIDServiceClientCopyProperty` returns a `+1` retained `CFTypeRef` or null.
    let raw = unsafe { copy_prop(service, (&*prop as *const CFString).cast()) };
    let Some(nn) = NonNull::new(raw.cast_mut()) else {
        return Vec::new();
    };
    // SAFETY: Immediately wrapped in `CFRetained<CFType>`.
    let obj: CFRetained<CFType> = unsafe { CFRetained::from_raw(nn.cast()) };
    let Ok(arr) = obj.downcast::<CFArray>() else {
        return Vec::new();
    };

    let src_key = CFString::from_str("HIDKeyboardModifierMappingSrc");
    let dst_key = CFString::from_str("HIDKeyboardModifierMappingDst");
    let count = arr.count();
    let mut out = Vec::new();
    for i in 0..count {
        // SAFETY: `i < count` within valid `CFArray`.
        let elem = unsafe { arr.value_at_index(i) };
        let Some(enn) = NonNull::new(elem.cast_mut()) else {
            continue;
        };
        // SAFETY: Borrowed element from `CFArray` while `arr` is alive.
        let etype: &CFType = unsafe { enn.cast().as_ref() };
        let Some(raw_dict) = etype.downcast_ref::<CFDictionary>() else {
            continue;
        };
        // SAFETY: `CFDictionary<K, V>` is `#[repr(transparent)]` over the opaque `CFDictionary`
        // type and `UserKeyMapping` elements are `CFDictionary<CFString, CFType>`.
        let dict: &CFDictionary<CFString, CFType> =
            unsafe { &*std::ptr::from_ref(raw_dict).cast::<CFDictionary<CFString, CFType>>() };
        let src = dict
            .get(&src_key)
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_i64());
        let dst = dict
            .get(&dst_key)
            .and_then(|v| v.downcast::<CFNumber>().ok())
            .and_then(|n| n.as_i64());
        if let (Some(s), Some(d)) = (src, dst) {
            out.push(HyperKeyMapping {
                source: s as u64,
                destination: d as u64,
            });
        }
    }
    out
}

fn write_keyboard_mappings(
    service: *const c_void,
    mappings: &[HyperKeyMapping],
    fns: &IoKitHidFns,
) -> bool {
    let Some(set_prop) = fns.set_prop else {
        return false;
    };
    let prop = CFString::from_str("UserKeyMapping");
    let src_key = CFString::from_str("HIDKeyboardModifierMappingSrc");
    let dst_key = CFString::from_str("HIDKeyboardModifierMappingDst");

    let mut dicts: Vec<CFRetained<CFDictionary<CFString, CFNumber>>> =
        Vec::with_capacity(mappings.len());
    for m in mappings {
        let s = CFNumber::new_i64(m.source as i64);
        let d = CFNumber::new_i64(m.destination as i64);
        dicts.push(CFDictionary::from_slices(
            &[&*src_key, &*dst_key],
            &[&*s, &*d],
        ));
    }
    let arr = CFArray::from_retained_objects(&dicts);
    // SAFETY: `service`, `prop`, and `arr` are valid live CoreFoundation objects.
    unsafe {
        set_prop(
            service,
            (&*prop as *const CFString).cast(),
            (&*arr as *const CFArray<CFDictionary<CFString, CFNumber>>).cast(),
        ) != 0
    }
}

pub(crate) fn set_caps_lock_state(change: impl FnOnce(bool) -> bool) -> bool {
    let fns = iokit();
    let (
        Some(matching_fn),
        Some(get_matching),
        Some(open_fn),
        Some(close_fn),
        Some(release_fn),
        Some(get_lock),
        Some(set_lock),
        Some(task_self_fn),
    ) = (
        fns.service_matching,
        fns.get_matching,
        fns.service_open,
        fns.service_close,
        fns.object_release,
        fns.get_lock_state,
        fns.set_lock_state,
        fns.mach_task_self_fn,
    )
    else {
        return false;
    };

    struct IoObjectGuard {
        handle: u32,
        release: FnIoObjectRelease,
    }
    impl Drop for IoObjectGuard {
        fn drop(&mut self) {
            // SAFETY: `self.handle` is a non-zero IOKit object owned by this guard.
            unsafe {
                let _ = (self.release)(self.handle);
            }
        }
    }

    struct IoConnectGuard {
        conn: u32,
        close: FnIoServiceClose,
    }
    impl Drop for IoConnectGuard {
        fn drop(&mut self) {
            // SAFETY: `self.conn` is a non-zero IOKit connection opened by `IOServiceOpen`.
            unsafe {
                let _ = (self.close)(self.conn);
            }
        }
    }

    let cls = c"IOHIDSystem";
    // SAFETY: `IOServiceMatching` returns a `+1` CFDictionary consumed by `IOServiceGetMatchingService`.
    let matching = unsafe { matching_fn(cls.as_ptr()) };
    if matching.is_null() {
        return false;
    }
    // SAFETY: `kIOMainPortDefault` is `0`; consumes `matching` reference.
    let service = unsafe { get_matching(0, matching) };
    if service == 0 {
        return false;
    }
    let service_guard = IoObjectGuard {
        handle: service,
        release: release_fn,
    };
    let mut conn: u32 = 0;
    // SAFETY: `service_guard.handle` is a valid `IOHIDSystem` service and `&raw mut conn` is aligned.
    let open_kr = unsafe {
        open_fn(
            service_guard.handle,
            task_self_fn(),
            KIO_HID_PARAM_CONNECT_TYPE,
            &raw mut conn,
        )
    };
    drop(service_guard);
    if open_kr != KERN_SUCCESS || conn == 0 {
        return false;
    }
    let conn_guard = IoConnectGuard {
        conn,
        close: close_fn,
    };
    let mut locked: u8 = 0;
    // SAFETY: `conn_guard.conn` is an open IOKit HID parameter connection and `&raw mut locked` is a valid `u8` out-parameter.
    unsafe {
        if get_lock(conn_guard.conn, KIO_HID_CAPS_LOCK_STATE, &raw mut locked) == KERN_SUCCESS {
            let next = u8::from(change(locked != 0));
            set_lock(conn_guard.conn, KIO_HID_CAPS_LOCK_STATE, next) == KERN_SUCCESS
        } else {
            false
        }
    }
}

pub(crate) enum ClaimOutcome {
    NewlyClaimed(Vec<HyperKeyMapping>),
    Adopted,
    Failed,
}

pub(crate) fn claim_keyboard_outcome(
    current: &[HyperKeyMapping],
    write: impl FnOnce(&[HyperKeyMapping]) -> bool,
) -> ClaimOutcome {
    let Some((next, prev)) = HyperKeyMapping::claim_caps_lock(current) else {
        return ClaimOutcome::Adopted;
    };
    if write(&next) {
        ClaimOutcome::NewlyClaimed(prev)
    } else {
        ClaimOutcome::Failed
    }
}

pub(crate) fn restore_keyboard(
    replaced: &BTreeMap<String, Vec<HyperKeyMapping>>,
    id: &str,
    current: &[HyperKeyMapping],
    write: impl FnOnce(&[HyperKeyMapping]) -> bool,
) -> bool {
    let prior = replaced.get(id).map_or(&[][..], Vec::as_slice);
    let Some(restored) = HyperKeyMapping::restore_caps_lock(current, prior) else {
        return false;
    };
    write(&restored)
}

fn for_each_hid_keyboard(mut f: impl FnMut(*const c_void, &IoKitHidFns)) {
    let _ = with_hid_client(|client, fns| {
        let (Some(copy_services), Some(conforms_to)) = (fns.copy_services, fns.conforms_to) else {
            return;
        };
        // SAFETY: `IOHIDEventSystemClientCopyServices` returns `+1` retained `CFArrayRef` or null.
        let raw = unsafe { copy_services(client) };
        let Some(nn) = NonNull::new(raw.cast_mut()) else {
            return;
        };
        // SAFETY: Immediately wrapped in `CFRetained<CFArray>`.
        let arr: CFRetained<CFArray> = unsafe { CFRetained::from_raw(nn.cast()) };
        for i in 0..arr.count() {
            // SAFETY: `i < count` within live `CFArray`.
            let svc = unsafe { arr.value_at_index(i) };
            if svc.is_null() {
                continue;
            }
            // SAFETY: Checks if service conforms to Generic Desktop / Keyboard (`boolean_t`).
            if unsafe { conforms_to(svc, HID_PAGE_GENERIC_DESKTOP, HID_USAGE_GD_KEYBOARD) } == 0 {
                continue;
            }
            f(svc, fns);
        }
    });
}

pub(crate) struct ClaimBatch {
    pub(crate) newly_claimed: BTreeMap<String, Vec<HyperKeyMapping>>,
    pub(crate) adopted: BTreeSet<String>,
}

pub(crate) fn claim_all_keyboards() -> ClaimBatch {
    let mut batch = ClaimBatch {
        newly_claimed: BTreeMap::new(),
        adopted: BTreeSet::new(),
    };
    for_each_hid_keyboard(|svc, fns| {
        let current = read_keyboard_mappings(svc, fns);
        let id = keyboard_registry_id(svc, fns);
        match claim_keyboard_outcome(&current, |next| write_keyboard_mappings(svc, next, fns)) {
            ClaimOutcome::NewlyClaimed(prev) => {
                batch.newly_claimed.entry(id).or_insert(prev);
            }
            ClaimOutcome::Adopted => {
                batch.adopted.insert(id);
            }
            ClaimOutcome::Failed => {}
        }
    });
    batch
}

pub(crate) fn restore_all_keyboards(replaced: &BTreeMap<String, Vec<HyperKeyMapping>>) {
    for_each_hid_keyboard(|svc, fns| {
        let id = keyboard_registry_id(svc, fns);
        if !replaced.contains_key(&id) {
            return;
        }
        let current = read_keyboard_mappings(svc, fns);
        let _ = restore_keyboard(replaced, &id, &current, |restored| {
            write_keyboard_mappings(svc, restored, fns)
        });
    });
}

pub(crate) fn post_synthetic_tap(tap: HyperKeyTap, flags: u64, own_tag: i64) {
    match tap {
        HyperKeyTap::CapsLock => {
            let _ = set_caps_lock_state(|locked| !locked);
        }
        HyperKeyTap::Key(kn) => {
            let Some(src) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
                return;
            };
            for down in [true, false] {
                if let Some(ev) = CGEvent::new_keyboard_event(Some(&src), kn.keycode(), down) {
                    CGEvent::set_flags(Some(&ev), CGEventFlags::from_bits_retain(flags));
                    CGEvent::set_integer_value_field(
                        Some(&ev),
                        CGEventField::EventSourceUserData,
                        own_tag,
                    );
                    CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&ev));
                }
            }
        }
    }
}
