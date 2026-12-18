#![allow(unsafe_code)]

//! Native Hyper key runtime: maps Caps Lock -> F18 via `hidutil` and runs a dedicated
//! `CGEventTap` thread with an explicit state machine (`Idle` -> `HeldPendingTap` -> `HeldChord`)
//! that injects `HyperKeySpec::modifiers` on chords and emits `tap_key` on clean taps.

use std::ffi::c_void;
use std::process::Command;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use gary_types::{HyperKeySpec, KeyName, Modifiers};
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TapPhase {
    Idle,
    HeldPendingTap { down_at: Instant },
    HeldChord,
}

struct TapState {
    spec: HyperKeySpec,
    phase: TapPhase,
}

struct ActiveHyperKey {
    state: Arc<Mutex<TapState>>,
    runloop_raw: usize,
    thread: Option<JoinHandle<()>>,
    mapped_capslock: bool,
}

static HYPER_INSTANCE: OnceLock<Mutex<Option<ActiveHyperKey>>> = OnceLock::new();

fn keyname_to_macos_keycode(key: KeyName) -> Option<u16> {
    match key.as_str() {
        "escape" => Some(53),
        "return" | "enter" => Some(36),
        "tab" => Some(48),
        "space" => Some(49),
        "delete" | "backspace" => Some(51),
        "f18" => Some(0x4f),
        "f19" => Some(0x50),
        _ => None,
    }
}

fn modifiers_to_cgflags(mods: Modifiers) -> CGEventFlags {
    let mut flags = CGEventFlags::empty();
    if mods.contains(Modifiers::CTRL) {
        flags |= CGEventFlags::MaskControl;
    }
    if mods.contains(Modifiers::ALT) {
        flags |= CGEventFlags::MaskAlternate;
    }
    if mods.contains(Modifiers::CMD) {
        flags |= CGEventFlags::MaskCommand;
    }
    if mods.contains(Modifiers::SHIFT) {
        flags |= CGEventFlags::MaskShift;
    }
    flags
}

fn set_capslock_to_f18(enabled: bool) -> bool {
    let payload = if enabled {
        r#"{"UserKeyMapping":[{"HIDKeyboardModifierMappingSrc":30064771129,"HIDKeyboardModifierMappingDst":30064771181}]}"#
    } else {
        r#"{"UserKeyMapping":[]}"#
    };
    Command::new("/usr/bin/hidutil")
        .args(["property", "--set", payload])
        .status()
        .is_ok_and(|s| s.success())
}

fn post_tap_key(keycode: u16) {
    let Some(src) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    if let Some(down) = CGEvent::new_keyboard_event(Some(&src), keycode, true) {
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&down));
    }
    if let Some(up) = CGEvent::new_keyboard_event(Some(&src), keycode, false) {
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&up));
    }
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
    // SAFETY: `user_info` points to the `Arc<Mutex<TapState>>` kept alive for the tap's lifetime.
    let state_mutex = unsafe { &*(user_info.cast::<Mutex<TapState>>()) };
    let Ok(mut st) = state_mutex.lock() else {
        return event_ptr.as_ptr();
    };
    // SAFETY: `event_ptr` is a valid `CGEventRef` owned by the event tap callback.
    let event = unsafe { event_ptr.as_ref() };
    let keycode =
        CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode) as u16;

    if keycode == st.spec.trigger_keycode {
        match event_type {
            CGEventType::KeyDown => {
                if matches!(st.phase, TapPhase::Idle) {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "HyperKey event tap measures tap-vs-hold threshold in real time"
                    )]
                    let now = Instant::now();
                    st.phase = TapPhase::HeldPendingTap { down_at: now };
                }
                return std::ptr::null_mut();
            }
            CGEventType::KeyUp => {
                let emit_tap = match st.phase {
                    TapPhase::HeldPendingTap { down_at } => {
                        down_at.elapsed().as_millis() <= u128::from(st.spec.tap_threshold_ms)
                    }
                    TapPhase::Idle | TapPhase::HeldChord => false,
                };
                st.phase = TapPhase::Idle;
                let tap_key = st.spec.tap_key;
                drop(st);
                if emit_tap
                    && let Some(kn) = tap_key
                    && let Some(kc) = keyname_to_macos_keycode(kn)
                {
                    post_tap_key(kc);
                }
                return std::ptr::null_mut();
            }
            _ => {}
        }
    } else if !matches!(st.phase, TapPhase::Idle)
        && matches!(event_type, CGEventType::KeyDown | CGEventType::KeyUp)
    {
        st.phase = TapPhase::HeldChord;
        let existing = CGEvent::flags(Some(event));
        let extra = modifiers_to_cgflags(st.spec.modifiers);
        CGEvent::set_flags(Some(event), existing | extra);
    }

    event_ptr.as_ptr()
}

fn stop_active(mut active: ActiveHyperKey) {
    if active.runloop_raw != 0 {
        let ptr = active.runloop_raw as *mut CFRunLoop;
        if let Some(nn) = NonNull::new(ptr) {
            // SAFETY: `CFRunLoopStop` is thread-safe for the active tap thread's `CFRunLoop`.
            let rl = unsafe { nn.as_ref() };
            rl.stop();
        }
    }
    if let Some(th) = active.thread.take() {
        drop(th.join());
    }
    if active.mapped_capslock {
        let _restored = set_capslock_to_f18(false);
    }
}

/// Activates, updates, or releases the native Hyper key event tap + Caps Lock mapping.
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
        if let Ok(mut st) = active.state.lock() {
            st.spec = new_spec;
        }
        return Ok(());
    }

    let mapped_capslock = if new_spec.trigger_keycode == 0x4f {
        set_capslock_to_f18(true)
    } else {
        false
    };

    let state = Arc::new(Mutex::new(TapState {
        spec: new_spec,
        phase: TapPhase::Idle,
    }));
    let state_thread = Arc::clone(&state);
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<usize, String>>(1);

    let thread = std::thread::Builder::new()
        .name("gary-hyperkey".to_owned())
        .spawn(move || {
            let mask = (1u64 << CGEventType::KeyDown.0) | (1u64 << CGEventType::KeyUp.0);
            let ctx_ptr = Arc::as_ptr(&state_thread) as *mut c_void;
            // SAFETY: Valid `tap_callback` and `ctx_ptr` kept alive until after `CFRunLoop::run()` returns.
            let port = unsafe {
                CGEvent::tap_create(
                    CGEventTapLocation::HIDEventTap,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::Default,
                    mask,
                    Some(tap_callback),
                    ctx_ptr,
                )
            };
            let Some(port) = port else {
                drop(ready_tx.send(Err(
                    "CGEventTapCreate failed (Accessibility permission required)".to_owned(),
                )));
                return;
            };
            let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
                drop(ready_tx.send(Err("CFMachPortCreateRunLoopSource failed".to_owned())));
                return;
            };
            let Some(rl) = CFRunLoop::current() else {
                drop(ready_tx.send(Err("CFRunLoopGetCurrent returned null".to_owned())));
                return;
            };
            // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
            unsafe { rl.add_source(Some(&source), kCFRunLoopCommonModes) };
            CGEvent::tap_enable(&port, true);
            let rl_raw = (&*rl as *const CFRunLoop) as usize;
            drop(ready_tx.send(Ok(rl_raw)));
            CFRunLoop::run();
            CGEvent::tap_enable(&port, false);
            let _keep_port: CFRetained<CFMachPort> = port;
            let _keep_state = state_thread;
        })
        .map_err(|e| format!("failed to spawn hyperkey thread: {e}"))?;

    match ready_rx.recv() {
        Ok(Ok(runloop_raw)) => {
            *guard = Some(ActiveHyperKey {
                state,
                runloop_raw,
                thread: Some(thread),
                mapped_capslock,
            });
            Ok(())
        }
        Ok(Err(msg)) => {
            drop(thread.join());
            if mapped_capslock {
                let _restored = set_capslock_to_f18(false);
            }
            Err(msg)
        }
        Err(_) => {
            drop(thread.join());
            if mapped_capslock {
                let _restored = set_capslock_to_f18(false);
            }
            Err("hyperkey tap thread exited unexpectedly".to_owned())
        }
    }
}
