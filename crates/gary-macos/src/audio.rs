#![allow(unsafe_code)]

//! CoreAudio devices, volume/mute, default routing, and audio process enumeration via `SpiTable`.

use std::collections::BTreeSet;
use std::ffi::{CStr, c_int, c_void};
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::time::Duration;

use gary_types::{
    AudioApp, AudioDeviceState, AudioDeviceSummary, AudioMicUser, AudioScope, AudioSnapshot,
};
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{CFRetained, CFString, CFType};

use crate::cache::TtlCache;
use crate::spi::{self, AudioObjectPropertyAddress};

static AUDIO_CACHE: TtlCache<AudioSnapshot> = TtlCache::new(Duration::from_millis(500));

/// UID prefix for private aggregate devices created by Gary's CoreAudio process taps.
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
const SEL_PROCESS_BUNDLE_ID: u32 = fourcc(b"pbid");
const SEL_PROCESS_RUNNING_IN: u32 = fourcc(b"piri");
const SEL_PROCESS_RUNNING_OUT: u32 = fourcc(b"piro");

type FnProcName = unsafe extern "C" fn(c_int, *mut c_void, u32) -> c_int;
static PROC_NAME_FN: OnceLock<Option<FnProcName>> = OnceLock::new();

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

/// Returns `(device_id, device_uid, nominal_sample_rate)` for the current default output device.
#[must_use]
pub(crate) fn default_output_device_info() -> Option<(u32, String, f64)> {
    let id = default_device_id(AudioScope::Output)?;
    let uid = device_uid(id)?;
    let rate = get_pod(id, SEL_NOMINAL_SAMPLE_RATE, SCOPE_GLOBAL, 0.0f64)
        .filter(|r| r.is_finite())
        .unwrap_or(0.0);
    Some((id, uid, rate))
}

pub(crate) fn local_non_airplay_output_names() -> BTreeSet<String> {
    all_visible_devices()
        .into_iter()
        .filter(|d| d.output && d.transport != "airplay")
        .map(|d| d.name)
        .collect()
}

fn proc_name_for_pid(pid: i32) -> String {
    let func = *PROC_NAME_FN.get_or_init(|| {
        // SAFETY: `proc_name` in libproc matches `FnProcName`.
        unsafe { crate::spi::dlsym_fn::<FnProcName>(std::ptr::null_mut(), "proc_name") }
    });
    let Some(proc_name) = func else {
        return format!("pid {pid}");
    };
    let mut buf = [0u8; 256];
    // SAFETY: Passes valid writable buffer and exact byte length to `proc_name`.
    let written = unsafe { proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if written > 0
        && let Some(nul) = buf.iter().position(|&b| b == 0)
        && let Some(slice) = buf.get(..=nul)
        && let Ok(cstr) = CStr::from_bytes_with_nul(slice)
        && let Ok(text) = cstr.to_str()
        && !text.is_empty()
    {
        return text.to_owned();
    }
    format!("pid {pid}")
}

fn read_processes() -> (Vec<AudioMicUser>, Vec<AudioApp>) {
    let my_pid = std::process::id() as i32;
    let (mut microphone, mut apps) = (Vec::new(), Vec::new());

    for proc_obj in process_object_list() {
        let Some(pid) = get_pod(proc_obj, SEL_PROCESS_PID, SCOPE_GLOBAL, 0i32) else {
            continue;
        };
        if pid <= 0 || pid == my_pid {
            continue;
        }
        let recording = get_pod(proc_obj, SEL_PROCESS_RUNNING_IN, SCOPE_GLOBAL, 0u32) == Some(1);
        let app_volume = crate::audio_taps::tapped_app_volume(pid)
            .or_else(|| is_process_running_output(proc_obj).then_some(1.0));
        if !recording && app_volume.is_none() {
            continue;
        }
        let running = NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
        let localized = running
            .as_deref()
            .and_then(NSRunningApplication::localizedName)
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty());
        let app_bundle = running
            .as_deref()
            .and_then(NSRunningApplication::bundleIdentifier)
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty());
        let app_path = running
            .as_deref()
            .and_then(NSRunningApplication::bundleURL)
            .and_then(|u| u.path())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty());
        let bundle_id = get_cfstring(proc_obj, SEL_PROCESS_BUNDLE_ID, SCOPE_GLOBAL)
            .filter(|s| !s.is_empty())
            .or(app_bundle);

        if recording {
            microphone.push(AudioMicUser {
                pid,
                app: localized.clone(),
                bundle_id: bundle_id.clone(),
            });
        }
        if let Some(vol) = app_volume {
            apps.push(AudioApp {
                pid,
                name: localized.unwrap_or_else(|| proc_name_for_pid(pid)),
                bundle_id,
                path: app_path,
                volume: round_volume(vol),
            });
        }
    }

    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.pid.cmp(&b.pid))
    });
    (microphone, apps)
}

fn device_state(scope: AudioScope) -> Option<AudioDeviceState> {
    let dev = default_device_id(scope).and_then(read_device_meta)?;
    let sc = scope_code(scope);
    let volume = get_pod(dev.id, SEL_VIRTUAL_MAIN_VOL, sc, 0.0f32)
        .filter(|v| v.is_finite())
        .map(round_volume);
    let muted = get_pod(dev.id, SEL_MUTE, sc, 0u32).map(|m| m != 0);
    Some(AudioDeviceState {
        id: dev.uid,
        name: dev.name,
        transport: dev.transport,
        volume,
        muted,
    })
}

/// Samples CoreAudio devices, default output/input endpoints, active audio apps, mic users, and EQ.
#[must_use]
pub fn audio_snapshot() -> AudioSnapshot {
    AUDIO_CACHE
        .get_or_refresh(read_audio_native)
        .as_ref()
        .clone()
}

fn read_audio_native() -> AudioSnapshot {
    let devices = all_visible_devices()
        .into_iter()
        .map(|d| AudioDeviceSummary {
            id: d.uid,
            name: d.name,
            transport: d.transport,
            output: d.output,
            input: d.input,
        })
        .collect();
    let (microphone, apps) = read_processes();
    AudioSnapshot {
        devices,
        output: device_state(AudioScope::Output),
        input: device_state(AudioScope::Input),
        microphone,
        apps,
        equalizer: crate::audio_taps::current_equalizer(),
    }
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
            crate::audio_taps::invalidate_inflight();
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_devices() -> Vec<DeviceMeta> {
        vec![
            DeviceMeta {
                id: 42,
                uid: "BuiltInSpeakerDevice".to_owned(),
                name: "MacBook Pro Speakers".to_owned(),
                transport: "builtin".to_owned(),
                output: true,
                input: false,
            },
            DeviceMeta {
                id: 77,
                uid: "BuiltInMicrophoneDevice".to_owned(),
                name: "MacBook Pro Microphone".to_owned(),
                transport: "builtin".to_owned(),
                output: false,
                input: true,
            },
            DeviceMeta {
                id: 99,
                uid: "USB-Headset-UID".to_owned(),
                name: "USB Headset".to_owned(),
                transport: "usb".to_owned(),
                output: true,
                input: true,
            },
        ]
    }

    #[test]
    fn transport_labels_cover_all_coreaudio_fourccs() {
        assert_eq!(transport_label(fourcc(b"bltn")), "builtin");
        assert_eq!(transport_label(fourcc(b"usb ")), "usb");
        assert_eq!(transport_label(fourcc(b"blue")), "bluetooth");
        assert_eq!(transport_label(fourcc(b"blea")), "bluetooth");
        assert_eq!(transport_label(fourcc(b"hdmi")), "hdmi");
        assert_eq!(transport_label(fourcc(b"dprt")), "displayport");
        assert_eq!(transport_label(fourcc(b"airp")), "airplay");
        assert_eq!(transport_label(fourcc(b"virt")), "virtual");
        assert_eq!(transport_label(fourcc(b"grup")), "aggregate");
        assert_eq!(transport_label(fourcc(b"thun")), "thunderbolt");
        assert_eq!(transport_label(fourcc(b"ccwd")), "continuity");
        assert_eq!(transport_label(fourcc(b"ccwl")), "continuity");
        assert_eq!(transport_label(0), "other");
        assert_eq!(transport_label(fourcc(b"zzzz")), "other");
    }

    #[test]
    fn visibility_filters_hidden_and_gary_tap_devices() {
        assert!(is_visible_device("BuiltInSpeakerDevice", false));
        assert!(!is_visible_device("BuiltInSpeakerDevice", true));
        assert!(!is_visible_device("com.sndrgrdn.gary.tap.1234", false));
        assert!(!is_visible_device("", false));
    }

    #[test]
    fn resolve_device_id_matches_uid_and_numeric_fallback_respecting_scope() {
        let devices = sample_devices();
        assert_eq!(
            resolve_device_id(&devices, AudioScope::Output, "BuiltInSpeakerDevice"),
            Some(42)
        );
        assert_eq!(
            resolve_device_id(&devices, AudioScope::Input, "BuiltInSpeakerDevice"),
            None
        );
        assert_eq!(
            resolve_device_id(&devices, AudioScope::Input, "BuiltInMicrophoneDevice"),
            Some(77)
        );
        assert_eq!(
            resolve_device_id(&devices, AudioScope::Output, "42"),
            Some(42)
        );
        assert_eq!(resolve_device_id(&devices, AudioScope::Input, "42"), None);
        assert_eq!(
            resolve_device_id(&devices, AudioScope::Output, "99"),
            Some(99)
        );
        assert_eq!(
            resolve_device_id(&devices, AudioScope::Input, "99"),
            Some(99)
        );
        assert_eq!(
            resolve_device_id(&devices, AudioScope::Output, "555"),
            Some(555)
        );
        assert_eq!(resolve_device_id(&devices, AudioScope::Output, "0"), None);
        assert_eq!(
            resolve_device_id(&devices, AudioScope::Output, "unknown"),
            None
        );
    }

    #[test]
    fn round_volume_clamps_and_rounds_to_three_decimals() {
        assert_eq!(round_volume(-0.5), 0.0);
        assert_eq!(round_volume(1.5), 1.0);
        assert_eq!(round_volume(0.1234), 0.123);
        assert_eq!(round_volume(0.1236), 0.124);
    }
}
