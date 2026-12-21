//! Bounded non-blocking host-command runner for Wasm plugin slots with `(SlotKey, VmId)`
//! pairing, single-flight scan deduplication, panic-safe cleanup, and deterministic test mode.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use gary_core::VmId;
use gary_types::{
    AirPlayTarget, CapabilityName, InvariantViolation, Platform, SlotKey, WifiNetwork, ensure,
};

use crate::driver::state::WakeSlot;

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

fn fire_wake(slot: &WakeSlot) {
    let cb = slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .cloned();
    if let Some(wake) = cb {
        wake();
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
            let drained = {
                let mut guard = drain.waiters.lock().unwrap_or_else(PoisonError::into_inner);
                std::mem::take(&mut *guard)
            };
            if !drained.is_empty() {
                let mut out = drain
                    .completions
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                for (slot, vm_id) in drained {
                    out.push(WasmAsyncCompletion {
                        slot,
                        vm_id,
                        outcome: (drain.build_err)("async host task panicked".to_owned()),
                    });
                }
            }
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
        !self
            .completions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }

    pub(crate) fn drain(&self) -> Vec<WasmAsyncCompletion> {
        let mut guard = self
            .completions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *guard)
    }

    pub(crate) fn purge_slot(&self, slot: &SlotKey) {
        self.completions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|item| &item.slot != slot);
        self.wifi_scan_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(s, _)| s != slot);
        self.airplay_waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(s, _)| s != slot);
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

    pub(crate) fn run_wifi_scan(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        platform: Arc<dyn Platform>,
    ) {
        if self.mode == AsyncMode::Synchronous {
            let result = platform.wifi_scan();
            self.completions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(WasmAsyncCompletion {
                    slot,
                    vm_id,
                    outcome: WasmAsyncOutcome::WifiScan(result),
                });
            fire_wake(&self.wake);
            return;
        }
        self.prune_finished_handles();
        let target = (slot, vm_id);
        let first_waiter = {
            let mut waiters = self
                .wifi_scan_waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let was_empty = waiters.is_empty();
            if !waiters.contains(&target) {
                waiters.push(target.clone());
            }
            was_empty
        };
        if !first_waiter {
            return;
        }
        if !self.try_acquire_slot() {
            let drained = {
                let mut waiters = self
                    .wifi_scan_waiters
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                std::mem::take(&mut *waiters)
            };
            let mut out = self
                .completions
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for (s, v) in drained {
                out.push(WasmAsyncCompletion {
                    slot: s,
                    vm_id: v,
                    outcome: WasmAsyncOutcome::WifiScan(Err(
                        "too many concurrent async host tasks".to_owned(),
                    )),
                });
            }
            fire_wake(&self.wake);
            return;
        }
        let completions = Arc::clone(&self.completions);
        let waiters = Arc::clone(&self.wifi_scan_waiters);
        let wake = Arc::clone(&self.wake);
        let in_flight = Arc::clone(&self.in_flight);
        match std::thread::Builder::new()
            .name("gary-wifi-scan".to_owned())
            .spawn(move || {
                let guard = InFlightGuard::with_waiters(
                    in_flight,
                    wake,
                    Arc::clone(&waiters),
                    Arc::clone(&completions),
                    |msg| WasmAsyncOutcome::WifiScan(Err(msg)),
                );
                let result = platform.wifi_scan();
                let drained = {
                    let mut w = waiters.lock().unwrap_or_else(PoisonError::into_inner);
                    std::mem::take(&mut *w)
                };
                if !drained.is_empty() {
                    let mut out = completions.lock().unwrap_or_else(PoisonError::into_inner);
                    for (s, v) in drained {
                        out.push(WasmAsyncCompletion {
                            slot: s,
                            vm_id: v,
                            outcome: WasmAsyncOutcome::WifiScan(result.clone()),
                        });
                    }
                }
                guard.finish();
            }) {
            Ok(handle) => self.handles.push(handle),
            Err(err) => {
                self.in_flight.fetch_sub(1, Ordering::AcqRel);
                let drained = {
                    let mut w = self
                        .wifi_scan_waiters
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    std::mem::take(&mut *w)
                };
                let msg = format!("wifi scan thread failed: {err}");
                let mut out = self
                    .completions
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                for (s, v) in drained {
                    out.push(WasmAsyncCompletion {
                        slot: s,
                        vm_id: v,
                        outcome: WasmAsyncOutcome::WifiScan(Err(msg.clone())),
                    });
                }
                fire_wake(&self.wake);
            }
        }
    }

    pub(crate) fn run_load_airplay(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        platform: Arc<dyn Platform>,
    ) {
        if self.mode == AsyncMode::Synchronous {
            let result = platform.airplay_targets();
            self.completions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(WasmAsyncCompletion {
                    slot,
                    vm_id,
                    outcome: WasmAsyncOutcome::AirplayTargets(result),
                });
            fire_wake(&self.wake);
            return;
        }
        self.prune_finished_handles();
        let target = (slot, vm_id);
        let first_waiter = {
            let mut waiters = self
                .airplay_waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let was_empty = waiters.is_empty();
            if !waiters.contains(&target) {
                waiters.push(target.clone());
            }
            was_empty
        };
        if !first_waiter {
            return;
        }
        if !self.try_acquire_slot() {
            let drained = {
                let mut waiters = self
                    .airplay_waiters
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                std::mem::take(&mut *waiters)
            };
            let mut out = self
                .completions
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for (s, v) in drained {
                out.push(WasmAsyncCompletion {
                    slot: s,
                    vm_id: v,
                    outcome: WasmAsyncOutcome::AirplayTargets(Err(
                        "too many concurrent async host tasks".to_owned(),
                    )),
                });
            }
            fire_wake(&self.wake);
            return;
        }
        let completions = Arc::clone(&self.completions);
        let waiters = Arc::clone(&self.airplay_waiters);
        let wake = Arc::clone(&self.wake);
        let in_flight = Arc::clone(&self.in_flight);
        match std::thread::Builder::new()
            .name("gary-airplay-load".to_owned())
            .spawn(move || {
                let guard = InFlightGuard::with_waiters(
                    in_flight,
                    wake,
                    Arc::clone(&waiters),
                    Arc::clone(&completions),
                    |msg| WasmAsyncOutcome::AirplayTargets(Err(msg)),
                );
                let result = platform.airplay_targets();
                let drained = {
                    let mut w = waiters.lock().unwrap_or_else(PoisonError::into_inner);
                    std::mem::take(&mut *w)
                };
                if !drained.is_empty() {
                    let mut out = completions.lock().unwrap_or_else(PoisonError::into_inner);
                    for (s, v) in drained {
                        out.push(WasmAsyncCompletion {
                            slot: s,
                            vm_id: v,
                            outcome: WasmAsyncOutcome::AirplayTargets(result.clone()),
                        });
                    }
                }
                guard.finish();
            }) {
            Ok(handle) => self.handles.push(handle),
            Err(err) => {
                self.in_flight.fetch_sub(1, Ordering::AcqRel);
                let drained = {
                    let mut w = self
                        .airplay_waiters
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    std::mem::take(&mut *w)
                };
                let msg = format!("airplay load thread failed: {err}");
                let mut out = self
                    .completions
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                for (s, v) in drained {
                    out.push(WasmAsyncCompletion {
                        slot: s,
                        vm_id: v,
                        outcome: WasmAsyncOutcome::AirplayTargets(Err(msg.clone())),
                    });
                }
                fire_wake(&self.wake);
            }
        }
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
            let result = task();
            self.completions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(WasmAsyncCompletion {
                    slot,
                    vm_id,
                    outcome: WasmAsyncOutcome::ActionResult {
                        label,
                        refresh,
                        result,
                    },
                });
            fire_wake(&self.wake);
            return;
        }
        self.prune_finished_handles();
        if !self.try_acquire_slot() {
            self.completions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(WasmAsyncCompletion {
                    slot,
                    vm_id,
                    outcome: WasmAsyncOutcome::ActionResult {
                        label,
                        refresh,
                        result: Err("too many concurrent async host tasks".to_owned()),
                    },
                });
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
                completions
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(WasmAsyncCompletion {
                        slot: slot_for_thread,
                        vm_id,
                        outcome: WasmAsyncOutcome::ActionResult {
                            label,
                            refresh,
                            result,
                        },
                    });
                guard.finish();
            }) {
            Ok(handle) => self.handles.push(handle),
            Err(err) => {
                self.in_flight.fetch_sub(1, Ordering::AcqRel);
                self.completions
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(WasmAsyncCompletion {
                        slot,
                        vm_id,
                        outcome: WasmAsyncOutcome::ActionResult {
                            label,
                            refresh,
                            result: Err(format!("{label} thread failed: {err}")),
                        },
                    });
                fire_wake(&self.wake);
            }
        }
    }
}
