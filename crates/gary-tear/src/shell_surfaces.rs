use std::collections::BTreeSet;
use std::time::Duration;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_core::sim::SimHost;
use gary_core::{Event, Shell, ShellPhase, SlotPhase, Tokens};
use gary_protocol::{ProcessExit, Request};
use gary_types::{DisplayId, DisplayInfo, Pid, PluginId, PluginOrigin, Rect, SurfaceAddress};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum SurfaceAction {
    Summon { plugin: String, surface: String },
    Hide { plugin: String, surface: String },
    Toggle { plugin: String, surface: String },
    ClickOutside,
    SetDisplays { ids: Vec<String> },
    ToggleEnabled { plugin: String },
    VmLoaded { plugin: String },
    FailActiveVm { plugin: String },
    AdvanceSec { secs: u64 },
    Shutdown,
}

pub struct SurfaceApp {
    shell: Shell,
    sim: SimHost,
    tokens: Tokens,
    enabled: BTreeSet<PluginId>,
    catalog: Vec<PluginManifest>,
    theme: Theme,
}

fn build_catalog() -> Result<Vec<PluginManifest>, Failure> {
    let menu = PluginManifest::parse_json(
        r#"{
            "schemaVersion": 2,
            "id": "test.menu",
            "name": "Test Menu",
            "kinds": ["menu"],
            "entryPoints": { "menu": "menu.tsx" },
            "surfaces": { "menu": ["main"] }
        }"#,
        PluginOrigin::User,
    )
    .map_err(|e| Failure::assert("manifest", e.to_string()))?;

    let panel = PluginManifest::parse_json(
        r#"{
            "schemaVersion": 2,
            "id": "test.panel",
            "name": "Test Panel",
            "kinds": ["overlay"],
            "entryPoints": { "overlay": "panel.tsx" },
            "surfaces": { "overlay": ["main"] }
        }"#,
        PluginOrigin::User,
    )
    .map_err(|e| Failure::assert("manifest", e.to_string()))?;

    Ok(vec![menu, panel])
}

fn make_display(id: &str, index: usize) -> Result<DisplayInfo, Failure> {
    Ok(DisplayInfo {
        id: DisplayId::parse(id).map_err(|e| Failure::assert("display-id", e.to_string()))?,
        index,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: None,
        refresh_rate: 120,
    })
}

impl SurfaceApp {
    fn open() -> Result<Self, Failure> {
        let own_pid = Pid::new(1000).ok_or_else(|| Failure::assert("pid", "invalid own_pid"))?;
        let catalog = build_catalog()?;
        let enabled: BTreeSet<PluginId> = catalog.iter().map(|m| m.id.clone()).collect();
        let config = ShellConfig {
            enabled: enabled.clone(),
            ..ShellConfig::default()
        };
        let theme = Theme::from_palette(&Palette::default());
        let displays = vec![make_display("d1", 0)?, make_display("d2", 1)?];

        let mut app = Self {
            shell: Shell::new(own_pid, true),
            sim: SimHost::new(),
            tokens: Tokens::new(),
            enabled,
            catalog: catalog.clone(),
            theme: theme.clone(),
        };

        app.sim.drive(
            &mut app.shell,
            Event::Started {
                own_pid,
                drives_system: true,
                displays,
                config,
                theme,
                catalog,
            },
        );
        Ok(app)
    }

    fn sim_vm_count(&self) -> usize {
        self.sim.running_vms.values().map(BTreeSet::len).sum()
    }

    fn apply(&mut self, action: SurfaceAction) -> Result<Value, Failure> {
        match action {
            SurfaceAction::Summon { plugin, surface } => {
                let target = SurfaceAddress::parse(&format!("{plugin}:{surface}"))
                    .map_err(|e| Failure::assert("addr", e.to_string()))?;
                let id = self
                    .tokens
                    .issue_request()
                    .ok_or_else(|| Failure::assert("request-id", "token space exhausted"))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::IpcRequest {
                        id,
                        request: Request::Summon { target },
                    },
                );
            }
            SurfaceAction::Hide { plugin, surface } => {
                let target = SurfaceAddress::parse(&format!("{plugin}:{surface}"))
                    .map_err(|e| Failure::assert("addr", e.to_string()))?;
                let id = self
                    .tokens
                    .issue_request()
                    .ok_or_else(|| Failure::assert("request-id", "token space exhausted"))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::IpcRequest {
                        id,
                        request: Request::Hide { target },
                    },
                );
            }
            SurfaceAction::Toggle { plugin, surface } => {
                let target = SurfaceAddress::parse(&format!("{plugin}:{surface}"))
                    .map_err(|e| Failure::assert("addr", e.to_string()))?;
                let id = self
                    .tokens
                    .issue_request()
                    .ok_or_else(|| Failure::assert("request-id", "token space exhausted"))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::IpcRequest {
                        id,
                        request: Request::Toggle { target },
                    },
                );
            }
            SurfaceAction::ClickOutside => {
                self.sim.drive(&mut self.shell, Event::ClickOutside);
            }
            SurfaceAction::SetDisplays { ids } => {
                let mut displays = Vec::with_capacity(ids.len());
                for (i, id) in ids.iter().enumerate() {
                    displays.push(make_display(id, i)?);
                }
                let focused = displays.first().map(|d| d.id.clone());
                self.sim.drive(
                    &mut self.shell,
                    Event::DisplaysChanged { displays, focused },
                );
            }
            SurfaceAction::ToggleEnabled { plugin } => {
                let pid = PluginId::parse(&plugin)
                    .map_err(|e| Failure::assert("plugin-id", e.to_string()))?;
                if !self.enabled.remove(&pid) {
                    self.enabled.insert(pid);
                }
                let config = ShellConfig {
                    enabled: self.enabled.clone(),
                    ..ShellConfig::default()
                };
                self.sim.drive(
                    &mut self.shell,
                    Event::ConfigReloaded {
                        config,
                        theme: self.theme.clone(),
                        catalog: self.catalog.clone(),
                    },
                );
            }
            SurfaceAction::VmLoaded { plugin } => {
                let pid = PluginId::parse(&plugin)
                    .map_err(|e| Failure::assert("plugin-id", e.to_string()))?;
                let target = self.shell.slots().slots().iter().find_map(|(k, rec)| {
                    if k.plugin != pid {
                        return None;
                    }
                    match rec.phase {
                        SlotPhase::Loading { vm } => Some((k.clone(), vm)),
                        SlotPhase::Running {
                            reloading: Some(vm),
                            ..
                        } => Some((k.clone(), vm)),
                        _ => None,
                    }
                });
                if let Some((slot, vm)) = target {
                    self.sim
                        .drive(&mut self.shell, Event::VmLoaded { slot, vm });
                }
            }
            SurfaceAction::FailActiveVm { plugin } => {
                let pid = PluginId::parse(&plugin)
                    .map_err(|e| Failure::assert("plugin-id", e.to_string()))?;
                let target = self.shell.slots().slots().iter().find_map(|(k, rec)| {
                    if k.plugin != pid {
                        return None;
                    }
                    match rec.phase {
                        SlotPhase::Loading { vm } | SlotPhase::Running { vm, .. } => {
                            Some((k.clone(), vm))
                        }
                        _ => None,
                    }
                });
                if let Some((slot, vm)) = target {
                    self.sim.drive(
                        &mut self.shell,
                        Event::VmFailed {
                            slot,
                            vm,
                            reason: "injected crash".to_owned(),
                        },
                    );
                }
            }
            SurfaceAction::AdvanceSec { secs } => {
                self.sim.advance(&mut self.shell, Duration::from_secs(secs));
            }
            SurfaceAction::Shutdown => {
                self.sim.drive(
                    &mut self.shell,
                    Event::ShutdownRequested {
                        exit: ProcessExit::Ok,
                    },
                );
            }
        }
        Ok(json!({
            "mounts": self.shell.surfaces().mounts().len(),
            "sim_mounted": self.sim.mounted_surfaces.len(),
            "sim_parked": self.sim.parked_surfaces.len(),
            "sim_timers": self.sim.armed_timers.len(),
        }))
    }
}

struct SurfaceHost;

impl Host for SurfaceHost {
    type App = SurfaceApp;
    type Action = SurfaceAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<SurfaceApp, Failure> {
        SurfaceApp::open()
    }

    fn act(
        &self,
        app: &mut SurfaceApp,
        action: SurfaceAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &SurfaceApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "phase": format!("{:?}", app.shell.phase()),
            "displays": app.shell.surfaces().displays().len(),
            "mounts": app.shell.surfaces().mounts().len(),
            "sim_mounted": app.sim.mounted_surfaces.len(),
            "sim_parked": app.sim.parked_surfaces.len(),
            "sim_vms": app.sim_vm_count(),
            "sim_timers": app.sim.armed_timers.len(),
        }))
    }
}

pub struct ShellSurfacesTest;

impl Test for ShellSurfacesTest {
    type State = ();
    type Action = SurfaceAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "shell-surfaces".to_owned(),
            description: Some(
                "Shell + SimHost surface mount/park/unmount, crash, display, and shutdown invariants"
                    .to_owned(),
            ),
            max_steps: Some(15),
            bug: None,
            services: None,
            hosts: vec!["shell".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("shell", SurfaceHost)
    }

    fn state(&self) {}

    fn choices(&self, w: &World<'_, ()>) -> Vec<Choice<SurfaceAction>> {
        let app = w.app::<SurfaceApp>("shell");
        if matches!(app.shell.phase(), ShellPhase::ShuttingDown) {
            return Vec::new();
        }
        vec![
            Choice::exact(SurfaceAction::Summon {
                plugin: "test.menu".to_owned(),
                surface: "main".to_owned(),
            })
            .weight(3),
            Choice::exact(SurfaceAction::Summon {
                plugin: "test.panel".to_owned(),
                surface: "main".to_owned(),
            })
            .weight(3),
            Choice::exact(SurfaceAction::Hide {
                plugin: "test.menu".to_owned(),
                surface: "main".to_owned(),
            })
            .weight(2),
            Choice::exact(SurfaceAction::Toggle {
                plugin: "test.panel".to_owned(),
                surface: "main".to_owned(),
            })
            .weight(2),
            Choice::exact(SurfaceAction::ClickOutside),
            Choice::exact(SurfaceAction::SetDisplays {
                ids: vec!["d2".to_owned()],
            }),
            Choice::exact(SurfaceAction::SetDisplays {
                ids: vec!["d1".to_owned(), "d2".to_owned()],
            }),
            Choice::exact(SurfaceAction::SetDisplays { ids: vec![] }),
            Choice::exact(SurfaceAction::ToggleEnabled {
                plugin: "test.menu".to_owned(),
            }),
            Choice::exact(SurfaceAction::VmLoaded {
                plugin: "test.menu".to_owned(),
            })
            .weight(2),
            Choice::exact(SurfaceAction::VmLoaded {
                plugin: "test.panel".to_owned(),
            })
            .weight(2),
            Choice::exact(SurfaceAction::FailActiveVm {
                plugin: "test.menu".to_owned(),
            })
            .weight(2),
            Choice::exact(SurfaceAction::FailActiveVm {
                plugin: "test.panel".to_owned(),
            })
            .weight(2),
            Choice::exact(SurfaceAction::AdvanceSec { secs: 2 }),
            Choice::exact(SurfaceAction::AdvanceSec { secs: 65 }),
            Choice::exact(SurfaceAction::Shutdown),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: SurfaceAction) -> Result<(), Failure> {
        w.send("shell", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<SurfaceApp>("shell");
        app.shell
            .check_invariants()
            .map_err(|v| Failure::assert("shell-invariants", v.to_string()))?;

        // 1. Shell's mounts must agree with SimHost's mounted + parked surfaces.
        let sim_total = app.sim.mounted_surfaces.len() + app.sim.parked_surfaces.len();
        if app.shell.surfaces().mounts().len() != sim_total {
            return Err(Failure::mismatch(
                "sim-surface-count",
                app.shell.surfaces().mounts().len(),
                sim_total,
            ));
        }

        // 2. No surface may remain mounted/parked for a missing, Failed, or Disabled slot.
        for key in app.shell.surfaces().mounts().keys() {
            let Some(rec) = app.shell.slots().get(&key.slot) else {
                return Err(Failure::assert(
                    "mount-has-slot",
                    format!("surface {key:?} exists for missing slot {}", key.slot),
                ));
            };
            if matches!(
                rec.phase,
                SlotPhase::Disabled { .. } | SlotPhase::Failed { .. }
            ) {
                return Err(Failure::assert(
                    "mount-not-dead-slot",
                    format!(
                        "surface {key:?} still present while slot {} is in {:?}",
                        key.slot, rec.phase
                    ),
                ));
            }
        }

        // 3. Every live VM in SimHost must match Shell's active (Loading/Running/reloading) VMs.
        let mut expected_vms = 0usize;
        for rec in app.shell.slots().slots().values() {
            match rec.phase {
                SlotPhase::Loading { .. } => expected_vms += 1,
                SlotPhase::Running { reloading, .. } => {
                    expected_vms += 1 + usize::from(reloading.is_some());
                }
                SlotPhase::Stopped | SlotPhase::Failed { .. } | SlotPhase::Disabled { .. } => {}
            }
        }
        if app.sim_vm_count() != expected_vms {
            return Err(Failure::mismatch(
                "sim-vm-count",
                expected_vms,
                app.sim_vm_count(),
            ));
        }

        // 4. On Shutdown, SimHost must have zero surfaces, zero VMs, and zero armed timers.
        if matches!(app.shell.phase(), ShellPhase::ShuttingDown) {
            if sim_total != 0 {
                return Err(Failure::mismatch(
                    "shutdown-surfaces-empty",
                    0usize,
                    sim_total,
                ));
            }
            if app.sim_vm_count() != 0 {
                return Err(Failure::mismatch(
                    "shutdown-vms-empty",
                    0usize,
                    app.sim_vm_count(),
                ));
            }
            if !app.sim.armed_timers.is_empty() {
                return Err(Failure::mismatch(
                    "shutdown-timers-empty",
                    0usize,
                    app.sim.armed_timers.len(),
                ));
            }
        }

        Ok(())
    }
}
