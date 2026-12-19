#![allow(unsafe_code)]

//! Native macOS Hyper key runtime backed by [`HyperKeyGate`] and IOKit HID keyboard remapping.
//!
//! - For `HyperKeyTrigger::CapsLock`, remaps Caps Lock -> F18 on every connected HID keyboard via
//!   `IOHIDEventSystemClient`, preserving any unrelated `UserKeyMapping` entries and restoring
//!   each keyboard's prior mapping on stop.
//! - Runs a `CGEventTap` at `HIDEventTap` (`HeadInsertEventTap`) listening to `KeyDown`, `KeyUp`,
//!   and `FlagsChanged`, converting the trigger into `FlagsChanged` with logical + device-dependent
//!   Hyper modifier flags, injecting Hyper onto chords, emitting clean taps (including Caps Lock
//!   toggle via `IOHIDSetModifierLockState`), and remapping newly attached keyboards automatically.

use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use gary_types::{
    HyperKeyDecision, HyperKeyEvent, HyperKeyGate, HyperKeyMapping, HyperKeySpec, HyperKeyTap,
    hyper_flags,
};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};

use crate::event_tap::{self, SendRunLoop, TapPort};

const OWN_TAG: i64 = 0x4859_5052;
const KVK_CONTROL: i64 = 0x3b;
const HID_PAGE_GENERIC_DESKTOP: u32 = 0x01;
const HID_USAGE_GD_KEYBOARD: u32 = 0x06;
const KIO_HID_PARAM_CONNECT_TYPE: u32 = 1;
const KIO_HID_CAPS_LOCK_STATE: i32 = 1;
const KERN_SUCCESS: c_int = 0;

type FnHidClientCreate = unsafe extern "C" fn(*const c_void) -> *const c_void;
type FnHidClientCopyServices = unsafe extern "C" fn(*const c_void) -> *const c_void;
type FnHidServiceConformsTo = unsafe extern "C" fn(*const c_void, u32, u32) -> u8;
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
        unsafe fn load<T: Copy>(h: *mut c_void, name: &str) -> Option<T> {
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
        // SAFETY: `UserKeyMapping` elements are `CFDictionary<CFString, CFType>`.
        let dict: &CFDictionary<CFString, CFType> =
            unsafe { &*(raw_dict as *const CFDictionary as *const CFDictionary<CFString, CFType>) };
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

fn set_caps_lock_state(change: impl FnOnce(bool) -> bool) -> bool {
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
    let mut conn: u32 = 0;
    // SAFETY: Opens a parameter connection to `IOHIDSystem`.
    let open_kr = unsafe {
        open_fn(
            service,
            task_self_fn(),
            KIO_HID_PARAM_CONNECT_TYPE,
            &mut conn,
        )
    };
    // SAFETY: Releases `service` Mach port handle.
    unsafe {
        let _ = release_fn(service);
    }
    if open_kr != KERN_SUCCESS || conn == 0 {
        return false;
    }
    let mut locked: u8 = 0;
    // SAFETY: Queries and updates Caps Lock modifier lock state on open HID connection.
    let ok = unsafe {
        if get_lock(conn, KIO_HID_CAPS_LOCK_STATE, &mut locked) == KERN_SUCCESS {
            let next = u8::from(change(locked != 0));
            set_lock(conn, KIO_HID_CAPS_LOCK_STATE, next) == KERN_SUCCESS
        } else {
            false
        }
    };
    // SAFETY: Closes opened IOKit connection.
    unsafe {
        let _ = close_fn(conn);
    }
    ok
}

fn claim_keyboard(
    replaced: &mut BTreeMap<String, Vec<HyperKeyMapping>>,
    id: String,
    current: &[HyperKeyMapping],
    write: impl FnOnce(&[HyperKeyMapping]) -> bool,
) -> bool {
    let Some((next, prev)) = HyperKeyMapping::claim_caps_lock(current) else {
        return true;
    };
    if write(&next) {
        replaced.entry(id).or_insert(prev);
        true
    } else {
        false
    }
}

fn restore_keyboard(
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

fn claim_all_keyboards(replaced: &mut BTreeMap<String, Vec<HyperKeyMapping>>) {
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
            // SAFETY: Checks if service conforms to Generic Desktop / Keyboard.
            if unsafe { conforms_to(svc, HID_PAGE_GENERIC_DESKTOP, HID_USAGE_GD_KEYBOARD) } == 0 {
                continue;
            }
            let current = read_keyboard_mappings(svc, fns);
            let id = keyboard_registry_id(svc, fns);
            let _ = claim_keyboard(replaced, id, &current, |next| {
                write_keyboard_mappings(svc, next, fns)
            });
        }
    });
    let _ = set_caps_lock_state(|_| false);
}

fn restore_all_keyboards(replaced: &BTreeMap<String, Vec<HyperKeyMapping>>) {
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
            // SAFETY: Checks if service conforms to Generic Desktop / Keyboard.
            if unsafe { conforms_to(svc, HID_PAGE_GENERIC_DESKTOP, HID_USAGE_GD_KEYBOARD) } == 0 {
                continue;
            }
            let id = keyboard_registry_id(svc, fns);
            let current = read_keyboard_mappings(svc, fns);
            let _ = restore_keyboard(replaced, &id, &current, |restored| {
                write_keyboard_mappings(svc, restored, fns)
            });
        }
    });
}

struct TapState {
    gate: HyperKeyGate,
    origin: Instant,
    tap_port: TapPort,
    replaced: BTreeMap<String, Vec<HyperKeyMapping>>,
}

struct ActiveHyperKey {
    state: Arc<Mutex<TapState>>,
    runloop: SendRunLoop,
    thread: Option<JoinHandle<()>>,
}

static HYPER_INSTANCE: OnceLock<Mutex<Option<ActiveHyperKey>>> = OnceLock::new();
static REMAP_LOCK: Mutex<()> = Mutex::new(());

fn claim_keyboards_for(state: &Mutex<TapState>) {
    let Ok(_serial) = REMAP_LOCK.lock() else {
        return;
    };
    let should_claim = state
        .lock()
        .map(|st| st.gate.spec().trigger.is_caps_lock())
        .unwrap_or(false);
    if !should_claim {
        return;
    }
    let mut claimed = BTreeMap::new();
    claim_all_keyboards(&mut claimed);
    let should_restore = match state.lock() {
        Ok(mut st) if st.gate.spec().trigger.is_caps_lock() => {
            for (id, prior) in std::mem::take(&mut claimed) {
                st.replaced.entry(id).or_insert(prior);
            }
            false
        }
        _ => true,
    };
    if should_restore {
        restore_all_keyboards(&claimed);
    }
}

fn restore_keyboards_for(state: &Mutex<TapState>) {
    let Ok(_serial) = REMAP_LOCK.lock() else {
        return;
    };
    let replaced = match state.lock() {
        Ok(mut st) => std::mem::take(&mut st.replaced),
        Err(_) => return,
    };
    if !replaced.is_empty() {
        restore_all_keyboards(&replaced);
    }
}

fn post_let_go(gate: &mut HyperKeyGate) {
    if !gate.let_go() {
        return;
    }
    let Some(src) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    if let Some(ev) = CGEvent::new_keyboard_event(Some(&src), KVK_CONTROL as u16, false) {
        CGEvent::set_type(Some(&ev), CGEventType::FlagsChanged);
        let held = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState).0;
        let clean = gate.spec().trigger.stripping(held) & !hyper_flags::HYPER;
        CGEvent::set_flags(Some(&ev), CGEventFlags::from_bits_retain(clean));
        CGEvent::set_integer_value_field(Some(&ev), CGEventField::EventSourceUserData, OWN_TAG);
        CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&ev));
    }
}

fn post_tap_async(tap: HyperKeyTap, flags: u64) {
    drop(
        std::thread::Builder::new()
            .name("gary-hyperkey-tap".to_owned())
            .spawn(move || match tap {
                HyperKeyTap::CapsLock => {
                    let _ = set_caps_lock_state(|locked| !locked);
                }
                HyperKeyTap::Key(kn) => {
                    let Some(src) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
                        return;
                    };
                    for down in [true, false] {
                        if let Some(ev) =
                            CGEvent::new_keyboard_event(Some(&src), kn.keycode(), down)
                        {
                            CGEvent::set_flags(Some(&ev), CGEventFlags::from_bits_retain(flags));
                            CGEvent::set_integer_value_field(
                                Some(&ev),
                                CGEventField::EventSourceUserData,
                                OWN_TAG,
                            );
                            CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&ev));
                        }
                    }
                }
            }),
    );
}

fn remap_keyboards_async(state: Arc<Mutex<TapState>>) {
    drop(
        std::thread::Builder::new()
            .name("gary-hyperkey-remap".to_owned())
            .spawn(move || claim_keyboards_for(&state)),
    );
}

fn transform_to_modifier(event: &CGEvent, flags: u64) {
    CGEvent::set_type(Some(event), CGEventType::FlagsChanged);
    CGEvent::set_integer_value_field(Some(event), CGEventField::KeyboardEventKeycode, KVK_CONTROL);
    CGEvent::set_flags(Some(event), CGEventFlags::from_bits_retain(flags));
}

unsafe extern "C-unwind" fn tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event_ptr: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    if user_info.is_null() {
        return event_ptr.as_ptr();
    }
    let state_ptr = user_info.cast::<Mutex<TapState>>();
    // SAFETY: `user_info` points to the `Arc<Mutex<TapState>>` kept alive for the tap's lifetime.
    let state_mutex = unsafe { &*state_ptr };

    if matches!(
        event_type,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        if let Ok(mut st) = state_mutex.lock() {
            post_let_go(&mut st.gate);
            st.tap_port.enable();
        }
        return event_ptr.as_ptr();
    }

    // SAFETY: `event_ptr` is a valid `CGEventRef` owned by the event tap callback.
    let event = unsafe { event_ptr.as_ref() };
    if CGEvent::integer_value_field(Some(event), CGEventField::EventSourceUserData) == OWN_TAG {
        return event_ptr.as_ptr();
    }

    let keycode =
        CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode) as u16;
    let input = match event_type {
        CGEventType::KeyDown => HyperKeyEvent::KeyDown {
            keycode,
            autorepeat: CGEvent::integer_value_field(
                Some(event),
                CGEventField::KeyboardEventAutorepeat,
            ) != 0,
        },
        CGEventType::KeyUp => HyperKeyEvent::KeyUp { keycode },
        CGEventType::FlagsChanged => HyperKeyEvent::FlagsChanged { keycode },
        _ => return event_ptr.as_ptr(),
    };
    let flags = CGEvent::flags(Some(event)).0;

    let decision = {
        let Ok(mut st) = state_mutex.lock() else {
            return event_ptr.as_ptr();
        };
        let at_ns = if st.gate.spec().tap.is_some() {
            st.origin.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
        } else {
            0
        };
        st.gate.decide(input, flags, at_ns)
    };

    match decision {
        HyperKeyDecision::Pass => event_ptr.as_ptr(),
        HyperKeyDecision::Drop => std::ptr::null_mut(),
        HyperKeyDecision::Flags(new_flags) => {
            CGEvent::set_flags(Some(event), CGEventFlags::from_bits_retain(new_flags));
            event_ptr.as_ptr()
        }
        HyperKeyDecision::Modifier(new_flags) => {
            transform_to_modifier(event, new_flags);
            event_ptr.as_ptr()
        }
        HyperKeyDecision::Tap {
            flags: new_flags,
            tap,
        } => {
            post_tap_async(tap, new_flags);
            transform_to_modifier(event, new_flags);
            event_ptr.as_ptr()
        }
        HyperKeyDecision::Remap => {
            if let Some(slot) = HYPER_INSTANCE.get()
                && let Ok(guard) = slot.try_lock()
                && let Some(ref active) = *guard
            {
                remap_keyboards_async(Arc::clone(&active.state));
            }
            std::ptr::null_mut()
        }
    }
}

fn stop_active(mut active: ActiveHyperKey) {
    if let Ok(mut st) = active.state.lock() {
        post_let_go(&mut st.gate);
    }
    active.runloop.stop();
    if let Some(th) = active.thread.take() {
        drop(th.join());
    }
    restore_keyboards_for(&active.state);
}

/// Activates, updates, or releases the native Hyper key event tap + IOKit Caps Lock mapping.
pub fn set_hyperkey(spec: Option<HyperKeySpec>) -> Result<(), String> {
    let slot = HYPER_INSTANCE.get_or_init(|| Mutex::new(None));
    let mut guard = slot
        .lock()
        .map_err(|_| "hyperkey state lock poisoned".to_owned())?;

    let Some(new_spec) = spec else {
        if let Some(active) = guard.take() {
            stop_active(active);
        }
        return Ok(());
    };

    if let Some(ref active) = *guard {
        let transition = {
            let Ok(mut st) = active.state.lock() else {
                return Ok(());
            };
            let old_trigger = st.gate.spec().trigger;
            let transition = if old_trigger != new_spec.trigger {
                post_let_go(&mut st.gate);
                match (new_spec.trigger.is_caps_lock(), old_trigger.is_caps_lock()) {
                    (true, false) => Some(true),
                    (false, true) => Some(false),
                    _ => None,
                }
            } else {
                None
            };
            st.gate.set_spec(new_spec);
            transition
        };
        if transition == Some(true) {
            claim_keyboards_for(&active.state);
        } else if transition == Some(false) {
            restore_keyboards_for(&active.state);
        }
        return Ok(());
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "HyperKey event tap measures tap-vs-hold threshold in monotonic real time"
    )]
    let origin = Instant::now();
    let state = Arc::new(Mutex::new(TapState {
        gate: HyperKeyGate::new(new_spec),
        origin,
        tap_port: TapPort::new(),
        replaced: BTreeMap::new(),
    }));
    let mask = (1u64 << CGEventType::KeyDown.0)
        | (1u64 << CGEventType::KeyUp.0)
        | (1u64 << CGEventType::FlagsChanged.0);
    let (runloop, thread) = event_tap::spawn_event_tap(
        "hyperkey",
        event_tap::TapConfig {
            location: CGEventTapLocation::HIDEventTap,
            placement: CGEventTapPlacement::HeadInsertEventTap,
            options: CGEventTapOptions::Default,
            mask,
            create_error: "CGEventTapCreate failed (Accessibility permission required)",
        },
        tap_callback,
        Arc::clone(&state),
        |st: &mut TapState, port| st.tap_port.set(port),
    )?;
    if new_spec.trigger.is_caps_lock() {
        claim_keyboards_for(&state);
    }
    *guard = Some(ActiveHyperKey {
        state,
        runloop,
        thread: Some(thread),
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_claim_failure_still_restores_every_modified_keyboard() {
        let other = HyperKeyMapping {
            source: 0x7_0000_0004,
            destination: 0x7_0000_0005,
        };
        let prior_a = HyperKeyMapping {
            source: HyperKeyMapping::CAPS_LOCK_TO_F18.source,
            destination: 0x7_0000_0029,
        };
        let prior_c = HyperKeyMapping {
            source: HyperKeyMapping::CAPS_LOCK_TO_F18.source,
            destination: 0x7_0000_002a,
        };
        let mut replaced = BTreeMap::new();
        assert!(claim_keyboard(
            &mut replaced,
            "A".to_owned(),
            &[other, prior_a],
            |next| {
                assert_eq!(next, &[other, HyperKeyMapping::CAPS_LOCK_TO_F18]);
                true
            }
        ));
        assert!(!claim_keyboard(
            &mut replaced,
            "B".to_owned(),
            &[prior_a],
            |_| false
        ));
        assert!(claim_keyboard(
            &mut replaced,
            "C".to_owned(),
            &[prior_c],
            |next| {
                assert_eq!(next, &[HyperKeyMapping::CAPS_LOCK_TO_F18]);
                true
            }
        ));
        assert_eq!(replaced.len(), 2);
        assert!(replaced.contains_key("A"));
        assert!(replaced.contains_key("C"));

        let mut restored_a = Vec::new();
        assert!(restore_keyboard(
            &replaced,
            "A",
            &[other, HyperKeyMapping::CAPS_LOCK_TO_F18],
            |next| {
                restored_a = next.to_vec();
                true
            }
        ));
        assert_eq!(restored_a, vec![other, prior_a]);
        let mut restored_c = Vec::new();
        assert!(restore_keyboard(
            &replaced,
            "C",
            &[HyperKeyMapping::CAPS_LOCK_TO_F18],
            |next| {
                restored_c = next.to_vec();
                true
            }
        ));
        assert_eq!(restored_c, vec![prior_c]);
        let mut untouched_written = false;
        assert!(!restore_keyboard(&replaced, "B", &[prior_a], |_| {
            untouched_written = true;
            true
        }));
        assert!(!untouched_written);
    }
}
