#![allow(unsafe_code)]

//! Native macOS `IOBluetooth` / `CoreBluetooth` / `IOKit` adapter for Bluetooth state, power,
//! pairing, connections, battery levels, and ref-counted nearby device discovery.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, c_void};
use std::ptr::NonNull;
use std::sync::OnceLock;

use gary_types::{BluetoothDevice, BluetoothNearbyDevice, BluetoothSnapshot};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{msg_send, sel};
use objc2_core_foundation::{CFNumber, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSString};

mod lifecycle;
mod ops;

use crate::spi::{self, dlopen_framework, dlsym_fn, has_bluetooth_usage_description};

pub use ops::{
    bluetooth_connect, bluetooth_disconnect, bluetooth_discover, bluetooth_pair,
    bluetooth_request_access, stop_discovery,
};

const SET_POWER_SYM: &str = "IOBluetoothPreferenceSetControllerPowerState";
const IO_OK: i32 = 0;

type FnCopyProp = unsafe extern "C" fn(u32, *const c_void, *const c_void, u32) -> *const c_void;
type FnRelease = unsafe extern "C" fn(u32) -> i32;

pub(super) struct BtFrameworks {
    pub(super) iobt: bool,
    pub(super) cb: bool,
    has_set_power: bool,
    io_match: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
    io_get_svcs: Option<unsafe extern "C" fn(u32, *const c_void, *mut u32) -> i32>,
    io_next: Option<unsafe extern "C" fn(u32) -> u32>,
    io_copy_prop: Option<FnCopyProp>,
    io_release: Option<FnRelease>,
}
// SAFETY: Fields are booleans and immutable process-lifetime C function pointers.
unsafe impl Send for BtFrameworks {}
// SAFETY: Function pointers and immutable flags are safe to share across threads.
unsafe impl Sync for BtFrameworks {}

struct IoGuard(u32, FnRelease);
impl Drop for IoGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: `self.0` is an owned live IOKit object handle.
            unsafe {
                let _ = (self.1)(self.0);
            }
        }
    }
}

static BT_FRAMEWORKS: OnceLock<BtFrameworks> = OnceLock::new();

pub(super) fn bt_frameworks() -> &'static BtFrameworks {
    BT_FRAMEWORKS.get_or_init(|| {
        let iobt = dlopen_framework("/System/Library/Frameworks/IOBluetooth.framework/IOBluetooth");
        let cb =
            dlopen_framework("/System/Library/Frameworks/CoreBluetooth.framework/CoreBluetooth");
        let iokit = dlopen_framework("/System/Library/Frameworks/IOKit.framework/IOKit");
        // SAFETY: `SET_POWER_SYM` and IOKit symbols match Apple headers; handles checked non-null.
        unsafe {
            let has_set_power = !iobt.is_null()
                && dlsym_fn::<unsafe extern "C" fn(i32)>(iobt, SET_POWER_SYM).is_some();
            BtFrameworks {
                iobt: !iobt.is_null(),
                cb: !cb.is_null(),
                has_set_power,
                io_match: (!iokit.is_null())
                    .then(|| dlsym_fn(iokit, "IOServiceMatching"))
                    .flatten(),
                io_get_svcs: (!iokit.is_null())
                    .then(|| dlsym_fn(iokit, "IOServiceGetMatchingServices"))
                    .flatten(),
                io_next: (!iokit.is_null())
                    .then(|| dlsym_fn(iokit, "IOIteratorNext"))
                    .flatten(),
                io_copy_prop: (!iokit.is_null())
                    .then(|| dlsym_fn(iokit, "IORegistryEntryCreateCFProperty"))
                    .flatten(),
                io_release: (!iokit.is_null())
                    .then(|| dlsym_fn(iokit, "IOObjectRelease"))
                    .flatten(),
            }
        }
    })
}

const fn cb_permission_str(raw: isize) -> &'static str {
    match raw {
        1 => "restricted",
        2 => "denied",
        3 => "allowed",
        _ => "notDetermined",
    }
}

pub(super) fn normalize_bt_address(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace(':', "-")
}

const fn should_include_paired_device(class_of_device: u32, is_connected: bool) -> bool {
    class_of_device != 0 || is_connected
}

fn parse_hid_battery_percent(raw: i64) -> Option<u8> {
    (0..=100).contains(&raw).then_some(raw as u8)
}

fn resolve_device_battery(
    levels: [Option<u8>; 4],
    hid: &BTreeMap<String, u8>,
    address: &str,
) -> Option<u8> {
    levels
        .into_iter()
        .flatten()
        .find(|&v| v > 0)
        .or_else(|| hid.get(address).copied())
}

fn missing_symbols_list(has_set_power: bool) -> Vec<String> {
    if has_set_power {
        Vec::new()
    } else {
        vec![SET_POWER_SYM.to_owned()]
    }
}

pub(super) fn refuse_pairing_message(name: &str, asks: &str) -> String {
    format!(
        "{name} asks for {asks}, which Gary cannot show; pair it in System Settings > Bluetooth"
    )
}

#[derive(Debug, Default)]
pub(super) struct DiscoveryHolders {
    holders: BTreeSet<String>,
    found: BTreeMap<String, (Option<String>, bool)>,
}

impl DiscoveryHolders {
    const fn new() -> Self {
        Self {
            holders: BTreeSet::new(),
            found: BTreeMap::new(),
        }
    }

    fn set_holder(&mut self, holder: &str, on: bool) -> Option<bool> {
        let was_empty = self.holders.is_empty();
        if on {
            self.holders.insert(holder.to_owned());
        } else {
            self.holders.remove(holder);
        }
        match (was_empty, self.holders.is_empty()) {
            (true, false) => Some(true),
            (false, true) => {
                self.found.clear();
                Some(false)
            }
            _ => None,
        }
    }

    fn record_found(&mut self, address: String, name: Option<String>, paired: bool) {
        if !address.is_empty() {
            let entry = self.found.entry(address).or_insert((None, paired));
            entry.1 = paired;
            if name.is_some() {
                entry.0 = name;
            }
        }
    }

    fn nearby_devices(&self, paired: &BTreeSet<String>) -> Vec<BluetoothNearbyDevice> {
        self.found
            .iter()
            .filter(|(addr, (_, p))| !p && !paired.contains(addr.as_str()))
            .map(|(a, (n, _))| BluetoothNearbyDevice {
                address: a.clone(),
                name: n.clone(),
            })
            .collect()
    }
}

pub(super) fn current_permission() -> &'static str {
    if !has_bluetooth_usage_description() || !bt_frameworks().cb {
        return "notDetermined";
    }
    AnyClass::get(c"CBManager").map_or("notDetermined", |cls| {
        // SAFETY: `+[CBManager authorization]` is a read-only class property returning `NSInteger`.
        cb_permission_str(unsafe { msg_send![cls, authorization] })
    })
}

pub(super) fn controller_power_state() -> Option<bool> {
    if bt_frameworks().iobt
        && let Some(cls) = AnyClass::get(c"IOBluetoothHostController")
    {
        // SAFETY: `defaultController` returns `IOBluetoothHostController *` or nil.
        let ctrl: Option<Retained<AnyObject>> = unsafe { msg_send![cls, defaultController] };
        if let Some(ctrl) = ctrl {
            // SAFETY: `-[IOBluetoothHostController powerState]` returns `BluetoothHCIPowerState` (`i32`).
            let state: i32 = unsafe { msg_send![&*ctrl, powerState] };
            return Some(state == 0x01);
        }
    }
    spi::get_bluetooth_power()
}

fn read_hid_batteries() -> BTreeMap<String, u8> {
    let f = bt_frameworks();
    let (Some(io_match), Some(get_svcs), Some(next), Some(copy_prop), Some(release)) = (
        f.io_match,
        f.io_get_svcs,
        f.io_next,
        f.io_copy_prop,
        f.io_release,
    ) else {
        return BTreeMap::new();
    };
    // SAFETY: `IOServiceMatching` returns a `+1` dict consumed by `IOServiceGetMatchingServices`.
    let matching = unsafe { io_match(c"AppleDeviceManagementHIDEventService".as_ptr()) };
    let mut iter: u32 = 0;
    // SAFETY: Consumes `matching` and writes an `io_iterator_t` handle on `KERN_SUCCESS`.
    if matching.is_null() || unsafe { get_svcs(0, matching, &raw mut iter) } != IO_OK || iter == 0 {
        return BTreeMap::new();
    }
    let _iter_guard = IoGuard(iter, release);
    let (k_addr, k_pct) = (
        CFString::from_str("DeviceAddress"),
        CFString::from_str("BatteryPercent"),
    );
    let prop = |svc: u32, key: &CFString| -> Option<CFRetained<CFType>> {
        // SAFETY: Queries `+1` retained `CFTypeRef` on a live IOKit registry entry.
        let raw = unsafe { copy_prop(svc, (key as *const CFString).cast(), std::ptr::null(), 0) };
        let nn = NonNull::new(raw.cast_mut())?;
        // SAFETY: Immediately adopts `+1` retained `CFTypeRef` into `CFRetained`.
        Some(unsafe { CFRetained::from_raw(nn.cast()) })
    };
    let mut out = BTreeMap::new();
    loop {
        // SAFETY: `iter` is a live IOKit iterator handle.
        let svc = unsafe { next(iter) };
        if svc == 0 {
            break;
        }
        let _svc_guard = IoGuard(svc, release);
        if let Some(a) = prop(svc, &k_addr).and_then(|v| v.downcast::<CFString>().ok())
            && let Some(p) = prop(svc, &k_pct)
                .and_then(|v| v.downcast::<CFNumber>().ok())
                .and_then(|n| n.as_i64())
                .and_then(parse_hid_battery_percent)
        {
            out.insert(normalize_bt_address(&a.to_string()), p);
        }
    }
    out
}

fn read_device_battery_selectors(dev: &AnyObject) -> [Option<u8>; 4] {
    let has = |s: Sel| -> bool {
        // SAFETY: Standard `NSObject` introspection query.
        let ok: Bool = unsafe { msg_send![dev, respondsToSelector: s] };
        ok.as_bool()
    };
    // SAFETY: Each getter is invoked only after `respondsToSelector:` confirmed it returns `UInt8`.
    unsafe {
        [
            has(sel!(batteryPercentSingle)).then(|| msg_send![dev, batteryPercentSingle]),
            has(sel!(batteryPercentCombined)).then(|| msg_send![dev, batteryPercentCombined]),
            has(sel!(batteryPercentLeft)).then(|| msg_send![dev, batteryPercentLeft]),
            has(sel!(batteryPercentRight)).then(|| msg_send![dev, batteryPercentRight]),
        ]
    }
}

pub(super) fn record_device(holders: &mut DiscoveryHolders, device: &AnyObject) {
    // SAFETY: `device` is a live `IOBluetoothDevice *` supplied by IOBluetooth.
    let (addr, name, paired) = unsafe {
        let a: Option<Retained<NSString>> = msg_send![device, addressString];
        let n: Option<Retained<NSString>> = msg_send![device, name];
        let p: Bool = msg_send![device, isPaired];
        (
            a.map(|s| normalize_bt_address(&s.to_string())),
            n.map(|s| s.to_string()),
            p.as_bool(),
        )
    };
    if let Some(address) = addr {
        holders.record_found(address, name, paired);
    }
}

pub(super) fn snapshot_native(
    holders: &mut DiscoveryHolders,
    inquiry: Option<&AnyObject>,
) -> BluetoothSnapshot {
    let permission = current_permission();
    if permission != "allowed" {
        return BluetoothSnapshot {
            permission: permission.to_owned(),
            ..BluetoothSnapshot::default()
        };
    }
    autoreleasepool(|_| {
        let hid = read_hid_batteries();
        let (mut devices, mut paired_addrs) = (Vec::new(), BTreeSet::new());
        if bt_frameworks().iobt
            && let Some(cls) = AnyClass::get(c"IOBluetoothDevice")
        {
            // SAFETY: `+[IOBluetoothDevice pairedDevices]` returns `NSArray *` or nil.
            let paired: Option<Retained<NSArray<AnyObject>>> =
                unsafe { msg_send![cls, pairedDevices] };
            for dev in paired.iter().flat_map(|a| a.iter()) {
                // SAFETY: Standard read-only `IOBluetoothDevice` property getters.
                let (addr_ns, name_ns, cod, conn) = unsafe {
                    let a: Option<Retained<NSString>> = msg_send![&*dev, addressString];
                    let n: Option<Retained<NSString>> = msg_send![&*dev, name];
                    let c: u32 = msg_send![&*dev, classOfDevice];
                    let cn: Bool = msg_send![&*dev, isConnected];
                    (a, n, c, cn.as_bool())
                };
                let Some(address) = addr_ns.map(|s| normalize_bt_address(&s.to_string())) else {
                    continue;
                };
                paired_addrs.insert(address.clone());
                if should_include_paired_device(cod, conn) {
                    let battery =
                        resolve_device_battery(read_device_battery_selectors(&dev), &hid, &address);
                    devices.push(BluetoothDevice {
                        address,
                        name: name_ns.map(|s| s.to_string()),
                        connected: conn,
                        battery,
                    });
                }
            }
        }
        if !holders.holders.is_empty()
            && let Some(inq) = inquiry
        {
            // SAFETY: `-[IOBluetoothDeviceInquiry foundDevices]` returns `NSArray *` or nil.
            let found: Option<Retained<NSArray<AnyObject>>> =
                unsafe { msg_send![inq, foundDevices] };
            for dev in found.iter().flat_map(|a| a.iter()) {
                record_device(holders, &dev);
            }
        }
        let nearby = holders.nearby_devices(&paired_addrs);
        BluetoothSnapshot {
            available: true,
            permission: permission.to_owned(),
            power: controller_power_state(),
            devices,
            nearby,
            missing: missing_symbols_list(bt_frameworks().has_set_power),
        }
    })
}

/// Samples macOS Bluetooth authorization, power state, paired devices with battery levels, and
/// discovered unpaired nearby devices.
#[must_use]
pub fn bluetooth_snapshot() -> BluetoothSnapshot {
    ops::snapshot()
}

/// Sets Bluetooth controller power state via `IOBluetoothPreferenceSetControllerPowerState`.
pub fn set_bluetooth_power(enabled: bool) -> bool {
    ops::set_power(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cb_authorization_maps_all_known_and_unknown_values() {
        assert_eq!(cb_permission_str(0), "notDetermined");
        assert_eq!(cb_permission_str(1), "restricted");
        assert_eq!(cb_permission_str(2), "denied");
        assert_eq!(cb_permission_str(3), "allowed");
        assert_eq!(cb_permission_str(-1), "notDetermined");
        assert_eq!(cb_permission_str(99), "notDetermined");
    }

    #[test]
    fn normalize_address_lowercases_trims_and_converts_colons() {
        assert_eq!(
            normalize_bt_address(" AA:BB:CC:DD:EE:FF "),
            "aa-bb-cc-dd-ee-ff"
        );
        assert_eq!(
            normalize_bt_address("12-34-56-78-9A-BC"),
            "12-34-56-78-9a-bc"
        );
        assert_eq!(normalize_bt_address(""), "");
    }

    #[test]
    fn paired_device_filter_drops_disconnected_icloud_entries() {
        assert!(!should_include_paired_device(0, false));
        assert!(should_include_paired_device(0, true));
        assert!(should_include_paired_device(0x240404, false));
        assert!(should_include_paired_device(0x240404, true));
    }

    #[test]
    fn battery_resolution_prefers_first_nonzero_selector_then_hid_fallback() {
        let mut hid = BTreeMap::new();
        hid.insert("aa-bb-cc-dd-ee-ff".to_owned(), 73);
        assert_eq!(
            resolve_device_battery(
                [Some(80), Some(50), Some(40), Some(30)],
                &hid,
                "aa-bb-cc-dd-ee-ff"
            ),
            Some(80)
        );
        assert_eq!(
            resolve_device_battery(
                [Some(0), None, Some(45), Some(90)],
                &hid,
                "aa-bb-cc-dd-ee-ff"
            ),
            Some(45)
        );
        assert_eq!(
            resolve_device_battery([Some(0), Some(0), None, None], &hid, "aa-bb-cc-dd-ee-ff"),
            Some(73)
        );
        assert_eq!(
            resolve_device_battery([None, None, None, None], &hid, "00-11-22-33-44-55"),
            None
        );
    }

    #[test]
    fn parse_hid_battery_rejects_out_of_range_values() {
        assert_eq!(parse_hid_battery_percent(-1), None);
        assert_eq!(parse_hid_battery_percent(0), Some(0));
        assert_eq!(parse_hid_battery_percent(55), Some(55));
        assert_eq!(parse_hid_battery_percent(100), Some(100));
        assert_eq!(parse_hid_battery_percent(101), None);
    }

    #[test]
    fn missing_symbols_and_pairing_refusal_messages_match_contract() {
        assert!(missing_symbols_list(true).is_empty());
        assert_eq!(
            missing_symbols_list(false),
            vec!["IOBluetoothPreferenceSetControllerPowerState".to_owned()]
        );
        assert_eq!(
            refuse_pairing_message("Keyboard", "a PIN"),
            "Keyboard asks for a PIN, which Gary cannot show; pair it in System Settings > Bluetooth"
        );
    }

    #[test]
    fn discovery_holders_refcount_transitions_and_nearby_filtering() {
        let mut state = DiscoveryHolders::new();
        assert_eq!(state.set_holder("plugin-a", false), None);
        assert_eq!(state.set_holder("plugin-a", true), Some(true));
        assert_eq!(state.set_holder("plugin-a", true), None);
        assert_eq!(state.set_holder("plugin-b", true), None);

        state.record_found("bb-00-00-00-00-02".to_owned(), None, false);
        state.record_found(
            "aa-00-00-00-00-01".to_owned(),
            Some("AirPods".to_owned()),
            false,
        );
        state.record_found(
            "cc-00-00-00-00-03".to_owned(),
            Some("Mouse".to_owned()),
            true,
        );
        state.record_found(
            "bb-00-00-00-00-02".to_owned(),
            Some("Speaker".to_owned()),
            false,
        );

        let paired: BTreeSet<String> = ["aa-00-00-00-00-01".to_owned()].into_iter().collect();
        assert_eq!(
            state.nearby_devices(&paired),
            vec![BluetoothNearbyDevice {
                address: "bb-00-00-00-00-02".to_owned(),
                name: Some("Speaker".to_owned()),
            }]
        );

        assert_eq!(state.set_holder("plugin-a", false), None);
        assert_eq!(state.set_holder("plugin-b", false), Some(false));
        assert!(state.nearby_devices(&BTreeSet::new()).is_empty());
    }
}
