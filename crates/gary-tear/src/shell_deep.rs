use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_core::sim::SimHost;
use gary_core::{Event, Shell, ShellPhase, Tokens};
use gary_protocol::{ProcessExit, Request};
use gary_types::{
    CapabilityName, DisplayId, DisplayInfo, NotchRange, Pid, PluginId, Rect, Rgba, SurfaceAddress,
    SurfaceName, Topic, TopicCapability, TopicPayload,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum DeepAction {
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
    WallpaperSampled {
        display: String,
        dark: bool,
    },
    PublishTopic {
        topic: String,
        seq: u64,
    },
    SetDisplays {
        ids: Vec<String>,
        with_notch: bool,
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
    let sub_cap = if change_sub {
        CapabilityName::Battery
    } else {
        CapabilityName::Clock
    };
    let sub = Topic::Capability(
        TopicCapability::new(sub_cap).map_err(|e| Failure::assert("topic", e.to_string()))?,
    );
    let surf_name = if drop_surface { "alt" } else { "main" };
    let surf = SurfaceName::parse(surf_name).map_err(|e| Failure::assert("surf", e.to_string()))?;
    let clock = Topic::Capability(
        TopicCapability::new(CapabilityName::Clock)
            .map_err(|e| Failure::assert("topic", e.to_string()))?,
    );

    let svc = PluginManifest::builtin(
        PluginId::parse("p.svc").map_err(|e| Failure::assert("id", e.to_string()))?,
        "Svc".to_owned(),
        BTreeSet::new(),
        BTreeSet::from([sub]),
        BTreeSet::new(),
        BTreeSet::from([surf]),
        false,
        true,
    )
    .map_err(|e| Failure::assert("mf", e.to_string()))?;
    let bar = PluginManifest::builtin(
        PluginId::parse("p.bar").map_err(|e| Failure::assert("id", e.to_string()))?,
        "Custom Bar".to_owned(),
        BTreeSet::new(),
        BTreeSet::from([clock]),
        BTreeSet::new(),
        BTreeSet::new(),
        true,
        false,
    )
    .map_err(|e| Failure::assert("mf", e.to_string()))?;

    Ok(vec![svc, bar])
}

fn make_display(id: &str, index: usize, with_notch: bool) -> Result<DisplayInfo, Failure> {
    let notch = if with_notch && index == 0 {
        Some(NotchRange::new(656.0, 856.0).ok_or_else(|| Failure::assert("notch", "bad notch"))?)
    } else {
        None
    };
    Ok(DisplayInfo {
        id: DisplayId::parse(id).map_err(|e| Failure::assert("display", e.to_string()))?,
        index,
        frame: Rect::new((index as f64) * 1512.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch,
        refresh_rate: 120,
    })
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
        let displays = vec![make_display("d1", 0, false)?, make_display("d2", 1, false)?];
        let mut app = Self {
            shell: Shell::new(own_pid),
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
                let theme_before = self.shell.theme().clone();
                let theme_json = match bg.as_str() {
                    "light" => {
                        r##"{ "colors": { "background": "#f5f5f7", "foreground": "#1d1d1f", "accent": "#0071e3" }, "bar": { "height": 32, "paddingX": 10, "background": "solid", "glassyAlpha": 0.28 } }"##
                            .to_owned()
                    }
                    "invalid" => "{ not valid json".to_owned(),
                    _ => format!(
                        r#"{{ "bar": {{ "height": 32, "paddingX": 10, "background": "{bg}", "glassyAlpha": 0.28 }} }}"#
                    ),
                };
                let was_running = !matches!(self.shell.phase(), ShellPhase::ShuttingDown);
                let effects = self.sim.drive(
                    &mut self.shell,
                    Event::IpcRequest {
                        id,
                        request: Request::ApplyTheme { theme_json },
                    },
                );
                if bg == "invalid" {
                    if self.shell.theme() != &theme_before {
                        return Err(Failure::assert(
                            "invalid-theme-mutated-state",
                            "malformed ApplyTheme mutated shell theme",
                        ));
                    }
                    if was_running {
                        let got_err = effects.iter().any(|fx| {
                            matches!(
                                fx,
                                gary_core::Effect::IpcReply {
                                    id: reply_id,
                                    response: gary_protocol::Response::Error { .. },
                                } if *reply_id == id
                            )
                        });
                        if !got_err {
                            return Err(Failure::assert(
                                "invalid-theme-missing-err-reply",
                                format!(
                                    "malformed ApplyTheme did not emit Error reply: {effects:?}"
                                ),
                            ));
                        }
                    }
                }
            }
            DeepAction::WallpaperSampled { display, dark } => {
                let d =
                    DisplayId::parse(&display).map_err(|e| Failure::assert("id", e.to_string()))?;
                let average = if dark {
                    Rgba::from_u8(24, 24, 28, 255)
                } else {
                    Rgba::from_u8(220, 220, 225, 255)
                };
                self.sim.drive(
                    &mut self.shell,
                    Event::WallpaperBandSampled {
                        display: d,
                        average,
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
            DeepAction::SetDisplays { ids, with_notch } => {
                let mut displays = Vec::with_capacity(ids.len());
                for (i, id) in ids.iter().enumerate() {
                    displays.push(make_display(id, i, with_notch)?);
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
            Choice::exact(DeepAction::TopEdgeEnter {
                display: "d1".to_owned(),
                native_shown: false,
            })
            .weight(2),
            Choice::exact(DeepAction::TopEdgeEnter {
                display: "d1".to_owned(),
                native_shown: true,
            }),
            Choice::exact(DeepAction::RevealSample {
                display: "d1".to_owned(),
                in_band: false,
                native_revealed: false,
            }),
            Choice::exact(DeepAction::RevealSample {
                display: "d1".to_owned(),
                in_band: true,
                native_revealed: false,
            }),
            Choice::exact(DeepAction::RevealSample {
                display: "d1".to_owned(),
                in_band: false,
                native_revealed: true,
            }),
            Choice::exact(DeepAction::RevealSample {
                display: "d1".to_owned(),
                in_band: true,
                native_revealed: true,
            }),
            Choice::exact(DeepAction::ApplyTheme {
                bg: "none".to_owned(),
            }),
            Choice::exact(DeepAction::ApplyTheme {
                bg: "solid".to_owned(),
            }),
            Choice::exact(DeepAction::ApplyTheme {
                bg: "light".to_owned(),
            }),
            Choice::exact(DeepAction::ApplyTheme {
                bg: "invalid".to_owned(),
            }),
            Choice::exact(DeepAction::WallpaperSampled {
                display: "d1".to_owned(),
                dark: true,
            }),
            Choice::exact(DeepAction::WallpaperSampled {
                display: "d1".to_owned(),
                dark: false,
            }),
            Choice::exact(DeepAction::PublishTopic {
                topic: "clock".to_owned(),
                seq: 1,
            }),
            Choice::exact(DeepAction::PublishTopic {
                topic: "battery".to_owned(),
                seq: 2,
            }),
            Choice::exact(DeepAction::SetDisplays {
                ids: Vec::new(),
                with_notch: false,
            }),
            Choice::exact(DeepAction::SetDisplays {
                ids: vec!["d2".to_owned()],
                with_notch: false,
            }),
            Choice::exact(DeepAction::SetDisplays {
                ids: vec!["d1".to_owned(), "d2".to_owned()],
                with_notch: true,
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
                .get(&key.plugin)
                .is_some_and(|m| m.surfaces.contains(&key.surface));
            if !declared {
                return Err(Failure::assert(
                    "mount-declared-in-manifest",
                    format!(
                        "surface {}:{} still mounted/parked after removed from manifest",
                        key.plugin, key.surface
                    ),
                ));
            }
        }

        // 2. Every active plugin's StateHub subscriptions must match its current catalog manifest.
        for plugin in app.shell.active_plugins() {
            let wanted = app
                .shell
                .catalog()
                .get(plugin)
                .map(|m| m.subscribes.clone())
                .unwrap_or_default();
            let actual: BTreeSet<Topic> = app
                .shell
                .hub()
                .subscribers()
                .iter()
                .filter(|(_, subs)| subs.contains(plugin))
                .map(|(t, _)| t.clone())
                .collect();
            if actual != wanted {
                return Err(Failure::mismatch(
                    "active-plugin-subscriptions-match-manifest",
                    wanted.iter().map(ToString::to_string).collect::<Vec<_>>(),
                    actual.iter().map(ToString::to_string).collect::<Vec<_>>(),
                ));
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

        // 4. Once ShuttingDown, SimHost must stay completely clean (no resurrected surfaces/timers).
        if matches!(app.shell.phase(), ShellPhase::ShuttingDown) {
            let sim_surfaces = app.sim.mounted_surfaces.len() + app.sim.parked_surfaces.len();
            if sim_surfaces != 0 || !app.sim.armed_timers.is_empty() {
                return Err(Failure::assert(
                    "post-shutdown-clean",
                    format!(
                        "dirty state after shutdown: surfaces={sim_surfaces}, timers={}",
                        app.sim.armed_timers.len()
                    ),
                ));
            }
        }

        Ok(())
    }
}
