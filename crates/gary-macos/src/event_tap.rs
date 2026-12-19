#![allow(unsafe_code)]

//! Shared CFRunLoop/CGEventTap thread bootstrap for macOS event taps.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use gary_types::Modifiers;
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};

pub(crate) fn cgflags_to_modifiers(flags: CGEventFlags) -> Modifiers {
    let mut mods = Modifiers::NONE;
    if flags.contains(CGEventFlags::MaskControl) {
        mods = mods.union(Modifiers::CTRL);
    }
    if flags.contains(CGEventFlags::MaskAlternate) {
        mods = mods.union(Modifiers::ALT);
    }
    if flags.contains(CGEventFlags::MaskShift) {
        mods = mods.union(Modifiers::SHIFT);
    }
    if flags.contains(CGEventFlags::MaskCommand) {
        mods = mods.union(Modifiers::CMD);
    }
    mods
}

pub(crate) struct SendRunLoop(CFRetained<CFRunLoop>);

// SAFETY: Apple documents `CFRunLoopStop` as thread-safe on a retained `CFRunLoopRef`.
unsafe impl Send for SendRunLoop {}

impl SendRunLoop {
    pub(crate) fn stop(&self) {
        self.0.stop();
    }
}

pub(crate) struct TapPort {
    port: Mutex<Option<NonNull<CFMachPort>>>,
}

// SAFETY: `TapPort` stores only the event-tap port handle; the pointer is dereferenced only on the
// event-tap thread while `CFRunLoop::run()` keeps the port alive.
unsafe impl Send for TapPort {}

impl TapPort {
    pub(crate) const fn new() -> Self {
        Self {
            port: Mutex::new(None),
        }
    }

    pub(crate) fn set(&self, port: Option<NonNull<CFMachPort>>) {
        if let Ok(mut guard) = self.port.lock() {
            *guard = port;
        }
    }

    pub(crate) fn enable(&self) {
        let Ok(guard) = self.port.lock() else {
            return;
        };
        let Some(ptr) = *guard else {
            return;
        };
        // SAFETY: The callback runs on the event-tap thread while `CFRunLoop::run()` is active.
        let port = unsafe { ptr.as_ref() };
        CGEvent::tap_enable(port, true);
    }
}

pub(crate) struct TapConfig {
    pub(crate) location: CGEventTapLocation,
    pub(crate) placement: CGEventTapPlacement,
    pub(crate) options: CGEventTapOptions,
    pub(crate) mask: u64,
    pub(crate) create_error: &'static str,
}

pub(crate) type TapCallback = unsafe extern "C-unwind" fn(
    CGEventTapProxy,
    CGEventType,
    NonNull<CGEvent>,
    *mut c_void,
) -> *mut CGEvent;

pub(crate) fn spawn_event_tap<State: Send + 'static>(
    name: &'static str,
    config: TapConfig,
    callback: TapCallback,
    state: Arc<Mutex<State>>,
    set_port: impl Fn(&mut State, Option<NonNull<CFMachPort>>) + Send + 'static,
) -> Result<(SendRunLoop, JoinHandle<()>), String> {
    let state_thread = Arc::clone(&state);
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<SendRunLoop, String>>(1);
    let thread = std::thread::Builder::new()
        .name(format!("gary-{name}"))
        .spawn(move || {
            let ctx_ptr = Arc::as_ptr(&state_thread) as *mut c_void;
            // SAFETY: `callback` and `ctx_ptr` stay valid until after `CFRunLoop::run()` returns.
            let port = unsafe {
                CGEvent::tap_create(
                    config.location,
                    config.placement,
                    config.options,
                    config.mask,
                    Some(callback),
                    ctx_ptr,
                )
            };
            let Some(port) = port else {
                drop(ready_tx.send(Err(config.create_error.to_owned())));
                return;
            };
            if let Ok(mut st) = state_thread.lock() {
                set_port(
                    &mut st,
                    NonNull::new((&*port as *const CFMachPort).cast_mut()),
                );
            }
            let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
                if let Ok(mut st) = state_thread.lock() {
                    set_port(&mut st, None);
                }
                drop(ready_tx.send(Err("CFMachPortCreateRunLoopSource failed".to_owned())));
                return;
            };
            let Some(rl) = CFRunLoop::current() else {
                if let Ok(mut st) = state_thread.lock() {
                    set_port(&mut st, None);
                }
                drop(ready_tx.send(Err("CFRunLoopGetCurrent returned null".to_owned())));
                return;
            };
            // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
            unsafe { rl.add_source(Some(&source), kCFRunLoopCommonModes) };
            CGEvent::tap_enable(&port, true);
            drop(ready_tx.send(Ok(SendRunLoop(rl))));
            CFRunLoop::run();
            CGEvent::tap_enable(&port, false);
            if let Ok(mut st) = state_thread.lock() {
                set_port(&mut st, None);
            }
            let _keep_port: CFRetained<CFMachPort> = port;
            let _keep_state = state_thread;
        })
        .map_err(|e| format!("failed to spawn {name} thread: {e}"))?;

    match ready_rx.recv() {
        Ok(Ok(runloop)) => Ok((runloop, thread)),
        Ok(Err(msg)) => {
            drop(thread.join());
            Err(msg)
        }
        Err(_) => {
            drop(thread.join());
            Err(format!("{name} tap thread exited unexpectedly"))
        }
    }
}
