//! [`ShellDriver::check_invariants`]: cross-subsystem consistency checks between `Shell`,
//! topic feeds, active plugin runtimes, and plugin timers.

use std::collections::BTreeSet;

use gary_types::{InvariantViolation, ensure};

use crate::driver::ShellDriver;
use crate::driver::state::BarDismiss;

impl ShellDriver {
    /// Verifies driver-owned state stays consistent with `gary-core::Shell`.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.shell.check_invariants()?;
        self.headless.check_invariants()?;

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

        for (plugin, runtime) in &self.plugins {
            ensure(
                self.shell.active_plugins().contains(plugin),
                "ShellDriver",
                || format!("loaded runtime for inactive plugin {plugin}"),
            )?;
            runtime.check_invariants()?;
        }

        for (plugin, token) in self.plugin_timers.keys() {
            ensure(*token >= 1, "ShellDriver", || {
                format!("armed plugin timer for {plugin} has invalid token {token}")
            })?;
            ensure(self.plugins.contains_key(plugin), "ShellDriver", || {
                format!("armed plugin timer for unloaded plugin {plugin}")
            })?;
        }

        if let BarDismiss::Armed { addresses, .. } = &self.bar_dismiss {
            ensure(!addresses.is_empty(), "ShellDriver", || {
                "armed bar dismiss has no target addresses".into()
            })?;
        }

        let expected_panel_caps = self.mounted_panel_capabilities();
        ensure(
            self.applied_panel_caps == expected_panel_caps,
            "ShellDriver",
            || {
                format!(
                    "applied panel capabilities {:?} differ from mounted panel capabilities {:?}",
                    self.applied_panel_caps, expected_panel_caps
                )
            },
        )?;

        Ok(())
    }
}
