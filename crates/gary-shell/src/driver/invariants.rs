//! [`ShellDriver::check_invariants`]: cross-subsystem consistency checks between `Shell`,
//! topic feeds, loaded VMs, dirty flags, dock ownership, and hardware sync state.

use std::collections::BTreeSet;

use gary_types::{InvariantViolation, PluginKind, ensure};

use crate::driver::ShellDriver;
use crate::driver::state::BarDismiss;

impl ShellDriver {
    /// Verifies driver-owned state stays consistent with `gary-core::Shell`.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.shell.check_invariants()?;

        let feed_topics: BTreeSet<_> = self.feeds.active_keys().cloned().collect();
        ensure(
            &feed_topics == self.shell.hub().running_feeds(),
            "ShellDriver",
            || "active feed topics differ from StateHub running_feeds".into(),
        )?;

        for slot in self.vms.keys() {
            ensure(self.shell.slots().is_running(slot), "ShellDriver", || {
                format!("loaded VM for non-running slot {slot}")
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
