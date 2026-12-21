//! [`ShellDriver::check_invariants`]: cross-subsystem consistency checks between `Shell`,
//! topic feeds, loaded VMs, dirty flags, dock ownership, and hardware sync state.

use std::collections::BTreeSet;

use gary_core::SlotPhase;
use gary_types::{InvariantViolation, PluginKind, ensure};

use crate::driver::ShellDriver;
use crate::driver::state::BarDismiss;

impl ShellDriver {
    /// Verifies driver-owned state stays consistent with `gary-core::Shell`.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.shell.check_invariants()?;
        self.headless.check_invariants()?;
        self.wasm_async.check_invariants()?;

        let feed_topics: BTreeSet<_> = self.feeds.active_keys().cloned().collect();
        ensure(
            &feed_topics == self.shell.hub().running_feeds(),
            "ShellDriver",
            || "active feed topics differ from StateHub running_feeds".into(),
        )?;

        let mut has_wasm = false;
        for (slot, loaded) in &self.vms {
            ensure(self.shell.slots().is_running(slot), "ShellDriver", || {
                format!("loaded VM for non-running slot {slot}")
            })?;
            if let crate::driver::SlotRuntime::Wasm(w) = &loaded.runtime {
                has_wasm = true;
                match w.try_borrow() {
                    Ok(guard) => guard.check_invariants()?,
                    Err(_) => {
                        return Err(InvariantViolation::new(
                            "ShellDriver",
                            format!("wasm slot {slot} is mutably borrowed during check_invariants"),
                        ));
                    }
                }
            }
        }

        ensure(
            !has_wasm || self.wasm_engine.is_some(),
            "ShellDriver",
            || "loaded wasm slot without initialized WasmEngine".into(),
        )?;

        for (slot, rec) in self.shell.slots().slots() {
            if let SlotPhase::Running { vm, .. } = rec.phase {
                ensure(
                    self.vms.get(slot).is_some_and(|l| l.vm_id == vm),
                    "ShellDriver",
                    || format!("running slot {slot} (vm {vm}) missing or mismatched in vms"),
                )?;
            }
        }

        for (slot, token) in self.wasm_timers.keys() {
            ensure(*token >= 1, "ShellDriver", || {
                format!("armed wasm timer for {slot} has invalid token {token}")
            })?;
            let is_wasm = self
                .vms
                .get(slot)
                .is_some_and(|l| matches!(l.runtime, crate::driver::SlotRuntime::Wasm(_)));
            ensure(is_wasm, "ShellDriver", || {
                format!("armed wasm timer for non-wasm or unloaded slot {slot}")
            })?;
        }

        for slot in &self.dirty.dirty_surfaces {
            ensure(
                !matches!(slot.kind, PluginKind::BarWidget | PluginKind::Bar),
                "ShellDriver",
                || format!("bar slot {slot} recorded in dirty_surfaces"),
            )?;
        }

        if let BarDismiss::Armed { addresses, .. } = &self.bar_dismiss {
            ensure(!addresses.is_empty(), "ShellDriver", || {
                "armed bar dismiss has no target addresses".into()
            })?;
        }

        let expected_hyperkey = self.active_hyperkey_spec();
        ensure(
            self.hyperkey_state.desired() == &expected_hyperkey,
            "ShellDriver",
            || "hyperkey sync state desired value is stale".into(),
        )?;

        Ok(())
    }
}
