use std::fs;

use gary_protocol::{Request, Response};
use gary_types::platform::fake::FakeMutation;
use gary_types::{AwakeMode, Platform};
use serde_json::{Value, json};
use tear_host::Failure;

use super::actions::ManifestProfile;
use super::{CORRUPT_WASM_BYTES, WasmDriverApp};

impl WasmDriverApp {
    pub(super) fn apply_reload_plugins(&mut self) -> Result<Value, Failure> {
        let prev_vms = self.driver.loaded_vm_count();
        let prev_awake = self.fake.stay_awake_mode();
        let bindings_same = self.applied_profile == self.disk_profile;
        let resp = self.send_ipc(Request::ReloadPlugins {
            plugin: Some(self.plugin_id.clone()),
        })?;
        if !matches!(resp, Response::Ok { .. }) {
            return Err(Failure::assert(
                "reload-plugins-ipc-error",
                format!("ReloadPlugins failed: {resp:?}"),
            ));
        }
        drop(self.driver.drain_overlay_commands());

        if self.enabled
            && prev_vms > 0
            && bindings_same
            && !self.disk_wasm_valid
            && (self.driver.loaded_vm_count() != prev_vms
                || !self.driver.has_plugin_vm(&self.plugin_id))
        {
            return Err(Failure::assert(
                "keep-last-good-dropped-wasm-vm",
                format!(
                    "corrupt hot reload lost running VMs (before={prev_vms}, after={})",
                    self.driver.loaded_vm_count()
                ),
            ));
        }
        if self.enabled
            && prev_vms > 0
            && bindings_same
            && self.disk_wasm_valid
            && self.fake.stay_awake_mode() != prev_awake
        {
            return Err(Failure::mismatch(
                "awake-lost-across-hot-reload",
                format!("{prev_awake:?}"),
                format!("{:?}", self.fake.stay_awake_mode()),
            ));
        }
        if self.enabled && self.disk_wasm_valid {
            if self.driver.loaded_vm_count() != 3 {
                return Err(Failure::mismatch(
                    "valid-reload-vm-count",
                    3usize,
                    self.driver.loaded_vm_count(),
                ));
            }
            if !self.driver.shell().slots().disabled_slots().is_empty() {
                return Err(Failure::assert(
                    "valid-reload-left-disabled-slots",
                    format!(
                        "disabled slots remained after valid reload: {:?}",
                        self.driver.shell().slots().disabled_slots()
                    ),
                ));
            }
            self.prime_guest_action_tables()?;
        }
        if !self.driver.has_plugin_vm(&self.plugin_id) {
            self.expected_awake = AwakeMode::Off;
        }
        Ok(json!({
            "op": "reload_plugins",
            "vms": self.driver.loaded_vm_count(),
            "awake": format!("{:?}", self.fake.stay_awake_mode()),
        }))
    }

    pub(super) fn apply_switch_manifest(
        &mut self,
        profile: ManifestProfile,
    ) -> Result<Value, Failure> {
        self.disk_profile = profile;
        fs::write(
            self.plugin_dir().join("manifest.json"),
            profile.manifest_json(),
        )
        .map_err(|e| Failure::assert("write-manifest", e.to_string()))?;
        self.driver
            .reload_from_disk(self.now(), self.wall())
            .map_err(|e| Failure::assert("reload-disk-manifest", e.to_string()))?;
        self.applied_profile = profile;
        drop(self.driver.drain_overlay_commands());

        if !self.driver.has_plugin_vm(&self.plugin_id) {
            self.expected_awake = AwakeMode::Off;
        } else if self.disk_wasm_valid {
            self.prime_guest_action_tables()?;
        }
        Ok(json!({
            "op": "switch_manifest",
            "profile": profile,
            "vms": self.driver.loaded_vm_count(),
        }))
    }

    pub(super) fn apply_toggle_enabled(&mut self, enabled: bool) -> Result<Value, Failure> {
        self.enabled = enabled;
        let cfg = if enabled {
            r#"{ "enabled": ["user.probe"], "bar": { "right": ["user.probe"] } }"#
        } else {
            r#"{ "enabled": [], "bar": { "right": [] } }"#
        };
        fs::write(self.paths.shell_config(), cfg)
            .map_err(|e| Failure::assert("write-shell-cfg", e.to_string()))?;
        drop(self.fake.take_mutations());
        self.driver
            .reload_from_disk(self.now(), self.wall())
            .map_err(|e| Failure::assert("reload-disk-toggle", e.to_string()))?;
        drop(self.driver.drain_overlay_commands());
        if !enabled {
            self.expected_awake = AwakeMode::Off;
            if self.fake.stay_awake_mode() != AwakeMode::Off {
                return Err(Failure::mismatch(
                    "disable-did-not-release-awake",
                    format!("{:?}", AwakeMode::Off),
                    format!("{:?}", self.fake.stay_awake_mode()),
                ));
            }
        } else {
            self.applied_profile = self.disk_profile;
            if !self.driver.has_plugin_vm(&self.plugin_id) {
                self.expected_awake = AwakeMode::Off;
            } else if self.disk_wasm_valid {
                self.prime_guest_action_tables()?;
            }
        }
        Ok(
            json!({ "op": "toggle_enabled", "enabled": enabled, "vms": self.driver.loaded_vm_count() }),
        )
    }

    pub(super) fn apply_exhaust_restart_budget(&mut self) -> Result<Value, Failure> {
        if !self.enabled {
            return Ok(json!({ "op": "exhaust_budget", "skipped": "disabled" }));
        }
        self.disk_wasm_valid = false;
        fs::write(self.plugin_dir().join("probe.wasm"), CORRUPT_WASM_BYTES)
            .map_err(|e| Failure::assert("write-corrupt", e.to_string()))?;
        let next_profile = self.applied_profile.opposite();
        self.disk_profile = next_profile;
        fs::write(
            self.plugin_dir().join("manifest.json"),
            next_profile.manifest_json(),
        )
        .map_err(|e| Failure::assert("write-manifest-flip", e.to_string()))?;
        drop(self.fake.take_mutations());
        self.driver
            .reload_from_disk(self.now(), self.wall())
            .map_err(|e| Failure::assert("reload-corrupt-binding-change", e.to_string()))?;
        self.applied_profile = next_profile;
        self.expected_awake = AwakeMode::Off;

        if self.driver.loaded_vm_count() != 0 {
            return Err(Failure::mismatch(
                "corrupt-binding-change-did-not-evict",
                0usize,
                self.driver.loaded_vm_count(),
            ));
        }
        if self.fake.stay_awake_mode() != AwakeMode::Off {
            return Err(Failure::mismatch(
                "evict-did-not-release-awake",
                format!("{:?}", AwakeMode::Off),
                format!("{:?}", self.fake.stay_awake_mode()),
            ));
        }

        for _ in 0..8 {
            if !self.driver.shell().slots().disabled_slots().is_empty() {
                break;
            }
            self.now_ms += 1_500;
            let _ = self.driver.fire_due_timers(self.now(), self.wall());
            self.driver
                .check_invariants()
                .map_err(|v| Failure::assert("invariants-mid-restart-loop", v.to_string()))?;
        }
        drop(self.driver.drain_overlay_commands());

        if self.driver.shell().slots().disabled_slots().is_empty() {
            return Err(Failure::assert(
                "restart-budget-did-not-disable",
                "repeated corrupt wasm restarts did not exhaust RestartBudget into Disabled",
            ));
        }
        if self.driver.toasts().is_empty() {
            return Err(Failure::assert(
                "restart-budget-no-toast",
                "exhausting RestartBudget did not emit a disable notification toast",
            ));
        }
        let released = self
            .fake
            .take_mutations()
            .into_iter()
            .filter(|m| matches!(m, FakeMutation::StopPluginResources(_)))
            .count();
        Ok(json!({
            "op": "exhaust_budget",
            "disabled": self.driver.shell().slots().disabled_slots().len(),
            "released_holders": released,
        }))
    }
}
