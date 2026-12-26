#![allow(unsafe_code)]

//! Native macOS media key event tap (`NX_SYSDEFINED`, subtype 8).
//!
//! Claims hardware volume/mute/brightness/playback keys at `SessionEventTap` and swallows
//! intercepted presses/releases (`return null`) so WindowServer / `OSDUIHelper` never shows
//! the native macOS OSD when Gary owns those keys.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;

use gary_types::{MediaKey, MediaKeyEvent, MediaKeyGate};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSEvent;
use objc2_core_graphics::{
    CGEvent, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy,
    CGEventType,
};

use crate::event_tap::{self, SendRunLoop, TapPort, cgflags_to_modifiers};

const NX_SYSDEFINED_EVENT_TYPE: u32 = 14;
const NX_SUBTYPE_AUX_CONTROL_BUTTONS: i16 = 8;

type MediaKeyCallback = Arc<dyn Fn(MediaKeyEvent) + Send + Sync>;

struct TapState {
    keys: BTreeSet<MediaKey>,
    gate: MediaKeyGate,
    callback: Option<MediaKeyCallback>,
}

struct MediaTapContext {
    state: Mutex<TapState>,
    tap_port: TapPort,
}

struct ActiveMediaTap {
    ctx: Arc<MediaTapContext>,
    runloop: SendRunLoop,
    thread: Option<JoinHandle<()>>,
}

static MEDIA_TAP: OnceLock<Mutex<Option<ActiveMediaTap>>> = OnceLock::new();

unsafe extern "C-unwind" fn tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event_ptr: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    if user_info.is_null() {
        return event_ptr.as_ptr();
    }
    // SAFETY: `user_info` points to `Arc<MediaTapContext>` kept alive until after `CFRunLoop::run()` returns.
    let ctx = unsafe { &*(user_info.cast::<MediaTapContext>()) };

    if matches!(
        event_type,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        {
            let mut st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.gate.clear_held();
        }
        // Only auto-reenable after a timeout; do not fight explicit user/system disable.
        if event_type == CGEventType::TapDisabledByTimeout {
            ctx.tap_port.enable();
        }
        return event_ptr.as_ptr();
    }

    if event_type.0 != NX_SYSDEFINED_EVENT_TYPE {
        return event_ptr.as_ptr();
    }

    // SAFETY: `event_ptr` is a valid `CGEventRef` owned by the event tap callback.
    let event = unsafe { event_ptr.as_ref() };
    let decoded = autoreleasepool(|_| {
        let ns_event = NSEvent::eventWithCGEvent(event)?;
        if ns_event.subtype().0 != NX_SUBTYPE_AUX_CONTROL_BUTTONS {
            return None;
        }
        MediaKey::decode_nx_data(ns_event.data1() as i64)
    });
    let Some((key, down, is_repeat)) = decoded else {
        return event_ptr.as_ptr();
    };

    let (swallowed, cb) = {
        let mut st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
        let claimed = st.keys.contains(&key);
        let swallowed = st.gate.swallows(key, down, claimed);
        let cb = if swallowed { st.callback.clone() } else { None };
        (swallowed, cb)
    };

    if !swallowed {
        return event_ptr.as_ptr();
    }

    if let Some(callback) = cb {
        let modifiers = cgflags_to_modifiers(CGEvent::flags(Some(event)));
        drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || {
                callback(MediaKeyEvent {
                    key,
                    down,
                    is_repeat,
                    modifiers,
                });
            },
        )));
    }
    std::ptr::null_mut()
}

fn stop_active(mut active: ActiveMediaTap) {
    active.runloop.stop();
    if let Some(th) = active.thread.take() {
        drop(th.join());
    }
}

/// Installs, updates, or tears down the native macOS `NX_SYSDEFINED` media-key event tap.
pub fn set_media_key_claims(
    keys: BTreeSet<MediaKey>,
    on_event: Option<MediaKeyCallback>,
) -> Result<(), String> {
    let slot = MEDIA_TAP.get_or_init(|| Mutex::new(None));
    let mut guard = slot
        .lock()
        .map_err(|_| "mediakeys state lock poisoned".to_owned())?;

    if keys.is_empty() {
        let active = guard.take();
        drop(guard);
        if let Some(active) = active {
            stop_active(active);
        }
        return Ok(());
    }

    if let Some(ref active) = *guard {
        let (old_keys, old_callback) = {
            let mut st = active
                .ctx
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            (
                std::mem::replace(&mut st.keys, keys),
                std::mem::replace(&mut st.callback, on_event),
            )
        };
        drop(guard);
        drop(old_keys);
        drop(old_callback);
        return Ok(());
    }
    drop(guard);

    let ctx = Arc::new(MediaTapContext {
        state: Mutex::new(TapState {
            keys,
            gate: MediaKeyGate::new(),
            callback: on_event,
        }),
        tap_port: TapPort::new(),
    });
    let mask = 1u64 << u64::from(NX_SYSDEFINED_EVENT_TYPE);
    let (runloop, thread) = event_tap::spawn_event_tap(
        "mediakeys",
        event_tap::TapConfig {
            location: CGEventTapLocation::SessionEventTap,
            placement: CGEventTapPlacement::HeadInsertEventTap,
            options: CGEventTapOptions::Default,
            mask,
            create_error: "CGEventTapCreate for media keys failed (Accessibility permission required)",
        },
        tap_callback,
        Arc::clone(&ctx),
        |c: &MediaTapContext, port| c.tap_port.set(port),
    )?;
    let new_active = ActiveMediaTap {
        ctx,
        runloop,
        thread: Some(thread),
    };
    let mut guard = slot
        .lock()
        .map_err(|_| "mediakeys state lock poisoned".to_owned())?;
    let displaced = guard.replace(new_active);
    drop(guard);
    if let Some(old) = displaced {
        stop_active(old);
    }
    Ok(())
}
