#![allow(unsafe_code)]

//! AirPlay output discovery and selection via Control Center Accessibility (`AXUIElement`).

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::ptr::{NonNull, from_ref, null};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use gary_types::AirPlayTarget;
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{CFArray, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::CGEvent;
use objc2_foundation::NSString;

use crate::audio::local_non_airplay_output_names;
use crate::cache::TtlCache;
use crate::spi::{self, dlopen_framework, dlsym_fn};

const SOUND_DEVICE_PREFIX: &str = "sound-device-";
static AIRPLAY_CACHE: TtlCache<Result<Vec<AirPlayTarget>, String>> =
    TtlCache::new(Duration::from_secs(120));

type Ptr = *const c_void;
type MutPtr = *mut c_void;

struct AxFfi {
    ax_sys: Option<unsafe extern "C" fn() -> MutPtr>,
    ax_app: Option<unsafe extern "C" fn(i32) -> MutPtr>,
    ax_attr: Option<unsafe extern "C" fn(Ptr, Ptr, *mut Ptr) -> i32>,
    ax_act: Option<unsafe extern "C" fn(Ptr, Ptr) -> i32>,
    ax_timeout: Option<unsafe extern "C" fn(Ptr, f32) -> i32>,
    cg_post_pid: Option<unsafe extern "C" fn(i32, Ptr)>,
}

static AX_FFI: OnceLock<AxFfi> = OnceLock::new();
static CONTROL_CENTER_LOCK: Mutex<()> = Mutex::new(());

fn ffi() -> &'static AxFfi {
    AX_FFI.get_or_init(|| {
        let ax = dlopen_framework(
            "/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices",
        );
        let cg = dlopen_framework("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics");
        // SAFETY: All symbol names and signatures match Apple ApplicationServices/CoreGraphics headers.
        unsafe {
            AxFfi {
                ax_sys: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementCreateSystemWide"))
                    .flatten(),
                ax_app: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementCreateApplication"))
                    .flatten(),
                ax_attr: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementCopyAttributeValue"))
                    .flatten(),
                ax_act: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementPerformAction"))
                    .flatten(),
                ax_timeout: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementSetMessagingTimeout"))
                    .flatten(),
                cg_post_pid: (!cg.is_null())
                    .then(|| dlsym_fn(cg, "CGEventPostToPid"))
                    .flatten(),
            }
        }
    })
}

struct CloseControlCenter(i32);

impl Drop for CloseControlCenter {
    fn drop(&mut self) {
        let Some(post_pid) = ffi().cg_post_pid else {
            return;
        };
        for down in [true, false] {
            if let Some(ev) = CGEvent::new_keyboard_event(None, 53, down) {
                // SAFETY: `CGEvent` reference address is the exact `CGEventRef` for `CGEventPostToPid`.
                unsafe {
                    post_pid(self.0, from_ref(&*ev).cast());
                }
            }
        }
    }
}

fn ax_attr(el: &CFType, attr: &str) -> Option<CFRetained<CFType>> {
    let key = CFString::from_str(attr);
    let mut out: Ptr = null();
    // SAFETY: Passes valid `AXUIElementRef`, `CFStringRef`, and `+1` `CFTypeRef` out-pointer.
    let ok =
        unsafe { ffi().ax_attr?(from_ref(el).cast(), from_ref(&*key).cast(), &raw mut out) == 0 };
    // SAFETY: `AXUIElementCopyAttributeValue` transfers `+1` ownership on success.
    ok.then(|| NonNull::new(out.cast_mut()).map(|nn| unsafe { CFRetained::from_raw(nn.cast()) }))?
}

fn ax_children(el: &CFType, attr: &str) -> Vec<CFRetained<CFType>> {
    let Some(arr) = ax_attr(el, attr).and_then(|v| v.downcast::<CFArray>().ok()) else {
        return Vec::new();
    };
    (0..arr.count())
        .filter_map(|i| {
            // SAFETY: `i < arr.count()` within valid `CFArray`; `retain` acquires `+1` ownership.
            NonNull::new(unsafe { arr.value_at_index(i) }.cast_mut())
                .map(|nn| unsafe { CFRetained::<CFType>::retain(nn.cast()) })
        })
        .collect()
}

fn ax_press(el: &CFType) {
    if let Some(act) = ffi().ax_act {
        let k = CFString::from_str("AXPress");
        // SAFETY: Passes valid `AXUIElementRef` and `CFStringRef` action name.
        unsafe {
            let _ = act(from_ref(el).cast(), from_ref(&*k).cast());
        }
    }
}

fn ax_id(el: &CFType) -> String {
    ax_attr(el, "AXIdentifier")
        .and_then(|v| v.downcast::<CFString>().ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn ax_find_all(
    el: &CFRetained<CFType>,
    pred: &impl Fn(&CFType) -> bool,
    out: &mut Vec<CFRetained<CFType>>,
) {
    if pred(el) {
        out.push(el.clone());
    }
    for child in ax_children(el, "AXChildren") {
        ax_find_all(&child, pred, out);
    }
}

pub(super) fn parse_sound_device_name(identifier: &str) -> Option<&str> {
    identifier
        .strip_prefix(SOUND_DEVICE_PREFIX)
        .filter(|n| !n.is_empty())
}

pub(super) fn filter_airplay_targets(
    outputs: &[AirPlayTarget],
    local: &BTreeSet<String>,
) -> Vec<AirPlayTarget> {
    outputs
        .iter()
        .filter(|t| !local.contains(&t.name))
        .cloned()
        .collect()
}

fn wait_for_ax<T>(mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    for _ in 0..200 {
        if let Some(val) = probe() {
            return Some(val);
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "Control Center AX automation polls UI appearance at 10ms intervals up to 2s"
        )]
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

fn with_sound_outputs<T>(
    body: impl FnOnce(&[(AirPlayTarget, CFRetained<CFType>)]) -> Result<T, String>,
) -> Result<T, String> {
    if spi::ax_is_trusted() != Some(true) {
        return Err("Accessibility permission required for AirPlay".to_owned());
    }
    let _serial = CONTROL_CENTER_LOCK
        .lock()
        .map_err(|_| "Control Center lock poisoned".to_owned())?;
    let f = ffi();
    let (create_sys, create_app, set_timeout) = (
        f.ax_sys.ok_or("AXUIElementCreateSystemWide unavailable")?,
        f.ax_app.ok_or("AXUIElementCreateApplication unavailable")?,
        f.ax_timeout
            .ok_or("AXUIElementSetMessagingTimeout unavailable")?,
    );
    let pid_of = |b: &str| {
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(b))
            .firstObject()
            .map(|a| a.processIdentifier())
            .ok_or_else(|| "Control Center is not running".to_owned())
    };
    let (agent_pid, center_pid) = (
        pid_of("com.apple.MenuBarAgent")?,
        pid_of("com.apple.controlcenter")?,
    );
    let wrap = |p: MutPtr, msg: &str| {
        // SAFETY: Caller passes a `+1` retained `AXUIElementRef` (or null).
        NonNull::new(p)
            .map(|nn| unsafe { CFRetained::<CFType>::from_raw(nn.cast()) })
            .ok_or_else(|| msg.to_owned())
    };
    // SAFETY: Creates `+1` system-wide and application `AXUIElementRef` handles and sets 1s timeout.
    let (agent_app, center_app) = unsafe {
        let sys = wrap(create_sys(), "failed to create system-wide AXUIElement")?;
        let _ = set_timeout(from_ref(&*sys).cast(), 1.0);
        (
            wrap(create_app(agent_pid), "failed to create MenuBarAgent AX")?,
            wrap(create_app(center_pid), "failed to create Control Center AX")?,
        )
    };

    let extras =
        ax_attr(&agent_app, "AXExtrasMenuBar").ok_or("Control Center is not in the menu bar")?;
    let mut items = Vec::new();
    ax_find_all(
        &extras,
        &|e| ax_id(e) == "com.apple.menuextra.controlcenter",
        &mut items,
    );
    let menu_item = items
        .first()
        .ok_or("Control Center is not in the menu bar")?;

    let _close = CloseControlCenter(center_pid);
    ax_press(menu_item);

    let sound = wait_for_ax(|| {
        let mut found = Vec::new();
        for win in ax_children(&center_app, "AXWindows") {
            ax_find_all(&win, &|e| ax_id(e) == "module-Sound", &mut found);
        }
        found.into_iter().next()
    })
    .ok_or("Control Center has no Sound control; add it with Edit Controls in Control Center")?;
    ax_press(&sound);

    let rows = wait_for_ax(|| {
        let mut matched = Vec::new();
        for win in ax_children(&center_app, "AXWindows") {
            ax_find_all(
                &win,
                &|e| ax_id(e).starts_with(SOUND_DEVICE_PREFIX),
                &mut matched,
            );
        }
        let rows: Vec<_> = matched
            .into_iter()
            .filter_map(|el| {
                let name = parse_sound_device_name(&ax_id(&el))?.to_owned();
                let selected = ax_attr(&el, "AXValue")
                    .and_then(|v| v.downcast::<CFNumber>().ok())
                    .and_then(|n| n.as_i64())
                    == Some(1);
                Some((AirPlayTarget { name, selected }, el))
            })
            .collect();
        (!rows.is_empty()).then_some(rows)
    })
    .ok_or("Control Center did not list its sound outputs")?;
    body(&rows)
}

fn cached_airplay_targets(
    cache: &TtlCache<Result<Vec<AirPlayTarget>, String>>,
    fetch: impl FnOnce() -> Result<Vec<AirPlayTarget>, String>,
) -> Result<Vec<AirPlayTarget>, String> {
    let mut is_leader = false;
    let result = cache
        .get_or_refresh(|| {
            is_leader = true;
            fetch()
        })
        .as_ref()
        .clone();
    if is_leader && result.is_err() {
        cache.invalidate();
    }
    result
}

/// Lists available AirPlay targets by automating Control Center's Sound module via Accessibility.
pub fn airplay_targets() -> Result<Vec<AirPlayTarget>, String> {
    cached_airplay_targets(&AIRPLAY_CACHE, || {
        let local = local_non_airplay_output_names();
        with_sound_outputs(|rows| {
            let outputs: Vec<AirPlayTarget> = rows.iter().map(|(t, _)| t.clone()).collect();
            Ok(filter_airplay_targets(&outputs, &local))
        })
    })
}

/// Selects the named AirPlay speaker via Control Center's Sound module.
pub fn select_airplay(name: &str) -> Result<(), String> {
    let result = with_sound_outputs(|rows| {
        let Some((target, el)) = rows.iter().find(|(t, _)| t.name == name) else {
            return Err(format!("Control Center has no sound output {name}"));
        };
        if !target.selected {
            ax_press(el);
        }
        Ok(())
    });
    AIRPLAY_CACHE.invalidate();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airplay_helpers_parse_and_filter_local_devices() {
        assert_eq!(
            parse_sound_device_name("sound-device-Living Room"),
            Some("Living Room")
        );
        assert_eq!(parse_sound_device_name("sound-device-"), None);
        assert_eq!(parse_sound_device_name("module-Sound"), None);
        let local: BTreeSet<String> = ["MacBook Pro Speakers".to_owned()].into_iter().collect();
        let outputs = vec![
            AirPlayTarget {
                name: "MacBook Pro Speakers".to_owned(),
                selected: true,
            },
            AirPlayTarget {
                name: "HomePod".to_owned(),
                selected: false,
            },
        ];
        let filtered = filter_airplay_targets(&outputs, &local);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "HomePod");
    }

    #[test]
    fn airplay_cache_caches_ok_retries_err_and_invalidates() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let cache = TtlCache::new(Duration::from_secs(120));
        let calls = AtomicUsize::new(0);

        let err = cached_airplay_targets(&cache, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("unavailable".to_owned())
        });
        assert_eq!(err, Err("unavailable".to_owned()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let sample = vec![AirPlayTarget {
            name: "HomePod".to_owned(),
            selected: false,
        }];
        let first = cached_airplay_targets(&cache, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(sample.clone())
        });
        assert_eq!(first.as_ref(), Ok(&sample));
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let second = cached_airplay_targets(&cache, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        });
        assert_eq!(second.as_ref(), Ok(&sample));
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        cache.invalidate();
        let third = cached_airplay_targets(&cache, || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        });
        assert_eq!(third.as_ref(), Ok(&Vec::new()));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }
}
