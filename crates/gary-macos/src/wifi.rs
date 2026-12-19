#![allow(unsafe_code)]

//! Native macOS CoreWLAN (`CWWiFiClient`, `CWInterface`, `CWNetwork`) and CoreLocation
//! (`CLLocationManager`) Wi-Fi adapter.
//!
//! Dynamically loads `CoreWLAN.framework` and `CoreLocation.framework` once via `OnceLock` +
//! `dlopen`, keeping all Objective-C handles internal and exposing pure [`WifiSnapshot`] and
//! [`WifiNetwork`] DTOs.

use std::collections::BTreeSet;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};

use gary_types::{WifiNetwork, WifiSnapshot};
use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_foundation::{NSArray, NSString};

const CORE_WLAN_PATH: &str = "/System/Library/Frameworks/CoreWLAN.framework/CoreWLAN";
const CORE_LOCATION_PATH: &str = "/System/Library/Frameworks/CoreLocation.framework/CoreLocation";
const LOCATION_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices";
const NETWORKSETUP_BIN: &str = "/usr/sbin/networksetup";
const OPEN_BIN: &str = "/usr/bin/open";
const CW_SECURITY_NONE: isize = 0;

static CORE_WLAN_LOADED: OnceLock<bool> = OnceLock::new();
static CORE_LOCATION_LOADED: OnceLock<bool> = OnceLock::new();
static LATEST_SCAN: Mutex<Option<Vec<WifiNetwork>>> = Mutex::new(None);
type LocationReply = mpsc::SyncSender<Result<(), String>>;
type LocationSender = mpsc::Sender<LocationReply>;
static LOCATION_WORKER: OnceLock<Option<LocationSender>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq)]
struct InterfaceReading {
    powered: bool,
    interface: Option<String>,
    ssid: Option<String>,
    bssid: Option<String>,
    rssi: i32,
    noise: i32,
    channel: Option<i32>,
    transmit_rate: f64,
}

fn ensure_framework_loaded(slot: &OnceLock<bool>, path: &str) -> bool {
    *slot.get_or_init(|| !crate::spi::dlopen_framework(path).is_null())
}

fn cw_wifi_client_class() -> Option<&'static AnyClass> {
    if !ensure_framework_loaded(&CORE_WLAN_LOADED, CORE_WLAN_PATH) {
        return None;
    }
    AnyClass::get(c"CWWiFiClient")
}

fn cl_location_manager_class() -> Option<&'static AnyClass> {
    if !ensure_framework_loaded(&CORE_LOCATION_LOADED, CORE_LOCATION_PATH) {
        return None;
    }
    AnyClass::get(c"CLLocationManager")
}

fn spawn_location_worker() -> Option<LocationSender> {
    let (tx, rx) = mpsc::channel::<LocationReply>();
    std::thread::Builder::new()
        .name("gary-location".to_owned())
        .spawn(move || {
            let Some(manager) = autoreleasepool(|_| -> Option<Retained<AnyObject>> {
                let cls = cl_location_manager_class()?;
                // SAFETY: Standard `[[CLLocationManager alloc] init]` via `+new` on this thread.
                let mgr: Option<Retained<AnyObject>> = unsafe { msg_send![cls, new] };
                mgr
            }) else {
                while let Ok(reply) = rx.recv() {
                    drop(reply.send(Err("failed to initialize CLLocationManager".to_owned())));
                }
                return;
            };
            while let Ok(reply) = rx.recv() {
                autoreleasepool(|_| {
                    // SAFETY: `manager` is created and retained on this worker thread.
                    let (): () = unsafe { msg_send![&*manager, requestWhenInUseAuthorization] };
                });
                drop(reply.send(Ok(())));
            }
        })
        .ok()
        .map(|_| tx)
}

fn request_location_in_use() -> Result<(), String> {
    let worker = LOCATION_WORKER.get_or_init(spawn_location_worker);
    let sender = worker
        .as_ref()
        .ok_or_else(|| "failed to start Location worker".to_owned())?;
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    sender
        .send(reply_tx)
        .map_err(|_| "Location worker stopped".to_owned())?;
    reply_rx
        .recv()
        .map_err(|_| "Location worker stopped".to_owned())?
}

fn map_location_status(raw: i32) -> &'static str {
    match raw {
        3 | 4 => "authorized",
        2 => "denied",
        1 => "restricted",
        _ => "notDetermined",
    }
}

fn location_authorization_status() -> &'static str {
    let Some(cls) = cl_location_manager_class() else {
        return "notDetermined";
    };
    // SAFETY: `+[CLLocationManager authorizationStatus]` is a class method returning
    // `CLAuthorizationStatus` (`int` / `i32`).
    let status: i32 = unsafe { msg_send![cls, authorizationStatus] };
    map_location_status(status)
}

fn clean_wifi_string(raw: Option<&str>) -> Option<String> {
    raw.filter(|s| !s.is_empty() && *s != "<redacted>")
        .map(ToOwned::to_owned)
}

fn ns_string_to_option(ns: Option<Retained<NSString>>) -> Option<String> {
    ns.and_then(|s| clean_wifi_string(Some(&s.to_string())))
}

fn clamp_isize_to_i32(value: isize) -> i32 {
    value.clamp(i32::MIN as isize, i32::MAX as isize) as i32
}

/// Extracts `-[NSError localizedDescription]` from an autoreleased `NSError *` out-parameter.
///
/// # Safety
/// `err` must be either null or a valid, live Objective-C `NSError` pointer within an active
/// autorelease pool.
unsafe fn error_description(err: *mut AnyObject) -> String {
    if err.is_null() {
        return "unknown CoreWLAN error".to_owned();
    }
    // SAFETY: Caller guarantees `err` is a live `NSError *`; `localizedDescription` returns an
    // optional `NSString *`.
    let desc: Option<Retained<NSString>> = unsafe { msg_send![err, localizedDescription] };
    desc.map(|s| s.to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown CoreWLAN error".to_owned())
}

fn wifi_interface() -> Result<Retained<AnyObject>, String> {
    let cls = cw_wifi_client_class().ok_or_else(|| "this Mac has no Wi-Fi interface".to_owned())?;
    // SAFETY: `+[CWWiFiClient sharedWiFiClient]` returns the singleton `CWWiFiClient *`.
    let client: Option<Retained<AnyObject>> = unsafe { msg_send![cls, sharedWiFiClient] };
    let client = client.ok_or_else(|| "this Mac has no Wi-Fi interface".to_owned())?;
    // SAFETY: `-[CWWiFiClient interface]` returns the default `CWInterface *` or `nil`.
    let iface: Option<Retained<AnyObject>> = unsafe { msg_send![&*client, interface] };
    iface.ok_or_else(|| "this Mac has no Wi-Fi interface".to_owned())
}

fn channel_number(obj: &AnyObject) -> Option<i32> {
    // SAFETY: Both `CWInterface` and `CWNetwork` implement `-wlanChannel` returning `CWChannel *`.
    let ch: Option<Retained<AnyObject>> = unsafe { msg_send![obj, wlanChannel] };
    ch.map(|channel| {
        // SAFETY: `-[CWChannel channelNumber]` returns `NSInteger`.
        let num: isize = unsafe { msg_send![&*channel, channelNumber] };
        clamp_isize_to_i32(num)
    })
}

fn known_networks(iface: &AnyObject) -> BTreeSet<String> {
    let mut known = BTreeSet::new();
    // SAFETY: `-[CWInterface configuration]` returns nullable `CWConfiguration *`.
    let config: Option<Retained<AnyObject>> = unsafe { msg_send![iface, configuration] };
    let Some(config) = config else {
        return known;
    };
    // SAFETY: `-[CWConfiguration networkProfiles]` returns `NSOrderedSet<CWNetworkProfile *> *`.
    let profiles: Option<Retained<AnyObject>> = unsafe { msg_send![&*config, networkProfiles] };
    let Some(profiles) = profiles else {
        return known;
    };
    // SAFETY: `-[NSOrderedSet array]` returns an `NSArray` view over the ordered set elements.
    let arr: Option<Retained<NSArray<AnyObject>>> = unsafe { msg_send![&*profiles, array] };
    let Some(arr) = arr else {
        return known;
    };
    for profile in arr.iter() {
        // SAFETY: `-[CWNetworkProfile ssid]` returns nullable `NSString *`.
        let ssid: Option<Retained<NSString>> = unsafe { msg_send![&*profile, ssid] };
        if let Some(name) = ns_string_to_option(ssid) {
            known.insert(name);
        }
    }
    known
}

fn read_network(net: &AnyObject, known: &BTreeSet<String>) -> WifiNetwork {
    // SAFETY: `CWNetwork` read-only properties per CoreWLAN SDK headers.
    let (ssid, bssid, rssi, noise, supports_none) = unsafe {
        let ssid: Option<Retained<NSString>> = msg_send![net, ssid];
        let bssid: Option<Retained<NSString>> = msg_send![net, bssid];
        let rssi: isize = msg_send![net, rssiValue];
        let noise: isize = msg_send![net, noiseMeasurement];
        let supports_none: Bool = msg_send![net, supportsSecurity: CW_SECURITY_NONE];
        (ssid, bssid, rssi, noise, supports_none)
    };
    let ssid = ns_string_to_option(ssid);
    let bssid = ns_string_to_option(bssid);
    let is_known = ssid.as_ref().is_some_and(|s| known.contains(s));
    WifiNetwork {
        ssid,
        bssid,
        rssi: clamp_isize_to_i32(rssi),
        noise: clamp_isize_to_i32(noise),
        channel: channel_number(net),
        secure: !supports_none.as_bool(),
        known: is_known,
    }
}

fn read_interface(iface: &AnyObject) -> InterfaceReading {
    // SAFETY: `CWInterface` read-only properties per CoreWLAN SDK headers.
    let (powered, name, ssid, bssid, rssi, noise, transmit_rate) = unsafe {
        let powered: Bool = msg_send![iface, powerOn];
        let name: Option<Retained<NSString>> = msg_send![iface, interfaceName];
        let ssid: Option<Retained<NSString>> = msg_send![iface, ssid];
        let bssid: Option<Retained<NSString>> = msg_send![iface, bssid];
        let rssi: isize = msg_send![iface, rssiValue];
        let noise: isize = msg_send![iface, noiseMeasurement];
        let transmit_rate: f64 = msg_send![iface, transmitRate];
        (powered, name, ssid, bssid, rssi, noise, transmit_rate)
    };
    InterfaceReading {
        powered: powered.as_bool(),
        interface: ns_string_to_option(name),
        ssid: ns_string_to_option(ssid),
        bssid: ns_string_to_option(bssid),
        rssi: clamp_isize_to_i32(rssi),
        noise: clamp_isize_to_i32(noise),
        channel: channel_number(iface),
        transmit_rate,
    }
}

fn build_snapshot(
    reading: Option<InterfaceReading>,
    location: &'static str,
    cached_networks: Option<Vec<WifiNetwork>>,
) -> WifiSnapshot {
    let Some(read) = reading else {
        return WifiSnapshot {
            powered: false,
            power: None,
            available: false,
            location: location.to_owned(),
            interface: None,
            connected: false,
            ssid: None,
            bssid: None,
            rssi: None,
            noise: None,
            channel: None,
            transmit_rate: None,
            networks: None,
        };
    };
    let connected = read.powered && read.channel.is_some();
    WifiSnapshot {
        powered: read.powered,
        power: Some(read.powered),
        available: true,
        location: location.to_owned(),
        interface: read.interface,
        connected,
        ssid: read.ssid,
        bssid: read.bssid,
        rssi: connected.then_some(read.rssi),
        noise: connected.then_some(read.noise),
        channel: read.channel,
        transmit_rate: connected.then_some(read.transmit_rate),
        networks: cached_networks,
    }
}

fn dedupe_and_sort_networks(mut networks: Vec<WifiNetwork>) -> Vec<WifiNetwork> {
    networks.sort_by(|a, b| {
        b.rssi
            .cmp(&a.rssi)
            .then_with(|| b.known.cmp(&a.known))
            .then_with(|| a.ssid.cmp(&b.ssid))
            .then_with(|| a.bssid.cmp(&b.bssid))
            .then_with(|| a.channel.cmp(&b.channel))
    });

    let mut seen_ssids = BTreeSet::new();
    let mut seen_bssids = BTreeSet::new();
    let mut out = Vec::with_capacity(networks.len());
    for net in networks {
        if let Some(ref ssid) = net.ssid {
            if !seen_ssids.insert(ssid.clone()) {
                continue;
            }
        } else if let Some(ref bssid) = net.bssid
            && !seen_bssids.insert(bssid.clone())
        {
            continue;
        }
        out.push(net);
    }
    out
}

fn mark_network_forgotten(networks: &mut [WifiNetwork], ssid: &str) {
    for net in networks {
        if net.ssid.as_deref() == Some(ssid) {
            net.known = false;
        }
    }
}

fn latest_scan_get() -> Option<Vec<WifiNetwork>> {
    LATEST_SCAN.lock().ok().and_then(|guard| guard.clone())
}

fn latest_scan_store(networks: &[WifiNetwork]) {
    if let Ok(mut guard) = LATEST_SCAN.lock() {
        *guard = Some(networks.to_vec());
    }
}

fn latest_scan_forget(ssid: &str) {
    if let Ok(mut guard) = LATEST_SCAN.lock()
        && let Some(ref mut cached) = *guard
    {
        mark_network_forgotten(cached, ssid);
    }
}

fn validate_ssid(ssid: &str) -> Result<(), String> {
    if ssid.is_empty() {
        return Err("SSID must not be empty".to_owned());
    }
    if ssid.contains('\0') {
        return Err("SSID must not contain NUL bytes".to_owned());
    }
    Ok(())
}

fn validate_interface_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.starts_with('-')
        || name.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(format!("invalid Wi-Fi interface name: {name}"));
    }
    Ok(())
}

fn format_join_missing_error(ssid: &str, total_scanned: usize, all_redacted: bool) -> String {
    if total_scanned > 0 && all_redacted {
        format!(
            "no network {ssid} in range; macOS hides network names without Location permission \
             (grant Location in System Settings > Privacy & Security > Location Services)"
        )
    } else {
        format!("no network {ssid} in range")
    }
}

fn format_command_output(stdout: &[u8], stderr: &[u8]) -> String {
    let out = String::from_utf8_lossy(stdout).trim().to_owned();
    let err = String::from_utf8_lossy(stderr).trim().to_owned();
    match (err.is_empty(), out.is_empty()) {
        (false, false) => format!("{err}; {out}"),
        (false, true) => err,
        (true, false) => out,
        (true, true) => "unknown error".to_owned(),
    }
}

fn scan_raw_networks(iface: &AnyObject) -> Result<Retained<NSArray<AnyObject>>, String> {
    let mut err: *mut AnyObject = std::ptr::null_mut();
    // SAFETY: `-[CWInterface scanForNetworksWithSSID:error:]` accepts `nil` (`NSData *`) and an
    // autoreleased `NSError **` out-parameter, returning nullable `NSSet<CWNetwork *> *`.
    let set: Option<Retained<AnyObject>> = unsafe {
        msg_send![
            iface,
            scanForNetworksWithSSID: std::ptr::null::<AnyObject>(),
            error: &raw mut err
        ]
    };
    let Some(set) = set else {
        // SAFETY: `err` was populated (or left null) by CoreWLAN inside the active autorelease pool.
        let desc = unsafe { error_description(err) };
        return Err(format!("Wi-Fi scan failed: {desc}"));
    };
    // SAFETY: `-[NSSet allObjects]` returns an `NSArray<CWNetwork *> *` (handled as optional).
    let objects: Option<Retained<NSArray<AnyObject>>> = unsafe { msg_send![&*set, allObjects] };
    Ok(objects.unwrap_or_default())
}

/// Reads the current macOS Wi-Fi interface state, Location authorization status, and latest cached
/// scan networks via CoreWLAN and CoreLocation.
#[must_use]
pub fn wifi_snapshot() -> WifiSnapshot {
    autoreleasepool(|_| {
        let location = location_authorization_status();
        let reading = wifi_interface().ok().map(|iface| read_interface(&iface));
        let cached = reading.as_ref().and_then(|_| latest_scan_get());
        build_snapshot(reading, location, cached)
    })
}

/// Turns the default Wi-Fi interface power on or off via `-[CWInterface setPower:error:]`.
pub fn wifi_set_power(enabled: bool) -> Result<(), String> {
    autoreleasepool(|_| {
        let iface = wifi_interface()?;
        let mut err: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: `-[CWInterface setPower:error:]` takes `BOOL` and autoreleased `NSError **`.
        let ok: Bool =
            unsafe { msg_send![&*iface, setPower: Bool::new(enabled), error: &raw mut err] };
        if ok.as_bool() {
            Ok(())
        } else {
            // SAFETY: `err` was populated (or left null) by CoreWLAN inside this autorelease pool.
            let desc = unsafe { error_description(err) };
            let state = if enabled { "on" } else { "off" };
            Err(format!("cannot turn Wi-Fi {state}: {desc}"))
        }
    })
}

/// Scans for nearby Wi-Fi networks, deduplicates and sorts descending by RSSI, marks known
/// profiles from `CWConfiguration.networkProfiles`, and caches the result for [`wifi_snapshot`].
pub fn wifi_scan() -> Result<Vec<WifiNetwork>, String> {
    autoreleasepool(|_| {
        let iface = wifi_interface()?;
        let known = known_networks(&iface);
        let objects = scan_raw_networks(&iface)?;
        let mut found = Vec::with_capacity(objects.count());
        for net in objects.iter() {
            found.push(read_network(&net, &known));
        }
        let sorted = dedupe_and_sort_networks(found);
        latest_scan_store(&sorted);
        Ok(sorted)
    })
}

/// Scans for `ssid` and associates the default Wi-Fi interface with the strongest matching AP.
pub fn wifi_join(ssid: &str, password: Option<&str>) -> Result<String, String> {
    validate_ssid(ssid)?;
    autoreleasepool(|_| {
        let iface = wifi_interface()?;
        let objects = scan_raw_networks(&iface)?;
        let total = objects.count();
        let mut all_redacted = true;
        let mut best: Option<(isize, Retained<AnyObject>)> = None;

        for net in objects.iter() {
            // SAFETY: `CWNetwork` read-only property getters `ssid` and `rssiValue`.
            let (raw_ssid, rssi): (Option<Retained<NSString>>, isize) = unsafe {
                let s: Option<Retained<NSString>> = msg_send![&*net, ssid];
                let r: isize = msg_send![&*net, rssiValue];
                (s, r)
            };
            let cleaned = ns_string_to_option(raw_ssid);
            if cleaned.is_some() {
                all_redacted = false;
            }
            if cleaned.as_deref() == Some(ssid)
                && best.as_ref().is_none_or(|(best_rssi, _)| rssi > *best_rssi)
            {
                best = Some((rssi, net));
            }
        }

        let Some((_, target)) = best else {
            return Err(format_join_missing_error(ssid, total, all_redacted));
        };

        let ns_password = password.map(NSString::from_str);
        let pw_ptr: *const NSString = ns_password
            .as_deref()
            .map_or(std::ptr::null(), std::ptr::from_ref);
        let mut err: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: `target` is a valid `CWNetwork *` from this scan, `pw_ptr` is either null or a
        // live `NSString *`, and `err` is an autoreleased `NSError **` out-parameter.
        let ok: Bool = unsafe {
            msg_send![
                &*iface,
                associateToNetwork: &*target,
                password: pw_ptr,
                error: &raw mut err
            ]
        };
        if ok.as_bool() {
            Ok("joined".to_owned())
        } else {
            // SAFETY: `err` was populated (or left null) by CoreWLAN inside this autorelease pool.
            let desc = unsafe { error_description(err) };
            Err(format!("cannot join {ssid}: {desc}"))
        }
    })
}

/// Forgets a known Wi-Fi network via `/usr/sbin/networksetup -removepreferredwirelessnetwork`
/// and clears its `known` flag in the cached scan results.
pub fn wifi_forget(ssid: &str) -> Result<String, String> {
    validate_ssid(ssid)?;
    autoreleasepool(|_| {
        let iface = wifi_interface()?;
        // SAFETY: `-[CWInterface interfaceName]` returns nullable `NSString *`.
        let raw_name: Option<Retained<NSString>> = unsafe { msg_send![&*iface, interfaceName] };
        let Some(iface_name) = ns_string_to_option(raw_name) else {
            return Err(format!("{ssid} is not a known network"));
        };
        validate_interface_name(&iface_name)?;
        if !known_networks(&iface).contains(ssid) {
            return Err(format!("{ssid} is not a known network"));
        }

        let output = Command::new(NETWORKSETUP_BIN)
            .args(["-removepreferredwirelessnetwork", &iface_name, ssid])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run networksetup: {e}"))?;

        if known_networks(&iface).contains(ssid) {
            let detail = format_command_output(&output.stdout, &output.stderr);
            return Err(format!("cannot forget {ssid}: {detail}"));
        }

        latest_scan_forget(ssid);
        Ok("forgotten".to_owned())
    })
}

/// Requests macOS Location Services permission so CoreWLAN exposes Wi-Fi SSIDs and BSSIDs.
pub fn wifi_request_location() -> Result<String, String> {
    autoreleasepool(|_| {
        if cl_location_manager_class().is_none() {
            return Err("CoreLocation framework unavailable".to_owned());
        }
        match location_authorization_status() {
            "authorized" => Ok("Gary already has Location".to_owned()),
            "denied" | "restricted" => {
                let _opened = Command::new(OPEN_BIN)
                    .arg(LOCATION_SETTINGS_URL)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                Ok(
                    "Gary was refused Location before, so macOS shows no prompt. \
                     Opened System Settings > Privacy & Security > Location Services. \
                     Turn Gary on there."
                        .to_owned(),
                )
            }
            _ => {
                request_location_in_use()?;
                Ok("macOS shows its Location prompt for Gary. Choose Allow.".to_owned())
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_network(
        ssid: Option<&str>,
        bssid: Option<&str>,
        rssi: i32,
        channel: Option<i32>,
        known: bool,
    ) -> WifiNetwork {
        WifiNetwork {
            ssid: ssid.map(ToOwned::to_owned),
            bssid: bssid.map(ToOwned::to_owned),
            rssi,
            noise: -90,
            channel,
            secure: true,
            known,
        }
    }

    #[test]
    fn maps_core_location_authorization_codes() {
        assert_eq!(map_location_status(0), "notDetermined");
        assert_eq!(map_location_status(1), "restricted");
        assert_eq!(map_location_status(2), "denied");
        assert_eq!(map_location_status(3), "authorized");
        assert_eq!(map_location_status(4), "authorized");
        assert_eq!(map_location_status(-1), "notDetermined");
        assert_eq!(map_location_status(99), "notDetermined");
    }

    #[test]
    fn cleans_empty_and_redacted_wifi_strings() {
        assert_eq!(clean_wifi_string(None), None);
        assert_eq!(clean_wifi_string(Some("")), None);
        assert_eq!(clean_wifi_string(Some("<redacted>")), None);
        assert_eq!(
            clean_wifi_string(Some("HomeNet")),
            Some("HomeNet".to_owned())
        );
        assert_eq!(
            clean_wifi_string(Some(" Café WiFi ")),
            Some(" Café WiFi ".to_owned())
        );
    }

    #[test]
    fn snapshot_nones_link_metrics_when_disconnected() {
        let reading = InterfaceReading {
            powered: true,
            interface: Some("en0".to_owned()),
            ssid: None,
            bssid: None,
            rssi: -42,
            noise: -91,
            channel: None,
            transmit_rate: 866.0,
        };
        let snap = build_snapshot(Some(reading), "authorized", Some(vec![]));
        assert!(snap.available);
        assert!(snap.powered);
        assert_eq!(snap.power, Some(true));
        assert!(!snap.connected);
        assert_eq!(snap.rssi, None);
        assert_eq!(snap.noise, None);
        assert_eq!(snap.transmit_rate, None);
        assert_eq!(snap.channel, None);
        assert_eq!(snap.networks, Some(vec![]));

        let off_with_channel = InterfaceReading {
            powered: false,
            interface: Some("en0".to_owned()),
            ssid: Some("Office".to_owned()),
            bssid: Some("aa:bb:cc:dd:ee:ff".to_owned()),
            rssi: -50,
            noise: -90,
            channel: Some(36),
            transmit_rate: 400.0,
        };
        let snap_off = build_snapshot(Some(off_with_channel), "denied", None);
        assert!(!snap_off.powered);
        assert_eq!(snap_off.power, Some(false));
        assert!(!snap_off.connected);
        assert_eq!(snap_off.rssi, None);
        assert_eq!(snap_off.noise, None);
        assert_eq!(snap_off.transmit_rate, None);
    }

    #[test]
    fn snapshot_populates_metrics_when_connected_and_handles_missing_interface() {
        let reading = InterfaceReading {
            powered: true,
            interface: Some("en0".to_owned()),
            ssid: Some("Home".to_owned()),
            bssid: Some("11:22:33:44:55:66".to_owned()),
            rssi: -48,
            noise: -92,
            channel: Some(149),
            transmit_rate: 1200.0,
        };
        let cached = vec![sample_network(
            Some("Home"),
            Some("11:22:33:44:55:66"),
            -48,
            Some(149),
            true,
        )];
        let snap = build_snapshot(Some(reading), "authorized", Some(cached.clone()));
        assert!(snap.available);
        assert!(snap.powered);
        assert_eq!(snap.power, Some(true));
        assert!(snap.connected);
        assert_eq!(snap.interface.as_deref(), Some("en0"));
        assert_eq!(snap.ssid.as_deref(), Some("Home"));
        assert_eq!(snap.bssid.as_deref(), Some("11:22:33:44:55:66"));
        assert_eq!(snap.rssi, Some(-48));
        assert_eq!(snap.noise, Some(-92));
        assert_eq!(snap.channel, Some(149));
        assert_eq!(snap.transmit_rate, Some(1200.0));
        assert_eq!(snap.networks, Some(cached));

        let missing = build_snapshot(None, "notDetermined", Some(vec![]));
        assert!(!missing.available);
        assert!(!missing.powered);
        assert_eq!(missing.power, None);
        assert!(!missing.connected);
        assert_eq!(missing.location, "notDetermined");
        assert_eq!(missing.networks, None);
    }

    #[test]
    fn dedupes_by_ssid_or_bssid_and_sorts_descending_by_rssi() {
        let input = vec![
            sample_network(Some("Mesh"), Some("00:00:00:00:00:01"), -72, Some(6), true),
            sample_network(
                Some("Cafe"),
                Some("00:00:00:00:00:02"),
                -55,
                Some(36),
                false,
            ),
            sample_network(
                Some("Mesh"),
                Some("00:00:00:00:00:03"),
                -45,
                Some(149),
                true,
            ),
            sample_network(None, Some("aa:bb:cc:dd:ee:01"), -65, Some(1), false),
            sample_network(None, Some("aa:bb:cc:dd:ee:01"), -80, Some(1), false),
            sample_network(None, None, -70, Some(11), false),
            sample_network(None, None, -75, Some(44), false),
        ];
        let out = dedupe_and_sort_networks(input);
        assert_eq!(out.len(), 5);
        assert_eq!(out[0].ssid.as_deref(), Some("Mesh"));
        assert_eq!(out[0].rssi, -45);
        assert_eq!(out[0].channel, Some(149));
        assert_eq!(out[1].ssid.as_deref(), Some("Cafe"));
        assert_eq!(out[1].rssi, -55);
        assert_eq!(out[2].bssid.as_deref(), Some("aa:bb:cc:dd:ee:01"));
        assert_eq!(out[2].rssi, -65);
        assert_eq!(out[3].rssi, -70);
        assert_eq!(out[4].rssi, -75);
    }

    #[test]
    fn forget_clears_known_flag_only_for_matching_ssid() {
        let mut nets = vec![
            sample_network(Some("Home"), None, -40, Some(36), true),
            sample_network(Some("Work"), None, -60, Some(149), true),
            sample_network(None, Some("11:22:33:44:55:66"), -70, Some(1), false),
        ];
        mark_network_forgotten(&mut nets, "Home");
        assert!(!nets[0].known);
        assert!(nets[1].known);
        assert!(!nets[2].known);
    }

    #[test]
    fn validates_ssid_interface_and_error_formatting() {
        assert!(validate_ssid("HomeNet").is_ok());
        assert!(validate_ssid("").is_err());
        assert!(validate_ssid("bad\0ssid").is_err());

        assert!(validate_interface_name("en0").is_ok());
        assert!(validate_interface_name("").is_err());
        assert!(validate_interface_name("-en0").is_err());
        assert!(validate_interface_name("en 0").is_err());

        let redacted_msg = format_join_missing_error("Home", 3, true);
        assert!(redacted_msg.contains("Location permission"));
        let plain_msg = format_join_missing_error("Home", 3, false);
        assert_eq!(plain_msg, "no network Home in range");
        let empty_msg = format_join_missing_error("Home", 0, true);
        assert_eq!(empty_msg, "no network Home in range");

        assert_eq!(format_command_output(b"out\n", b"err\n"), "err; out");
        assert_eq!(format_command_output(b"only out\n", b""), "only out");
        assert_eq!(format_command_output(b"", b""), "unknown error");
    }

    #[test]
    fn clamps_isize_to_i32_without_wrapping() {
        assert_eq!(clamp_isize_to_i32(-55), -55);
        assert_eq!(clamp_isize_to_i32(isize::MAX), i32::MAX);
        assert_eq!(clamp_isize_to_i32(isize::MIN), i32::MIN);
    }
}
