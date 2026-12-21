#![allow(unsafe_code)]

//! Native CoreAudio process taps (per-app volume & RBJ biquad system EQ) and Control Center AirPlay.

mod airplay;
mod dsp;

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr::{addr_of, addr_of_mut, from_ref, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gary_types::Equalizer;
use objc2::msg_send;
use objc2::rc::{Allocated, Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_foundation::NSString;

use crate::audio::{
    TAP_DEVICE_PREFIX, default_output_device_info, device_uid, invalidate_cache,
    is_process_running_output, process_object_list, translate_pid_to_process_object,
};
use crate::spi::{self, dlopen_framework, dlsym_fn};

pub(crate) use airplay::invalidate_inflight;
pub use airplay::{airplay_targets, select_airplay};
use dsp::{DspState, EqStage, MAX_CH};

#[repr(C)]
struct AudioBuffer {
    m_number_channels: u32,
    m_data_byte_size: u32,
    m_data: *mut c_void,
}

#[repr(C)]
struct AudioBufferList {
    m_number_buffers: u32,
    m_buffers: [AudioBuffer; 1],
}

type Ptr = *const c_void;
type MutPtr = *mut c_void;
type IdFn = unsafe extern "C" fn(u32) -> i32;
type IoCtlFn = unsafe extern "C" fn(u32, MutPtr) -> i32;
type IoProcFn = unsafe extern "C" fn(
    u32,
    Ptr,
    *const AudioBufferList,
    Ptr,
    *mut AudioBufferList,
    Ptr,
    MutPtr,
) -> i32;

struct Ffi {
    create_tap: Option<unsafe extern "C" fn(*const AnyObject, *mut u32) -> i32>,
    destroy_tap: Option<IdFn>,
    create_agg: Option<unsafe extern "C" fn(Ptr, *mut u32) -> i32>,
    destroy_agg: Option<IdFn>,
    create_io: Option<unsafe extern "C" fn(u32, IoProcFn, MutPtr, *mut MutPtr) -> i32>,
    destroy_io: Option<IoCtlFn>,
    start_io: Option<IoCtlFn>,
    stop_io: Option<IoCtlFn>,
}

static FFI: OnceLock<Ffi> = OnceLock::new();
static TAP_MANAGER: OnceLock<Mutex<TapManager>> = OnceLock::new();

fn ffi() -> &'static Ffi {
    FFI.get_or_init(|| {
        let ca = dlopen_framework("/System/Library/Frameworks/CoreAudio.framework/CoreAudio");
        if ca.is_null() {
            return Ffi {
                create_tap: None,
                destroy_tap: None,
                create_agg: None,
                destroy_agg: None,
                create_io: None,
                destroy_io: None,
                start_io: None,
                stop_io: None,
            };
        }
        // SAFETY: All symbol names and signatures match Apple CoreAudio headers.
        unsafe {
            Ffi {
                create_tap: dlsym_fn(ca, "AudioHardwareCreateProcessTap"),
                destroy_tap: dlsym_fn(ca, "AudioHardwareDestroyProcessTap"),
                create_agg: dlsym_fn(ca, "AudioHardwareCreateAggregateDevice"),
                destroy_agg: dlsym_fn(ca, "AudioHardwareDestroyAggregateDevice"),
                create_io: dlsym_fn(ca, "AudioDeviceCreateIOProcID"),
                destroy_io: dlsym_fn(ca, "AudioDeviceDestroyIOProcID"),
                start_io: dlsym_fn(ca, "AudioDeviceStart"),
                stop_io: dlsym_fn(ca, "AudioDeviceStop"),
            }
        }
    })
}

fn manager() -> &'static Mutex<TapManager> {
    TAP_MANAGER.get_or_init(|| Mutex::new(TapManager::default()))
}

struct RenderState {
    gain: AtomicU32,
    pending: Mutex<EqStage>,
    dsp: Mutex<DspState>,
}

unsafe extern "C" fn tap_io_proc(
    _dev: u32,
    _now: Ptr,
    in_data: *const AudioBufferList,
    _in_time: Ptr,
    out_data: *mut AudioBufferList,
    _out_time: Ptr,
    client: MutPtr,
) -> i32 {
    if in_data.is_null() || out_data.is_null() || client.is_null() {
        return 0;
    }
    // SAFETY: `client` is an `Arc<RenderState>` raw pointer kept alive until after `DestroyIOProcID`.
    let state = unsafe { &*(client.cast::<RenderState>()) };
    // SAFETY: CoreAudio passes valid `AudioBufferList`s with `m_number_buffers` contiguous entries.
    let (in_bufs, out_bufs) = unsafe {
        let ip = addr_of!((*in_data).m_buffers).cast::<AudioBuffer>();
        let op = addr_of_mut!((*out_data).m_buffers).cast::<AudioBuffer>();
        (
            std::slice::from_raw_parts(ip, (*in_data).m_number_buffers as usize),
            std::slice::from_raw_parts_mut(op, (*out_data).m_number_buffers as usize),
        )
    };
    let Some(src) = in_bufs.last().filter(|s| !s.m_data.is_null()) else {
        return 0;
    };
    let width = (src.m_number_channels as usize).clamp(1, MAX_CH);
    let sample_bytes = std::mem::size_of::<f32>();
    let total = (src.m_data_byte_size as usize) / sample_bytes;
    // SAFETY: `src.m_data` holds `src.m_data_byte_size` bytes of `f32` PCM samples.
    let samples = unsafe { std::slice::from_raw_parts(src.m_data.cast::<f32>(), total) };
    let gain = f32::from_bits(state.gain.load(Ordering::Relaxed));
    let Ok(mut dsp) = state.dsp.try_lock() else {
        return 0;
    };
    dsp.prepare(&state.pending);
    let active = dsp.is_active();
    for idx in 0..(total / width) {
        let (frame, level) = dsp.process_frame(samples, idx * width, width, active, gain);
        let mut first = 0usize;
        for target in out_bufs.iter_mut() {
            if first >= width {
                break;
            }
            let chs = target.m_number_channels as usize;
            let cap = (target.m_data_byte_size as usize) / sample_bytes;
            if !target.m_data.is_null() && chs > 0 && idx < cap / chs {
                // SAFETY: `target.m_data` holds `target.m_data_byte_size` writable `f32` samples.
                let into =
                    unsafe { std::slice::from_raw_parts_mut(target.m_data.cast::<f32>(), cap) };
                for ch in 0..chs.min(width - first) {
                    if let (Some(&v), Some(d)) =
                        (frame.get(first + ch), into.get_mut(idx * chs + ch))
                    {
                        *d = v * level;
                    }
                }
            }
            first += chs;
        }
    }
    0
}

// ============================================================================
// Native CoreAudio Process Tap & Aggregate Device Management
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TapKey {
    App(i32),
    System,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TapSource {
    Process(u32),
    AllExcept(Vec<u32>),
}

#[derive(Debug, Clone, PartialEq)]
struct TapRoute {
    source: TapSource,
    output_id: u32,
    sample_rate: f64,
}

struct ProcessTap {
    route: TapRoute,
    state: Arc<RenderState>,
    state_raw: *mut RenderState,
    tap_id: u32,
    device_id: u32,
    proc_id: MutPtr,
    running: bool,
}

// SAFETY: Exclusively owned under `TapManager`'s mutex; CoreAudio C APIs are thread-safe and
// `state_raw` is reclaimed only after `AudioDeviceDestroyIOProcID` returns.
unsafe impl Send for ProcessTap {}

impl Drop for ProcessTap {
    fn drop(&mut self) {
        let f = ffi();
        let (stop_ok, destroy_ok) = if self.proc_id.is_null() {
            (false, false)
        } else {
            // SAFETY: Stops and destroys the owned IO proc on the owned aggregate device.
            unsafe {
                let stop_ok = !self.running
                    || f.stop_io
                        .is_some_and(|stop| stop(self.device_id, self.proc_id) == 0);
                let destroy_ok = f
                    .destroy_io
                    .is_some_and(|destroy| destroy(self.device_id, self.proc_id) == 0);
                (stop_ok, destroy_ok)
            }
        };
        if !self.state_raw.is_null() && stop_ok && destroy_ok {
            // SAFETY: The IO proc is stopped and destroyed, so reclaim the `Arc::into_raw` ref.
            unsafe {
                drop(Arc::from_raw(self.state_raw.cast_const()));
            }
        } else if !self.state_raw.is_null() {
            // SAFETY: Stop or destroy failed, so an audio callback may still reference `state_raw`.
            // Intentionally leak the Arc count instead of freeing the callback's RenderState.
        }
        // SAFETY: Destroys owned CoreAudio aggregate device and process tap if created.
        unsafe {
            if self.device_id != 0
                && let Some(d) = f.destroy_agg
            {
                let _ = d(self.device_id);
            }
            if self.tap_id != 0
                && let Some(d) = f.destroy_tap
            {
                let _ = d(self.tap_id);
            }
        }
    }
}

fn check_os(status: i32, action: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("cannot {action} ({status})"))
    }
}

fn build_aggregate_dict(
    name: &str,
    out_uid: &str,
    tap_uuid: &str,
) -> CFRetained<CFDictionary<CFString, CFType>> {
    let cf_str = CFString::from_str;
    let (k_uid, k_drift, v_out, v_tap) = (
        cf_str("uid"),
        cf_str("drift"),
        cf_str(out_uid),
        cf_str(tap_uuid),
    );
    let (cf_true, cf_false) = (CFBoolean::new(true), CFBoolean::new(false));
    let sub_dev = CFDictionary::<CFString, CFString>::from_slices(&[&*k_uid], &[&*v_out]);
    let sub_devs = CFArray::<CFType>::from_objects(&[sub_dev.as_ref()]);
    let sub_tap = CFDictionary::<CFString, CFType>::from_slices(
        &[&*k_uid, &*k_drift],
        &[v_tap.as_ref(), cf_true.as_ref()],
    );
    let sub_taps = CFArray::<CFType>::from_objects(&[sub_tap.as_ref()]);
    let keys = [
        cf_str("name"),
        k_uid,
        cf_str("master"),
        cf_str("private"),
        cf_str("stacked"),
        cf_str("subdevices"),
        cf_str("taps"),
    ];
    let (v_name, v_agg) = (
        cf_str(name),
        cf_str(&format!("{TAP_DEVICE_PREFIX}{tap_uuid}")),
    );
    let krefs: Vec<&CFString> = keys.iter().map(|k| &**k).collect();
    CFDictionary::from_slices(
        &krefs,
        &[
            v_name.as_ref(),
            v_agg.as_ref(),
            v_out.as_ref(),
            cf_true.as_ref(),
            cf_false.as_ref(),
            sub_devs.as_ref(),
            sub_taps.as_ref(),
        ],
    )
}

impl ProcessTap {
    fn new(route: TapRoute, name: &str) -> Result<Self, String> {
        let f = ffi();
        let create_tap = f
            .create_tap
            .ok_or("AudioHardwareCreateProcessTap unavailable")?;
        let create_agg = f
            .create_agg
            .ok_or("AudioHardwareCreateAggregateDevice unavailable")?;
        let create_io = f.create_io.ok_or("AudioDeviceCreateIOProcID unavailable")?;
        let out_uid = device_uid(route.output_id).ok_or("the output device has no UID")?;
        let tap_cls = AnyClass::get(c"CATapDescription").ok_or("CATapDescription unavailable")?;
        let uuid_cls = AnyClass::get(c"NSUUID").ok_or("NSUUID unavailable")?;
        let arr_cls = AnyClass::get(c"NSMutableArray").ok_or("NSMutableArray unavailable")?;
        let num_cls = AnyClass::get(c"NSNumber").ok_or("NSNumber unavailable")?;
        let ids: &[u32] = match &route.source {
            TapSource::Process(p) => std::slice::from_ref(p),
            TapSource::AllExcept(ex) => ex,
        };
        let (desc, uuid_str) =
            autoreleasepool(|_| -> Result<(Retained<AnyObject>, String), String> {
                // SAFETY: Constructs `NSArray<NSNumber *>`, `CATapDescription`, and `NSUUID` via Obj-C APIs.
                unsafe {
                    let arr: Option<Retained<AnyObject>> =
                        msg_send![arr_cls, arrayWithCapacity: ids.len()];
                    let arr = arr.ok_or("failed to allocate NSMutableArray")?;
                    for &id in ids {
                        let n: Option<Retained<AnyObject>> =
                            msg_send![num_cls, numberWithUnsignedInt: id];
                        if let Some(n) = n {
                            let _: () = msg_send![&*arr, addObject: &*n];
                        }
                    }
                    let alloc: Allocated<AnyObject> = msg_send![tap_cls, alloc];
                    let desc: Option<Retained<AnyObject>> = match &route.source {
                        TapSource::Process(_) => {
                            msg_send![alloc, initStereoMixdownOfProcesses: &*arr]
                        }
                        TapSource::AllExcept(_) => {
                            msg_send![alloc, initStereoGlobalTapButExcludeProcesses: &*arr]
                        }
                    };
                    let desc = desc.ok_or("failed to initialize CATapDescription")?;
                    let uuid: Option<Retained<AnyObject>> = msg_send![uuid_cls, UUID];
                    let uuid = uuid.ok_or("failed to create NSUUID")?;
                    let ustr: Option<Retained<NSString>> = msg_send![&*uuid, UUIDString];
                    let uuid_str = ustr.map(|s| s.to_string()).ok_or("failed to read NSUUID")?;
                    let _: () = msg_send![&*desc, setUUID: &*uuid];
                    let _: () = msg_send![&*desc, setMuteBehavior: 1isize];
                    let _: () = msg_send![&*desc, setPrivate: Bool::YES];
                    Ok((desc, uuid_str))
                }
            })?;

        let state = Arc::new(RenderState {
            gain: AtomicU32::new(1.0f32.to_bits()),
            pending: Mutex::new(EqStage::FLAT),
            dsp: Mutex::new(DspState::new()),
        });
        let mut this = Self {
            route,
            state,
            state_raw: null_mut(),
            tap_id: 0,
            device_id: 0,
            proc_id: null_mut(),
            running: false,
        };
        let (mut tap_id, mut device_id, mut proc_id) = (0u32, 0u32, null_mut());
        // SAFETY: Valid `CATapDescription *` and out-pointer for `AudioHardwareCreateProcessTap`.
        let tap_status = unsafe { create_tap(&*desc, &raw mut tap_id) };
        check_os(tap_status, "create the process tap")?;
        this.tap_id = tap_id;
        let agg = build_aggregate_dict(name, &out_uid, &uuid_str);
        // SAFETY: `CFDictionary` reference address is the exact `CFDictionaryRef` expected.
        let agg_status = unsafe { create_agg(from_ref(&*agg).cast(), &raw mut device_id) };
        check_os(agg_status, "create the aggregate device")?;
        this.device_id = device_id;
        let raw_state = Arc::into_raw(Arc::clone(&this.state)).cast_mut();
        this.state_raw = raw_state;
        // SAFETY: Registers `tap_io_proc` with owned `state_raw` on the aggregate device.
        let io_status =
            unsafe { create_io(device_id, tap_io_proc, raw_state.cast(), &raw mut proc_id) };
        if let Err(err) = check_os(io_status, "add the IO proc") {
            // SAFETY: CreateIOProcID failed, so no IO proc can invoke tap_io_proc with raw_state.
            unsafe {
                drop(Arc::from_raw(this.state_raw.cast_const()));
            }
            this.state_raw = null_mut();
            return Err(err);
        }
        if proc_id.is_null() {
            return Err("add the IO proc returned a null IO proc id".to_owned());
        }
        this.proc_id = proc_id;
        Ok(this)
    }

    fn set_running(&mut self, playing: bool) -> Result<(), String> {
        if playing == self.running || self.proc_id.is_null() {
            return Ok(());
        }
        let (f, action) = if playing {
            (
                ffi().start_io.ok_or("AudioDeviceStart unavailable")?,
                "start the tap",
            )
        } else {
            (
                ffi().stop_io.ok_or("AudioDeviceStop unavailable")?,
                "stop the tap",
            )
        };
        // SAFETY: Starts or stops owned IO proc on owned aggregate device.
        check_os(unsafe { f(self.device_id, self.proc_id) }, action)?;
        self.running = playing;
        Ok(())
    }
}

#[derive(Default)]
struct TapManager {
    volumes: BTreeMap<i32, f32>,
    equalizer: Option<Equalizer>,
    taps: BTreeMap<TapKey, ProcessTap>,
}

impl TapManager {
    fn reconcile(&mut self) -> BTreeMap<TapKey, String> {
        let (output_info, processes) = (default_output_device_info(), process_object_list());
        let (mut failures, mut routes, mut tapped) = (BTreeMap::new(), BTreeMap::new(), Vec::new());
        for pid in self.volumes.keys().copied().collect::<Vec<_>>() {
            let Some(proc_obj) = translate_pid_to_process_object(pid) else {
                self.volumes.remove(&pid);
                continue;
            };
            tapped.push(proc_obj);
            if let Some((out_id, _, rate)) = &output_info {
                routes.insert(
                    TapKey::App(pid),
                    TapRoute {
                        source: TapSource::Process(proc_obj),
                        output_id: *out_id,
                        sample_rate: *rate,
                    },
                );
            }
        }
        if self.equalizer.is_some() {
            if let Some(own) = translate_pid_to_process_object(std::process::id() as i32) {
                tapped.push(own);
                tapped.sort_unstable();
                tapped.dedup();
                if let Some((out_id, _, rate)) = &output_info {
                    routes.insert(
                        TapKey::System,
                        TapRoute {
                            source: TapSource::AllExcept(tapped),
                            output_id: *out_id,
                            sample_rate: *rate,
                        },
                    );
                }
            } else {
                failures.insert(
                    TapKey::System,
                    "Gary has no audio process to leave out of the equalizer".to_owned(),
                );
                self.equalizer = None;
            }
        }
        self.taps.retain(|k, tap| routes.get(k) == Some(&tap.route));
        for (key, route) in routes {
            let rate = route.sample_rate;
            let playing = match &route.source {
                TapSource::Process(p) => is_process_running_output(*p),
                TapSource::AllExcept(ex) => processes
                    .iter()
                    .any(|p| !ex.contains(p) && is_process_running_output(*p)),
            };
            let res = (|| -> Result<(), String> {
                if let std::collections::btree_map::Entry::Vacant(e) = self.taps.entry(key) {
                    let name = if key == TapKey::System {
                        "Gary equalizer"
                    } else {
                        "Gary app volume"
                    };
                    e.insert(ProcessTap::new(route, name)?);
                }
                if let Some(tap) = self.taps.get_mut(&key) {
                    let gain = match key {
                        TapKey::App(pid) => self.volumes.get(&pid).copied().unwrap_or(1.0),
                        TapKey::System => 1.0,
                    };
                    tap.state.gain.store(gain.to_bits(), Ordering::Relaxed);
                    if let Ok(mut g) = tap.state.pending.lock() {
                        *g = EqStage::build(
                            self.equalizer.as_ref(),
                            rate,
                            g.generation.wrapping_add(1),
                        );
                    }
                    tap.set_running(playing)?;
                }
                Ok(())
            })();
            if let Err(err) = res {
                failures.insert(key, err);
                self.taps.remove(&key);
                match key {
                    TapKey::App(pid) => {
                        self.volumes.remove(&pid);
                    }
                    TapKey::System => {
                        self.equalizer = None;
                    }
                }
            }
        }
        failures
    }
}

fn require_audio_capture(call: &str) -> Result<(), String> {
    (spi::tcc_preflight("kTCCServiceAudioCapture") != Some(1))
        .then_some(())
        .ok_or_else(|| format!("Audio Capture permission denied for {call}"))
}

fn validate_app_volume(volume: f32) -> Result<f32, String> {
    (volume.is_finite() && (0.0..=1.0).contains(&volume))
        .then_some(volume)
        .ok_or_else(|| "volume must be a finite number between 0 and 1".to_owned())
}

/// Sets per-app output volume (`0.0..=1.0`) for `pid` via a CoreAudio process tap.
/// Setting `volume >= 1.0` removes the tap immediately.
pub fn set_app_volume(pid: i32, volume: f32) -> Result<(), String> {
    let volume = validate_app_volume(volume)?;
    if pid <= 0
        || pid == std::process::id() as i32
        || translate_pid_to_process_object(pid).is_none()
    {
        return Err(format!("process {pid} has no audio"));
    }
    if volume < 1.0 {
        require_audio_capture("audio.setAppVolume")?;
    }
    let failure = {
        let mut mgr = manager()
            .lock()
            .map_err(|_| "audio tap manager lock poisoned".to_owned())?;
        if volume < 1.0 {
            mgr.volumes.insert(pid, volume);
        } else {
            mgr.volumes.remove(&pid);
        }
        mgr.reconcile().remove(&TapKey::App(pid))
    };
    invalidate_cache();
    failure.map_or(Ok(()), Err)
}

/// Installs or clears the system-wide parametric equalizer via a CoreAudio global process tap.
pub fn set_equalizer(eq: Option<Equalizer>) -> Result<(), String> {
    if let Some(ref spec) = eq {
        spec.validate()?;
        require_audio_capture("audio.setEqualizer")?;
    }
    let failure = {
        let mut mgr = manager()
            .lock()
            .map_err(|_| "audio tap manager lock poisoned".to_owned())?;
        mgr.equalizer = eq;
        mgr.reconcile().remove(&TapKey::System)
    };
    invalidate_cache();
    failure.map_or(Ok(()), Err)
}

/// Returns the currently active system equalizer configuration, if any.
#[must_use]
pub fn current_equalizer() -> Option<Equalizer> {
    manager().lock().ok().and_then(|m| m.equalizer.clone())
}

pub(crate) fn tapped_app_volume(pid: i32) -> Option<f32> {
    manager()
        .lock()
        .ok()
        .and_then(|m| m.volumes.get(&pid).copied())
}

// ============================================================================
// AirPlay via Control Center Accessibility (AXUIElement)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_app_volume_accepts_unit_interval_and_rejects_bad_values() {
        assert_eq!(validate_app_volume(0.0), Ok(0.0));
        assert_eq!(validate_app_volume(0.5), Ok(0.5));
        assert_eq!(validate_app_volume(1.0), Ok(1.0));
        assert!(validate_app_volume(-0.01).is_err());
        assert!(validate_app_volume(1.01).is_err());
        assert!(validate_app_volume(f32::NAN).is_err());
        assert!(validate_app_volume(f32::INFINITY).is_err());
    }
}
