use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_core::sim::SimHost;
use gary_core::{Event, Shell, ShellPhase, SlotPhase, Tokens};
use gary_protocol::{ProcessExit, Request, TopicRecord};
use gary_types::{
    CapabilityName, DisplayId, DisplayInfo, DockEdge, Pid, PluginId, PluginKind, PluginOrigin,
    Rect, Rgba, SlotKey, SurfaceAddress, Topic, TopicCapability, TopicPayload,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum DeepAction {
    VmLoaded {
        plugin: String,
        kind: String,
    },
    VmFailed {
        plugin: String,
        kind: String,
    },
    ReloadPlugins {
        plugin: Option<String>,
    },
    ConfigMutateManifest {
        drop_surface: bool,
        change_sub: bool,
        reveal: bool,
    },
    ToggleEnabled {
        plugin: String,
    },
    Summon {
        plugin: String,
        surface: String,
    },
    ClaimMenuBar {
        plugin: String,
    },
    ReleaseMenuBar {
        plugin: String,
    },
    ClaimDock {
        plugin: String,
        edge: String,
    },
    ReleaseDock {
        plugin: String,
    },
    TopEdgeEnter {
        display: String,
        native_shown: bool,
    },
    RevealSample {
        display: String,
        in_band: bool,
        native_revealed: bool,
    },
    ApplyTheme {
        bg: String,
    },
    WallpaperChanged,
    WallpaperSampled {
        display: String,
    },
    PublishTopic {
        topic: String,
        seq: u64,
    },
    BeginReplay {
        scoped: bool,
    },
    EndReplay,
    SetDisplays {
        ids: Vec<String>,
    },
    AdvanceSec {
        secs: u64,
    },
    Shutdown,
}

pub struct DeepApp {
    shell: Shell,
    sim: SimHost,
    tokens: Tokens,
    enabled: BTreeSet<PluginId>,
    drop_surface: bool,
    change_sub: bool,
    reveal_enabled: bool,
    theme: Theme,
}

fn make_catalog(drop_surface: bool, change_sub: bool) -> Result<Vec<PluginManifest>, Failure> {
    let subs = if change_sub {
        r#"["battery"]"#
    } else {
        r#"["clock"]"#
    };
    let surfs = if drop_surface {
        r#"{ "overlay": ["alt"] }"#
    } else {
        r#"{ "overlay": ["main"] }"#
    };
    let svc = PluginManifest::parse_json(
        &format!(
            r#"{{
                "schemaVersion": 2,
                "id": "p.svc",
                "name": "Svc",
                "kinds": ["service", "overlay"],
                "entryPoints": {{ "service": "svc.ts", "overlay": "ov.tsx" }},
                "surfaces": {surfs},
                "subscribes": {subs}
            }}"#
        ),
        PluginOrigin::User,
    )
    .map_err(|e| Failure::assert("manifest", e.to_string()))?;

    let bar = PluginManifest::parse_json(
        r#"{
            "schemaVersion": 2,
            "id": "p.bar",
            "name": "Custom Bar",
            "kinds": ["bar"],
            "entryPoints": { "bar": "bar.tsx" },
            "subscribes": ["clock"]
        }"#,
        PluginOrigin::User,
    )
    .map_err(|e| Failure::assert("manifest", e.to_string()))?;

    Ok(vec![svc, bar])
}

fn make_display(id: &str, index: usize) -> Result<DisplayInfo, Failure> {
    Ok(DisplayInfo {
        id: DisplayId::parse(id).map_err(|e| Failure::assert("display", e.to_string()))?,
        index,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: None,
        refresh_rate: 120,
    })
}

fn parse_kind(raw: &str) -> Result<PluginKind, Failure> {
    match raw {
        "service" => Ok(PluginKind::Service),
        "overlay" => Ok(PluginKind::Overlay),
        "bar" => Ok(PluginKind::Bar),
        _ => Err(Failure::assert("kind", format!("bad kind {raw}"))),
    }
}

impl DeepApp {
    fn open() -> Result<Self, Failure> {
        let own_pid = Pid::new(2000).ok_or_else(|| Failure::assert("pid", "bad pid"))?;
        let catalog = make_catalog(false, false)?;
        let mut enabled = BTreeSet::new();
        enabled.insert(PluginId::parse("p.svc").map_err(|e| Failure::assert("id", e.to_string()))?);
        let config = ShellConfig {
            enabled: enabled.clone(),
            reveal_menu_bar: true,
            ..ShellConfig::default()
        };
        let theme = Theme::from_palette(&Palette::default());
        let displays = vec![make_display("d1", 0)?, make_display("d2", 1)?];
        let mut app = Self {
            shell: Shell::new(own_pid, true),
            sim: SimHost::new(),
            tokens: Tokens::new(),
            enabled,
            drop_surface: false,
            change_sub: false,
            reveal_enabled: true,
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

    fn reload_config(&mut self) -> Result<(), Failure> {
        let catalog = make_catalog(self.drop_surface, self.change_sub)?;
        let config = ShellConfig {
            enabled: self.enabled.clone(),
            reveal_menu_bar: self.reveal_enabled,
            ..ShellConfig::default()
        };
        self.sim.drive(
            &mut self.shell,
            Event::ConfigReloaded {
                config,
                theme: self.theme.clone(),
                catalog,
            },
        );
        Ok(())
    }

    fn apply(&mut self, action: DeepAction) -> Result<Value, Failure> {
        match action {
            DeepAction::VmLoaded { plugin, kind } => {
                let slot = SlotKey::new(
                    PluginId::parse(&plugin).map_err(|e| Failure::assert("id", e.to_string()))?,
                    parse_kind(&kind)?,
                );
                let vm = self.shell.slots().get(&slot).and_then(|r| match r.phase {
                    SlotPhase::Loading { vm } => Some(vm),
                    SlotPhase::Running {
                        reloading: Some(vm),
                        ..
                    } => Some(vm),
                    _ => None,
                });
                if let Some(vm) = vm {
                    self.sim
                        .drive(&mut self.shell, Event::VmLoaded { slot, vm });
                }
            }
            DeepAction::VmFailed { plugin, kind } => {
                let slot = SlotKey::new(
                    PluginId::parse(&plugin).map_err(|e| Failure::assert("id", e.to_string()))?,
                    parse_kind(&kind)?,
                );
                let vm = self.shell.slots().get(&slot).and_then(|r| match r.phase {
                    SlotPhase::Loading { vm } | SlotPhase::Running { vm, .. } => Some(vm),
                    _ => None,
                });
                if let Some(vm) = vm {
                    self.sim.drive(
                        &mut self.shell,
                        Event::VmFailed {
                            slot,
                            vm,
                            reason: "crash".to_owned(),
                        },
                    );
                }
            }
            DeepAction::ReloadPlugins { plugin } => {
                let pid = match plugin {
                    Some(p) => Some(
                        PluginId::parse(&p).map_err(|e| Failure::assert("id", e.to_string()))?,
                    ),
                    None => None,
                };
                let id = self
                    .tokens
                    .issue_request()
                    .ok_or_else(|| Failure::assert("request-id", "token space exhausted"))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::IpcRequest {
                        id,
                        request: Request::ReloadPlugins { plugin: pid },
                    },
                );
            }
            DeepAction::ConfigMutateManifest {
                drop_surface,
                change_sub,
                reveal,
            } => {
                self.drop_surface = drop_surface;
                self.change_sub = change_sub;
                self.reveal_enabled = reveal;
                self.reload_config()?;
            }
            DeepAction::ToggleEnabled { plugin } => {
                let pid =
                    PluginId::parse(&plugin).map_err(|e| Failure::assert("id", e.to_string()))?;
                if !self.enabled.remove(&pid) {
                    self.enabled.insert(pid);
                }
                self.reload_config()?;
            }
            DeepAction::Summon { plugin, surface } => {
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
            DeepAction::ClaimMenuBar { plugin } => {
                let owner = SlotKey::new(
                    PluginId::parse(&plugin).map_err(|e| Failure::assert("id", e.to_string()))?,
                    PluginKind::Service,
                );
                self.sim
                    .drive(&mut self.shell, Event::ClaimMenuBarHide { owner });
            }
            DeepAction::ReleaseMenuBar { plugin } => {
                let owner = SlotKey::new(
                    PluginId::parse(&plugin).map_err(|e| Failure::assert("id", e.to_string()))?,
                    PluginKind::Service,
                );
                self.sim
                    .drive(&mut self.shell, Event::ReleaseMenuBarHide { owner });
            }
            DeepAction::ClaimDock { plugin, edge } => {
                let owner = SlotKey::new(
                    PluginId::parse(&plugin).map_err(|e| Failure::assert("id", e.to_string()))?,
                    PluginKind::Service,
                );
                let e = DockEdge::parse(&edge).unwrap_or(DockEdge::Bottom);
                self.sim.drive(
                    &mut self.shell,
                    Event::ClaimDockReserve {
                        owner,
                        edge: e,
                        size: 48.0,
                    },
                );
            }
            DeepAction::ReleaseDock { plugin } => {
                let owner = SlotKey::new(
                    PluginId::parse(&plugin).map_err(|e| Failure::assert("id", e.to_string()))?,
                    PluginKind::Service,
                );
                self.sim
                    .drive(&mut self.shell, Event::ReleaseDockReserve { owner });
            }
            DeepAction::TopEdgeEnter {
                display,
                native_shown,
            } => {
                let d =
                    DisplayId::parse(&display).map_err(|e| Failure::assert("id", e.to_string()))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::TopEdgeEntered {
                        display: d,
                        native_menu_bar_shown: native_shown,
                    },
                );
            }
            DeepAction::RevealSample {
                display,
                in_band,
                native_revealed,
            } => {
                let d =
                    DisplayId::parse(&display).map_err(|e| Failure::assert("id", e.to_string()))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::MenuBarRevealSampled {
                        display: d,
                        pointer_in_band: in_band,
                        native_menu_bar_revealed: native_revealed,
                    },
                );
            }
            DeepAction::ApplyTheme { bg } => {
                let id = self
                    .tokens
                    .issue_request()
                    .ok_or_else(|| Failure::assert("request-id", "token space exhausted"))?;
                let theme_json = format!(
                    r#"{{ "bar": {{ "height": 32, "paddingX": 10, "background": "{bg}", "glassyAlpha": 0.28 }} }}"#
                );
                self.sim.drive(
                    &mut self.shell,
                    Event::IpcRequest {
                        id,
                        request: Request::ApplyTheme { theme_json },
                    },
                );
            }
            DeepAction::WallpaperChanged => {
                self.sim.drive(&mut self.shell, Event::WallpaperChanged);
            }
            DeepAction::WallpaperSampled { display } => {
                let d =
                    DisplayId::parse(&display).map_err(|e| Failure::assert("id", e.to_string()))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::WallpaperBandSampled {
                        display: d,
                        average: Rgba::from_u8(200, 200, 200, 255),
                    },
                );
            }
            DeepAction::PublishTopic { topic, seq } => {
                let cap = if topic == "battery" {
                    CapabilityName::Battery
                } else {
                    CapabilityName::Clock
                };
                let t = Topic::Capability(
                    TopicCapability::new(cap)
                        .map_err(|e| Failure::assert("topic", e.to_string()))?,
                );
                self.sim.drive(
                    &mut self.shell,
                    Event::TopicPublished {
                        topic: t,
                        value: TopicPayload::Json(Arc::new(json!({ "seq": seq }))),
                    },
                );
            }
            DeepAction::BeginReplay { scoped } => {
                let t = Topic::Capability(
                    TopicCapability::new(CapabilityName::Clock)
                        .map_err(|e| Failure::assert("topic", e.to_string()))?,
                );
                let scoped_plugin = if scoped {
                    Some(
                        PluginId::parse("p.svc")
                            .map_err(|e| Failure::assert("id", e.to_string()))?,
                    )
                } else {
                    None
                };
                self.sim.drive(
                    &mut self.shell,
                    Event::BeginReplay {
                        records: vec![TopicRecord {
                            topic: t,
                            value: json!({ "replayed": true }),
                            at_ms: 10,
                        }],
                        scoped_plugin,
                    },
                );
            }
            DeepAction::EndReplay => {
                self.sim.drive(&mut self.shell, Event::EndReplay);
            }
            DeepAction::SetDisplays { ids } => {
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
            DeepAction::AdvanceSec { secs } => {
                self.sim.advance(&mut self.shell, Duration::from_secs(secs));
            }
            DeepAction::Shutdown => {
                self.sim.drive(
                    &mut self.shell,
                    Event::ShutdownRequested {
                        exit: ProcessExit::Ok,
                    },
                );
            }
        }
        Ok(json!({
            "phase": format!("{:?}", self.shell.phase()),
            "mounts": self.shell.surfaces().mounts().len(),
            "feeds": self.shell.hub().running_feeds().len(),
            "timers": self.sim.armed_timers.len(),
        }))
    }
}

struct DeepHost;

impl Host for DeepHost {
    type App = DeepApp;
    type Action = DeepAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<DeepApp, Failure> {
        DeepApp::open()
    }

    fn act(&self, app: &mut DeepApp, action: DeepAction, _ctx: &HostCtx) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &DeepApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "phase": format!("{:?}", app.shell.phase()),
            "mounts": app.shell.surfaces().mounts().len(),
            "feeds": app.shell.hub().running_feeds().len(),
            "sim_feeds": app.sim.running_feeds.len(),
            "sim_timers": app.sim.armed_timers.len(),
            "menubar_hidden": app.sim.menubar_hidden,
        }))
    }
}

pub struct ShellDeepTest;

impl Test for ShellDeepTest {
    type State = ();
    type Action = DeepAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "shell-deep".to_owned(),
            description: Some(
                "Shell deep cross-machine invariants: manifest mutation, subscriptions, claims, reveal, bar, replay, shutdown"
                    .to_owned(),
            ),
            max_steps: Some(20),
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
        Hosts::new().host("shell", DeepHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<DeepAction>> {
        // Deliberately keep offering events even after Shutdown to test post-shutdown guards!
        vec![
            Choice::exact(DeepAction::VmLoaded {
                plugin: "p.svc".to_owned(),
                kind: "service".to_owned(),
            })
            .weight(3),
            Choice::exact(DeepAction::VmLoaded {
                plugin: "p.svc".to_owned(),
                kind: "overlay".to_owned(),
            })
            .weight(2),
            Choice::exact(DeepAction::VmLoaded {
                plugin: "p.bar".to_owned(),
                kind: "bar".to_owned(),
            })
            .weight(2),
            Choice::exact(DeepAction::VmFailed {
                plugin: "p.svc".to_owned(),
                kind: "service".to_owned(),
            })
            .weight(2),
            Choice::exact(DeepAction::ReloadPlugins { plugin: None }).weight(2),
            Choice::exact(DeepAction::ConfigMutateManifest {
                drop_surface: true,
                change_sub: true,
                reveal: true,
            })
            .weight(2),
            Choice::exact(DeepAction::ConfigMutateManifest {
                drop_surface: false,
                change_sub: false,
                reveal: false,
            })
            .weight(2),
            Choice::exact(DeepAction::ToggleEnabled {
                plugin: "p.bar".to_owned(),
            })
            .weight(2),
            Choice::exact(DeepAction::ToggleEnabled {
                plugin: "p.svc".to_owned(),
            }),
            Choice::exact(DeepAction::Summon {
                plugin: "p.svc".to_owned(),
                surface: "main".to_owned(),
            })
            .weight(3),
            Choice::exact(DeepAction::ClaimMenuBar {
                plugin: "p.svc".to_owned(),
            })
            .weight(2),
            Choice::exact(DeepAction::ReleaseMenuBar {
                plugin: "p.svc".to_owned(),
            }),
            Choice::exact(DeepAction::ClaimDock {
                plugin: "p.svc".to_owned(),
                edge: "bottom".to_owned(),
            }),
            Choice::exact(DeepAction::ReleaseDock {
                plugin: "p.svc".to_owned(),
            }),
            Choice::exact(DeepAction::TopEdgeEnter {
                display: "d1".to_owned(),
                native_shown: false,
            })
            .weight(2),
            Choice::exact(DeepAction::RevealSample {
                display: "d1".to_owned(),
                in_band: false,
                native_revealed: false,
            }),
            Choice::exact(DeepAction::ApplyTheme {
                bg: "none".to_owned(),
            }),
            Choice::exact(DeepAction::ApplyTheme {
                bg: "solid".to_owned(),
            }),
            Choice::exact(DeepAction::WallpaperChanged),
            Choice::exact(DeepAction::WallpaperSampled {
                display: "d1".to_owned(),
            }),
            Choice::exact(DeepAction::PublishTopic {
                topic: "clock".to_owned(),
                seq: 1,
            }),
            Choice::exact(DeepAction::PublishTopic {
                topic: "battery".to_owned(),
                seq: 2,
            }),
            Choice::exact(DeepAction::BeginReplay { scoped: false }),
            Choice::exact(DeepAction::BeginReplay { scoped: true }),
            Choice::exact(DeepAction::EndReplay),
            Choice::exact(DeepAction::SetDisplays {
                ids: vec!["d2".to_owned()],
            }),
            Choice::exact(DeepAction::SetDisplays {
                ids: vec!["d1".to_owned(), "d2".to_owned()],
            }),
            Choice::exact(DeepAction::AdvanceSec { secs: 2 }),
            Choice::exact(DeepAction::Shutdown),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: DeepAction) -> Result<(), Failure> {
        w.send("shell", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<DeepApp>("shell");
        app.shell
            .check_invariants()
            .map_err(|v| Failure::assert("shell-invariants", v.to_string()))?;

        // 1. Every mounted/parked surface must still be declared in its plugin's current catalog manifest.
        for key in app.shell.surfaces().mounts().keys() {
            let declared = app
                .shell
                .catalog()
                .get(&key.slot.plugin)
                .and_then(|m| m.surfaces.get(&key.slot.kind))
                .is_some_and(|names| names.contains(&key.surface));
            if !declared {
                return Err(Failure::assert(
                    "mount-declared-in-manifest",
                    format!(
                        "surface {}:{} still mounted/parked after removed from manifest",
                        key.slot, key.surface
                    ),
                ));
            }
        }

        // 2. Every running slot's StateHub subscriptions must match its current catalog manifest.
        for (slot, rec) in app.shell.slots().slots() {
            if matches!(rec.phase, SlotPhase::Running { .. }) {
                let wanted = app
                    .shell
                    .catalog()
                    .get(&slot.plugin)
                    .and_then(|m| m.subscribes.get(&slot.kind))
                    .cloned()
                    .unwrap_or_default();
                let actual: BTreeSet<Topic> = app
                    .shell
                    .hub()
                    .subscribers()
                    .iter()
                    .filter(|(_, subs)| subs.contains(slot))
                    .map(|(t, _)| t.clone())
                    .collect();
                if actual != wanted {
                    return Err(Failure::mismatch(
                        "running-slot-subscriptions-match-manifest",
                        wanted.iter().map(ToString::to_string).collect::<Vec<_>>(),
                        actual.iter().map(ToString::to_string).collect::<Vec<_>>(),
                    ));
                }
            }
        }

        // 3. SimHost running_feeds must equal Shell's StateHub running_feeds.
        if &app.sim.running_feeds != app.shell.hub().running_feeds() {
            return Err(Failure::mismatch(
                "sim-feeds-match-hub",
                app.shell.hub().running_feeds().len(),
                app.sim.running_feeds.len(),
            ));
        }

        // 4. Every claim owner must be a currently running slot, and menubar claim forbids reveal.
        for owner in app.shell.claims().all_owners() {
            if !app.shell.slots().is_running(&owner) {
                return Err(Failure::assert(
                    "claim-owner-running",
                    format!("claim held by non-running slot {owner}"),
                ));
            }
        }
        if app.shell.claims().menubar_hidden() && !app.shell.reveal().is_empty() {
            return Err(Failure::assert(
                "no-reveal-while-menubar-hidden",
                "MenuBarReveal has aside displays while menubar is hidden by claim",
            ));
        }

        // 5. Once ShuttingDown, SimHost must stay completely clean (no resurrected VMs/surfaces/timers/claims).
        if matches!(app.shell.phase(), ShellPhase::ShuttingDown) {
            let sim_surfaces = app.sim.mounted_surfaces.len() + app.sim.parked_surfaces.len();
            let sim_vms: usize = app.sim.running_vms.values().map(BTreeSet::len).sum();
            if sim_surfaces != 0 || sim_vms != 0 || !app.sim.armed_timers.is_empty() {
                return Err(Failure::assert(
                    "post-shutdown-clean",
                    format!(
                        "dirty state after shutdown: surfaces={sim_surfaces}, vms={sim_vms}, timers={}",
                        app.sim.armed_timers.len()
                    ),
                ));
            }
            if app.sim.menubar_hidden || app.sim.dock_reserve.is_some() || app.sim.restore_persisted
            {
                return Err(Failure::assert(
                    "post-shutdown-claims-released",
                    "system claims still active after shutdown",
                ));
            }
        }

        Ok(())
    }
}
