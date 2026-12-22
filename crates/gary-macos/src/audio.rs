#![allow(unsafe_code)]

//! CoreAudio devices, volume/mute, default routing, and microphone-user enumeration via `SpiTable`.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::time::Duration;

use gary_types::{AudioDeviceState, AudioDeviceSummary, AudioMicUser, AudioScope, AudioSnapshot};
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{CFRetained, CFString, CFType};

use crate::cache::TtlCache;
use crate::spi::{self, AudioObjectPropertyAddress};

static AUDIO_CACHE: TtlCache<AudioSnapshot> = TtlCache::new(Duration::from_millis(500));

pub(crate) const TAP_DEVICE_PREFIX: &str = "com.sndrgrdn.gary.tap.";

const fn fourcc(bytes: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*bytes)
}

const K_AUDIO_OBJECT_SYSTEM: u32 = 1;
const K_AUDIO_OBJECT_UNKNOWN: u32 = 0;
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
const SCOPE_OUTPUT: u32 = fourcc(b"outp");
const SCOPE_INPUT: u32 = fourcc(b"inpt");

const SEL_DEVICES: u32 = fourcc(b"dev#");
const SEL_DEFAULT_OUT: u32 = fourcc(b"dOut");
const SEL_DEFAULT_IN: u32 = fourcc(b"dIn ");
const SEL_PROCESS_OBJECTS: u32 = fourcc(b"prs#");
const SEL_TRANSLATE_PID: u32 = fourcc(b"id2p");
const SEL_DEVICE_UID: u32 = fourcc(b"uid ");
const SEL_OBJECT_NAME: u32 = fourcc(b"lnam");
const SEL_TRANSPORT_TYPE: u32 = fourcc(b"tran");
const SEL_IS_HIDDEN: u32 = fourcc(b"hidn");
const SEL_STREAMS: u32 = fourcc(b"stm#");
const SEL_NOMINAL_SAMPLE_RATE: u32 = fourcc(b"nsrt");
const SEL_MUTE: u32 = fourcc(b"mute");
const SEL_VIRTUAL_MAIN_VOL: u32 = fourcc(b"vmvc");
const SEL_PROCESS_PID: u32 = fourcc(b"ppid");
const SEL_PROCESS_RUNNING_IN: u32 = fourcc(b"piri");
const SEL_PROCESS_RUNNING_OUT: u32 = fourcc(b"piro");

struct DeviceMeta {
    id: u32,
    uid: String,
    name: String,
    transport: String,
    output: bool,
    input: bool,
}

pub(crate) fn invalidate_cache() {
    AUDIO_CACHE.invalidate();
}

const fn scope_code(scope: AudioScope) -> u32 {
    match scope {
        AudioScope::Output => SCOPE_OUTPUT,
        AudioScope::Input => SCOPE_INPUT,
    }
}

const fn prop_addr(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        selector,
        scope,
        element: 0,
    }
}

fn transport_label(code: u32) -> &'static str {
    match code {
        c if c == fourcc(b"bltn") => "builtin",
        c if c == fourcc(b"usb ") => "usb",
        c if c == fourcc(b"blue") || c == fourcc(b"blea") => "bluetooth",
        c if c == fourcc(b"hdmi") => "hdmi",
        c if c == fourcc(b"dprt") => "displayport",
        c if c == fourcc(b"airp") => "airplay",
        c if c == fourcc(b"virt") => "virtual",
        c if c == fourcc(b"grup") => "aggregate",
        c if c == fourcc(b"thun") => "thunderbolt",
        c if c == fourcc(b"ccwd") || c == fourcc(b"ccwl") => "continuity",
        _ => "other",
    }
}

fn is_visible_device(uid: &str, is_hidden: bool) -> bool {
    !uid.is_empty() && !uid.starts_with(TAP_DEVICE_PREFIX) && !is_hidden
}

fn round_volume(volume: f32) -> f32 {
    ((f64::from(volume.clamp(0.0, 1.0)) * 1000.0).round() / 1000.0) as f32
}

fn resolve_device_id(devices: &[DeviceMeta], scope: AudioScope, device_id: &str) -> Option<u32> {
    let matches = |d: &DeviceMeta| match scope {
        AudioScope::Output => d.output,
        AudioScope::Input => d.input,
    };
    if let Some(dev) = devices.iter().find(|d| d.uid == device_id && matches(d)) {
        return Some(dev.id);
    }
    let numeric = device_id.parse::<u32>().ok()?;
    if numeric == K_AUDIO_OBJECT_UNKNOWN {
        return None;
    }
    match devices.iter().find(|d| d.id == numeric) {
        Some(dev) => matches(dev).then_some(dev.id),
        None => Some(numeric),
    }
}

fn get_pod<T: Copy>(object: u32, selector: u32, scope: u32, mut val: T) -> Option<T> {
    let get = spi::table().audio_get_data?;
    let addr = prop_addr(selector, scope);
    let mut size = std::mem::size_of::<T>() as u32;
    // SAFETY: Valid aligned out-pointers for `AudioObjectGetPropertyData` on POD scalar `T`.
    let status = unsafe {
        get(
            object,
            &raw const addr,
            0,
            std::ptr::null(),
            &raw mut size,
            (&raw mut val).cast(),
        )
    };
    (status == 0).then_some(val)
}

fn set_pod<T: Copy>(object: u32, selector: u32, scope: u32, val: T) -> bool {
    let Some(set) = spi::table().audio_set_data else {
        return false;
    };
    let addr = prop_addr(selector, scope);
    // SAFETY: Valid aligned pointer to POD scalar `T` with exact byte size.
    unsafe {
        set(
            object,
            &raw const addr,
            0,
            std::ptr::null(),
            std::mem::size_of::<T>() as u32,
            (&raw const val).cast(),
        ) == 0
    }
}

fn get_cfstring(object: u32, selector: u32, scope: u32) -> Option<String> {
    let cf_ptr = get_pod::<*const CFString>(object, selector, scope, std::ptr::null())?;
    let nn = NonNull::new(cf_ptr.cast_mut())?;
    // SAFETY: CoreAudio transfers ownership (`+1`) of a valid non-null `CFStringRef`.
    let retained = unsafe { CFRetained::from_raw(nn) };
    let _: &CFType = retained.as_ref();
    Some(retained.to_string())
}

fn get_u32_list(object: u32, selector: u32, scope: u32) -> Vec<u32> {
    let (Some(get_size), Some(get_data)) =
        (spi::table().audio_get_size, spi::table().audio_get_data)
    else {
        return Vec::new();
    };
    let addr = prop_addr(selector, scope);
    let mut bytes: u32 = 0;
    // SAFETY: Queries byte length of a CoreAudio `AudioObjectID` array.
    let ok = unsafe { get_size(object, &raw const addr, 0, std::ptr::null(), &raw mut bytes) == 0 };
    let elem = std::mem::size_of::<u32>();
    if !ok || (bytes as usize) < elem {
        return Vec::new();
    }
    let mut ids = vec![0u32; (bytes as usize) / elem];
    let mut out_bytes = bytes;
    // SAFETY: `ids` holds `bytes` bytes of aligned `u32` storage.
    let got = unsafe {
        get_data(
            object,
            &raw const addr,
            0,
            std::ptr::null(),
            &raw mut out_bytes,
            ids.as_mut_ptr().cast::<c_void>(),
        ) == 0
    };
    if !got {
        return Vec::new();
    }
    ids.truncate(((out_bytes as usize) / elem).min(ids.len()));
    ids
}

fn default_device_id(scope: AudioScope) -> Option<u32> {
    let sel = match scope {
        AudioScope::Output => SEL_DEFAULT_OUT,
        AudioScope::Input => SEL_DEFAULT_IN,
    };
    get_pod(K_AUDIO_OBJECT_SYSTEM, sel, SCOPE_GLOBAL, 0u32)
        .filter(|&id| id != K_AUDIO_OBJECT_UNKNOWN)
}

fn has_streams(id: u32, scope: u32) -> bool {
    let Some(get_size) = spi::table().audio_get_size else {
        return false;
    };
    let addr = prop_addr(SEL_STREAMS, scope);
    let mut size: u32 = 0;
    // SAFETY: Valid out-pointer for `AudioObjectGetPropertyDataSize`.
    unsafe { get_size(id, &raw const addr, 0, std::ptr::null(), &raw mut size) == 0 && size > 0 }
}

pub(crate) fn device_uid(id: u32) -> Option<String> {
    get_cfstring(id, SEL_DEVICE_UID, SCOPE_GLOBAL)
}

pub(crate) fn translate_pid_to_process_object(pid: i32) -> Option<u32> {
    let get = spi::table().audio_get_data?;
    let addr = prop_addr(SEL_TRANSLATE_PID, SCOPE_GLOBAL);
    let mut obj = K_AUDIO_OBJECT_UNKNOWN;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: Passes valid `pid_t` qualifier and aligned `AudioObjectID` out-pointer.
    let status = unsafe {
        get(
            K_AUDIO_OBJECT_SYSTEM,
            &raw const addr,
            std::mem::size_of::<i32>() as u32,
            (&raw const pid).cast(),
            &raw mut size,
            (&raw mut obj).cast(),
        )
    };
    (status == 0 && obj != K_AUDIO_OBJECT_UNKNOWN).then_some(obj)
}

pub(crate) fn process_object_list() -> Vec<u32> {
    get_u32_list(K_AUDIO_OBJECT_SYSTEM, SEL_PROCESS_OBJECTS, SCOPE_GLOBAL)
}

pub(crate) fn is_process_running_output(process_obj: u32) -> bool {
    get_pod(process_obj, SEL_PROCESS_RUNNING_OUT, SCOPE_GLOBAL, 0u32) == Some(1)
}

pub(crate) fn default_output_device_info() -> Option<(u32, String, f64)> {
    let id = default_device_id(AudioScope::Output)?;
    let uid = device_uid(id)?;
    let rate = get_pod(id, SEL_NOMINAL_SAMPLE_RATE, SCOPE_GLOBAL, 0.0f64)
        .filter(|r| r.is_finite())
        .unwrap_or(0.0);
    Some((id, uid, rate))
}

fn read_device_meta(id: u32) -> Option<DeviceMeta> {
    let uid = device_uid(id)?;
    let hidden = get_pod(id, SEL_IS_HIDDEN, SCOPE_GLOBAL, 0u32) == Some(1);
    if !is_visible_device(&uid, hidden) {
        return None;
    }
    let name = get_cfstring(id, SEL_OBJECT_NAME, SCOPE_GLOBAL)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| uid.clone());
    let transport = get_pod(id, SEL_TRANSPORT_TYPE, SCOPE_GLOBAL, 0u32)
        .map_or("other", transport_label)
        .to_owned();
    Some(DeviceMeta {
        id,
        uid,
        name,
        transport,
        output: has_streams(id, SCOPE_OUTPUT),
        input: has_streams(id, SCOPE_INPUT),
    })
}

fn all_visible_devices() -> Vec<DeviceMeta> {
    let mut devices: Vec<DeviceMeta> =
        get_u32_list(K_AUDIO_OBJECT_SYSTEM, SEL_DEVICES, SCOPE_GLOBAL)
            .into_iter()
            .filter_map(read_device_meta)
            .collect();
    devices.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.uid.cmp(&b.uid)));
    devices
}

pub(crate) fn local_non_airplay_output_names() -> BTreeSet<String> {
    all_visible_devices()
        .into_iter()
        .filter(|d| d.output && d.transport != "airplay")
        .map(|d| d.name)
        .collect()
}

fn read_mic_users() -> Vec<AudioMicUser> {
    let my_pid = std::process::id() as i32;
    let mut microphone = Vec::new();

    for proc_obj in process_object_list() {
        let Some(pid) = get_pod(proc_obj, SEL_PROCESS_PID, SCOPE_GLOBAL, 0i32) else {
            continue;
        };
        if pid <= 0 || pid == my_pid {
            continue;
        }
        let recording = get_pod(proc_obj, SEL_PROCESS_RUNNING_IN, SCOPE_GLOBAL, 0u32) == Some(1);
        if !recording {
            continue;
        }
        let running = NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
        let localized = running
            .as_deref()
            .and_then(NSRunningApplication::localizedName)
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty());
        microphone.push(AudioMicUser {
            pid,
            app: localized,
        });
    }

    microphone
}

fn device_state(devices: &[DeviceMeta], scope: AudioScope) -> Option<AudioDeviceState> {
    let default_id = default_device_id(scope)?;
    let owned;
    let dev = if let Some(found) = devices.iter().find(|d| d.id == default_id) {
        found
    } else {
        owned = read_device_meta(default_id)?;
        &owned
    };
    let sc = scope_code(scope);
    let volume = get_pod(dev.id, SEL_VIRTUAL_MAIN_VOL, sc, 0.0f32)
        .filter(|v| v.is_finite())
        .map(round_volume);
    let muted = get_pod(dev.id, SEL_MUTE, sc, 0u32).map(|m| m != 0);
    Some(AudioDeviceState {
        id: dev.uid.clone(),
        name: dev.name.clone(),
        transport: dev.transport.clone(),
        volume,
        muted,
    })
}

/// Samples CoreAudio devices, default output/input endpoints, and active microphone users.
#[must_use]
pub fn audio_snapshot() -> AudioSnapshot {
    AUDIO_CACHE
        .get_or_refresh(read_audio_native)
        .as_ref()
        .clone()
}

fn read_audio_native() -> AudioSnapshot {
    let raw_devices = all_visible_devices();
    let output = device_state(&raw_devices, AudioScope::Output);
    let input = device_state(&raw_devices, AudioScope::Input);
    let devices = raw_devices
        .into_iter()
        .map(|d| AudioDeviceSummary {
            id: d.uid,
            name: d.name,
            transport: d.transport,
            output: d.output,
            input: d.input,
        })
        .collect();
    AudioSnapshot {
        devices,
        output,
        input,
        microphone: read_mic_users(),
        equalizer: crate::equalizer::current_equalizer(),
        eq_summary: None,
    }
}

type FnAudioAddListener = unsafe extern "C" fn(
    u32,
    *const AudioObjectPropertyAddress,
    unsafe extern "C" fn(u32, u32, *const AudioObjectPropertyAddress, *mut c_void) -> i32,
    *mut c_void,
) -> i32;

type FnAudioRemoveListener = unsafe extern "C" fn(
    u32,
    *const AudioObjectPropertyAddress,
    unsafe extern "C" fn(u32, u32, *const AudioObjectPropertyAddress, *mut c_void) -> i32,
    *mut c_void,
) -> i32;

struct AudioListenerFns {
    add: FnAudioAddListener,
    remove: FnAudioRemoveListener,
}

static AUDIO_LISTENER_FNS: std::sync::OnceLock<Option<AudioListenerFns>> =
    std::sync::OnceLock::new();
static AUDIO_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static AUDIO_RESYNC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static AUDIO_WORKER: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();
static DEFAULT_WATCHED: std::sync::Mutex<(u32, u32)> = std::sync::Mutex::new((0, 0));
static PROCESS_WATCHED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

fn listener_fns() -> Option<&'static AudioListenerFns> {
    AUDIO_LISTENER_FNS
        .get_or_init(|| {
            let h =
                spi::dlopen_framework("/System/Library/Frameworks/CoreAudio.framework/CoreAudio");
            if h.is_null() {
                return None;
            }
            // SAFETY: Symbol signatures match CoreAudio `AudioHardware.h`.
            unsafe {
                let add = spi::dlsym_fn(h, "AudioObjectAddPropertyListener")?;
                let remove = spi::dlsym_fn(h, "AudioObjectRemovePropertyListener")?;
                Some(AudioListenerFns { add, remove })
            }
        })
        .as_ref()
}

fn sync_default_device_listeners(fns: &AudioListenerFns) {
    let next_out = default_device_id(AudioScope::Output).unwrap_or(0);
    let next_in = default_device_id(AudioScope::Input).unwrap_or(0);
    let (prev_out, prev_in) = {
        let guard = DEFAULT_WATCHED.lock();
        let Ok(mut slot) = guard else {
            return;
        };
        let prev = *slot;
        *slot = (next_out, next_in);
        prev
    };
    let toggle = |dev: u32, scope: u32, add: bool| {
        if dev == 0 {
            return;
        }
        for sel in [SEL_VIRTUAL_MAIN_VOL, SEL_MUTE] {
            let addr = prop_addr(sel, scope);
            // SAFETY: Valid CoreAudio object/address and static C callback.
            unsafe {
                if add {
                    let _ = (fns.add)(
                        dev,
                        &raw const addr,
                        on_audio_property_change,
                        std::ptr::null_mut(),
                    );
                } else {
                    let _ = (fns.remove)(
                        dev,
                        &raw const addr,
                        on_audio_property_change,
                        std::ptr::null_mut(),
                    );
                }
            }
        }
    };
    if prev_out != next_out {
        toggle(prev_out, SCOPE_OUTPUT, false);
        toggle(next_out, SCOPE_OUTPUT, true);
    }
    if prev_in != next_in {
        toggle(prev_in, SCOPE_INPUT, false);
        toggle(next_in, SCOPE_INPUT, true);
    }
}

fn sync_process_listeners(fns: &AudioListenerFns) {
    let mut next_procs = process_object_list();
    next_procs.sort_unstable();
    next_procs.dedup();
    let prev_procs = {
        let guard = PROCESS_WATCHED.lock();
        let Ok(mut slot) = guard else {
            return;
        };
        std::mem::replace(&mut *slot, next_procs.clone())
    };
    for sel in [SEL_PROCESS_RUNNING_IN, SEL_PROCESS_RUNNING_OUT] {
        let addr = prop_addr(sel, SCOPE_GLOBAL);
        for &old in &prev_procs {
            if next_procs.binary_search(&old).is_err() {
                // SAFETY: Removes listener from previously registered process object.
                unsafe {
                    let _ = (fns.remove)(
                        old,
                        &raw const addr,
                        on_audio_property_change,
                        std::ptr::null_mut(),
                    );
                }
            }
        }
        for &pid_obj in &next_procs {
            if prev_procs.binary_search(&pid_obj).is_err() {
                // SAFETY: Registers listener for process input/output running state.
                unsafe {
                    let _ = (fns.add)(
                        pid_obj,
                        &raw const addr,
                        on_audio_property_change,
                        std::ptr::null_mut(),
                    );
                }
            }
        }
    }
}

unsafe extern "C" fn on_audio_property_change(
    _obj: u32,
    count: u32,
    addrs: *const AudioObjectPropertyAddress,
    _ctx: *mut c_void,
) -> i32 {
    if !addrs.is_null() {
        // SAFETY: CoreAudio passes `count` valid `AudioObjectPropertyAddress` entries.
        let slice = unsafe { std::slice::from_raw_parts(addrs, count as usize) };
        if slice.iter().any(|a| {
            matches!(
                a.selector,
                SEL_DEFAULT_OUT | SEL_DEFAULT_IN | SEL_PROCESS_OBJECTS
            )
        }) {
            AUDIO_RESYNC.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    AUDIO_DIRTY.store(true, std::sync::atomic::Ordering::Release);
    if let Some(worker) = AUDIO_WORKER.get() {
        worker.unpark();
    }
    0
}

fn audio_watch_loop() {
    loop {
        while !AUDIO_DIRTY.swap(false, std::sync::atomic::Ordering::AcqRel) {
            std::thread::park();
        }
        AUDIO_CACHE.invalidate();
        if AUDIO_RESYNC.swap(false, std::sync::atomic::Ordering::AcqRel)
            && let Some(fns) = listener_fns()
        {
            sync_default_device_listeners(fns);
            sync_process_listeners(fns);
        }
        crate::equalizer::reconcile_on_audio_change();
        crate::feed_wake::notify(gary_types::CapabilityName::Audio);
    }
}

/// Registers CoreAudio property listeners and spawns the non-HAL `gary-audio-watch` thread.
pub(crate) fn ensure_listener() {
    static REGISTERED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    let _ = REGISTERED.get_or_init(|| {
        let Some(fns) = listener_fns() else {
            return;
        };
        if let Ok(handle) = std::thread::Builder::new()
            .name("gary-audio-watch".to_owned())
            .spawn(audio_watch_loop)
        {
            drop(AUDIO_WORKER.set(handle.thread().clone()));
        }
        for sel in [
            SEL_DEVICES,
            SEL_DEFAULT_OUT,
            SEL_DEFAULT_IN,
            SEL_PROCESS_OBJECTS,
        ] {
            let addr = prop_addr(sel, SCOPE_GLOBAL);
            // SAFETY: Valid system object, global address, and lock-free static C callback.
            unsafe {
                let _ = (fns.add)(
                    K_AUDIO_OBJECT_SYSTEM,
                    &raw const addr,
                    on_audio_property_change,
                    std::ptr::null_mut(),
                );
            }
        }
        sync_default_device_listeners(fns);
        sync_process_listeners(fns);
    });
}

/// Sets the virtual main volume (`0.0..=1.0`) of the default output or input device.
pub fn set_volume(scope: AudioScope, volume: f32) -> bool {
    if !volume.is_finite() {
        return false;
    }
    AUDIO_CACHE.invalidate();
    let Some(id) = default_device_id(scope) else {
        return false;
    };
    set_pod(
        id,
        SEL_VIRTUAL_MAIN_VOL,
        scope_code(scope),
        volume.clamp(0.0, 1.0),
    )
}

/// Sets the mute state of the default output or input device.
pub fn set_muted(scope: AudioScope, muted: bool) -> bool {
    AUDIO_CACHE.invalidate();
    let Some(id) = default_device_id(scope) else {
        return false;
    };
    set_pod(id, SEL_MUTE, scope_code(scope), u32::from(muted))
}

/// Sets the default output or input audio device by CoreAudio UID string (or numeric ID fallback).
pub fn set_default_device(scope: AudioScope, device_id: &str) -> bool {
    AUDIO_CACHE.invalidate();
    let devices = all_visible_devices();
    let Some(id) = resolve_device_id(&devices, scope, device_id) else {
        return false;
    };
    let sel = match scope {
        AudioScope::Output => SEL_DEFAULT_OUT,
        AudioScope::Input => SEL_DEFAULT_IN,
    };
    let ok = set_pod(K_AUDIO_OBJECT_SYSTEM, sel, SCOPE_GLOBAL, id);
    if ok {
        AUDIO_CACHE.invalidate();
        if matches!(scope, AudioScope::Output) {
            crate::airplay::invalidate_inflight();
        }
    }
    ok
}
