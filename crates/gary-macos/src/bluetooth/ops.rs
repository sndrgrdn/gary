#![allow(unsafe_code)]

//! Asynchronous `IOBluetooth` connection, pairing, inquiry discovery, permission access, and
//! push-notification observer wiring executed on the dedicated `gary-bluetooth` worker thread.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_core_foundation::{CFRetained, CFRunLoop, CFRunLoopTimer};
use objc2_foundation::NSString;

use crate::spi::has_bluetooth_usage_description;

use super::lifecycle::{PendingEffect, PendingEvent, PendingPhase, advance_phase};
use super::observers::{ensure_bt_observers, on_bt_device_connected, on_bt_device_disconnected};
use super::worker::{reconcile_deadline_timer, request, send_signal};
use super::{
    DiscoveryHolders, bt_frameworks, controller_power_state, current_permission,
    publish_snapshot_if_changed, record_device, refuse_pairing_message, snapshot_native,
};

const IO_OK: i32 = 0;

pub(super) type Obj = *mut AnyObject;

struct PendingOp {
    label: String,
    device: Option<Retained<AnyObject>>,
    pair: Option<Retained<AnyObject>>,
    delegate: Retained<AnyObject>,
    reply: Option<SyncSender<Result<String, String>>>,
    timeout_msg: String,
    deadline: Instant,
    phase: PendingPhase,
}

struct AsyncOp {
    label: String,
    device: Option<Retained<AnyObject>>,
    pair: Option<Retained<AnyObject>>,
    timeout: Duration,
    timeout_msg: String,
    start_err: &'static str,
}

struct DiscoveryRuntime {
    holders: DiscoveryHolders,
    inquiry: Option<Retained<AnyObject>>,
    delegate: Option<Retained<AnyObject>>,
}

pub(super) struct Runtime {
    discovery: DiscoveryRuntime,
    pending: BTreeMap<u64, PendingOp>,
    access: Option<(Retained<AnyObject>, Retained<AnyObject>)>,
    pub(super) observer_delegate: Option<Retained<AnyObject>>,
    pub(super) connect_note: Option<Retained<AnyObject>>,
    pub(super) disconnect_notes: BTreeMap<String, Retained<AnyObject>>,
    pub(super) power_observers_registered: bool,
    pub(super) runloop: Option<CFRetained<CFRunLoop>>,
    pub(super) deadline_timer: Option<CFRetained<CFRunLoopTimer>>,
    retired: Vec<Retained<AnyObject>>,
}

thread_local! {
    static RUNTIME: RefCell<Option<Runtime>> = const { RefCell::new(None) };
}

pub(super) fn install_runtime(rt: Runtime) {
    RUNTIME.with(|cell| {
        *cell.borrow_mut() = Some(rt);
    });
}

pub(super) fn take_runtime() {
    RUNTIME.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

pub(super) fn with_runtime<R>(f: impl FnOnce(&mut Runtime) -> R) -> Option<R> {
    RUNTIME.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

pub(super) enum Command {
    Connect {
        address: String,
        reply: SyncSender<Result<String, String>>,
    },
    Disconnect {
        address: String,
        reply: SyncSender<Result<String, String>>,
    },
    Pair {
        address: String,
        reply: SyncSender<Result<String, String>>,
    },
    Discover {
        holder: String,
        on: bool,
        reply: SyncSender<Result<(), String>>,
    },
    RequestAccess {
        reply: SyncSender<Result<String, String>>,
    },
    SetPower {
        enabled: bool,
        reply: SyncSender<bool>,
    },
}

pub(super) enum Signal {
    Command(Command),
    CoreBluetoothStateChanged,
    RefreshSnapshot,
}

static NEXT_OP_ID: AtomicU64 = AtomicU64::new(1);

#[expect(
    clippy::disallowed_methods,
    reason = "Bluetooth worker enforces bounded async operation deadlines"
)]
pub(super) fn now() -> Instant {
    Instant::now()
}

impl Runtime {
    pub(super) fn new(runloop: CFRetained<CFRunLoop>) -> Self {
        Self {
            discovery: DiscoveryRuntime {
                holders: DiscoveryHolders::new(),
                inquiry: None,
                delegate: None,
            },
            pending: BTreeMap::new(),
            access: None,
            observer_delegate: None,
            connect_note: None,
            disconnect_notes: BTreeMap::new(),
            power_observers_registered: false,
            runloop: Some(runloop),
            deadline_timer: None,
            retired: Vec::new(),
        }
    }

    fn retire(&mut self, object: Retained<AnyObject>) {
        self.retired.push(object);
    }

    pub(super) fn drain_retired(&mut self) {
        self.retired.clear();
    }

    fn retire_op(&mut self, op: PendingOp) {
        self.retire(op.delegate);
        if let Some(device) = op.device {
            self.retire(device);
        }
        if let Some(pair) = op.pair {
            self.retire(pair);
        }
    }

    pub(super) fn earliest_active_deadline(&self) -> Option<Instant> {
        self.pending
            .values()
            .filter(|op| op.phase == PendingPhase::Active)
            .map(|op| op.deadline)
            .min()
    }

    pub(super) fn expire_pending(&mut self) {
        let now = now();
        let expired: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, op)| op.phase == PendingPhase::Active && now >= op.deadline)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            let Some(op) = self.pending.get_mut(&id) else {
                continue;
            };
            let (phase, effect) = advance_phase(op.phase, PendingEvent::DeadlineExpired);
            op.phase = phase;
            if effect != PendingEffect::CancelAndReplyTimeout {
                continue;
            }
            if let Some(ref device) = op.device {
                // SAFETY: `device` is the live IOBluetoothDevice for this timed-out connection.
                let _: i32 = unsafe { msg_send![&**device, closeConnection] };
            }
            if let Some(ref pair) = op.pair {
                detach_pair(pair, true, false);
            }
            if let Some(reply) = op.reply.take() {
                drop(reply.send(Err(op.timeout_msg.clone())));
            }
        }
    }
}

pub(super) fn refresh_snapshot(rt: &mut Runtime) {
    let snap = snapshot_native(&mut rt.discovery.holders, rt.discovery.inquiry.as_deref());
    publish_snapshot_if_changed(snap);
}

pub(super) fn handle_signal(signal: Signal) {
    match signal {
        Signal::Command(command) => {
            let _ = with_runtime(|rt| handle_command(rt, command));
        }
        Signal::CoreBluetoothStateChanged => {
            let _ = with_runtime(|rt| {
                ensure_bt_observers(rt);
                resume_inquiry_if_needed(rt);
                refresh_snapshot(rt);
            });
        }
        Signal::RefreshSnapshot => {
            let _ = with_runtime(|rt| {
                ensure_bt_observers(rt);
                refresh_snapshot(rt);
            });
        }
    }
}

fn handle_command(rt: &mut Runtime, command: Command) {
    match command {
        Command::Connect { address, reply } => {
            if current_permission() != "allowed" {
                drop(reply.send(Err("bluetooth permission required".to_owned())));
                return;
            }
            let (dev, label, connected) = match require_paired_device(&address) {
                Ok(v) => v,
                Err(err) => {
                    drop(reply.send(Err(err)));
                    return;
                }
            };
            if connected {
                drop(reply.send(Ok("connected".to_owned())));
                return;
            }
            run_async_op(
                rt,
                AsyncOp {
                    label,
                    device: Some(dev.clone()),
                    pair: None,
                    timeout: Duration::from_secs(20),
                    timeout_msg: format!("connecting {address} took longer than 20 s"),
                    start_err: "cannot connect",
                },
                reply,
                |del| {
                    // SAFETY: Exact `openConnection:withPageTimeout:authenticationRequired:` ABI.
                    unsafe {
                        msg_send![&*dev, openConnection: del, withPageTimeout: 0x2000u16, authenticationRequired: Bool::NO]
                    }
                },
            );
            reconcile_deadline_timer(rt);
        }
        Command::Disconnect { address, reply } => {
            let result = if current_permission() != "allowed" {
                Err("bluetooth permission required".to_owned())
            } else {
                disconnect_native(&address)
            };
            drop(reply.send(result));
            refresh_snapshot(rt);
        }
        Command::Pair { address, reply } => {
            if current_permission() != "allowed" {
                drop(reply.send(Err("bluetooth permission required".to_owned())));
                return;
            }
            let (pair, label) = match prepare_pair(&address) {
                Ok(v) => v,
                Err(err) => {
                    drop(reply.send(Err(err)));
                    return;
                }
            };
            run_async_op(
                rt,
                AsyncOp {
                    label,
                    device: None,
                    pair: Some(pair.clone()),
                    timeout: Duration::from_secs(30),
                    timeout_msg: format!("pairing {address} timed out"),
                    start_err: "cannot pair",
                },
                reply,
                |del| {
                    // SAFETY: Assigns delegate and starts pairing while `PendingOp` retains both.
                    unsafe {
                        let _: () = msg_send![&*pair, setDelegate: del];
                        msg_send![&*pair, start]
                    }
                },
            );
            reconcile_deadline_timer(rt);
        }
        Command::Discover { holder, on, reply } => {
            match rt.discovery.holders.set_holder(&holder, on) {
                Some(true) => resume_inquiry_if_needed(rt),
                Some(false) => stop_inquiry(rt),
                None if !on && rt.discovery.holders.holders.is_empty() => stop_inquiry(rt),
                None => {}
            }
            drop(reply.send(Ok(())));
            refresh_snapshot(rt);
        }
        Command::RequestAccess { reply } => {
            drop(reply.send(request_access_native(rt)));
            ensure_bt_observers(rt);
            refresh_snapshot(rt);
        }
        Command::SetPower { enabled, reply } => {
            let ok = current_permission() == "allowed" && crate::spi::set_bluetooth_power(enabled);
            let _sent = reply.send(ok).is_ok();
            refresh_snapshot(rt);
        }
    }
}

fn prepare_pair(address: &str) -> Result<(Retained<AnyObject>, String), String> {
    let dev =
        lookup_bt_device(address).ok_or_else(|| format!("{address} is not a Bluetooth address"))?;
    let label = device_label(&dev, address);
    let cls = AnyClass::get(c"IOBluetoothDevicePair")
        .ok_or_else(|| "IOBluetoothDevicePair unavailable".to_owned())?;
    // SAFETY: `+[IOBluetoothDevicePair pairWithDevice:]` returns an autoreleased pairer or nil.
    let pair: Option<Retained<AnyObject>> = unsafe { msg_send![cls, pairWithDevice: &*dev] };
    Ok((pair.ok_or_else(|| format!("cannot pair {label}"))?, label))
}

fn disconnect_native(address: &str) -> Result<String, String> {
    let (dev, label, _) = require_paired_device(address)?;
    // SAFETY: `-[IOBluetoothDevice closeConnection]` returns `IOReturn`.
    let status: i32 = unsafe { msg_send![&*dev, closeConnection] };
    if status == IO_OK {
        Ok("disconnected".to_owned())
    } else {
        Err(format!("cannot disconnect {label} ({status})"))
    }
}

fn request_access_native(rt: &mut Runtime) -> Result<String, String> {
    if !has_bluetooth_usage_description() {
        return Err("NSBluetoothAlwaysUsageDescription missing from Info.plist".to_owned());
    }
    let perm = current_permission();
    if perm != "notDetermined" {
        return Ok(perm.to_owned());
    }
    if !bt_frameworks().cb {
        return Err("CoreBluetooth framework unavailable".to_owned());
    }
    if rt.access.is_none() {
        let cls = AnyClass::get(c"CBCentralManager")
            .ok_or_else(|| "CBCentralManager unavailable".to_owned())?;
        let del = alloc_delegate(0).ok_or_else(|| "Bluetooth delegate unavailable".to_owned())?;
        // SAFETY: `[[CBCentralManager alloc] initWithDelegate:del queue:nil]` dispatches on main queue.
        let mgr: Option<Retained<AnyObject>> = unsafe {
            let alloc: Obj = msg_send![cls, alloc];
            if alloc.is_null() {
                None
            } else {
                Retained::from_raw(msg_send![
                    alloc,
                    initWithDelegate: &*del,
                    queue: std::ptr::null::<AnyObject>()
                ])
            }
        };
        let mgr = mgr.ok_or_else(|| "failed to initialize CBCentralManager".to_owned())?;
        rt.access = Some((mgr, del));
    }
    Ok(current_permission().to_owned())
}

fn device_label(device: &AnyObject, fallback: &str) -> String {
    // SAFETY: `name` and `addressString` return `NSString *` or nil on `IOBluetoothDevice`.
    let (name, addr): (Option<Retained<NSString>>, Option<Retained<NSString>>) =
        unsafe { (msg_send![device, name], msg_send![device, addressString]) };
    name.map(|s| s.to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| addr.map(|s| s.to_string()).filter(|s| !s.is_empty()))
        .unwrap_or_else(|| fallback.to_owned())
}

fn lookup_bt_device(address: &str) -> Option<Retained<AnyObject>> {
    let cls = bt_frameworks()
        .iobt
        .then(|| AnyClass::get(c"IOBluetoothDevice"))
        .flatten()?;
    let addr_ns = NSString::from_str(address);
    // SAFETY: `+[IOBluetoothDevice deviceWithAddressString:]` returns a device or nil.
    unsafe { msg_send![cls, deviceWithAddressString: &*addr_ns] }
}

fn require_paired_device(address: &str) -> Result<(Retained<AnyObject>, String, bool), String> {
    let dev =
        lookup_bt_device(address).ok_or_else(|| format!("{address} is not a paired device"))?;
    // SAFETY: Standard read-only `IOBluetoothDevice` status getters.
    let (paired, connected): (Bool, Bool) =
        unsafe { (msg_send![&*dev, isPaired], msg_send![&*dev, isConnected]) };
    if !paired.as_bool() {
        return Err(format!("{address} is not a paired device"));
    }
    let label = device_label(&dev, address);
    Ok((dev, label, connected.as_bool()))
}

pub(super) fn alloc_delegate(op_id: u64) -> Option<Retained<AnyObject>> {
    let cls = bt_delegate_class()?;
    // SAFETY: Standard `[[GaryBluetoothDelegate alloc] init]`.
    let obj: Option<Retained<AnyObject>> = unsafe { msg_send![cls, new] };
    let obj = obj?;
    let ivar = cls.instance_variable(c"_op_id")?;
    // SAFETY: `_op_id` has type `u64` and `obj` is uniquely owned prior to handoff.
    unsafe { ivar.load_ptr::<u64>(&obj).write(op_id) };
    Some(obj)
}

fn detach_pair(pair: &AnyObject, stop: bool, reject_confirm: bool) {
    // SAFETY: Valid `IOBluetoothDevicePair` handle retained by caller until after this returns.
    unsafe {
        if reject_confirm {
            let _: () = msg_send![pair, replyUserConfirmation: Bool::NO];
        }
        if stop {
            let _: () = msg_send![pair, stop];
        }
        let _: () = msg_send![pair, setDelegate: std::ptr::null::<AnyObject>()];
    }
}

fn resume_inquiry_if_needed(rt: &mut Runtime) {
    if current_permission() != "allowed" || controller_power_state() != Some(true) {
        return;
    }
    if rt.discovery.holders.holders.is_empty() {
        return;
    }
    let inquiry = if let Some(ref existing) = rt.discovery.inquiry {
        existing.clone()
    } else {
        let Some(cls) = bt_frameworks()
            .iobt
            .then(|| AnyClass::get(c"IOBluetoothDeviceInquiry"))
            .flatten()
        else {
            return;
        };
        let Some(del) = alloc_delegate(0) else {
            return;
        };
        // SAFETY: Creates `IOBluetoothDeviceInquiry` bound to `del` and enables name updates.
        let inq: Option<Retained<AnyObject>> = unsafe {
            let i: Option<Retained<AnyObject>> = msg_send![cls, inquiryWithDelegate: &*del];
            if let Some(ref obj) = i {
                let _: () = msg_send![&**obj, setUpdateNewDeviceNames: Bool::YES];
            }
            i
        };
        let Some(inq) = inq else {
            return;
        };
        rt.discovery.delegate = Some(del);
        rt.discovery.inquiry = Some(inq.clone());
        inq
    };
    // SAFETY: Starts asynchronous `IOBluetoothDeviceInquiry` on the worker thread run loop.
    unsafe {
        let _: i32 = msg_send![&*inquiry, start];
    }
}

fn stop_inquiry(rt: &mut Runtime) {
    if let Some(inq) = rt.discovery.inquiry.take() {
        // SAFETY: Detaches the delegate, stops, and clears the worker-owned inquiry.
        unsafe {
            let _: () = msg_send![&*inq, setDelegate: std::ptr::null::<AnyObject>()];
            let _: i32 = msg_send![&*inq, stop];
            let _: () = msg_send![&*inq, clearFoundDevices];
        }
        rt.retire(inq);
    }
    if let Some(del) = rt.discovery.delegate.take() {
        rt.retire(del);
    }
}

fn run_async_op(
    runtime: &mut Runtime,
    op: AsyncOp,
    reply: SyncSender<Result<String, String>>,
    invoke: impl FnOnce(&AnyObject) -> i32,
) {
    let AsyncOp {
        label,
        device,
        pair,
        timeout,
        timeout_msg,
        start_err,
    } = op;
    let op_id = NEXT_OP_ID.fetch_add(1, Ordering::Relaxed);
    let Some(delegate) = alloc_delegate(op_id) else {
        drop(reply.send(Err("Bluetooth delegate unavailable".to_owned())));
        return;
    };
    let op = PendingOp {
        label: label.clone(),
        device,
        pair,
        delegate: delegate.clone(),
        reply: Some(reply),
        timeout_msg,
        deadline: now() + timeout,
        phase: PendingPhase::Active,
    };
    runtime.pending.insert(op_id, op);
    let status = invoke(&delegate);
    if status != IO_OK
        && let Some(mut op) = runtime.pending.remove(&op_id)
    {
        if let Some(ref pair) = op.pair {
            detach_pair(pair, false, false);
        }
        if let Some(reply) = op.reply.take() {
            drop(reply.send(Err(format!("{start_err} {label} ({status})"))));
        }
        runtime.retire_op(op);
    }
}

fn complete_op(
    obj: &AnyObject,
    stop_pair: bool,
    reject_confirm: bool,
    outcome: impl FnOnce(&str) -> Result<String, String>,
) {
    let Some(ivar) = bt_delegate_class().and_then(|c| c.instance_variable(c"_op_id")) else {
        return;
    };
    // SAFETY: `_op_id` was registered with type `u64` and initialized before callbacks fire.
    let op_id = unsafe { *ivar.load::<u64>(obj) };
    let _ = with_runtime(|rt| {
        let Some(mut op) = rt.pending.remove(&op_id) else {
            return;
        };
        let (phase, effect) = advance_phase(op.phase, PendingEvent::CallbackArrived);
        op.phase = phase;
        match effect {
            PendingEffect::CompleteReply => {
                if let Some(ref pair) = op.pair {
                    detach_pair(pair, stop_pair, reject_confirm);
                }
                if let Some(reply) = op.reply.take() {
                    drop(reply.send(outcome(&op.label)));
                }
            }
            PendingEffect::ReleaseLateDelegate => {}
            PendingEffect::None | PendingEffect::CancelAndReplyTimeout => {}
        }
        rt.retire_op(op);
        reconcile_deadline_timer(rt);
        refresh_snapshot(rt);
    });
}

unsafe extern "C-unwind" fn on_conn_done(this: &AnyObject, _: Sel, _: Obj, st: i32) {
    complete_op(this, false, false, |l| {
        if st == IO_OK {
            Ok("connected".to_owned())
        } else {
            Err(format!("cannot connect {l} ({st})"))
        }
    });
}
unsafe extern "C-unwind" fn on_pair_done(this: &AnyObject, _: Sel, _: Obj, err: i32) {
    complete_op(this, false, false, |l| {
        if err == IO_OK {
            Ok("paired".to_owned())
        } else {
            Err(format!("cannot pair {l} ({err})"))
        }
    });
}
unsafe extern "C-unwind" fn on_pair_pin(this: &AnyObject, _: Sel, _: Obj) {
    complete_op(this, true, false, |l| {
        Err(refuse_pairing_message(l, "a PIN"))
    });
}
unsafe extern "C-unwind" fn on_pair_confirm(this: &AnyObject, _: Sel, _: Obj, _: u32) {
    complete_op(this, true, true, |l| {
        Err(refuse_pairing_message(l, "a code to confirm"))
    });
}
unsafe extern "C-unwind" fn on_pair_passkey(this: &AnyObject, _: Sel, _: Obj, _: u32) {
    complete_op(this, true, false, |l| {
        Err(refuse_pairing_message(l, "a passkey to type"))
    });
}
unsafe extern "C-unwind" fn on_inq_found(_: &AnyObject, _: Sel, _: Obj, dev: Obj) {
    if dev.is_null() {
        return;
    }
    // SAFETY: `dev` is a live `IOBluetoothDevice *` for the duration of this callback.
    let device = unsafe { &*dev };
    let _ = with_runtime(|rt| {
        record_device(&mut rt.discovery.holders, device);
        refresh_snapshot(rt);
    });
}
unsafe extern "C-unwind" fn on_inq_named(_: &AnyObject, _: Sel, _: Obj, dev: Obj, _: u32) {
    if dev.is_null() {
        return;
    }
    // SAFETY: `dev` is a live `IOBluetoothDevice *` for the duration of this callback.
    let device = unsafe { &*dev };
    let _ = with_runtime(|rt| {
        record_device(&mut rt.discovery.holders, device);
        refresh_snapshot(rt);
    });
}
unsafe extern "C-unwind" fn on_inq_done(_: &AnyObject, _: Sel, _: Obj, err: i32, aborted: Bool) {
    if err == IO_OK && !aborted.as_bool() {
        let _ = with_runtime(resume_inquiry_if_needed);
    }
}
unsafe extern "C-unwind" fn on_cb_state(_: &AnyObject, _: Sel, _: Obj) {
    send_signal(Signal::CoreBluetoothStateChanged);
}

fn bt_delegate_class() -> Option<&'static AnyClass> {
    static CLS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    *CLS.get_or_init(|| {
        if let Some(existing) = AnyClass::get(c"GaryBluetoothDelegate") {
            return Some(existing);
        }
        let mut b = ClassBuilder::new(c"GaryBluetoothDelegate", NSObject::class())?;
        b.add_ivar::<u64>(c"_op_id");
        macro_rules! m {
            (3, $s:expr, $f:ident) => {
                b.add_method($s, $f as unsafe extern "C-unwind" fn(_, _, _));
            };
            (4, $s:expr, $f:ident) => {
                b.add_method($s, $f as unsafe extern "C-unwind" fn(_, _, _, _));
            };
            (5, $s:expr, $f:ident) => {
                b.add_method($s, $f as unsafe extern "C-unwind" fn(_, _, _, _, _));
            };
        }
        // SAFETY: Every selector and C ABI signature matches IOBluetooth/CoreBluetooth protocols.
        unsafe {
            m!(4, sel!(connectionComplete:status:), on_conn_done);
            m!(4, sel!(devicePairingFinished:error:), on_pair_done);
            m!(3, sel!(devicePairingPINCodeRequest:), on_pair_pin);
            m!(
                4,
                sel!(devicePairingUserConfirmationRequest:numericValue:),
                on_pair_confirm
            );
            m!(
                4,
                sel!(devicePairingUserPasskeyNotification:passkey:),
                on_pair_passkey
            );
            m!(4, sel!(deviceInquiryDeviceFound:device:), on_inq_found);
            m!(
                5,
                sel!(deviceInquiryDeviceNameUpdated:device:devicesRemaining:),
                on_inq_named
            );
            m!(5, sel!(deviceInquiryComplete:error:aborted:), on_inq_done);
            m!(3, sel!(centralManagerDidUpdateState:), on_cb_state);
            m!(4, sel!(btDeviceConnected:device:), on_bt_device_connected);
            m!(
                4,
                sel!(btDeviceDisconnected:device:),
                on_bt_device_disconnected
            );
        }
        Some(b.register())
    })
}

/// Opens an asynchronous ACL connection to a paired Bluetooth device (20s timeout).
pub fn bluetooth_connect(address: &str) -> Result<String, String> {
    request(|reply| Command::Connect {
        address: address.to_owned(),
        reply,
    })
    .unwrap_or_else(|| Err("Bluetooth worker unavailable".to_owned()))
}

/// Closes the active Bluetooth connection to a paired device.
pub fn bluetooth_disconnect(address: &str) -> Result<String, String> {
    request(|reply| Command::Disconnect {
        address: address.to_owned(),
        reply,
    })
    .unwrap_or_else(|| Err("Bluetooth worker unavailable".to_owned()))
}

/// Pairs with a nearby Bluetooth device using `IOBluetoothDevicePair`, refusing PIN, passkey, or
/// numeric confirmation prompts that Gary cannot display.
pub fn bluetooth_pair(address: &str) -> Result<String, String> {
    request(|reply| Command::Pair {
        address: address.to_owned(),
        reply,
    })
    .unwrap_or_else(|| Err("Bluetooth worker unavailable".to_owned()))
}

/// Reference-counted nearby device discovery toggled per plugin `holder`.
pub fn bluetooth_discover(holder: &str, on: bool) -> Result<(), String> {
    request(|reply| Command::Discover {
        holder: holder.to_owned(),
        on,
        reply,
    })
    .unwrap_or_else(|| Err("Bluetooth worker unavailable".to_owned()))
}

/// Releases a discovery hold for `holder`, stopping inquiry when the last holder exits.
pub fn stop_discovery(holder: &str) {
    drop(bluetooth_discover(holder, false));
}

/// Prompts macOS for Bluetooth access via `CBCentralManager` and returns the authorization status.
pub fn bluetooth_request_access() -> Result<String, String> {
    request(|reply| Command::RequestAccess { reply })
        .unwrap_or_else(|| Err("Bluetooth worker unavailable".to_owned()))
}
