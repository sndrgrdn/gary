//! [`ShellDriver::check_invariants`]: cross-subsystem consistency checks between `Shell`,
//! topic feeds, loaded plugin slots, plugin timers, dirty flags, and hardware sync state.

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
        self.native_async.check_invariants()?;

        match self.icon_cache.try_borrow() {
            Ok(guard) => guard.check_invariants()?,
            Err(_) => {
                return Err(InvariantViolation::new(
                    "ShellDriver",
                    "icon cache is mutably borrowed during check_invariants",
                ));
            }
        }

        let feed_topics: BTreeSet<_> = self.feeds.active_keys().cloned().collect();
        ensure(
            &feed_topics == self.shell.hub().running_feeds(),
            "ShellDriver",
            || "active feed topics differ from StateHub running_feeds".into(),
        )?;

        for (slot, loaded) in &self.vms {
            ensure(self.shell.slots().is_running(slot), "ShellDriver", || {
                format!("loaded VM for non-running slot {slot}")
            })?;
            loaded.runtime.check_invariants()?;
        }

        for (slot, rec) in self.shell.slots().slots() {
            if let SlotPhase::Running { vm, .. } = rec.phase {
                ensure(
                    self.vms.get(slot).is_some_and(|l| l.vm_id == vm),
                    "ShellDriver",
                    || format!("running slot {slot} (vm {vm}) missing or mismatched in vms"),
                )?;
            }
        }

        for (slot, token) in self.plugin_timers.keys() {
            ensure(*token >= 1, "ShellDriver", || {
                format!("armed plugin timer for {slot} has invalid token {token}")
            })?;
            ensure(self.vms.contains_key(slot), "ShellDriver", || {
                format!("armed plugin timer for unloaded slot {slot}")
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

        Ok(())
    }
}
