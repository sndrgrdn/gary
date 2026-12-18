#![allow(unsafe_code)]

//! Dynamic `EventKit.framework` (`EKEventStore`) reader for macOS 27.3 calendars and events.

use std::ffi::CString;
use std::sync::OnceLock;

use gary_types::{CalendarEvent, CalendarInfo, CalendarSnapshot};
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_core_graphics::CGColor;
use objc2_foundation::{NSArray, NSDate, NSString};

const EVENTKIT_PATH: &str = "/System/Library/Frameworks/EventKit.framework/EventKit";
static EVENTKIT_LOADED: OnceLock<bool> = OnceLock::new();

fn ensure_eventkit_loaded() -> bool {
    *EVENTKIT_LOADED.get_or_init(|| {
        let Ok(cpath) = CString::new(EVENTKIT_PATH) else {
            return false;
        };
        // SAFETY: Valid NUL-terminated path to system EventKit framework, loaded once per process.
        let h = unsafe { libc::dlopen(cpath.as_ptr(), libc::RTLD_LAZY) };
        !h.is_null()
    })
}

fn event_store_class() -> Option<&'static AnyClass> {
    if !ensure_eventkit_loaded() {
        return None;
    }
    AnyClass::get(c"EKEventStore")
}

/// Checks `EKEventStore authorizationStatusForEntityType:0` without prompting.
/// On macOS 14+/27: `3` = fullAccess, `4` = writeOnly (legacy `3` = authorized).
fn has_calendar_access() -> bool {
    let Some(cls) = event_store_class() else {
        return false;
    };
    // SAFETY: `authorizationStatusForEntityType:` is a class method returning `NSInteger`.
    let status: isize = unsafe { msg_send![cls, authorizationStatusForEntityType: 0usize] };
    status == 3
}

fn new_event_store() -> Option<Retained<AnyObject>> {
    let cls = event_store_class()?;
    // SAFETY: Standard `[[EKEventStore alloc] init]` Objective-C allocation.
    unsafe { msg_send![cls, new] }
}

fn cgcolor_to_hex(cg: *const CGColor) -> String {
    if cg.is_null() {
        return "#888888".to_owned();
    }
    // SAFETY: Non-null `CGColorRef` returned by `EKCalendar.CGColor`.
    let (n, comps) = unsafe {
        let n = CGColor::number_of_components(Some(&*cg));
        let ptr = CGColor::components(Some(&*cg));
        (n, ptr)
    };
    if comps.is_null() || n == 0 {
        return "#888888".to_owned();
    }
    // SAFETY: `comps` has at least `n` `CGFloat` elements per CoreGraphics contract.
    let slice = unsafe { std::slice::from_raw_parts(comps, n) };
    let (r, g, b) = if n >= 3 {
        (slice[0], slice[1], slice[2])
    } else {
        (slice[0], slice[0], slice[0])
    };
    let to_u8 = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", to_u8(r), to_u8(g), to_u8(b))
}

/// Returns calendar availability status without triggering a permission dialog.
#[must_use]
pub fn calendar_snapshot() -> CalendarSnapshot {
    if !has_calendar_access() {
        return CalendarSnapshot {
            available: false,
            reason: Some("calendar permission required".to_owned()),
            count: 0,
        };
    }
    let count = new_event_store().map_or(0, |store| {
        // SAFETY: `calendarsForEntityType:0` returns `NSArray<EKCalendar *> *`.
        let arr: Retained<NSArray<AnyObject>> =
            unsafe { msg_send![&*store, calendarsForEntityType: 0usize] };
        arr.count() as u64
    });
    CalendarSnapshot {
        available: true,
        reason: None,
        count,
    }
}

/// Lists all EventKit calendars visible to Gary.
pub fn calendar_list() -> Result<Vec<CalendarInfo>, String> {
    if !has_calendar_access() {
        return Err("calendar permission required".to_owned());
    }
    let store = new_event_store().ok_or_else(|| "EventKit unavailable".to_owned())?;
    // SAFETY: `calendarsForEntityType:0` returns `NSArray<EKCalendar *> *`.
    let arr: Retained<NSArray<AnyObject>> =
        unsafe { msg_send![&*store, calendarsForEntityType: 0usize] };
    let mut out = Vec::with_capacity(arr.count());
    for cal in arr.iter() {
        // SAFETY: Standard `EKCalendar` property getters.
        let info = unsafe {
            let id: Option<Retained<NSString>> = msg_send![&*cal, calendarIdentifier];
            let title: Option<Retained<NSString>> = msg_send![&*cal, title];
            let src: Option<Retained<AnyObject>> = msg_send![&*cal, source];
            let st: Option<Retained<NSString>> = match src {
                Some(ref s) => msg_send![&**s, title],
                None => None,
            };
            let cg: *const CGColor = msg_send![&*cal, CGColor];
            CalendarInfo {
                id: id.map(|s| s.to_string()).unwrap_or_default(),
                title: title.map(|s| s.to_string()).unwrap_or_default(),
                color: cgcolor_to_hex(cg),
                source: st.map(|s| s.to_string()).unwrap_or_default(),
            }
        };
        out.push(info);
    }
    Ok(out)
}

/// Queries EventKit events overlapping `[start_ms, end_ms]` (Unix epoch milliseconds).
pub fn calendar_events(start_ms: i64, end_ms: i64) -> Result<Vec<CalendarEvent>, String> {
    if end_ms < start_ms {
        return Ok(Vec::new());
    }
    if !has_calendar_access() {
        return Err("calendar permission required".to_owned());
    }
    let store = new_event_store().ok_or_else(|| "EventKit unavailable".to_owned())?;
    let start_date = NSDate::dateWithTimeIntervalSince1970(start_ms as f64 / 1000.0);
    let end_date = NSDate::dateWithTimeIntervalSince1970(end_ms as f64 / 1000.0);
    // SAFETY: Standard `EKEventStore` predicate and matching query with valid `NSDate` objects.
    let pred: Retained<AnyObject> = unsafe {
        msg_send![
            &*store,
            predicateForEventsWithStartDate: &*start_date,
            endDate: &*end_date,
            calendars: std::ptr::null::<AnyObject>()
        ]
    };
    // SAFETY: `eventsMatchingPredicate:` returns `NSArray<EKEvent *> *` (may be empty).
    let events: Retained<NSArray<AnyObject>> =
        unsafe { msg_send![&*store, eventsMatchingPredicate: &*pred] };
    let mut out = Vec::with_capacity(events.count());
    for ev in events.iter() {
        // SAFETY: Standard `EKEvent` property getters.
        let item = unsafe {
            let id: Option<Retained<NSString>> = msg_send![&*ev, eventIdentifier];
            let title: Option<Retained<NSString>> = msg_send![&*ev, title];
            let location: Option<Retained<NSString>> = msg_send![&*ev, location];
            let all_day: bool = msg_send![&*ev, isAllDay];
            let sdate: Option<Retained<NSDate>> = msg_send![&*ev, startDate];
            let edate: Option<Retained<NSDate>> = msg_send![&*ev, endDate];
            let cal: Option<Retained<AnyObject>> = msg_send![&*ev, calendar];
            let (cal_id, cg) = match cal {
                Some(ref c) => {
                    let cid: Option<Retained<NSString>> = msg_send![&**c, calendarIdentifier];
                    let cg: *const CGColor = msg_send![&**c, CGColor];
                    (cid.map(|s| s.to_string()).unwrap_or_default(), cg)
                }
                None => (String::new(), std::ptr::null()),
            };
            CalendarEvent {
                id: id.map(|s| s.to_string()).unwrap_or_default(),
                calendar: cal_id,
                title: title.map(|s| s.to_string()).unwrap_or_default(),
                start_ms: sdate.map_or(start_ms, |d| (d.timeIntervalSince1970() * 1000.0) as i64),
                end_ms: edate.map_or(end_ms, |d| (d.timeIntervalSince1970() * 1000.0) as i64),
                all_day,
                location: location.map(|s| s.to_string()).filter(|s| !s.is_empty()),
                color: cgcolor_to_hex(cg),
            }
        };
        out.push(item);
    }
    Ok(out)
}
