#![allow(unsafe_code)]

//! Read-only CoreGraphics + AppKit display enumeration mapped into `gary_types::DisplayInfo`.

use std::collections::BTreeMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use gary_types::{DisplayId, DisplayInfo, NotchRange, Rect};
use objc2_app_kit::NSScreen;
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGGetActiveDisplayList,
    CGMainDisplayID,
};
use objc2_foundation::{NSNumber, NSString};

use crate::spi;

const K_CG_DISPLAY_BEGIN_CONFIGURATION_FLAG: u32 = 1 << 0;
const RECONFIG_COALESCE: Duration = Duration::from_millis(50);

type FnCgDisplayReconfigCallback = unsafe extern "C" fn(u32, u32, *mut c_void);
type FnCgRegisterReconfig = unsafe extern "C" fn(FnCgDisplayReconfigCallback, *mut c_void) -> c_int;
type FnCgRemoveReconfig = unsafe extern "C" fn(FnCgDisplayReconfigCallback, *mut c_void) -> c_int;
type FnCgDisplayIsBuiltin = unsafe extern "C" fn(u32) -> c_int;

struct DisplayCgFns {
    register: Option<FnCgRegisterReconfig>,
    remove: Option<FnCgRemoveReconfig>,
    is_builtin: Option<FnCgDisplayIsBuiltin>,
}

// SAFETY: Resolved CoreGraphics function pointers live for the process lifetime and are immutable.
unsafe impl Send for DisplayCgFns {}
// SAFETY: Function pointers are immutable after initialization.
unsafe impl Sync for DisplayCgFns {}

static DISPLAY_CG_FNS: OnceLock<DisplayCgFns> = OnceLock::new();

fn cg_fns() -> &'static DisplayCgFns {
    DISPLAY_CG_FNS.get_or_init(|| {
        let handle =
            spi::dlopen_framework("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics");
        // SAFETY: Symbol signatures match CoreGraphics `CGDisplayConfiguration.h`.
        unsafe {
            DisplayCgFns {
                register: (!handle.is_null())
                    .then(|| spi::dlsym_fn(handle, "CGDisplayRegisterReconfigurationCallback"))
                    .flatten(),
                remove: (!handle.is_null())
                    .then(|| spi::dlsym_fn(handle, "CGDisplayRemoveReconfigurationCallback"))
                    .flatten(),
                is_builtin: (!handle.is_null())
                    .then(|| spi::dlsym_fn(handle, "CGDisplayIsBuiltin"))
                    .flatten(),
            }
        }
    })
}

#[derive(Default)]
struct ReconfigState {
    dirty: bool,
    stopped: bool,
}

struct ReconfigSignal {
    state: Mutex<ReconfigState>,
    cv: Condvar,
}

impl ReconfigSignal {
    fn new() -> Self {
        Self {
            state: Mutex::new(ReconfigState::default()),
            cv: Condvar::new(),
        }
    }

    fn mark_dirty(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.stopped {
            return;
        }
        guard.dirty = true;
        self.cv.notify_one();
    }

    fn stop(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.stopped = true;
        self.cv.notify_all();
    }
}

static NEXT_RECONFIG_TOKEN: AtomicUsize = AtomicUsize::new(1);
static RECONFIG_SLOTS: OnceLock<Mutex<BTreeMap<usize, Arc<ReconfigSignal>>>> = OnceLock::new();

fn reconfig_slots() -> &'static Mutex<BTreeMap<usize, Arc<ReconfigSignal>>> {
    RECONFIG_SLOTS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Returns `true` when `flags` represents a completed display reconfiguration (not the transient
/// `kCGDisplayBeginConfigurationFlag` pre-change notification).
pub(crate) fn is_completed_display_reconfig(flags: u32) -> bool {
    (flags & K_CG_DISPLAY_BEGIN_CONFIGURATION_FLAG) == 0
}

unsafe extern "C" fn display_reconfig_callback(_display: u32, flags: u32, user_info: *mut c_void) {
    if !is_completed_display_reconfig(flags) {
        return;
    }
    let token = user_info as usize;
    let signal = {
        let slots = reconfig_slots()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        slots.get(&token).cloned()
    };
    if let Some(signal) = signal {
        signal.mark_dirty();
    }
}

/// RAII observer for CoreGraphics display reconfiguration completions.
///
/// The C callback only filters `kCGDisplayBeginConfigurationFlag` and wakes a dedicated worker
/// thread via an integer token lookup, avoiding any raw-pointer dereference or callback-vs-`Drop`
/// use-after-free. Callers in headless processes must pump the main `CFRunLoop` (see
/// [`crate::wake::run_main_runloop_until`]) for CoreGraphics to deliver callbacks.
pub struct DisplayReconfigObserver {
    token: usize,
    signal: Arc<ReconfigSignal>,
    worker: Option<JoinHandle<()>>,
}

impl DisplayReconfigObserver {
    /// Registers a CoreGraphics display reconfiguration callback and runs `on_change` on a
    /// dedicated worker thread after transient begin flags are filtered and bursts coalesce.
    pub fn new(on_change: impl Fn() + Send + 'static) -> Result<Self, String> {
        let register = cg_fns()
            .register
            .ok_or_else(|| "CGDisplayRegisterReconfigurationCallback unavailable".to_owned())?;
        let token = NEXT_RECONFIG_TOKEN.fetch_add(1, Ordering::Relaxed);
        let signal = Arc::new(ReconfigSignal::new());
        let worker_signal = Arc::clone(&signal);
        let worker = std::thread::Builder::new()
            .name("gary-display-watch".to_owned())
            .spawn(move || {
                loop {
                    {
                        let mut guard = worker_signal
                            .state
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        while !guard.dirty && !guard.stopped {
                            guard = worker_signal
                                .cv
                                .wait(guard)
                                .unwrap_or_else(PoisonError::into_inner);
                        }
                        if guard.stopped {
                            break;
                        }
                        let (mut next, _) = worker_signal
                            .cv
                            .wait_timeout_while(guard, RECONFIG_COALESCE, |s| !s.stopped)
                            .unwrap_or_else(PoisonError::into_inner);
                        if next.stopped {
                            break;
                        }
                        next.dirty = false;
                    }
                    on_change();
                }
            })
            .map_err(|e| format!("failed to spawn display observer worker: {e}"))?;

        {
            let mut slots = reconfig_slots()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            slots.insert(token, Arc::clone(&signal));
        }

        // SAFETY: `token` is an opaque integer key looked up in `RECONFIG_SLOTS` (never
        // dereferenced), and `display_reconfig_callback` matches `CGDisplayReconfigurationCallBack`.
        let err = unsafe { register(display_reconfig_callback, token as *mut c_void) };
        if err != 0 {
            {
                let mut slots = reconfig_slots()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                slots.remove(&token);
            }
            signal.stop();
            drop(worker.join());
            return Err(format!(
                "CGDisplayRegisterReconfigurationCallback failed ({err})"
            ));
        }

        Ok(Self {
            token,
            signal,
            worker: Some(worker),
        })
    }
}

impl Drop for DisplayReconfigObserver {
    fn drop(&mut self) {
        self.signal.stop();
        {
            let mut slots = reconfig_slots()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            slots.remove(&self.token);
        }
        if let Some(remove) = cg_fns().remove {
            // SAFETY: Removes the exact callback + integer token pair registered in `new`.
            let _ = unsafe { remove(display_reconfig_callback, self.token as *mut c_void) };
        }
        if let Some(worker) = self.worker.take() {
            drop(worker.join());
        }
    }
}

fn display_refresh_rate(cg_id: u32) -> u32 {
    let Some(mode) = CGDisplayCopyDisplayMode(cg_id) else {
        return 60;
    };
    let rate = CGDisplayMode::refresh_rate(Some(&mode));
    if rate.is_finite() && rate >= 24.0 {
        rate.round() as u32
    } else {
        // Apple Silicon built-in ProMotion panels report 0 Hz from CGDisplayModeGetRefreshRate.
        120
    }
}

fn screen_band_and_notch(cg_id: u32, width: f64) -> (f64, Option<NotchRange>) {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return (32.0, None);
    };
    let key = NSString::from_str("NSScreenNumber");
    for screen in NSScreen::screens(mtm).iter() {
        let desc = screen.deviceDescription();
        let num = desc
            .objectForKey(&key)
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .map(|n| n.unsignedIntValue());
        if num != Some(cg_id) {
            continue;
        }
        let insets = screen.safeAreaInsets();
        let top = insets.top;
        if top > 1.0 && top.is_finite() {
            let left_aux = screen.auxiliaryTopLeftArea();
            let right_aux = screen.auxiliaryTopRightArea();
            let notch = if left_aux.size.width > 0.0 && right_aux.size.width > 0.0 {
                let start = left_aux.size.width;
                let end = (width - right_aux.size.width).max(start);
                NotchRange::new(start, end)
            } else {
                None
            };
            return (top, notch);
        }
        return (32.0, None);
    }
    (32.0, None)
}

/// Enumerates all active macOS displays without initializing AppKit windows.
#[must_use]
pub fn snapshot_displays() -> Vec<DisplayInfo> {
    let mut ids = [0u32; 32];
    let mut count = 0u32;
    // SAFETY: `ids` has capacity 32 matching `max_displays`; `count` is a valid aligned pointer.
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &raw mut count) };
    if err.0 != 0 {
        return Vec::new();
    }
    let main_id = CGMainDisplayID();
    let n = (count as usize).min(ids.len());
    let mut ordered: Vec<u32> = ids[..n].to_vec();
    ordered.sort_by_key(|&id| (id != main_id, id));

    let mut out = Vec::with_capacity(ordered.len());
    for (index, cg_id) in ordered.into_iter().enumerate() {
        let bounds = CGDisplayBounds(cg_id);
        let Ok(id) = DisplayId::parse(format!("cg-{cg_id}")) else {
            continue;
        };
        let width = bounds.size.width.max(0.0);
        let height = bounds.size.height.max(0.0);
        let (band, notch) = screen_band_and_notch(cg_id, width);
        out.push(DisplayInfo {
            id,
            index,
            frame: Rect::new(bounds.origin.x, bounds.origin.y, width, height),
            band,
            notch,
            refresh_rate: display_refresh_rate(cg_id),
        });
    }
    out
}

/// Returns the numeric `CGDirectDisplayID` for the primary display.
#[must_use]
pub fn main_display_cg_id() -> u32 {
    CGMainDisplayID()
}

/// Parses the numeric `CGDirectDisplayID` from a `"cg-<id>"` [`DisplayId`].
pub(crate) fn parse_cg_id(id: &DisplayId) -> Option<u32> {
    id.as_str().strip_prefix("cg-")?.parse::<u32>().ok()
}

const fn interpret_cg_boolean(raw: c_int) -> bool {
    raw > 0
}

/// Returns whether `cg_id` refers to a built-in display (`CGDisplayIsBuiltin`).
#[must_use]
pub fn display_is_builtin(cg_id: u32) -> bool {
    if cg_id == 0 {
        return false;
    }
    cg_fns().is_builtin.is_some_and(|func| {
        // SAFETY: `CGDisplayIsBuiltin` takes a `CGDirectDisplayID` (`u32`) and returns
        // Mach `boolean_t` (`c_int` on arm64: `1` for built-in, `0` for external, `-1` on
        // invalid display ID) with no pointer arguments.
        interpret_cg_boolean(unsafe { func(cg_id) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const K_CG_DISPLAY_MOVED_FLAG: u32 = 1 << 1;
    const K_CG_DISPLAY_SET_MODE_FLAG: u32 = 1 << 3;
    const K_CG_DISPLAY_ADD_FLAG: u32 = 1 << 4;
    const K_CG_DISPLAY_REMOVE_FLAG: u32 = 1 << 5;

    #[test]
    fn filters_transient_begin_configuration_flag() {
        assert!(!is_completed_display_reconfig(
            K_CG_DISPLAY_BEGIN_CONFIGURATION_FLAG
        ));
        assert!(!is_completed_display_reconfig(
            K_CG_DISPLAY_BEGIN_CONFIGURATION_FLAG | K_CG_DISPLAY_MOVED_FLAG
        ));
        assert!(is_completed_display_reconfig(0));
        assert!(is_completed_display_reconfig(K_CG_DISPLAY_ADD_FLAG));
        assert!(is_completed_display_reconfig(K_CG_DISPLAY_REMOVE_FLAG));
        assert!(is_completed_display_reconfig(
            K_CG_DISPLAY_MOVED_FLAG | K_CG_DISPLAY_SET_MODE_FLAG
        ));
    }

    #[test]
    fn parse_cg_id_accepts_cg_prefix_and_rejects_malformed_ids() {
        let parse = |raw: &str| parse_cg_id(&DisplayId::parse(raw).expect("valid display id"));
        assert_eq!(parse("cg-0"), Some(0));
        assert_eq!(parse("cg-1"), Some(1));
        assert_eq!(parse("cg-4294967295"), Some(u32::MAX));
        assert_eq!(parse("1"), None);
        assert_eq!(parse("cg-"), None);
        assert_eq!(parse("cg-abc"), None);
        assert_eq!(parse("cg--1"), None);
        assert_eq!(parse("cg-4294967296"), None);
        assert_eq!(parse("display-1"), None);
    }

    #[test]
    fn interpret_cg_boolean_accepts_positive_and_rejects_zero_or_error() {
        assert!(interpret_cg_boolean(1));
        assert!(!interpret_cg_boolean(0));
        assert!(!interpret_cg_boolean(-1));
    }

    #[test]
    fn cg_display_is_builtin_resolves_and_rejects_null_or_invalid_display_ids() {
        assert!(cg_fns().is_builtin.is_some());
        assert!(!display_is_builtin(0));
        assert!(!display_is_builtin(u32::MAX));
    }
}
