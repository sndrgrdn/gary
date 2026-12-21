//! Bounded non-blocking host-command runner for Wasm plugin slots with `(SlotKey, VmId)`
//! pairing, single-flight scan deduplication, panic-safe cleanup, and deterministic test mode.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gary_core::VmId;
use gary_types::{
    AirPlayTarget, CapabilityName, InvariantViolation, Platform, SlotKey, WifiNetwork, ensure,
};

use crate::driver::state::{WakeSlot, fire_wake};

const MAX_ASYNC_TASKS: usize = 8;

type WaiterList = Arc<Mutex<Vec<(SlotKey, VmId)>>>;
type CompletionQueue = Arc<Mutex<Vec<WasmAsyncCompletion>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AsyncMode {
    Synchronous,
    Background,
}

pub(crate) enum WasmAsyncOutcome {
    WifiScan(Result<Vec<WifiNetwork>, String>),
    AirplayTargets(Result<Vec<AirPlayTarget>, String>),
    ActionResult {
        label: &'static str,
        refresh: Option<CapabilityName>,
        result: Result<(), String>,
    },
}

pub(crate) struct WasmAsyncCompletion {
    pub slot: SlotKey,
    pub vm_id: VmId,
    pub outcome: WasmAsyncOutcome,
}

fn lock_unpoison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn push_completion(
    completions: &CompletionQueue,
    slot: SlotKey,
    vm_id: VmId,
    outcome: WasmAsyncOutcome,
) {
    lock_unpoison(completions).push(WasmAsyncCompletion {
        slot,
        vm_id,
        outcome,
    });
}

fn drain_waiters_into(
    waiters: &WaiterList,
    completions: &CompletionQueue,
    mut build_outcome: impl FnMut() -> WasmAsyncOutcome,
) {
    let drained = std::mem::take(&mut *lock_unpoison(waiters));
    if drained.is_empty() {
        return;
    }
    let mut out = lock_unpoison(completions);
    for (slot, vm_id) in drained {
        out.push(WasmAsyncCompletion {
            slot,
            vm_id,
            outcome: build_outcome(),
        });
    }
}

struct PanicWaiterDrain {
    waiters: WaiterList,
    completions: CompletionQueue,
    build_err: fn(String) -> WasmAsyncOutcome,
}

struct InFlightGuard {
    in_flight: Arc<AtomicUsize>,
    wake: WakeSlot,
    panic_waiters: Option<PanicWaiterDrain>,
    completed: bool,
}

impl InFlightGuard {
    fn new(in_flight: Arc<AtomicUsize>, wake: WakeSlot) -> Self {
        Self {
            in_flight,
            wake,
            panic_waiters: None,
            completed: false,
        }
    }

    fn with_waiters(
        in_flight: Arc<AtomicUsize>,
        wake: WakeSlot,
        waiters: WaiterList,
        completions: CompletionQueue,
        build_err: fn(String) -> WasmAsyncOutcome,
    ) -> Self {
        Self {
            in_flight,
            wake,
            panic_waiters: Some(PanicWaiterDrain {
                waiters,
                completions,
                build_err,
            }),
            completed: false,
        }
    }

    fn finish(mut self) {
        self.completed = true;
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if !self.completed
            && let Some(drain) = self.panic_waiters.take()
        {
            drain_waiters_into(&drain.waiters, &drain.completions, || {
                (drain.build_err)("async host task panicked".to_owned())
            });
        }
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
        fire_wake(&self.wake);
    }
}

pub(crate) struct WasmAsyncRunner {
    mode: AsyncMode,
    completions: CompletionQueue,
    wifi_scan_waiters: WaiterList,
    airplay_waiters: WaiterList,
    in_flight: Arc<AtomicUsize>,
    wake: WakeSlot,
    handles: Vec<std::thread::JoinHandle<()>>,
}

struct SingleFlightSpec<T> {
    waiters: WaiterList,
    thread_name: &'static str,
    label: &'static str,
    wrap: fn(Result<T, String>) -> WasmAsyncOutcome,
    wrap_err: fn(String) -> WasmAsyncOutcome,
}

impl WasmAsyncRunner {
    pub(crate) fn new(wake: WakeSlot) -> Self {
        Self {
            mode: AsyncMode::Synchronous,
            completions: Arc::new(Mutex::new(Vec::new())),
            wifi_scan_waiters: Arc::new(Mutex::new(Vec::new())),
            airplay_waiters: Arc::new(Mutex::new(Vec::new())),
            in_flight: Arc::new(AtomicUsize::new(0)),
            wake,
            handles: Vec::new(),
        }
    }

    pub(crate) fn set_background(&mut self, enabled: bool) {
        self.mode = if enabled {
            AsyncMode::Background
        } else {
            AsyncMode::Synchronous
        };
    }

    pub(crate) fn has_pending(&self) -> bool {
        !lock_unpoison(&self.completions).is_empty()
    }

    pub(crate) fn drain(&self) -> Vec<WasmAsyncCompletion> {
        std::mem::take(&mut *lock_unpoison(&self.completions))
    }

    pub(crate) fn purge_slot(&self, slot: &SlotKey) {
        lock_unpoison(&self.completions).retain(|item| &item.slot != slot);
        lock_unpoison(&self.wifi_scan_waiters).retain(|(s, _)| s != slot);
        lock_unpoison(&self.airplay_waiters).retain(|(s, _)| s != slot);
    }

    pub(crate) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let count = self.in_flight.load(Ordering::Acquire);
        ensure(count <= MAX_ASYNC_TASKS, "WasmAsyncRunner", || {
            format!("in_flight async tasks {count} exceeds cap {MAX_ASYNC_TASKS}")
        })
    }

    fn prune_finished_handles(&mut self) {
        self.handles.retain(|h| !h.is_finished());
    }

    fn try_acquire_slot(&self) -> bool {
        let mut cur = self.in_flight.load(Ordering::Acquire);
        loop {
            if cur >= MAX_ASYNC_TASKS {
                return false;
            }
            match self.in_flight.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
    }

    fn run_single_flight<T: Clone + Send + 'static>(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        spec: SingleFlightSpec<T>,
        fetch: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) {
        let SingleFlightSpec {
            waiters,
            thread_name,
            label,
            wrap,
            wrap_err,
        } = spec;
        if self.mode == AsyncMode::Synchronous {
            push_completion(&self.completions, slot, vm_id, wrap(fetch()));
            fire_wake(&self.wake);
            return;
        }
        self.prune_finished_handles();
        let target = (slot, vm_id);
        let first_waiter = {
            let mut list = lock_unpoison(&waiters);
            let was_empty = list.is_empty();
            if !list.contains(&target) {
                list.push(target);
            }
            was_empty
        };
        if !first_waiter {
            return;
        }
        if !self.try_acquire_slot() {
            drain_waiters_into(&waiters, &self.completions, || {
                wrap_err("too many concurrent async host tasks".to_owned())
            });
            fire_wake(&self.wake);
            return;
        }
        let completions = Arc::clone(&self.completions);
        let thread_waiters = Arc::clone(&waiters);
        let wake = Arc::clone(&self.wake);
        let in_flight = Arc::clone(&self.in_flight);
        match std::thread::Builder::new()
            .name(thread_name.to_owned())
            .spawn(move || {
                let guard = InFlightGuard::with_waiters(
                    in_flight,
                    wake,
                    Arc::clone(&thread_waiters),
                    Arc::clone(&completions),
                    wrap_err,
                );
                let result = fetch();
                drain_waiters_into(&thread_waiters, &completions, || wrap(result.clone()));
                guard.finish();
            }) {
            Ok(handle) => self.handles.push(handle),
            Err(err) => {
                self.in_flight.fetch_sub(1, Ordering::AcqRel);
                let msg = format!("{label} thread failed: {err}");
                drain_waiters_into(&waiters, &self.completions, || wrap_err(msg.clone()));
                fire_wake(&self.wake);
            }
        }
    }

    pub(crate) fn run_wifi_scan(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        platform: Arc<dyn Platform>,
    ) {
        self.run_single_flight(
            slot,
            vm_id,
            SingleFlightSpec {
                waiters: Arc::clone(&self.wifi_scan_waiters),
                thread_name: "gary-wifi-scan",
                label: "wifi scan",
                wrap: WasmAsyncOutcome::WifiScan,
                wrap_err: |msg| WasmAsyncOutcome::WifiScan(Err(msg)),
            },
            move || platform.wifi_scan(),
        );
    }

    pub(crate) fn run_load_airplay(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        platform: Arc<dyn Platform>,
    ) {
        self.run_single_flight(
            slot,
            vm_id,
            SingleFlightSpec {
                waiters: Arc::clone(&self.airplay_waiters),
                thread_name: "gary-airplay-load",
                label: "airplay load",
                wrap: WasmAsyncOutcome::AirplayTargets,
                wrap_err: |msg| WasmAsyncOutcome::AirplayTargets(Err(msg)),
            },
            move || platform.airplay_targets(),
        );
    }

    pub(crate) fn run_action(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        label: &'static str,
        refresh: Option<CapabilityName>,
        task: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        if self.mode == AsyncMode::Synchronous {
            push_completion(
                &self.completions,
                slot,
                vm_id,
                WasmAsyncOutcome::ActionResult {
                    label,
                    refresh,
                    result: task(),
                },
            );
            fire_wake(&self.wake);
            return;
        }
        self.prune_finished_handles();
        if !self.try_acquire_slot() {
            push_completion(
                &self.completions,
                slot,
                vm_id,
                WasmAsyncOutcome::ActionResult {
                    label,
                    refresh,
                    result: Err("too many concurrent async host tasks".to_owned()),
                },
            );
            fire_wake(&self.wake);
            return;
        }
        let completions = Arc::clone(&self.completions);
        let wake = Arc::clone(&self.wake);
        let in_flight = Arc::clone(&self.in_flight);
        let slot_for_thread = slot.clone();
        match std::thread::Builder::new()
            .name(format!("gary-{label}"))
            .spawn(move || {
                let guard = InFlightGuard::new(in_flight, wake);
                let result = task();
                push_completion(
                    &completions,
                    slot_for_thread,
                    vm_id,
                    WasmAsyncOutcome::ActionResult {
                        label,
                        refresh,
                        result,
                    },
                );
                guard.finish();
            }) {
            Ok(handle) => self.handles.push(handle),
            Err(err) => {
                self.in_flight.fetch_sub(1, Ordering::AcqRel);
                push_completion(
                    &self.completions,
                    slot,
                    vm_id,
                    WasmAsyncOutcome::ActionResult {
                        label,
                        refresh,
                        result: Err(format!("{label} thread failed: {err}")),
                    },
                );
                fire_wake(&self.wake);
            }
        }
    }
}
