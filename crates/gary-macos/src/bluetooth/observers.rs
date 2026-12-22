#![allow(unsafe_code)]

//! Native `IOBluetooth` connect/disconnect and controller power notification observers.
//!
//! Observers are registered strictly when Bluetooth authorization is already `"allowed"` so Gary
//! never triggers an unexpected TCC Bluetooth permission prompt.

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::{NSArray, NSString};

use super::ops::{Obj, Runtime, Signal, alloc_delegate, refresh_snapshot, with_runtime};
use super::worker::send_signal;
use super::{bt_frameworks, current_permission, normalize_bt_address};

fn unregister_note(note: &AnyObject) {
    // SAFETY: `note` is a live `IOBluetoothUserNotification *`.
    unsafe {
        let _: () = msg_send![note, unregister];
    }
}

pub(super) fn detach_observers(rt: &mut Runtime) {
    if let Some(note) = rt.connect_note.take() {
        unregister_note(&note);
    }
    let notes = std::mem::take(&mut rt.disconnect_notes);
    for (_, note) in notes {
        unregister_note(&note);
    }
    rt.observer_delegate = None;
}

fn track_disconnect_for_device(rt: &mut Runtime, device: &AnyObject) {
    let Some(ref delegate) = rt.observer_delegate else {
        return;
    };
    // SAFETY: `addressString` returns nullable `NSString *` on a live `IOBluetoothDevice`.
    let raw_addr: Option<Retained<NSString>> = unsafe { msg_send![device, addressString] };
    let Some(addr) = raw_addr.map(|s| normalize_bt_address(&s.to_string())) else {
        return;
    };
    if rt.disconnect_notes.contains_key(&addr) {
        return;
    }
    // SAFETY: `registerForDisconnectNotification:selector:` returns nullable retained notification.
    let note: Option<Retained<AnyObject>> = unsafe {
        msg_send![
            device,
            registerForDisconnectNotification: &**delegate,
            selector: sel!(btDeviceDisconnected:device:)
        ]
    };
    if let Some(note) = note {
        rt.disconnect_notes.insert(addr, note);
    }
}

fn register_power_notifications() {
    let add_to_center = |center: *mut AnyObject, name: &str| {
        if center.is_null() {
            return;
        }
        let ns_name = NSString::from_str(name);
        let block = RcBlock::new(|_note: *mut AnyObject| {
            send_signal(Signal::RefreshSnapshot);
        });
        let nil: *const AnyObject = std::ptr::null();
        // SAFETY: Valid notification center, name, and block copied by Foundation.
        unsafe {
            let _: *mut AnyObject = msg_send![
                center,
                addObserverForName: &*ns_name,
                object: nil,
                queue: nil,
                usingBlock: &*block
            ];
        }
    };
    for name in [
        "IOBluetoothHostControllerPoweredOnNotification",
        "IOBluetoothHostControllerPoweredOffNotification",
    ] {
        if let Some(cls) = AnyClass::get(c"NSNotificationCenter") {
            // SAFETY: Standard `+[NSNotificationCenter defaultCenter]`.
            let center: *mut AnyObject = unsafe { msg_send![cls, defaultCenter] };
            add_to_center(center, name);
        }
        if let Some(cls) = AnyClass::get(c"NSDistributedNotificationCenter") {
            // SAFETY: Standard `+[NSDistributedNotificationCenter defaultCenter]`.
            let center: *mut AnyObject = unsafe { msg_send![cls, defaultCenter] };
            add_to_center(center, name);
        }
    }
}

/// Registers Bluetooth connect, disconnect, and power-change observers ONLY after permission is
/// already `"allowed"` so Gary never triggers an unexpected TCC Bluetooth permission prompt.
pub(super) fn ensure_bt_observers(rt: &mut Runtime) {
    if current_permission() != "allowed" || !bt_frameworks().iobt {
        return;
    }
    if !rt.power_observers_registered {
        rt.power_observers_registered = true;
        register_power_notifications();
    }
    if rt.observer_delegate.is_none() {
        rt.observer_delegate = alloc_delegate(0);
    }
    let Some(cls) = AnyClass::get(c"IOBluetoothDevice") else {
        return;
    };
    if rt.connect_note.is_none()
        && let Some(ref delegate) = rt.observer_delegate
    {
        // SAFETY: `registerForConnectNotifications:selector:` returns nullable notification.
        let note: Option<Retained<AnyObject>> = unsafe {
            msg_send![
                cls,
                registerForConnectNotifications: &**delegate,
                selector: sel!(btDeviceConnected:device:)
            ]
        };
        rt.connect_note = note;
    }
    // SAFETY: `+[IOBluetoothDevice pairedDevices]` returns `NSArray *` or nil.
    let paired: Option<Retained<NSArray<AnyObject>>> = unsafe { msg_send![cls, pairedDevices] };
    for dev in paired.iter().flat_map(|a| a.iter()) {
        // SAFETY: Read-only `isConnected` getter on `IOBluetoothDevice`.
        let connected: Bool = unsafe { msg_send![&*dev, isConnected] };
        if connected.as_bool() {
            track_disconnect_for_device(rt, &dev);
        }
    }
}

pub(super) unsafe extern "C-unwind" fn on_bt_device_connected(
    _: &AnyObject,
    _: Sel,
    _: Obj,
    dev: Obj,
) {
    if dev.is_null() {
        return;
    }
    // SAFETY: `dev` is a live `IOBluetoothDevice *` for the duration of this callback.
    let device = unsafe { &*dev };
    autoreleasepool(|_| {
        let _ = with_runtime(|rt| {
            track_disconnect_for_device(rt, device);
            refresh_snapshot(rt);
        });
    });
}

pub(super) unsafe extern "C-unwind" fn on_bt_device_disconnected(
    _: &AnyObject,
    _: Sel,
    _: Obj,
    dev: Obj,
) {
    if dev.is_null() {
        return;
    }
    // SAFETY: `dev` is a live `IOBluetoothDevice *` for the duration of this callback.
    let device = unsafe { &*dev };
    autoreleasepool(|_| {
        let _ = with_runtime(|rt| {
            // SAFETY: `addressString` returns nullable `NSString *` on a live `IOBluetoothDevice`.
            let raw_addr: Option<Retained<NSString>> = unsafe { msg_send![device, addressString] };
            if let Some(addr) = raw_addr.map(|s| normalize_bt_address(&s.to_string()))
                && let Some(note) = rt.disconnect_notes.remove(&addr)
            {
                unregister_note(&note);
            }
            refresh_snapshot(rt);
        });
    });
}
