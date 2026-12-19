#![allow(unsafe_code)]

//! Shared CFRunLoop/CGEventTap thread bootstrap for macOS event taps.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use gary_types::Modifiers;
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopActivity, CFRunLoopObserver,
    CFRunLoopObserverContext, kCFRunLoopCommonModes,
};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunLoopPhase {
    Starting,
    Running,
    StopRequested,
    Stopped,
}

pub(crate) struct SendRunLoop {
    pub(crate) runloop: CFRetained<CFRunLoop>,
    pub(crate) phase: Arc<Mutex<RunLoopPhase>>,
}

// SAFETY: Apple documents `CFRunLoopStop` and `CFRunLoopWakeUp` as thread-safe on a retained
// `CFRunLoopRef`; `phase` is synchronized with a `Mutex`.
unsafe impl Send for SendRunLoop {}

impl SendRunLoop {
    pub(crate) fn stop(&self) {
        {
            let mut phase = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
            if *phase == RunLoopPhase::Stopped {
                return;
            }
            *phase = RunLoopPhase::StopRequested;
        }
        self.runloop.stop();
        self.runloop.wake_up();
    }
}

pub(crate) struct TapPort {
    port: Mutex<Option<NonNull<CFMachPort>>>,
}

// SAFETY: `TapPort` stores only the event-tap port handle; the pointer is dereferenced only on the
// event-tap thread while `CFRunLoop::run()` keeps the port alive.
unsafe impl Send for TapPort {}
// SAFETY: `port` is guarded by a `Mutex` and dereferenced strictly on the event-tap thread.
unsafe impl Sync for TapPort {}

impl TapPort {
    pub(crate) const fn new() -> Self {
        Self {
            port: Mutex::new(None),
        }
    }

    pub(crate) fn set(&self, port: Option<NonNull<CFMachPort>>) {
        let mut guard = self.port.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = port;
    }

    pub(crate) fn enable(&self) {
        let guard = self.port.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(ptr) = *guard else {
            return;
        };
        // SAFETY: `spawn_event_tap` clears `self.port` under this mutex before dropping `port`.
        let port = unsafe { ptr.as_ref() };
        CGEvent::tap_enable(port, true);
    }
}

unsafe extern "C-unwind" fn runloop_stop_observer(
    _observer: *mut CFRunLoopObserver,
    _activity: CFRunLoopActivity,
    info: *mut c_void,
) {
    if info.is_null() {
        return;
    }
    // SAFETY: `info` points to `Arc<Mutex<RunLoopPhase>>` kept alive until after the observer is
    // removed and invalidated on the same thread.
    let phase_mutex = unsafe { &*(info.cast::<Mutex<RunLoopPhase>>()) };
    let should_stop = {
        let mut phase = phase_mutex.lock().unwrap_or_else(PoisonError::into_inner);
        match *phase {
            RunLoopPhase::StopRequested => true,
            RunLoopPhase::Starting => {
                *phase = RunLoopPhase::Running;
                false
            }
            RunLoopPhase::Running | RunLoopPhase::Stopped => false,
        }
    };
    if should_stop && let Some(rl) = CFRunLoop::current() {
        rl.stop();
    }
}

pub(crate) fn attach_stop_observer(
    rl: &CFRunLoop,
    phase: &Arc<Mutex<RunLoopPhase>>,
) -> Option<CFRetained<CFRunLoopObserver>> {
    let mut ctx = CFRunLoopObserverContext {
        version: 0,
        info: Arc::as_ptr(phase).cast_mut().cast::<c_void>(),
        retain: None,
        release: None,
        copyDescription: None,
    };
    let activities = CFRunLoopActivity::Entry.0 | CFRunLoopActivity::BeforeWaiting.0;
    // SAFETY: `runloop_stop_observer` matches `CFRunLoopObserverCallBack`, and `phase` stays alive
    // until after the returned observer is removed and invalidated.
    let observer = unsafe {
        CFRunLoopObserver::new(
            None,
            activities,
            true,
            0,
            Some(runloop_stop_observer),
            &mut ctx,
        )
    }?;
    // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
    unsafe { rl.add_observer(Some(&observer), kCFRunLoopCommonModes) };
    Some(observer)
}

pub(crate) fn detach_stop_observer(rl: &CFRunLoop, observer: &CFRunLoopObserver) {
    // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
    unsafe { rl.remove_observer(Some(observer), kCFRunLoopCommonModes) };
    observer.invalidate();
}

pub(crate) fn run_until_stopped(phase: &Mutex<RunLoopPhase>) {
    let stop_early = {
        let guard = phase.lock().unwrap_or_else(PoisonError::into_inner);
        *guard == RunLoopPhase::StopRequested
    };
    if !stop_early {
        CFRunLoop::run();
    }
    let mut guard = phase.lock().unwrap_or_else(PoisonError::into_inner);
    *guard = RunLoopPhase::Stopped;
}

extern "C-unwind" fn keepalive_perform(_info: *mut c_void) {}

/// Runs the current thread's `CFRunLoop` until `wait_for_stop` returns, keeping a dummy source
/// installed so `CFRunLoop::run()` never exits prematurely before shutdown is requested.
pub(crate) fn run_current_until(wait_for_stop: impl FnOnce() + Send + 'static) {
    use objc2_core_foundation::{CFRunLoopSource, CFRunLoopSourceContext};

    let Some(rl) = CFRunLoop::current() else {
        wait_for_stop();
        return;
    };
    let mut src_ctx = CFRunLoopSourceContext {
        version: 0,
        info: std::ptr::null_mut(),
        retain: None,
        release: None,
        copyDescription: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: Some(keepalive_perform),
    };
    // SAFETY: Static noop perform callback with no external references.
    let Some(source) = (unsafe { CFRunLoopSource::new(None, 0, &mut src_ctx) }) else {
        wait_for_stop();
        return;
    };
    let phase = Arc::new(Mutex::new(RunLoopPhase::Starting));
    let Some(observer) = attach_stop_observer(&rl, &phase) else {
        wait_for_stop();
        return;
    };
    // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
    unsafe { rl.add_source(Some(&source), kCFRunLoopCommonModes) };

    let stopper = SendRunLoop {
        runloop: rl.clone(),
        phase: Arc::clone(&phase),
    };
    let waiter = std::thread::Builder::new()
        .name("gary-runloop-wait".to_owned())
        .spawn(move || {
            wait_for_stop();
            stopper.stop();
        });
    let Ok(waiter) = waiter else {
        // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
        unsafe { rl.remove_source(Some(&source), kCFRunLoopCommonModes) };
        detach_stop_observer(&rl, &observer);
        return;
    };

    run_until_stopped(&phase);
    // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
    unsafe { rl.remove_source(Some(&source), kCFRunLoopCommonModes) };
    detach_stop_observer(&rl, &observer);
    drop(observer);
    drop(source);
    drop(phase);
    drop(waiter.join());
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

pub(crate) fn spawn_event_tap<State: Send + Sync + 'static>(
    name: &'static str,
    config: TapConfig,
    callback: TapCallback,
    state: Arc<State>,
    set_port: impl Fn(&State, Option<NonNull<CFMachPort>>) + Send + 'static,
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
            set_port(
                &state_thread,
                NonNull::new((&*port as *const CFMachPort).cast_mut()),
            );
            let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
                set_port(&state_thread, None);
                drop(ready_tx.send(Err("CFMachPortCreateRunLoopSource failed".to_owned())));
                return;
            };
            let Some(rl) = CFRunLoop::current() else {
                set_port(&state_thread, None);
                drop(ready_tx.send(Err("CFRunLoopGetCurrent returned null".to_owned())));
                return;
            };
            let phase = Arc::new(Mutex::new(RunLoopPhase::Starting));
            let Some(observer) = attach_stop_observer(&rl, &phase) else {
                set_port(&state_thread, None);
                drop(ready_tx.send(Err("CFRunLoopObserverCreate failed".to_owned())));
                return;
            };
            // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
            unsafe { rl.add_source(Some(&source), kCFRunLoopCommonModes) };
            CGEvent::tap_enable(&port, true);
            drop(ready_tx.send(Ok(SendRunLoop {
                runloop: rl.clone(),
                phase: Arc::clone(&phase),
            })));
            run_until_stopped(&phase);
            CGEvent::tap_enable(&port, false);
            detach_stop_observer(&rl, &observer);
            set_port(&state_thread, None);
            drop(observer);
            drop(port);
            drop(source);
            drop(phase);
            drop(state_thread);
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

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::time::Duration;

    use objc2_core_foundation::{CFRunLoopSource, CFRunLoopSourceContext};

    use super::*;

    extern "C-unwind" fn noop_perform(_info: *mut c_void) {}

    #[test]
    fn early_stop_before_runloop_entry_does_not_deadlock() {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<SendRunLoop>(1);
        let (gate_tx, gate_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let thread = std::thread::spawn(move || {
            let rl = CFRunLoop::current().expect("current runloop");
            let mut src_ctx = CFRunLoopSourceContext {
                version: 0,
                info: std::ptr::null_mut(),
                retain: None,
                release: None,
                copyDescription: None,
                equal: None,
                hash: None,
                schedule: None,
                cancel: None,
                perform: Some(noop_perform),
            };
            // SAFETY: Static noop perform callback with zero external references.
            let source = unsafe { CFRunLoopSource::new(None, 0, &mut src_ctx) }.expect("source");
            // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
            unsafe { rl.add_source(Some(&source), kCFRunLoopCommonModes) };
            let phase = Arc::new(Mutex::new(RunLoopPhase::Starting));
            let observer = attach_stop_observer(&rl, &phase).expect("observer");
            ready_tx
                .send(SendRunLoop {
                    runloop: rl.clone(),
                    phase: Arc::clone(&phase),
                })
                .expect("send runloop");
            gate_rx.recv().expect("gate open");
            CFRunLoop::run();
            detach_stop_observer(&rl, &observer);
            drop(observer);
            drop(phase);
        });

        let handle = ready_rx.recv().expect("receive runloop");
        handle.stop();
        gate_tx.send(()).expect("release thread");

        let (done_tx, done_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let joiner = std::thread::spawn(move || {
            thread.join().expect("tap thread exited");
            done_tx.send(()).expect("receiver waiting");
        });
        assert!(
            done_rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "CFRunLoop::run deadlocked after early stop()"
        );
        joiner.join().expect("joiner");
    }
}
