#![allow(unsafe_code)]

//! IOKit system sleep/wake and HID keyboard attach observer on a dedicated `CFRunLoop` thread.

use std::ffi::{c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

use objc2_core_foundation::{CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes};

use crate::event_tap::{self, RunLoopPhase, SendRunLoop};
use crate::spi;

pub use crate::event_tap::MainLoopTrigger;

pub(crate) const K_IO_MESSAGE_CAN_SYSTEM_SLEEP: u32 = 0xE000_0270;
pub(crate) const K_IO_MESSAGE_SYSTEM_WILL_SLEEP: u32 = 0xE000_0280;
pub(crate) const K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON: u32 = 0xE000_0300;

/// Event delivered by [`SystemWakeObserver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemWakeEvent {
    /// System finished waking from sleep (`kIOMessageSystemHasPoweredOn`).
    PoweredOn,
    /// A new HID device matched (`IOServiceMatched` for `IOHIDDevice`).
    HidDeviceAttached,
}

/// Action required for a root power domain `IOServiceInterestCallback` message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PowerMessageAction {
    AllowSleep,
    PoweredOn,
    Ignore,
}

/// Maps an IOKit power message code to the required acknowledgment/notification action.
#[must_use]
pub(crate) fn classify_power_message(message_type: u32) -> PowerMessageAction {
    match message_type {
        K_IO_MESSAGE_CAN_SYSTEM_SLEEP | K_IO_MESSAGE_SYSTEM_WILL_SLEEP => {
            PowerMessageAction::AllowSleep
        }
        K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON => PowerMessageAction::PoweredOn,
        _ => PowerMessageAction::Ignore,
    }
}

type IoServiceInterestCallback = unsafe extern "C" fn(*mut c_void, u32, u32, *mut c_void);
type IoServiceMatchingCallback = unsafe extern "C" fn(*mut c_void, u32);

type FnIoRegisterForSystemPower =
    unsafe extern "C" fn(*mut c_void, *mut *mut c_void, IoServiceInterestCallback, *mut u32) -> u32;
type FnIoDeregisterForSystemPower = unsafe extern "C" fn(*mut u32) -> c_int;
type FnIoAllowPowerChange = unsafe extern "C" fn(u32, isize) -> c_int;
type FnIoServiceClose = unsafe extern "C" fn(u32) -> c_int;
type FnIoNotificationPortGetRunLoopSource = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type FnIoNotificationPortDestroy = unsafe extern "C" fn(*mut c_void);
type FnIoServiceMatching = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type FnIoServiceAddMatchingNotification = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *mut c_void,
    IoServiceMatchingCallback,
    *mut c_void,
    *mut u32,
) -> c_int;
type FnIoIteratorNext = unsafe extern "C" fn(u32) -> u32;
type FnIoObjectRelease = unsafe extern "C" fn(u32) -> c_int;

struct IoKitWakeFns {
    register_power: Option<FnIoRegisterForSystemPower>,
    deregister_power: Option<FnIoDeregisterForSystemPower>,
    allow_power_change: Option<FnIoAllowPowerChange>,
    service_close: Option<FnIoServiceClose>,
    get_runloop_source: Option<FnIoNotificationPortGetRunLoopSource>,
    destroy_port: Option<FnIoNotificationPortDestroy>,
    service_matching: Option<FnIoServiceMatching>,
    add_matching_notification: Option<FnIoServiceAddMatchingNotification>,
    iterator_next: Option<FnIoIteratorNext>,
    object_release: Option<FnIoObjectRelease>,
}

// SAFETY: Resolved IOKit function pointers are immutable and live for process lifetime.
unsafe impl Send for IoKitWakeFns {}
// SAFETY: Function pointers are immutable after initialization.
unsafe impl Sync for IoKitWakeFns {}

static IOKIT_WAKE: OnceLock<IoKitWakeFns> = OnceLock::new();

fn iokit_wake() -> &'static IoKitWakeFns {
    IOKIT_WAKE.get_or_init(|| {
        let handle = spi::dlopen_framework("/System/Library/Frameworks/IOKit.framework/IOKit");
        unsafe fn load<T: Copy>(h: *mut c_void, name: &str) -> Option<T> {
            // SAFETY: Caller guarantees `T` matches the exact C ABI signature of `name`.
            (!h.is_null())
                .then(|| unsafe { spi::dlsym_fn(h, name) })
                .flatten()
        }
        // SAFETY: Signatures verified against macOS SDK `IOPMLib.h` and `IOKitLib.h`.
        unsafe {
            IoKitWakeFns {
                register_power: load(handle, "IORegisterForSystemPower"),
                deregister_power: load(handle, "IODeregisterForSystemPower"),
                allow_power_change: load(handle, "IOAllowPowerChange"),
                service_close: load(handle, "IOServiceClose"),
                get_runloop_source: load(handle, "IONotificationPortGetRunLoopSource"),
                destroy_port: load(handle, "IONotificationPortDestroy"),
                service_matching: load(handle, "IOServiceMatching"),
                add_matching_notification: load(handle, "IOServiceAddMatchingNotification"),
                iterator_next: load(handle, "IOIteratorNext"),
                object_release: load(handle, "IOObjectRelease"),
            }
        }
    })
}

struct WakeContext {
    root_port: AtomicU32,
    on_event: Box<dyn Fn(SystemWakeEvent) + Send + 'static>,
}

unsafe extern "C" fn power_callback(
    refcon: *mut c_void,
    _service: u32,
    message_type: u32,
    message_argument: *mut c_void,
) {
    if refcon.is_null() {
        return;
    }
    // SAFETY: `refcon` points to `WakeContext` kept alive until after `IODeregisterForSystemPower`
    // and `IONotificationPortDestroy` complete on the same runloop thread.
    let ctx = unsafe { &*(refcon.cast::<WakeContext>()) };
    match classify_power_message(message_type) {
        PowerMessageAction::AllowSleep => {
            let root_port = ctx.root_port.load(Ordering::Acquire);
            if root_port != 0
                && let Some(allow) = iokit_wake().allow_power_change
            {
                // SAFETY: Immediately acknowledges `kIOMessageCanSystemSleep` /
                // `kIOMessageSystemWillSleep` so macOS never waits 30 seconds before sleeping.
                let _ = unsafe { allow(root_port, message_argument as isize) };
            }
        }
        PowerMessageAction::PoweredOn => {
            drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || {
                    (ctx.on_event)(SystemWakeEvent::PoweredOn);
                },
            )));
        }
        PowerMessageAction::Ignore => {}
    }
}

fn drain_iterator(iterator: u32, fns: &IoKitWakeFns) -> bool {
    let (Some(next), Some(release)) = (fns.iterator_next, fns.object_release) else {
        return false;
    };
    let mut saw_any = false;
    loop {
        // SAFETY: `iterator` is a valid IOKit iterator owned by the wake thread.
        let obj = unsafe { next(iterator) };
        if obj == 0 {
            break;
        }
        saw_any = true;
        // SAFETY: Releases each matched object returned by `IOIteratorNext`.
        let _ = unsafe { release(obj) };
    }
    saw_any
}

unsafe extern "C" fn hid_matched_callback(refcon: *mut c_void, iterator: u32) {
    let saw_any = drain_iterator(iterator, iokit_wake());
    if !saw_any || refcon.is_null() {
        return;
    }
    // SAFETY: `refcon` points to `WakeContext` kept alive until after the iterator is released and
    // `IONotificationPortDestroy` completes on the same runloop thread.
    let ctx = unsafe { &*(refcon.cast::<WakeContext>()) };
    drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || {
            (ctx.on_event)(SystemWakeEvent::HidDeviceAttached);
        },
    )));
}

/// RAII observer for macOS system wake (`IORegisterForSystemPower`) and HID device attachment
/// (`IOServiceAddMatchingNotification` for `IOHIDDevice`) running on a dedicated `CFRunLoop`
/// thread.
///
/// Immediately acknowledges `kIOMessageCanSystemSleep` and `kIOMessageSystemWillSleep` via
/// `IOAllowPowerChange` so sleep is never delayed.
pub struct SystemWakeObserver {
    runloop: SendRunLoop,
    thread: Option<JoinHandle<()>>,
}

impl SystemWakeObserver {
    /// Spawns the dedicated IOKit notification thread and invokes `on_event` on system wake or HID
    /// device attachment.
    pub fn new(on_event: impl Fn(SystemWakeEvent) + Send + 'static) -> Result<Self, String> {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<SendRunLoop, String>>(1);
        let thread = std::thread::Builder::new()
            .name("gary-wake".to_owned())
            .spawn(move || {
                struct PowerRegistration<'a> {
                    fns: &'a IoKitWakeFns,
                    root_port: u32,
                    notify_port: *mut c_void,
                    power_notifier: u32,
                    hid_iter: u32,
                }

                impl Drop for PowerRegistration<'_> {
                    fn drop(&mut self) {
                        if self.hid_iter != 0
                            && let Some(release) = self.fns.object_release
                        {
                            // SAFETY: Releases the HID matching notification iterator once.
                            let _ = unsafe { release(self.hid_iter) };
                        }
                        if self.power_notifier != 0
                            && let Some(deregister) = self.fns.deregister_power
                        {
                            // SAFETY: Deregisters the root power domain notifier.
                            let _ = unsafe { deregister(&raw mut self.power_notifier) };
                        }
                        if self.root_port != 0
                            && let Some(close) = self.fns.service_close
                        {
                            // SAFETY: Closes the root power domain connection port.
                            let _ = unsafe { close(self.root_port) };
                        }
                        if !self.notify_port.is_null()
                            && let Some(destroy) = self.fns.destroy_port
                        {
                            // SAFETY: Destroys the notification port and its runloop source.
                            unsafe { destroy(self.notify_port) };
                        }
                    }
                }

                let fns = iokit_wake();
                let (Some(register_power), Some(get_source)) =
                    (fns.register_power, fns.get_runloop_source)
                else {
                    drop(ready_tx.send(Err(
                        "IOKit power notification symbols unavailable".to_owned(),
                    )));
                    return;
                };
                if fns.allow_power_change.is_none()
                    || fns.deregister_power.is_none()
                    || fns.service_close.is_none()
                    || fns.destroy_port.is_none()
                {
                    drop(ready_tx.send(Err("IOKit power cleanup symbols unavailable".to_owned())));
                    return;
                }

                // Declared before `reg` so Rust drops `reg` (deregistering callbacks and
                // destroying the notification port) strictly before dropping `ctx`.
                let ctx = Box::new(WakeContext {
                    root_port: AtomicU32::new(0),
                    on_event: Box::new(on_event),
                });
                let ctx_ptr: *mut c_void = (&raw const *ctx).cast_mut().cast::<c_void>();
                let mut reg = PowerRegistration {
                    fns,
                    root_port: 0,
                    notify_port: std::ptr::null_mut(),
                    power_notifier: 0,
                    hid_iter: 0,
                };

                // SAFETY: `ctx` outlives `reg`, which deregisters and destroys all callbacks on drop.
                reg.root_port = unsafe {
                    register_power(
                        ctx_ptr,
                        &raw mut reg.notify_port,
                        power_callback,
                        &raw mut reg.power_notifier,
                    )
                };
                if reg.root_port == 0 || reg.notify_port.is_null() {
                    drop(ready_tx.send(Err("IORegisterForSystemPower failed".to_owned())));
                    return;
                }
                ctx.root_port.store(reg.root_port, Ordering::Release);

                // SAFETY: `reg.notify_port` is valid; the returned `CFRunLoopSourceRef` is owned by
                // `notify_port` and must not be CFReleased by the caller.
                let raw_source = unsafe { get_source(reg.notify_port) };
                let Some(source_nn) = NonNull::new(raw_source.cast::<CFRunLoopSource>()) else {
                    drop(ready_tx.send(Err(
                        "IONotificationPortGetRunLoopSource returned null".to_owned(),
                    )));
                    return;
                };
                // SAFETY: Borrowed `CFRunLoopSource` stays valid until `IONotificationPortDestroy`.
                let source = unsafe { source_nn.as_ref() };

                let Some(rl) = CFRunLoop::current() else {
                    drop(ready_tx.send(Err("CFRunLoopGetCurrent returned null".to_owned())));
                    return;
                };

                let phase = Arc::new(Mutex::new(RunLoopPhase::Starting));
                let Some(observer) = event_tap::attach_stop_observer(&rl, &phase) else {
                    drop(ready_tx.send(Err("CFRunLoopObserverCreate failed".to_owned())));
                    return;
                };

                // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
                unsafe { rl.add_source(Some(source), kCFRunLoopCommonModes) };

                // Best-effort HID device attachment notification on the same notification port.
                if let (Some(matching_fn), Some(add_matching)) =
                    (fns.service_matching, fns.add_matching_notification)
                {
                    // SAFETY: `IOServiceMatching` returns a `+1` dictionary consumed by
                    // `IOServiceAddMatchingNotification`.
                    let matching = unsafe { matching_fn(c"IOHIDDevice".as_ptr()) };
                    if !matching.is_null() {
                        // SAFETY: `kIOMatchedNotification` is `"IOServiceMatched"`; `matching` is
                        // consumed by `IOServiceAddMatchingNotification`.
                        let kr = unsafe {
                            add_matching(
                                reg.notify_port,
                                c"IOServiceMatched".as_ptr(),
                                matching,
                                hid_matched_callback,
                                ctx_ptr,
                                &raw mut reg.hid_iter,
                            )
                        };
                        if kr == 0 && reg.hid_iter != 0 {
                            // Drain existing HID devices once to arm the notification without firing.
                            let _ = drain_iterator(reg.hid_iter, fns);
                        } else {
                            reg.hid_iter = 0;
                        }
                    }
                }

                drop(ready_tx.send(Ok(SendRunLoop {
                    runloop: rl.clone(),
                    phase: Arc::clone(&phase),
                })));

                event_tap::run_until_stopped(&phase);
                // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
                unsafe { rl.remove_source(Some(source), kCFRunLoopCommonModes) };
                event_tap::detach_stop_observer(&rl, &observer);
                drop(observer);
                drop(phase);
                drop(reg);
                drop(ctx);
            })
            .map_err(|e| format!("failed to spawn wake observer thread: {e}"))?;

        match ready_rx.recv() {
            Ok(Ok(runloop)) => Ok(Self {
                runloop,
                thread: Some(thread),
            }),
            Ok(Err(msg)) => {
                drop(thread.join());
                Err(msg)
            }
            Err(_) => {
                drop(thread.join());
                Err("wake observer thread exited unexpectedly".to_owned())
            }
        }
    }
}

impl Drop for SystemWakeObserver {
    fn drop(&mut self) {
        self.runloop.stop();
        if let Some(th) = self.thread.take() {
            drop(th.join());
        }
    }
}

/// Runs the current thread's `CFRunLoop` until `wait_for_stop` returns, executing `on_refresh`
/// on this thread inside an autorelease pool whenever `trigger.signal()` is called.
///
/// Headless daemons use this on the main thread so CoreGraphics delivers display reconfiguration
/// callbacks and AppKit `NSScreen` queries run with a valid `MainThreadMarker`.
pub fn run_main_runloop_until(
    trigger: MainLoopTrigger,
    on_refresh: impl Fn() + Send + 'static,
    wait_for_stop: impl FnOnce() + Send + 'static,
) -> Result<(), String> {
    event_tap::run_current_until(trigger, on_refresh, wait_for_stop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_iokit_power_messages() {
        assert_eq!(
            classify_power_message(K_IO_MESSAGE_CAN_SYSTEM_SLEEP),
            PowerMessageAction::AllowSleep
        );
        assert_eq!(
            classify_power_message(K_IO_MESSAGE_SYSTEM_WILL_SLEEP),
            PowerMessageAction::AllowSleep
        );
        assert_eq!(
            classify_power_message(K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON),
            PowerMessageAction::PoweredOn
        );
        assert_eq!(
            classify_power_message(0xE000_0290), // kIOMessageSystemWillNotSleep
            PowerMessageAction::Ignore
        );
        assert_eq!(classify_power_message(0), PowerMessageAction::Ignore);
    }
}
