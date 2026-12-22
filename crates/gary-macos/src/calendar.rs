#![allow(unsafe_code)]

//! Native macOS `EventKit.framework` calendar snapshot and access prompt backend.

use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use block2::RcBlock;
use gary_types::{CalendarEvent, CalendarSnapshot, PermissionState, extract_meeting_url};
use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_core_graphics::CGColor;
use objc2_foundation::{NSArray, NSString};

const EK_ENTITY_TYPE_EVENT: usize = 0;
const MAX_EVENTS: usize = 32;
const LOOKBACK_SECS: f64 = 15.0 * 60.0;
const LOOKAHEAD_SECS: f64 = 48.0 * 3600.0;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[link(name = "EventKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorGetNumberOfComponents(color: *const CGColor) -> usize;
    fn CGColorGetComponents(color: *const CGColor) -> *const f64;
}

fn authorization_state() -> PermissionState {
    let Some(cls) = AnyClass::get(c"EKEventStore") else {
        return PermissionState::Unavailable;
    };
    // SAFETY: Standard EventKit class method returning `EKAuthorizationStatus` (`isize`).
    let status: isize =
        unsafe { msg_send![cls, authorizationStatusForEntityType: EK_ENTITY_TYPE_EVENT] };
    match status {
        3 => PermissionState::Granted,
        1 | 2 | 4 => PermissionState::Denied,
        _ => PermissionState::NotDetermined,
    }
}

/// Prompts the user for full calendar read access and waits up to [`REQUEST_TIMEOUT`].
pub fn request_calendar_access() -> PermissionState {
    let cur = authorization_state();
    if cur == PermissionState::Granted || cur == PermissionState::Unavailable {
        return cur;
    }
    autoreleasepool(|_| {
        let Some(cls) = AnyClass::get(c"EKEventStore") else {
            return PermissionState::Unavailable;
        };
        // SAFETY: Standard `EKEventStore` allocation.
        let store: Option<Retained<AnyObject>> = unsafe { msg_send![cls, new] };
        let Some(store) = store else {
            return PermissionState::Unavailable;
        };
        let done = Arc::new((Mutex::new(None::<bool>), Condvar::new()));
        let done_cb = Arc::clone(&done);
        let block = RcBlock::new(move |granted: Bool, _err: *mut AnyObject| {
            let guard = done_cb.0.lock();
            if let Ok(mut slot) = guard {
                *slot = Some(granted.as_bool());
                done_cb.1.notify_all();
            }
        });
        // SAFETY: Checks selector availability before calling modern macOS 14+ full-access API.
        let has_full: bool = unsafe {
            msg_send![
                &*store,
                respondsToSelector: objc2::sel!(requestFullAccessToEventsWithCompletion:)
            ]
        };
        // SAFETY: Valid `EKEventStore` instance and retained `RcBlock` completion callback.
        unsafe {
            if has_full {
                let _: () = msg_send![&*store, requestFullAccessToEventsWithCompletion: &*block];
            } else {
                let _: () = msg_send![
                    &*store,
                    requestAccessToEntityType: EK_ENTITY_TYPE_EVENT,
                    completion: &*block
                ];
            }
        }
        let guard = done.0.lock();
        if let Ok(slot) = guard {
            drop(
                done.1
                    .wait_timeout_while(slot, REQUEST_TIMEOUT, |v| v.is_none()),
            );
        }
        authorization_state()
    })
}

fn nsstring_to_option(obj: *const AnyObject) -> Option<String> {
    if obj.is_null() {
        return None;
    }
    // SAFETY: Caller passes a borrowed `NSString*` (or null checked above).
    let s: &NSString = unsafe { &*obj.cast::<NSString>() };
    let owned = s.to_string();
    let trimmed = owned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn cgcolor_to_rgb(cg_color: *const c_void) -> Option<[u8; 3]> {
    if cg_color.is_null() {
        return None;
    }
    let color = cg_color.cast::<CGColor>();
    // SAFETY: Caller passes a borrowed `CGColorRef` valid during autoreleasepool.
    let count = unsafe { CGColorGetNumberOfComponents(color) };
    // SAFETY: `CGColorGetComponents` returns pointer to `count` `CGFloat`s.
    let comps = unsafe { CGColorGetComponents(color) };
    if comps.is_null() || count == 0 {
        return None;
    }
    // SAFETY: Bounded pointer reads validated by `count`.
    let (r, g, b) = unsafe {
        if count >= 3 {
            (*comps, *comps.add(1), *comps.add(2))
        } else {
            let gray = *comps;
            (gray, gray, gray)
        }
    };
    let to_u8 = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some([to_u8(r), to_u8(g), to_u8(b)])
}

/// Reads upcoming calendar events from `[now - 15m, now + 48h]` via EventKit.
pub fn calendar_snapshot() -> CalendarSnapshot {
    let permission = authorization_state();
    if permission != PermissionState::Granted {
        return CalendarSnapshot {
            permission,
            events: Vec::new(),
        };
    }
    autoreleasepool(|_| {
        let Some(store_cls) = AnyClass::get(c"EKEventStore") else {
            return CalendarSnapshot {
                permission: PermissionState::Unavailable,
                events: Vec::new(),
            };
        };
        let Some(date_cls) = AnyClass::get(c"NSDate") else {
            return CalendarSnapshot {
                permission,
                events: Vec::new(),
            };
        };
        // SAFETY: Standard `EKEventStore` allocation inside autoreleasepool.
        let store: Option<Retained<AnyObject>> = unsafe { msg_send![store_cls, new] };
        // SAFETY: Standard `NSDate` construction for lookback bound.
        let start_date: Option<Retained<AnyObject>> =
            unsafe { msg_send![date_cls, dateWithTimeIntervalSinceNow: -LOOKBACK_SECS] };
        // SAFETY: Standard `NSDate` construction for lookahead bound.
        let end_date: Option<Retained<AnyObject>> =
            unsafe { msg_send![date_cls, dateWithTimeIntervalSinceNow: LOOKAHEAD_SECS] };
        let (Some(store), Some(start_date), Some(end_date)) = (store, start_date, end_date) else {
            return CalendarSnapshot {
                permission,
                events: Vec::new(),
            };
        };
        // SAFETY: Queries all event calendars using valid start/end `NSDate` bounds.
        let events_ptr: *const AnyObject = unsafe {
            let pred: Option<Retained<AnyObject>> = msg_send![
                &*store,
                predicateForEventsWithStartDate: &*start_date,
                endDate: &*end_date,
                calendars: std::ptr::null::<AnyObject>()
            ];
            let Some(pred) = pred else {
                return CalendarSnapshot {
                    permission,
                    events: Vec::new(),
                };
            };
            msg_send![&*store, eventsMatchingPredicate: &*pred]
        };
        let mut events = Vec::new();
        if !events_ptr.is_null() {
            // SAFETY: `eventsMatchingPredicate:` returns `NSArray<EKEvent*>*`.
            let arr: &NSArray<AnyObject> = unsafe { &*events_ptr.cast::<NSArray<AnyObject>>() };
            for i in 0..arr.len() {
                let ev = arr.objectAtIndex(i);
                // SAFETY: Standard `EKEvent` read-only properties inside autoreleasepool.
                unsafe {
                    let id_ptr: *const AnyObject = msg_send![&*ev, eventIdentifier];
                    let title_ptr: *const AnyObject = msg_send![&*ev, title];
                    let location_ptr: *const AnyObject = msg_send![&*ev, location];
                    let notes_ptr: *const AnyObject = msg_send![&*ev, notes];
                    let url_obj: *const AnyObject = msg_send![&*ev, URL];
                    let url_str_ptr: *const AnyObject = if url_obj.is_null() {
                        std::ptr::null()
                    } else {
                        msg_send![url_obj, absoluteString]
                    };
                    let start_obj: *const AnyObject = msg_send![&*ev, startDate];
                    let end_obj: *const AnyObject = msg_send![&*ev, endDate];
                    if start_obj.is_null() || end_obj.is_null() {
                        continue;
                    }
                    let start_secs: f64 = msg_send![start_obj, timeIntervalSince1970];
                    let end_secs: f64 = msg_send![end_obj, timeIntervalSince1970];
                    let all_day: bool = msg_send![&*ev, isAllDay];
                    let cal_obj: *const AnyObject = msg_send![&*ev, calendar];
                    let (calendar_name, calendar_color) = if cal_obj.is_null() {
                        ("Calendar".to_owned(), None)
                    } else {
                        let cname_ptr: *const AnyObject = msg_send![cal_obj, title];
                        let cg_ptr: *const c_void = msg_send![cal_obj, CGColor];
                        (
                            nsstring_to_option(cname_ptr).unwrap_or_else(|| "Calendar".to_owned()),
                            cgcolor_to_rgb(cg_ptr),
                        )
                    };
                    let title =
                        nsstring_to_option(title_ptr).unwrap_or_else(|| "(No Title)".to_owned());
                    let location = nsstring_to_option(location_ptr);
                    let notes = nsstring_to_option(notes_ptr);
                    let url_str = nsstring_to_option(url_str_ptr);
                    let meeting_url = extract_meeting_url(
                        url_str.as_deref(),
                        location.as_deref(),
                        notes.as_deref(),
                    );
                    let id = nsstring_to_option(id_ptr)
                        .unwrap_or_else(|| format!("{start_secs:.0}:{title}"));
                    events.push(CalendarEvent {
                        id,
                        title,
                        calendar_name,
                        calendar_color,
                        start_unix: start_secs.round() as i64,
                        end_unix: end_secs.round() as i64,
                        all_day,
                        location,
                        meeting_url,
                    });
                }
            }
        }
        events.sort_by(|a, b| {
            a.start_unix
                .cmp(&b.start_unix)
                .then_with(|| a.end_unix.cmp(&b.end_unix))
                .then_with(|| a.title.cmp(&b.title))
        });
        events.truncate(MAX_EVENTS);
        CalendarSnapshot { permission, events }
    })
}
