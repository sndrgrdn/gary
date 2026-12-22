#![allow(unsafe_code)]

//! Background `gary-wifi` `CFRunLoop` worker owning `CLLocationManagerDelegate`,
//! `CWEventDelegate` subscriptions (`0 Hz` idle), and the panel-open-only `2s` RSSI timer.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_core_foundation::{
    CFAbsoluteTimeGetCurrent, CFRetained, CFRunLoop, CFRunLoopSource, CFRunLoopSourceContext,
    CFRunLoopTimer, kCFRunLoopCommonModes,
};

use super::{
    cl_location_manager_class, cw_wifi_client_class, publish_snapshot_if_changed,
    read_snapshot_native,
};

const CW_EVENT_POWER_DID_CHANGE: isize = 1;
const CW_EVENT_SSID_DID_CHANGE: isize = 2;
const CW_EVENT_BSSID_DID_CHANGE: isize = 3;
const CW_EVENT_LINK_DID_CHANGE: isize = 5;
const CW_EVENT_MODE_DID_CHANGE: isize = 7;
const PANEL_REFRESH_INTERVAL_SECS: f64 = 2.0;

const MONITORED_EVENTS: [isize; 5] = [
    CW_EVENT_POWER_DID_CHANGE,
    CW_EVENT_SSID_DID_CHANGE,
    CW_EVENT_BSSID_DID_CHANGE,
    CW_EVENT_LINK_DID_CHANGE,
    CW_EVENT_MODE_DID_CHANGE,
];

type Obj = *mut AnyObject;

enum WifiCmd {
    RequestLocationInUse(mpsc::SyncSender<Result<(), String>>),
    Refresh,
    PanelOpen(bool),
}

struct WifiWorker {
    queue: Arc<Mutex<VecDeque<WifiCmd>>>,
    runloop: CFRetained<CFRunLoop>,
    source: CFRetained<CFRunLoopSource>,
}

// SAFETY: `CFRetain`/`CFRelease`, `CFRunLoopSourceSignal`, and `CFRunLoopWakeUp` are thread-safe
// on retained CoreFoundation handles; `queue` is synchronized with a `Mutex`.
unsafe impl Send for WifiWorker {}
// SAFETY: Callers only lock `queue` and call thread-safe signal/wake-up methods.
unsafe impl Sync for WifiWorker {}

struct CallbackCtx {
    queue: Arc<Mutex<VecDeque<WifiCmd>>>,
    manager: Option<Retained<AnyObject>>,
    runloop: CFRetained<CFRunLoop>,
    panel_timer: RefCell<Option<CFRetained<CFRunLoopTimer>>>,
}

static WIFI_WORKER: OnceLock<Option<WifiWorker>> = OnceLock::new();
static CACHED_LOCATION_RAW: AtomicI32 = AtomicI32::new(0);

pub(super) fn cached_location_status_raw() -> i32 {
    CACHED_LOCATION_RAW.load(Ordering::Acquire)
}

pub(super) fn ensure_started() {
    let _ = WIFI_WORKER.get_or_init(spawn_wifi_worker);
}

fn send_cmd(cmd: WifiCmd) {
    let Some(worker) = WIFI_WORKER.get_or_init(spawn_wifi_worker).as_ref() else {
        return;
    };
    {
        let mut guard = worker.queue.lock().unwrap_or_else(PoisonError::into_inner);
        guard.push_back(cmd);
    }
    worker.source.signal();
    worker.runloop.wake_up();
}

pub(super) fn request_refresh() {
    if let Some(Some(worker)) = WIFI_WORKER.get() {
        {
            let mut guard = worker.queue.lock().unwrap_or_else(PoisonError::into_inner);
            guard.push_back(WifiCmd::Refresh);
        }
        worker.source.signal();
        worker.runloop.wake_up();
    }
}

pub(super) fn set_panel_open(open: bool) {
    if WIFI_WORKER.get().is_some() || open {
        send_cmd(WifiCmd::PanelOpen(open));
    }
}

pub(super) fn request_location_in_use() -> Result<(), String> {
    let worker = WIFI_WORKER
        .get_or_init(spawn_wifi_worker)
        .as_ref()
        .ok_or_else(|| "failed to start Wi-Fi worker".to_owned())?;
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    {
        let mut guard = worker.queue.lock().unwrap_or_else(PoisonError::into_inner);
        guard.push_back(WifiCmd::RequestLocationInUse(reply_tx));
    }
    worker.source.signal();
    worker.runloop.wake_up();
    reply_rx
        .recv()
        .map_err(|_| "Wi-Fi worker stopped".to_owned())?
}

fn refresh_snapshot() {
    publish_snapshot_if_changed(read_snapshot_native());
}

fn update_cached_location(manager: &AnyObject) {
    // SAFETY: `manager` is a live `CLLocationManager`; `-authorizationStatus` returns `i32`.
    let status: i32 = unsafe { msg_send![manager, authorizationStatus] };
    let prev = CACHED_LOCATION_RAW.swap(status, Ordering::AcqRel);
    if prev != status {
        request_refresh();
    }
}

unsafe extern "C-unwind" fn on_location_auth_changed(_: &AnyObject, _: Sel, mgr: Obj) {
    if mgr.is_null() {
        return;
    }
    // SAFETY: `mgr` is a live `CLLocationManager *` for the duration of this delegate callback.
    let manager = unsafe { &*mgr };
    autoreleasepool(|_| update_cached_location(manager));
}

unsafe extern "C-unwind" fn on_location_auth_changed_legacy(
    _: &AnyObject,
    _: Sel,
    _: Obj,
    status: i32,
) {
    let prev = CACHED_LOCATION_RAW.swap(status, Ordering::AcqRel);
    if prev != status {
        request_refresh();
    }
}

unsafe extern "C-unwind" fn on_wifi_event(_: &AnyObject, _: Sel, _: Obj) {
    request_refresh();
}

unsafe extern "C-unwind" fn on_wifi_interrupted(_: &AnyObject, _: Sel) {
    request_refresh();
}

fn location_delegate_class() -> Option<&'static AnyClass> {
    static CLS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    *CLS.get_or_init(|| {
        if let Some(existing) = AnyClass::get(c"GaryLocationDelegate") {
            return Some(existing);
        }
        let mut b = ClassBuilder::new(c"GaryLocationDelegate", NSObject::class())?;
        // SAFETY: Selectors and C ABI signatures match `CLLocationManagerDelegate`.
        unsafe {
            b.add_method(
                sel!(locationManagerDidChangeAuthorization:),
                on_location_auth_changed as unsafe extern "C-unwind" fn(_, _, _),
            );
            b.add_method(
                sel!(locationManager:didChangeAuthorizationStatus:),
                on_location_auth_changed_legacy as unsafe extern "C-unwind" fn(_, _, _, _),
            );
        }
        Some(b.register())
    })
}

fn wifi_delegate_class() -> Option<&'static AnyClass> {
    static CLS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    *CLS.get_or_init(|| {
        if let Some(existing) = AnyClass::get(c"GaryWifiEventDelegate") {
            return Some(existing);
        }
        let mut b = ClassBuilder::new(c"GaryWifiEventDelegate", NSObject::class())?;
        // SAFETY: Selectors and C ABI signatures match `CWEventDelegate`.
        unsafe {
            b.add_method(
                sel!(clientConnectionInterrupted),
                on_wifi_interrupted as unsafe extern "C-unwind" fn(_, _),
            );
            for s in [
                sel!(powerStateDidChangeForWiFiInterfaceWithName:),
                sel!(ssidDidChangeForWiFiInterfaceWithName:),
                sel!(bssidDidChangeForWiFiInterfaceWithName:),
                sel!(linkDidChangeForWiFiInterfaceWithName:),
                sel!(modeDidChangeForWiFiInterfaceWithName:),
            ] {
                b.add_method(s, on_wifi_event as unsafe extern "C-unwind" fn(_, _, _));
            }
        }
        Some(b.register())
    })
}

fn setup_location_manager() -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    let cls = cl_location_manager_class()?;
    let del_cls = location_delegate_class()?;
    // SAFETY: Standard `+new` allocation of `CLLocationManager` and delegate on this thread.
    let (manager, delegate): (Option<Retained<AnyObject>>, Option<Retained<AnyObject>>) =
        unsafe { (msg_send![cls, new], msg_send![del_cls, new]) };
    let (manager, delegate) = (manager?, delegate?);
    // SAFETY: Assigns delegate before reading initial authorization status (does not prompt).
    unsafe {
        let _: () = msg_send![&*manager, setDelegate: &*delegate];
        let status: i32 = msg_send![&*manager, authorizationStatus];
        CACHED_LOCATION_RAW.store(status, Ordering::Release);
    }
    Some((manager, delegate))
}

fn setup_wifi_event_client() -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    let cls = cw_wifi_client_class()?;
    let del_cls = wifi_delegate_class()?;
    // SAFETY: `+[CWWiFiClient sharedWiFiClient]` returns the singleton client.
    let client: Option<Retained<AnyObject>> = unsafe { msg_send![cls, sharedWiFiClient] };
    // SAFETY: Standard `+new` allocation of `GaryWifiEventDelegate`.
    let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![del_cls, new] };
    let (client, delegate) = (client?, delegate?);
    // SAFETY: Assigns `CWEventDelegate` and subscribes to state-change events (no LinkQuality).
    unsafe {
        let _: () = msg_send![&*client, setDelegate: &*delegate];
        for event_type in MONITORED_EVENTS {
            let mut err: *mut AnyObject = std::ptr::null_mut();
            let _: Bool = msg_send![
                &*client,
                startMonitoringEventWithType: event_type,
                error: &raw mut err
            ];
        }
    }
    Some((client, delegate))
}

fn disarm_panel_timer(ctx: &CallbackCtx) {
    if let Some(timer) = ctx.panel_timer.borrow_mut().take() {
        // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
        unsafe {
            ctx.runloop
                .remove_timer(Some(&timer), kCFRunLoopCommonModes);
        }
        timer.invalidate();
    }
}

fn arm_panel_timer(ctx: &CallbackCtx) {
    if ctx.panel_timer.borrow().is_some() {
        return;
    }
    let block = RcBlock::new(|_timer: *mut CFRunLoopTimer| {
        if crate::feed_wake::is_panel_open(gary_types::CapabilityName::WiFi) {
            autoreleasepool(|_| refresh_snapshot());
        }
    });
    let fire_at = CFAbsoluteTimeGetCurrent() + PANEL_REFRESH_INTERVAL_SECS;
    // SAFETY: Valid fire date, interval, and block retained by the `CFRunLoopTimer`.
    let Some(timer) = (unsafe {
        CFRunLoopTimer::with_handler(
            None,
            fire_at,
            PANEL_REFRESH_INTERVAL_SECS,
            0,
            0,
            Some(&block),
        )
    }) else {
        return;
    };
    // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
    unsafe {
        ctx.runloop.add_timer(Some(&timer), kCFRunLoopCommonModes);
    }
    *ctx.panel_timer.borrow_mut() = Some(timer);
}

unsafe extern "C-unwind" fn wifi_source_perform(info: *mut c_void) {
    if info.is_null() {
        return;
    }
    // SAFETY: `info` points to `CallbackCtx` kept alive on `gary-wifi` until after source removal.
    let ctx = unsafe { &*(info.cast::<CallbackCtx>()) };
    let pending = {
        let mut guard = ctx.queue.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *guard)
    };
    for cmd in pending {
        match cmd {
            WifiCmd::RequestLocationInUse(reply) => {
                let res = if let Some(ref mgr) = ctx.manager {
                    autoreleasepool(|_| {
                        // SAFETY: `mgr` is a live `CLLocationManager` owned by this thread.
                        let (): () = unsafe { msg_send![&**mgr, requestWhenInUseAuthorization] };
                    });
                    Ok(())
                } else {
                    Err("CoreLocation framework unavailable".to_owned())
                };
                drop(reply.send(res));
            }
            WifiCmd::Refresh => {
                autoreleasepool(|_| refresh_snapshot());
            }
            WifiCmd::PanelOpen(open) => {
                if open {
                    autoreleasepool(|_| refresh_snapshot());
                    arm_panel_timer(ctx);
                } else {
                    disarm_panel_timer(ctx);
                }
            }
        }
    }
}

fn spawn_wifi_worker() -> Option<WifiWorker> {
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Option<WifiWorker>>(1);
    std::thread::Builder::new()
        .name("gary-wifi".to_owned())
        .spawn(move || {
            let loc_handles = autoreleasepool(|_| setup_location_manager());
            let cw_handles = autoreleasepool(|_| setup_wifi_event_client());
            let Some(runloop) = CFRunLoop::current() else {
                autoreleasepool(|_| {
                    drop(cw_handles);
                    drop(loc_handles);
                });
                drop(ready_tx.send(None));
                return;
            };
            let manager = loc_handles.as_ref().map(|(mgr, _)| mgr.clone());
            let queue = Arc::new(Mutex::new(VecDeque::new()));
            let callback_ctx = Box::new(CallbackCtx {
                queue: Arc::clone(&queue),
                manager,
                runloop: runloop.clone(),
                panel_timer: RefCell::new(None),
            });
            let mut src_ctx = CFRunLoopSourceContext {
                version: 0,
                info: (&raw const *callback_ctx).cast_mut().cast::<c_void>(),
                retain: None,
                release: None,
                copyDescription: None,
                equal: None,
                hash: None,
                schedule: None,
                cancel: None,
                perform: Some(wifi_source_perform),
            };
            // SAFETY: `callback_ctx` outlives `source`, which is removed and invalidated on this
            // thread before `callback_ctx` is dropped.
            let Some(source) = (unsafe { CFRunLoopSource::new(None, 0, &mut src_ctx) }) else {
                autoreleasepool(|_| {
                    drop(callback_ctx);
                    drop(cw_handles);
                    drop(loc_handles);
                });
                drop(ready_tx.send(None));
                return;
            };
            // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
            unsafe { runloop.add_source(Some(&source), kCFRunLoopCommonModes) };
            autoreleasepool(|_| refresh_snapshot());
            drop(ready_tx.send(Some(WifiWorker {
                queue,
                runloop: runloop.clone(),
                source: source.clone(),
            })));
            CFRunLoop::run();
            disarm_panel_timer(&callback_ctx);
            // SAFETY: `kCFRunLoopCommonModes` is a valid system constant CFString.
            unsafe { runloop.remove_source(Some(&source), kCFRunLoopCommonModes) };
            source.invalidate();
            drop(source);
            autoreleasepool(|_| {
                drop(callback_ctx);
                drop(cw_handles);
                drop(loc_handles);
            });
        })
        .ok()?;
    ready_rx.recv().ok().flatten()
}
