#![allow(unsafe_code)]

//! Background `gary-bluetooth` `CFRunLoop` worker (`0 Hz` idle and during discovery when no
//! pending operation deadline is active), replacing `recv_timeout(10ms)` polling.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFAbsoluteTimeGetCurrent, CFRetained, CFRunLoop, CFRunLoopSource, CFRunLoopSourceContext,
    CFRunLoopTimer, kCFRunLoopCommonModes,
};

use super::observers::{detach_observers, ensure_bt_observers};
use super::ops::{
    Command, Runtime, Signal, handle_signal, install_runtime, now, refresh_snapshot, take_runtime,
    with_runtime,
};

struct WorkerHandle {
    queue: Arc<Mutex<VecDeque<Signal>>>,
    runloop: CFRetained<CFRunLoop>,
    source: CFRetained<CFRunLoopSource>,
}

// SAFETY: `CFRetain`/`CFRelease`, `CFRunLoopSourceSignal`, and `CFRunLoopWakeUp` are thread-safe
// on retained CoreFoundation handles; `queue` is synchronized with a `Mutex`.
unsafe impl Send for WorkerHandle {}
// SAFETY: Callers only lock `queue` and call thread-safe signal/wake-up methods.
unsafe impl Sync for WorkerHandle {}

static WORKER: OnceLock<Option<WorkerHandle>> = OnceLock::new();

pub(super) fn ensure_started() {
    let _ = WORKER.get_or_init(spawn_worker);
}

pub(super) fn send_signal(signal: Signal) {
    let Some(worker) = WORKER.get_or_init(spawn_worker).as_ref() else {
        return;
    };
    {
        let mut guard = worker.queue.lock().unwrap_or_else(PoisonError::into_inner);
        guard.push_back(signal);
    }
    worker.source.signal();
    worker.runloop.wake_up();
}

pub(super) fn request_refresh() {
    send_signal(Signal::RefreshSnapshot);
}

pub(super) fn request<T>(make: impl FnOnce(mpsc::SyncSender<T>) -> Command) -> Option<T> {
    let worker = WORKER.get_or_init(spawn_worker).as_ref()?;
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    {
        let mut guard = worker.queue.lock().unwrap_or_else(PoisonError::into_inner);
        guard.push_back(Signal::Command(make(reply_tx)));
    }
    worker.source.signal();
    worker.runloop.wake_up();
    reply_rx.recv().ok()
}

pub(super) fn set_power(enabled: bool) -> bool {
    request(|reply| Command::SetPower { enabled, reply }).unwrap_or(false)
}

pub(super) fn disarm_deadline_timer(rt: &mut Runtime) {
    if let (Some(timer), Some(runloop)) = (rt.deadline_timer.take(), rt.runloop.as_ref()) {
        // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
        unsafe {
            runloop.remove_timer(Some(&timer), kCFRunLoopCommonModes);
        }
        timer.invalidate();
    }
}

pub(super) fn reconcile_deadline_timer(rt: &mut Runtime) {
    disarm_deadline_timer(rt);
    let Some(earliest) = rt.earliest_active_deadline() else {
        return;
    };
    let Some(runloop) = rt.runloop.clone() else {
        return;
    };
    let remaining = earliest
        .saturating_duration_since(now())
        .max(Duration::from_millis(1));
    let fire_at = CFAbsoluteTimeGetCurrent() + remaining.as_secs_f64();
    let block = RcBlock::new(|_timer: *mut CFRunLoopTimer| {
        autoreleasepool(|_| {
            let _ = with_runtime(|rt| {
                rt.expire_pending();
                rt.drain_retired();
                reconcile_deadline_timer(rt);
            });
        });
    });
    // SAFETY: One-shot timer (`interval = 0.0`) with valid fire date and block retained by timer.
    let Some(timer) =
        (unsafe { CFRunLoopTimer::with_handler(None, fire_at, 0.0, 0, 0, Some(&block)) })
    else {
        return;
    };
    // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
    unsafe {
        runloop.add_timer(Some(&timer), kCFRunLoopCommonModes);
    }
    rt.deadline_timer = Some(timer);
}

unsafe extern "C-unwind" fn source_perform(info: *mut c_void) {
    if info.is_null() {
        return;
    }
    // SAFETY: `info` points to `Arc<Mutex<VecDeque<Signal>>>` kept alive until after source removal.
    let queue = unsafe { &*(info.cast::<Mutex<VecDeque<Signal>>>()) };
    let pending = {
        let mut guard = queue.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *guard)
    };
    for signal in pending {
        autoreleasepool(|_| handle_signal(signal));
    }
    let _ = with_runtime(|rt| {
        rt.expire_pending();
        rt.drain_retired();
        reconcile_deadline_timer(rt);
    });
}

fn spawn_worker() -> Option<WorkerHandle> {
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Option<WorkerHandle>>(1);
    std::thread::Builder::new()
        .name("gary-bluetooth".to_owned())
        .spawn(move || {
            let Some(runloop) = CFRunLoop::current() else {
                drop(ready_tx.send(None));
                return;
            };
            let queue = Arc::new(Mutex::new(VecDeque::new()));
            let mut src_ctx = CFRunLoopSourceContext {
                version: 0,
                info: Arc::as_ptr(&queue).cast_mut().cast::<c_void>(),
                retain: None,
                release: None,
                copyDescription: None,
                equal: None,
                hash: None,
                schedule: None,
                cancel: None,
                perform: Some(source_perform),
            };
            // SAFETY: `queue` outlives `source`, which is removed and invalidated before `queue` drops.
            let Some(source) = (unsafe { CFRunLoopSource::new(None, 0, &mut src_ctx) }) else {
                drop(ready_tx.send(None));
                return;
            };
            // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
            unsafe { runloop.add_source(Some(&source), kCFRunLoopCommonModes) };
            install_runtime(Runtime::new(runloop.clone()));
            autoreleasepool(|_| {
                let _ = with_runtime(|rt| {
                    ensure_bt_observers(rt);
                    refresh_snapshot(rt);
                });
            });
            drop(ready_tx.send(Some(WorkerHandle {
                queue: Arc::clone(&queue),
                runloop: runloop.clone(),
                source: source.clone(),
            })));
            CFRunLoop::run();
            let _ = with_runtime(|rt| {
                disarm_deadline_timer(rt);
                detach_observers(rt);
            });
            // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
            unsafe { runloop.remove_source(Some(&source), kCFRunLoopCommonModes) };
            source.invalidate();
            drop(source);
            autoreleasepool(|_| take_runtime());
        })
        .ok()?;
    ready_rx.recv().ok().flatten()
}
