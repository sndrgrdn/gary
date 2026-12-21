use std::collections::BTreeSet;

use gary_config::{Palette, PluginManifest, ShellConfig, Theme};
use gary_core::sim::SimHost;
use gary_core::{Effect, Event, Shell, ShellPhase, Tokens};
use gary_protocol::Request;
use gary_types::{
    DisplayId, DisplayInfo, Pid, PluginId, Rect, SurfaceAddress, SurfaceLayer, SurfaceName,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum BootAction {
    Started,
    ConfigBeforeStart,
    Displays,
    Ping,
    Summon,
}

pub struct BootApp {
    shell: Shell,
    sim: SimHost,
    tokens: Tokens,
    last_effects: Vec<Effect>,
}

fn make_display() -> Result<DisplayInfo, Failure> {
    Ok(DisplayInfo {
        id: DisplayId::parse("d1").map_err(|e| Failure::assert("d", e.to_string()))?,
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: None,
        refresh_rate: 120,
    })
}

fn make_manifest() -> Result<PluginManifest, Failure> {
    let id = PluginId::parse("p.ov").map_err(|e| Failure::assert("id", e.to_string()))?;
    let surf = SurfaceName::parse("main").map_err(|e| Failure::assert("surf", e.to_string()))?;
    PluginManifest::builtin(
        id,
        "Ov".to_owned(),
        BTreeSet::new(),
        BTreeSet::new(),
        BTreeSet::new(),
        BTreeSet::from([surf]),
        false,
        true,
    )
    .map_err(|e| Failure::assert("mf", e.to_string()))
}

impl BootApp {
    fn open() -> Result<Self, Failure> {
        let own_pid = Pid::new(3000).ok_or_else(|| Failure::assert("pid", "bad pid"))?;
        Ok(Self {
            shell: Shell::new(own_pid),
            sim: SimHost::new(),
            tokens: Tokens::new(),
            last_effects: Vec::new(),
        })
    }

    fn apply(&mut self, action: BootAction) -> Result<Value, Failure> {
        let was_booting = self.shell.phase() == ShellPhase::Booting;
        let mf = make_manifest()?;
        let mut enabled = BTreeSet::new();
        enabled.insert(mf.id.clone());
        let config = ShellConfig {
            enabled,
            ..ShellConfig::default()
        };
        let theme = Theme::from_palette(&Palette::default());
        let displays = vec![make_display()?];

        let effects = match action {
            BootAction::Started => {
                let own_pid = Pid::new(3000).ok_or_else(|| Failure::assert("pid", "bad pid"))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::Started {
                        own_pid,
                        displays,
                        config,
                        theme,
                        catalog: vec![mf],
                    },
                )
            }
            BootAction::ConfigBeforeStart => self.sim.drive(
                &mut self.shell,
                Event::ConfigReloaded {
                    config,
                    theme,
                    catalog: vec![mf],
                },
            ),
            BootAction::Displays => self.sim.drive(
                &mut self.shell,
                Event::DisplaysChanged {
                    displays,
                    focused: None,
                },
            ),
            BootAction::Ping => {
                let id = self
                    .tokens
                    .issue_request()
                    .ok_or_else(|| Failure::assert("request-id", "token space exhausted"))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::IpcRequest {
                        id,
                        request: Request::Ping,
                    },
                )
            }
            BootAction::Summon => {
                let address = SurfaceAddress::parse("p.ov:main")
                    .map_err(|e| Failure::assert("addr", e.to_string()))?;
                self.sim.drive(
                    &mut self.shell,
                    Event::ShowSurface {
                        address,
                        origin: None,
                        layer: SurfaceLayer::Overlay,
                        focusable: true,
                    },
                )
            }
        };
        let effects_len = effects.len();
        self.last_effects = effects;

        // While in ShellPhase::Booting, non-Started events must NOT mutate slots, displays, or surfaces!
        if was_booting && !matches!(action, BootAction::Started) {
            if effects_len > 0 {
                return Err(Failure::assert(
                    "booting-accepted-non-start-event",
                    format!(
                        "Shell in Booting phase emitted {effects_len} effect(s) for {action:?}"
                    ),
                ));
            }
            if self.shell.phase() != ShellPhase::Booting
                || !self.shell.surfaces().displays().is_empty()
                || !self.shell.active_plugins().is_empty()
            {
                return Err(Failure::assert(
                    "booting-mutated-state",
                    format!(
                        "non-Started event {action:?} mutated shell in Booting phase: {:?}",
                        self.shell.phase()
                    ),
                ));
            }
        }

        // Event::Started must leave Booting and register the initial display and plugin.
        if was_booting && matches!(action, BootAction::Started) {
            if self.shell.phase() == ShellPhase::Booting {
                return Err(Failure::assert(
                    "started-stayed-booting",
                    "Shell remained in Booting phase after Event::Started",
                ));
            }
            if self.shell.surfaces().displays().len() != 1 {
                return Err(Failure::mismatch(
                    "started-display-count",
                    1usize,
                    self.shell.surfaces().displays().len(),
                ));
            }
            if self.shell.active_plugins().len() != 1 {
                return Err(Failure::mismatch(
                    "started-plugin-count",
                    1usize,
                    self.shell.active_plugins().len(),
                ));
            }
        }

        Ok(json!({
            "phase": format!("{:?}", self.shell.phase()),
            "effects": effects_len,
        }))
    }
}

struct BootHost;

impl Host for BootHost {
    type App = BootApp;
    type Action = BootAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<BootApp, Failure> {
        BootApp::open()
    }

    fn act(&self, app: &mut BootApp, action: BootAction, _ctx: &HostCtx) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &BootApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "phase": format!("{:?}", app.shell.phase()),
            "displays": app.shell.surfaces().displays().len(),
            "plugins": app.shell.active_plugins().len(),
        }))
    }
}

pub struct ShellBootTest;

impl Test for ShellBootTest {
    type State = ();
    type Action = BootAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "shell-boot".to_owned(),
            description: Some(
                "Shell Booting phase must ignore/reject lifecycle events before Event::Started"
                    .to_owned(),
            ),
            max_steps: Some(8),
            bug: None,
            services: None,
            hosts: vec!["boot".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("boot", BootHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<BootAction>> {
        vec![
            Choice::exact(BootAction::Started),
            Choice::exact(BootAction::ConfigBeforeStart).weight(2),
            Choice::exact(BootAction::Displays).weight(2),
            Choice::exact(BootAction::Ping),
            Choice::exact(BootAction::Summon),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: BootAction) -> Result<(), Failure> {
        w.send("boot", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<BootApp>("boot");
        app.shell
            .check_invariants()
            .map_err(|v| Failure::assert("invariants", v.to_string()))
    }
}
