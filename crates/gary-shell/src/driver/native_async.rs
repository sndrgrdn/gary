//! Bounded non-blocking async host-effect runner for native `GaryPlugin` slots.
//!
//! Every dispatched request carries its [`RequestId`] so completions (both `Ok` and `Err`,
//! including capacity rejection, thread-spawn failure, and task panics) always return to the
//! requesting plugin slot via `DynPluginSlot::dispatch_async`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gary_core::VmId;
use gary_plugin_sdk::{AsyncResult, RequestId};
use gary_types::{CapabilityName, InvariantViolation, Platform, SlotKey, ensure};

use crate::driver::state::{WakeSlot, fire_wake};

const MAX_ASYNC_TASKS: usize = 8;

type Waiter = (SlotKey, VmId, RequestId);
type WaiterList = Arc<Mutex<Vec<Waiter>>>;
type CompletionQueue = Arc<Mutex<Vec<NativeAsyncCompletion>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AsyncMode {
    Synchronous,
    Background,
}

pub(crate) struct NativeAsyncCompletion {
    pub slot: SlotKey,
    pub vm_id: VmId,
    pub id: RequestId,
    pub refresh: Option<CapabilityName>,
    pub result: Result<AsyncResult, String>,
}

fn lock_unpoison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn push_completion(
    completions: &CompletionQueue,
    slot: SlotKey,
    vm_id: VmId,
    id: RequestId,
    refresh: Option<CapabilityName>,
    result: Result<AsyncResult, String>,
) {
    lock_unpoison(completions).push(NativeAsyncCompletion {
        slot,
        vm_id,
        id,
        refresh,
        result,
    });
}

fn drain_waiters_into(
    waiters: &WaiterList,
    completions: &CompletionQueue,
    refresh: Option<CapabilityName>,
    mut build_result: impl FnMut() -> Result<AsyncResult, String>,
) {
    let drained = std::mem::take(&mut *lock_unpoison(waiters));
    if drained.is_empty() {
        return;
    }
    let mut out = lock_unpoison(completions);
    for (slot, vm_id, id) in drained {
        out.push(NativeAsyncCompletion {
            slot,
            vm_id,
            id,
            refresh,
            result: build_result(),
        });
    }
}

struct PanicWaiterDrain {
    waiters: WaiterList,
    completions: CompletionQueue,
    refresh: Option<CapabilityName>,
}

struct InFlightGuard {
    in_flight: Arc<AtomicUsize>,
    wake: WakeSlot,
    panic_waiters: Option<PanicWaiterDrain>,
    panic_single: Option<(CompletionQueue, Waiter, Option<CapabilityName>)>,
    completed: bool,
}

impl InFlightGuard {
    fn new_single(
        in_flight: Arc<AtomicUsize>,
        wake: WakeSlot,
        completions: CompletionQueue,
        waiter: Waiter,
        refresh: Option<CapabilityName>,
    ) -> Self {
        Self {
            in_flight,
            wake,
            panic_waiters: None,
            panic_single: Some((completions, waiter, refresh)),
            completed: false,
        }
    }

    fn with_waiters(
        in_flight: Arc<AtomicUsize>,
        wake: WakeSlot,
        waiters: WaiterList,
        completions: CompletionQueue,
        refresh: Option<CapabilityName>,
    ) -> Self {
        Self {
            in_flight,
            wake,
            panic_waiters: Some(PanicWaiterDrain {
                waiters,
                completions,
                refresh,
            }),
            panic_single: None,
            completed: false,
        }
    }

    fn finish(mut self) {
        self.completed = true;
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if !self.completed {
            if let Some(drain) = self.panic_waiters.take() {
                drain_waiters_into(&drain.waiters, &drain.completions, drain.refresh, || {
                    Err("async host task panicked".to_owned())
                });
            }
            if let Some((completions, (slot, vm_id, id), refresh)) = self.panic_single.take() {
                push_completion(
                    &completions,
                    slot,
                    vm_id,
                    id,
                    refresh,
                    Err("async host task panicked".to_owned()),
                );
            }
        }
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
        fire_wake(&self.wake);
    }
}

pub(crate) struct NativeAsyncRunner {
    mode: AsyncMode,
    completions: CompletionQueue,
    wifi_scan_waiters: WaiterList,
    airplay_waiters: WaiterList,
    in_flight: Arc<AtomicUsize>,
    wake: WakeSlot,
    handles: Vec<std::thread::JoinHandle<()>>,
}

struct SingleFlightSpec {
    waiters: WaiterList,
    thread_name: &'static str,
    label: &'static str,
    refresh: Option<CapabilityName>,
}

impl NativeAsyncRunner {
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

    pub(crate) fn drain(&self) -> Vec<NativeAsyncCompletion> {
        std::mem::take(&mut *lock_unpoison(&self.completions))
    }

    pub(crate) fn purge_slot(&self, slot: &SlotKey) {
        lock_unpoison(&self.completions).retain(|item| &item.slot != slot);
        lock_unpoison(&self.wifi_scan_waiters).retain(|(s, _, _)| s != slot);
        lock_unpoison(&self.airplay_waiters).retain(|(s, _, _)| s != slot);
    }

    pub(crate) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let count = self.in_flight.load(Ordering::Acquire);
        ensure(count <= MAX_ASYNC_TASKS, "NativeAsyncRunner", || {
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

    fn run_single_flight(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        id: RequestId,
        spec: SingleFlightSpec,
        fetch: impl FnOnce() -> Result<AsyncResult, String> + Send + 'static,
    ) {
        let SingleFlightSpec {
            waiters,
            thread_name,
            label,
            refresh,
        } = spec;
        if self.mode == AsyncMode::Synchronous {
            push_completion(&self.completions, slot, vm_id, id, refresh, fetch());
            fire_wake(&self.wake);
            return;
        }
        self.prune_finished_handles();
        let target = (slot, vm_id, id);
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
            drain_waiters_into(&waiters, &self.completions, refresh, || {
                Err("too many concurrent async host tasks".to_owned())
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
                    refresh,
                );
                let result = fetch();
                drain_waiters_into(&thread_waiters, &completions, refresh, || result.clone());
                guard.finish();
            }) {
            Ok(handle) => self.handles.push(handle),
            Err(err) => {
                self.in_flight.fetch_sub(1, Ordering::AcqRel);
                let msg = format!("{label} thread failed: {err}");
                drain_waiters_into(&waiters, &self.completions, refresh, || Err(msg.clone()));
                fire_wake(&self.wake);
            }
        }
    }

    pub(crate) fn run_wifi_scan(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        id: RequestId,
        platform: Arc<dyn Platform>,
    ) {
        self.run_single_flight(
            slot,
            vm_id,
            id,
            SingleFlightSpec {
                waiters: Arc::clone(&self.wifi_scan_waiters),
                thread_name: "gary-wifi-scan",
                label: "wifi scan",
                refresh: Some(CapabilityName::WiFi),
            },
            move || platform.wifi_scan().map(AsyncResult::WifiScan),
        );
    }

    pub(crate) fn run_load_airplay(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        id: RequestId,
        platform: Arc<dyn Platform>,
    ) {
        self.run_single_flight(
            slot,
            vm_id,
            id,
            SingleFlightSpec {
                waiters: Arc::clone(&self.airplay_waiters),
                thread_name: "gary-airplay-load",
                label: "airplay load",
                refresh: Some(CapabilityName::Audio),
            },
            move || platform.airplay_targets().map(AsyncResult::AirplayTargets),
        );
    }

    pub(crate) fn run_action(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        id: RequestId,
        label: &'static str,
        refresh: Option<CapabilityName>,
        task: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        if self.mode == AsyncMode::Synchronous {
            push_completion(
                &self.completions,
                slot,
                vm_id,
                id,
                refresh,
                task().map(|()| AsyncResult::Unit),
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
                id,
                refresh,
                Err("too many concurrent async host tasks".to_owned()),
            );
            fire_wake(&self.wake);
            return;
        }
        let completions = Arc::clone(&self.completions);
        let wake = Arc::clone(&self.wake);
        let in_flight = Arc::clone(&self.in_flight);
        let slot_for_thread = slot.clone();
        let panic_waiter = (slot.clone(), vm_id, id);
        match std::thread::Builder::new()
            .name(format!("gary-{label}"))
            .spawn(move || {
                let guard = InFlightGuard::new_single(
                    in_flight,
                    wake,
                    Arc::clone(&completions),
                    panic_waiter,
                    refresh,
                );
                let result = task().map(|()| AsyncResult::Unit);
                push_completion(&completions, slot_for_thread, vm_id, id, refresh, result);
                guard.finish();
            }) {
            Ok(handle) => self.handles.push(handle),
            Err(err) => {
                self.in_flight.fetch_sub(1, Ordering::AcqRel);
                push_completion(
                    &self.completions,
                    slot,
                    vm_id,
                    id,
                    refresh,
                    Err(format!("{label} thread failed: {err}")),
                );
                fire_wake(&self.wake);
            }
        }
    }
}
