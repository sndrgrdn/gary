#![allow(unsafe_code)]

//! AirPlay output discovery and selection via Control Center Accessibility (`AXUIElement`).

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::ptr::{NonNull, from_ref, null};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use gary_types::{AirPlayTarget, InvariantViolation};
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{CFArray, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::CGEvent;
use objc2_foundation::NSString;

use crate::audio::local_non_airplay_output_names;
use crate::spi::{self, dlopen_framework, dlsym_fn};

const SOUND_DEVICE_PREFIX: &str = "sound-device-";

enum SlotOutcome<T> {
    Pending,
    Ready(T),
    Aborted,
}

struct FlightSlot<T> {
    outcome: Mutex<SlotOutcome<T>>,
    done: Condvar,
    #[cfg(test)]
    waiters: Mutex<usize>,
    #[cfg(test)]
    waiter_joined: Condvar,
}

impl<T> FlightSlot<T> {
    fn new() -> Self {
        Self {
            outcome: Mutex::new(SlotOutcome::Pending),
            done: Condvar::new(),
            #[cfg(test)]
            waiters: Mutex::new(0),
            #[cfg(test)]
            waiter_joined: Condvar::new(),
        }
    }

    #[cfg(test)]
    fn wait_for_waiters(&self, expected: usize) {
        let mut count = lock_unpoisoned(&self.waiters);
        while *count < expected {
            count = match self.waiter_joined.wait(count) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }

    fn finish(&self, outcome: SlotOutcome<T>) {
        let mut slot = lock_unpoisoned(&self.outcome);
        if matches!(*slot, SlotOutcome::Pending) {
            *slot = outcome;
        }
        self.done.notify_all();
    }
}

enum FlightState<T> {
    Idle,
    Running(Arc<FlightSlot<T>>),
}

struct SingleFlight<T> {
    state: Mutex<FlightState<T>>,
}

struct FlightGuard<'a, T> {
    flight: &'a SingleFlight<T>,
    slot: &'a Arc<FlightSlot<T>>,
    armed: bool,
}

impl<T> Drop for FlightGuard<'_, T> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.flight.detach_if_same(self.slot);
        self.slot.finish(SlotOutcome::Aborted);
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl<T> SingleFlight<T> {
    const fn new() -> Self {
        Self {
            state: Mutex::new(FlightState::Idle),
        }
    }

    fn detach_if_same(&self, slot: &Arc<FlightSlot<T>>) {
        let mut state = lock_unpoisoned(&self.state);
        if matches!(&*state, FlightState::Running(cur) if Arc::ptr_eq(cur, slot)) {
            *state = FlightState::Idle;
        }
    }

    fn invalidate(&self) {
        let detached = {
            let mut state = lock_unpoisoned(&self.state);
            match std::mem::replace(&mut *state, FlightState::Idle) {
                FlightState::Idle => None,
                FlightState::Running(slot) => Some(slot),
            }
        };
        if let Some(slot) = detached {
            slot.finish(SlotOutcome::Aborted);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let state = self
            .state
            .lock()
            .map_err(|_| InvariantViolation::new("SingleFlight", "state lock poisoned"))?;
        match &*state {
            FlightState::Idle => Ok(()),
            FlightState::Running(slot) => {
                let outcome = slot
                    .outcome
                    .lock()
                    .map_err(|_| InvariantViolation::new("SingleFlight", "slot lock poisoned"))?;
                if !matches!(*outcome, SlotOutcome::Pending) {
                    return Err(InvariantViolation::new(
                        "SingleFlight",
                        "running flight slot must be pending",
                    ));
                }
                Ok(())
            }
        }
    }

    #[cfg(test)]
    fn wait_for_waiters(&self, expected: usize) {
        let slot = match &*lock_unpoisoned(&self.state) {
            FlightState::Running(slot) => Arc::clone(slot),
            FlightState::Idle => panic!("expected running flight slot"),
        };
        slot.wait_for_waiters(expected);
    }
}

impl<T: Clone> SingleFlight<T> {
    fn run(&self, f: impl FnOnce() -> T) -> T {
        loop {
            let existing = {
                let mut state = lock_unpoisoned(&self.state);
                match &*state {
                    FlightState::Running(slot) => Ok(Arc::clone(slot)),
                    FlightState::Idle => {
                        let slot = Arc::new(FlightSlot::new());
                        *state = FlightState::Running(Arc::clone(&slot));
                        Err(slot)
                    }
                }
            };
            match existing {
                Ok(slot) => {
                    let mut outcome = lock_unpoisoned(&slot.outcome);
                    while matches!(*outcome, SlotOutcome::Pending) {
                        #[cfg(test)]
                        {
                            *lock_unpoisoned(&slot.waiters) += 1;
                            slot.waiter_joined.notify_all();
                        }
                        outcome = match slot.done.wait(outcome) {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        #[cfg(test)]
                        {
                            *lock_unpoisoned(&slot.waiters) -= 1;
                        }
                    }
                    match &*outcome {
                        SlotOutcome::Ready(value) => return value.clone(),
                        SlotOutcome::Aborted | SlotOutcome::Pending => continue,
                    }
                }
                Err(slot) => {
                    let mut guard = FlightGuard {
                        flight: self,
                        slot: &slot,
                        armed: true,
                    };
                    let value = f();
                    self.detach_if_same(&slot);
                    slot.finish(SlotOutcome::Ready(value.clone()));
                    guard.armed = false;
                    return value;
                }
            }
        }
    }
}

static AIRPLAY_FLIGHT: SingleFlight<Result<Vec<AirPlayTarget>, String>> = SingleFlight::new();

type Ptr = *const c_void;
type MutPtr = *mut c_void;

struct AxFfi {
    ax_sys: Option<unsafe extern "C" fn() -> MutPtr>,
    ax_app: Option<unsafe extern "C" fn(i32) -> MutPtr>,
    ax_attr: Option<unsafe extern "C" fn(Ptr, Ptr, *mut Ptr) -> i32>,
    ax_act: Option<unsafe extern "C" fn(Ptr, Ptr) -> i32>,
    ax_timeout: Option<unsafe extern "C" fn(Ptr, f32) -> i32>,
    cg_post_pid: Option<unsafe extern "C" fn(i32, Ptr)>,
}

static AX_FFI: OnceLock<AxFfi> = OnceLock::new();
static CONTROL_CENTER_LOCK: Mutex<()> = Mutex::new(());

fn ffi() -> &'static AxFfi {
    AX_FFI.get_or_init(|| {
        let ax = dlopen_framework(
            "/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices",
        );
        let cg = dlopen_framework("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics");
        // SAFETY: All symbol names and signatures match Apple ApplicationServices/CoreGraphics headers.
        unsafe {
            AxFfi {
                ax_sys: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementCreateSystemWide"))
                    .flatten(),
                ax_app: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementCreateApplication"))
                    .flatten(),
                ax_attr: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementCopyAttributeValue"))
                    .flatten(),
                ax_act: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementPerformAction"))
                    .flatten(),
                ax_timeout: (!ax.is_null())
                    .then(|| dlsym_fn(ax, "AXUIElementSetMessagingTimeout"))
                    .flatten(),
                cg_post_pid: (!cg.is_null())
                    .then(|| dlsym_fn(cg, "CGEventPostToPid"))
                    .flatten(),
            }
        }
    })
}

struct CloseControlCenter(i32);

impl Drop for CloseControlCenter {
    fn drop(&mut self) {
        let Some(post_pid) = ffi().cg_post_pid else {
            return;
        };
        for down in [true, false] {
            if let Some(ev) = CGEvent::new_keyboard_event(None, 53, down) {
                // SAFETY: `CGEvent` reference address is the exact `CGEventRef` for `CGEventPostToPid`.
                unsafe {
                    post_pid(self.0, from_ref(&*ev).cast());
                }
            }
        }
    }
}

fn ax_attr(el: &CFType, attr: &str) -> Option<CFRetained<CFType>> {
    let key = CFString::from_str(attr);
    let mut out: Ptr = null();
    // SAFETY: Passes valid `AXUIElementRef`, `CFStringRef`, and `+1` `CFTypeRef` out-pointer.
    let ok =
        unsafe { ffi().ax_attr?(from_ref(el).cast(), from_ref(&*key).cast(), &raw mut out) == 0 };
    // SAFETY: `AXUIElementCopyAttributeValue` transfers `+1` ownership on success.
    ok.then(|| NonNull::new(out.cast_mut()).map(|nn| unsafe { CFRetained::from_raw(nn.cast()) }))?
}

fn ax_children(el: &CFType, attr: &str) -> Vec<CFRetained<CFType>> {
    let Some(arr) = ax_attr(el, attr).and_then(|v| v.downcast::<CFArray>().ok()) else {
        return Vec::new();
    };
    (0..arr.count())
        .filter_map(|i| {
            // SAFETY: `i < arr.count()` within valid `CFArray`; `retain` acquires `+1` ownership.
            NonNull::new(unsafe { arr.value_at_index(i) }.cast_mut())
                .map(|nn| unsafe { CFRetained::<CFType>::retain(nn.cast()) })
        })
        .collect()
}

fn ax_press(el: &CFType) {
    if let Some(act) = ffi().ax_act {
        let k = CFString::from_str("AXPress");
        // SAFETY: Passes valid `AXUIElementRef` and `CFStringRef` action name.
        unsafe {
            let _ = act(from_ref(el).cast(), from_ref(&*k).cast());
        }
    }
}

fn ax_id(el: &CFType) -> String {
    ax_attr(el, "AXIdentifier")
        .and_then(|v| v.downcast::<CFString>().ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn ax_find_all(
    el: &CFRetained<CFType>,
    pred: &impl Fn(&CFType) -> bool,
    out: &mut Vec<CFRetained<CFType>>,
) {
    if pred(el) {
        out.push(el.clone());
    }
    for child in ax_children(el, "AXChildren") {
        ax_find_all(&child, pred, out);
    }
}

pub(super) fn parse_sound_device_name(identifier: &str) -> Option<&str> {
    identifier
        .strip_prefix(SOUND_DEVICE_PREFIX)
        .filter(|n| !n.is_empty())
}

pub(super) fn filter_airplay_targets(
    outputs: &[AirPlayTarget],
    local: &BTreeSet<String>,
) -> Vec<AirPlayTarget> {
    outputs
        .iter()
        .filter(|t| !local.contains(&t.name))
        .cloned()
        .collect()
}

fn wait_for_ax<T>(mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    for _ in 0..200 {
        if let Some(val) = probe() {
            return Some(val);
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "Control Center AX automation polls UI appearance at 10ms intervals up to 2s"
        )]
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

fn with_sound_outputs<T>(
    body: impl FnOnce(&[(AirPlayTarget, CFRetained<CFType>)]) -> Result<T, String>,
) -> Result<T, String> {
    if spi::ax_is_trusted() != Some(true) {
        return Err("Accessibility permission required for AirPlay".to_owned());
    }
    let _serial = lock_unpoisoned(&CONTROL_CENTER_LOCK);
    let f = ffi();
    let (create_sys, create_app, set_timeout) = (
        f.ax_sys.ok_or("AXUIElementCreateSystemWide unavailable")?,
        f.ax_app.ok_or("AXUIElementCreateApplication unavailable")?,
        f.ax_timeout
            .ok_or("AXUIElementSetMessagingTimeout unavailable")?,
    );
    let pid_of = |b: &str| {
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(b))
            .firstObject()
            .map(|a| a.processIdentifier())
            .ok_or_else(|| "Control Center is not running".to_owned())
    };
    let (agent_pid, center_pid) = (
        pid_of("com.apple.MenuBarAgent")?,
        pid_of("com.apple.controlcenter")?,
    );
    let wrap = |p: MutPtr, msg: &str| {
        // SAFETY: Caller passes a `+1` retained `AXUIElementRef` (or null).
        NonNull::new(p)
            .map(|nn| unsafe { CFRetained::<CFType>::from_raw(nn.cast()) })
            .ok_or_else(|| msg.to_owned())
    };
    // SAFETY: Creates `+1` system-wide and application `AXUIElementRef` handles and sets 1s timeout.
    let (agent_app, center_app) = unsafe {
        let sys = wrap(create_sys(), "failed to create system-wide AXUIElement")?;
        let _ = set_timeout(from_ref(&*sys).cast(), 1.0);
        (
            wrap(create_app(agent_pid), "failed to create MenuBarAgent AX")?,
            wrap(create_app(center_pid), "failed to create Control Center AX")?,
        )
    };

    let extras =
        ax_attr(&agent_app, "AXExtrasMenuBar").ok_or("Control Center is not in the menu bar")?;
    let mut items = Vec::new();
    ax_find_all(
        &extras,
        &|e| ax_id(e) == "com.apple.menuextra.controlcenter",
        &mut items,
    );
    let menu_item = items
        .first()
        .ok_or("Control Center is not in the menu bar")?;

    let _close = CloseControlCenter(center_pid);
    ax_press(menu_item);

    let sound = wait_for_ax(|| {
        let mut found = Vec::new();
        for win in ax_children(&center_app, "AXWindows") {
            ax_find_all(&win, &|e| ax_id(e) == "module-Sound", &mut found);
        }
        found.into_iter().next()
    })
    .ok_or("Control Center has no Sound control; add it with Edit Controls in Control Center")?;
    ax_press(&sound);

    let rows = wait_for_ax(|| {
        let mut matched = Vec::new();
        for win in ax_children(&center_app, "AXWindows") {
            ax_find_all(
                &win,
                &|e| ax_id(e).starts_with(SOUND_DEVICE_PREFIX),
                &mut matched,
            );
        }
        let rows: Vec<_> = matched
            .into_iter()
            .filter_map(|el| {
                let name = parse_sound_device_name(&ax_id(&el))?.to_owned();
                let selected = ax_attr(&el, "AXValue")
                    .and_then(|v| v.downcast::<CFNumber>().ok())
                    .and_then(|n| n.as_i64())
                    == Some(1);
                Some((AirPlayTarget { name, selected }, el))
            })
            .collect();
        (!rows.is_empty()).then_some(rows)
    })
    .ok_or("Control Center did not list its sound outputs")?;
    body(&rows)
}

/// Detaches any in-flight AirPlay probe so waiting and subsequent callers re-probe fresh output state.
pub(crate) fn invalidate_inflight() {
    AIRPLAY_FLIGHT.invalidate();
}

/// Lists available AirPlay targets by automating Control Center's Sound module via Accessibility.
pub fn airplay_targets() -> Result<Vec<AirPlayTarget>, String> {
    AIRPLAY_FLIGHT.run(|| {
        let local = local_non_airplay_output_names();
        with_sound_outputs(|rows| {
            let outputs: Vec<AirPlayTarget> = rows.iter().map(|(t, _)| t.clone()).collect();
            Ok(filter_airplay_targets(&outputs, &local))
        })
    })
}

/// Selects the named AirPlay speaker via Control Center's Sound module.
pub fn select_airplay(name: &str) -> Result<(), String> {
    let result = with_sound_outputs(|rows| {
        let Some((target, el)) = rows.iter().find(|(t, _)| t.name == name) else {
            return Err(format!("Control Center has no sound output {name}"));
        };
        if !target.selected {
            ax_press(el);
        }
        Ok(())
    });
    if result.is_ok() {
        AIRPLAY_FLIGHT.invalidate();
        crate::audio::invalidate_cache();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tear_pbt::prelude::*;

    struct Gate {
        open: Mutex<bool>,
        cv: Condvar,
    }

    impl Gate {
        const fn new() -> Self {
            Self {
                open: Mutex::new(false),
                cv: Condvar::new(),
            }
        }

        fn wait(&self) {
            let mut open = lock_unpoisoned(&self.open);
            while !*open {
                open = match self.cv.wait(open) {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
            }
        }

        fn open(&self) {
            let mut open = lock_unpoisoned(&self.open);
            *open = true;
            self.cv.notify_all();
        }
    }

    #[test]
    fn airplay_helpers_parse_and_filter_local_devices() {
        assert_eq!(
            parse_sound_device_name("sound-device-Living Room"),
            Some("Living Room")
        );
        assert_eq!(parse_sound_device_name("sound-device-"), None);
        assert_eq!(parse_sound_device_name("module-Sound"), None);
        let local: BTreeSet<String> = ["MacBook Pro Speakers".to_owned()].into_iter().collect();
        let outputs = vec![
            AirPlayTarget {
                name: "MacBook Pro Speakers".to_owned(),
                selected: true,
            },
            AirPlayTarget {
                name: "HomePod".to_owned(),
                selected: false,
            },
        ];
        let filtered = filter_airplay_targets(&outputs, &local);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "HomePod");
    }

    #[test]
    fn airplay_single_flight_fetches_fresh_on_sequential_calls() {
        let flight = SingleFlight::new();
        let calls = AtomicUsize::new(0);
        let sample = vec![AirPlayTarget {
            name: "HomePod".to_owned(),
            selected: false,
        }];

        let first = flight.run(|| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(sample.clone())
        });
        assert_eq!(first, Ok(sample));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let second = flight.run(|| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("unavailable".to_owned())
        });
        assert_eq!(second, Err("unavailable".to_owned()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let third = flight.run(|| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        });
        assert_eq!(third, Ok(Vec::new()));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(flight.check_invariants().is_ok());
    }

    #[test]
    fn airplay_single_flight_coalesces_concurrent_calls() {
        let flight = Arc::new(SingleFlight::<Result<Vec<AirPlayTarget>, String>>::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Gate::new());
        let release = Arc::new(Gate::new());
        let sample = vec![AirPlayTarget {
            name: "Living Room".to_owned(),
            selected: true,
        }];

        let leader = {
            let flight = Arc::clone(&flight);
            let calls = Arc::clone(&calls);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            let sample = sample.clone();
            std::thread::spawn(move || {
                flight.run(|| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    entered.open();
                    release.wait();
                    Ok(sample)
                })
            })
        };

        entered.wait();
        assert!(flight.check_invariants().is_ok());
        let follower = {
            let flight = Arc::clone(&flight);
            let calls = Arc::clone(&calls);
            std::thread::spawn(move || {
                flight.run(|| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err("follower should coalesce".to_owned())
                })
            })
        };

        flight.wait_for_waiters(1);
        assert!(flight.check_invariants().is_ok());
        release.open();
        assert_eq!(leader.join().expect("leader joins"), Ok(sample.clone()));
        assert_eq!(follower.join().expect("follower joins"), Ok(sample));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(flight.check_invariants().is_ok());

        let next = flight.run(|| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        });
        assert_eq!(next, Ok(Vec::new()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(flight.check_invariants().is_ok());
    }

    #[test]
    fn airplay_single_flight_recovers_after_leader_panic() {
        let flight = Arc::new(SingleFlight::<Result<Vec<AirPlayTarget>, String>>::new());
        let entered = Arc::new(Gate::new());
        let release = Arc::new(Gate::new());
        let sample = vec![AirPlayTarget {
            name: "Studio".to_owned(),
            selected: false,
        }];

        let leader = {
            let flight = Arc::clone(&flight);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            std::thread::spawn(move || {
                flight.run(|| {
                    entered.open();
                    release.wait();
                    panic!("simulated AX panic");
                })
            })
        };

        entered.wait();
        let follower = {
            let flight = Arc::clone(&flight);
            let sample = sample.clone();
            std::thread::spawn(move || flight.run(|| Ok(sample)))
        };

        flight.wait_for_waiters(1);
        release.open();
        assert!(leader.join().is_err());
        assert_eq!(follower.join().expect("follower joins"), Ok(sample));
        assert!(flight.check_invariants().is_ok());
    }

    #[test]
    fn airplay_single_flight_invalidate_detaches_inflight_probe() {
        let flight = Arc::new(SingleFlight::<Result<Vec<AirPlayTarget>, String>>::new());
        let entered = Arc::new(Gate::new());
        let release = Arc::new(Gate::new());
        let stale = vec![AirPlayTarget {
            name: "HomePod".to_owned(),
            selected: true,
        }];
        let fresh = vec![AirPlayTarget {
            name: "HomePod".to_owned(),
            selected: false,
        }];

        let leader = {
            let flight = Arc::clone(&flight);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            let stale = stale.clone();
            std::thread::spawn(move || {
                flight.run(|| {
                    entered.open();
                    release.wait();
                    Ok(stale)
                })
            })
        };

        entered.wait();
        let waiter = {
            let flight = Arc::clone(&flight);
            let fresh = fresh.clone();
            std::thread::spawn(move || flight.run(|| Ok(fresh)))
        };

        flight.wait_for_waiters(1);
        flight.invalidate();
        assert!(flight.check_invariants().is_ok());

        assert_eq!(waiter.join().expect("waiter joins"), Ok(fresh));

        release.open();
        assert_eq!(leader.join().expect("leader joins"), Ok(stale));
        assert!(flight.check_invariants().is_ok());
    }

    #[tear_pbt::test]
    fn parse_sound_device_name_prefix_contract_holds() {
        let suffix_gen = gens::constant_from([
            "",
            "HomePod",
            "Living Room",
            "sound-device-",
            "sound-device-Office",
            " ",
            "-",
            "USB DAC (2)",
        ]);
        let bad_prefix_gen = gens::constant_from([
            "",
            "sound-device",
            "SOUND-DEVICE-",
            "sound_device-",
            " sound-device-",
            "module-Sound",
            "device-",
        ]);
        property(
            gens::tuple((suffix_gen, bad_prefix_gen)),
            |_cx, (suffix, bad_prefix)| {
                let prefixed = format!("{SOUND_DEVICE_PREFIX}{suffix}");
                if suffix.is_empty() {
                    prop_assert_eq!(parse_sound_device_name(&prefixed), None);
                } else {
                    prop_assert_eq!(parse_sound_device_name(&prefixed), Some(suffix));
                }

                let nested = format!("{SOUND_DEVICE_PREFIX}{SOUND_DEVICE_PREFIX}{suffix}");
                let expected_nested = format!("{SOUND_DEVICE_PREFIX}{suffix}");
                prop_assert_eq!(
                    parse_sound_device_name(&nested),
                    Some(expected_nested.as_str())
                );

                let rejected = format!("{bad_prefix}{suffix}");
                if !rejected.starts_with(SOUND_DEVICE_PREFIX) {
                    prop_assert_eq!(parse_sound_device_name(&rejected), None);
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn filter_airplay_targets_preserves_order_excludes_local_and_is_idempotent() {
        let name_gen = gens::constant_from([
            "MacBook Pro Speakers",
            "HomePod",
            "Living Room",
            "Studio Display",
            "Office TV",
            "AirPods Max",
        ]);
        let target_gen =
            gens::tuple((name_gen.clone(), gens::bool())).map(|(name, selected)| AirPlayTarget {
                name: name.to_owned(),
                selected,
            });
        let local_gen = gens::vec(name_gen, 0..=6).map(|names| {
            names
                .into_iter()
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        });
        property(
            gens::tuple((gens::vec(target_gen, 0..=12), local_gen)),
            |_cx, (outputs, local)| {
                let filtered = filter_airplay_targets(&outputs, &local);
                for target in &filtered {
                    prop_assert!(!local.contains(&target.name));
                }

                let expected: Vec<AirPlayTarget> = outputs
                    .iter()
                    .filter(|t| !local.contains(&t.name))
                    .cloned()
                    .collect();
                prop_assert_eq!(&filtered, &expected);

                let twice = filter_airplay_targets(&filtered, &local);
                prop_assert_eq!(twice, filtered);
            },
        )
        .check();
    }
}
