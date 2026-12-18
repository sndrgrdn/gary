#![allow(unsafe_code)]

//! CoreAudio default output/input device volume, mute, and device switching via `OnceLock<SpiTable>`.

use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static AUDIO_CACHE: Mutex<Option<(Instant, AudioSnapshot)>> = Mutex::new(None);

fn invalidate_audio_cache() {
    if let Ok(mut guard) = AUDIO_CACHE.lock() {
        *guard = None;
    }
}

use gary_types::{AudioDeviceState, AudioDeviceSummary, AudioScope, AudioSnapshot};
use objc2_core_foundation::{CFString, CFType};

use crate::spi::{self, AudioObjectPropertyAddress};

const K_AUDIO_OBJECT_SYSTEM: u32 = 1;
const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");
const K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT: u32 = u32::from_be_bytes(*b"outp");
const K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT: u32 = u32::from_be_bytes(*b"inpt");
const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: u32 = 0;

const K_AUDIO_HARDWARE_DEVICES: u32 = u32::from_be_bytes(*b"dev#");
const K_AUDIO_HARDWARE_DEFAULT_OUT: u32 = u32::from_be_bytes(*b"dOut");
const K_AUDIO_HARDWARE_DEFAULT_IN: u32 = u32::from_be_bytes(*b"dIn ");
const K_AUDIO_OBJECT_NAME: u32 = u32::from_be_bytes(*b"lnam");
const K_AUDIO_DEVICE_STREAMS: u32 = u32::from_be_bytes(*b"stm#");
const K_AUDIO_DEVICE_MUTE: u32 = u32::from_be_bytes(*b"mute");
const K_AUDIO_HARDWARE_VIRTUAL_MAIN_VOL: u32 = u32::from_be_bytes(*b"vmvc");

fn scope_code(scope: AudioScope) -> u32 {
    match scope {
        AudioScope::Output => K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
        AudioScope::Input => K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
    }
}

fn default_device_id(scope: AudioScope) -> Option<u32> {
    let get = spi::table().audio_get_data?;
    let addr = AudioObjectPropertyAddress {
        selector: match scope {
            AudioScope::Output => K_AUDIO_HARDWARE_DEFAULT_OUT,
            AudioScope::Input => K_AUDIO_HARDWARE_DEFAULT_IN,
        },
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut id: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: Valid aligned out-pointers for `AudioObjectGetPropertyData`.
    let status = unsafe {
        get(
            K_AUDIO_OBJECT_SYSTEM,
            &raw const addr,
            0,
            std::ptr::null(),
            &raw mut size,
            (&raw mut id).cast(),
        )
    };
    (status == 0 && id != 0).then_some(id)
}

fn device_name(id: u32) -> String {
    let Some(get) = spi::table().audio_get_data else {
        return format!("device-{id}");
    };
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_OBJECT_NAME,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut cf_ptr: *const CFString = std::ptr::null();
    let mut size = std::mem::size_of::<*const CFString>() as u32;
    // SAFETY: Receives a `+1` retained `CFStringRef` on success and releases via `CFRetained`.
    let status = unsafe {
        get(
            id,
            &raw const addr,
            0,
            std::ptr::null(),
            &raw mut size,
            (&raw mut cf_ptr).cast(),
        )
    };
    if status != 0 || cf_ptr.is_null() {
        return format!("device-{id}");
    }
    // SAFETY: CoreAudio transfers ownership of a valid non-null `CFStringRef`.
    let retained = unsafe {
        objc2_core_foundation::CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            cf_ptr.cast_mut(),
        ))
    };
    let _: &CFType = retained.as_ref();
    retained.to_string()
}

fn has_streams(id: u32, scope: u32) -> bool {
    let Some(get_size) = spi::table().audio_get_size else {
        return false;
    };
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_DEVICE_STREAMS,
        scope,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut size: u32 = 0;
    // SAFETY: Valid out-pointer for `AudioObjectGetPropertyDataSize`.
    let status = unsafe { get_size(id, &raw const addr, 0, std::ptr::null(), &raw mut size) };
    status == 0 && size > 0
}

fn get_volume(id: u32, scope: AudioScope) -> Option<f32> {
    let get = spi::table().audio_get_data?;
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_HARDWARE_VIRTUAL_MAIN_VOL,
        scope: scope_code(scope),
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut vol: f32 = 0.0;
    let mut size = std::mem::size_of::<f32>() as u32;
    // SAFETY: Valid aligned out-pointers for `AudioObjectGetPropertyData`.
    let status = unsafe {
        get(
            id,
            &raw const addr,
            0,
            std::ptr::null(),
            &raw mut size,
            (&raw mut vol).cast(),
        )
    };
    (status == 0 && vol.is_finite()).then(|| vol.clamp(0.0, 1.0))
}

fn get_muted(id: u32, scope: AudioScope) -> Option<bool> {
    let get = spi::table().audio_get_data?;
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_DEVICE_MUTE,
        scope: scope_code(scope),
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut muted: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: Valid aligned out-pointers for `AudioObjectGetPropertyData`.
    let status = unsafe {
        get(
            id,
            &raw const addr,
            0,
            std::ptr::null(),
            &raw mut size,
            (&raw mut muted).cast(),
        )
    };
    (status == 0).then_some(muted != 0)
}

/// Samples all CoreAudio devices and default output/input state (read-only).
#[must_use]
pub fn audio_snapshot() -> AudioSnapshot {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS audio adapter caches CoreAudio HAL enumeration"
    )]
    let now = Instant::now();
    if let Ok(guard) = AUDIO_CACHE.lock()
        && let Some((at, ref snap)) = *guard
        && now.duration_since(at) < Duration::from_millis(500)
    {
        return snap.clone();
    }
    let mut devices = Vec::new();
    if let (Some(get_size), Some(get_data)) =
        (spi::table().audio_get_size, spi::table().audio_get_data)
    {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_HARDWARE_DEVICES,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut bytes: u32 = 0;
        // SAFETY: Queries byte length of the device ID array.
        let ok = unsafe {
            get_size(
                K_AUDIO_OBJECT_SYSTEM,
                &raw const addr,
                0,
                std::ptr::null(),
                &raw mut bytes,
            ) == 0
        };
        if ok && bytes >= 4 {
            let count = (bytes as usize) / std::mem::size_of::<u32>();
            let mut ids = vec![0u32; count];
            let mut out_bytes = bytes;
            // SAFETY: `ids` holds `bytes` bytes of aligned `u32` storage.
            let got = unsafe {
                get_data(
                    K_AUDIO_OBJECT_SYSTEM,
                    &raw const addr,
                    0,
                    std::ptr::null(),
                    &raw mut out_bytes,
                    ids.as_mut_ptr().cast::<c_void>(),
                ) == 0
            };
            if got {
                let n = ((out_bytes as usize) / std::mem::size_of::<u32>()).min(ids.len());
                for &id in &ids[..n] {
                    devices.push(AudioDeviceSummary {
                        id: id.to_string(),
                        name: device_name(id),
                        output: has_streams(id, K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT),
                        input: has_streams(id, K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT),
                    });
                }
            }
        }
    }

    let output = default_device_id(AudioScope::Output).map(|id| AudioDeviceState {
        id: id.to_string(),
        name: device_name(id),
        volume: get_volume(id, AudioScope::Output),
        muted: get_muted(id, AudioScope::Output),
    });
    let input = default_device_id(AudioScope::Input).map(|id| AudioDeviceState {
        id: id.to_string(),
        name: device_name(id),
        volume: get_volume(id, AudioScope::Input),
        muted: get_muted(id, AudioScope::Input),
    });

    let snap = AudioSnapshot {
        devices,
        output,
        input,
    };
    if let Ok(mut guard) = AUDIO_CACHE.lock() {
        *guard = Some((now, snap.clone()));
    }
    snap
}

pub fn set_volume(scope: AudioScope, volume: f32) -> bool {
    if !volume.is_finite() {
        return false;
    }
    invalidate_audio_cache();
    let (Some(id), Some(set)) = (default_device_id(scope), spi::table().audio_set_data) else {
        return false;
    };
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_HARDWARE_VIRTUAL_MAIN_VOL,
        scope: scope_code(scope),
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let clamped = volume.clamp(0.0, 1.0);
    // SAFETY: Passes valid pointer to `clamped` scalar with exact byte size.
    unsafe {
        set(
            id,
            &raw const addr,
            0,
            std::ptr::null(),
            std::mem::size_of::<f32>() as u32,
            (&raw const clamped).cast(),
        ) == 0
    }
}

pub fn set_muted(scope: AudioScope, muted: bool) -> bool {
    invalidate_audio_cache();
    let (Some(id), Some(set)) = (default_device_id(scope), spi::table().audio_set_data) else {
        return false;
    };
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_DEVICE_MUTE,
        scope: scope_code(scope),
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let val: u32 = u32::from(muted);
    // SAFETY: Passes valid pointer to `val` with exact byte size.
    unsafe {
        set(
            id,
            &raw const addr,
            0,
            std::ptr::null(),
            std::mem::size_of::<u32>() as u32,
            (&raw const val).cast(),
        ) == 0
    }
}

pub fn set_default_device(scope: AudioScope, device_id: &str) -> bool {
    invalidate_audio_cache();
    let (Ok(id), Some(set)) = (device_id.parse::<u32>(), spi::table().audio_set_data) else {
        return false;
    };
    let addr = AudioObjectPropertyAddress {
        selector: match scope {
            AudioScope::Output => K_AUDIO_HARDWARE_DEFAULT_OUT,
            AudioScope::Input => K_AUDIO_HARDWARE_DEFAULT_IN,
        },
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    // SAFETY: Passes valid pointer to `u32` AudioDeviceID with exact byte size.
    unsafe {
        set(
            K_AUDIO_OBJECT_SYSTEM,
            &raw const addr,
            0,
            std::ptr::null(),
            std::mem::size_of::<u32>() as u32,
            (&raw const id).cast(),
        ) == 0
    }
}
