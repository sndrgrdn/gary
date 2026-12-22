//! Synchronous zero-wait Tear model (with Dark+Light Metal GPU checks) for `gary.menu`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{Platform, PowerAction, WallTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, VisualOpts};

const MENU_ID: &str = "gary.menu";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.menu:panel";

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum MenuAction {
    ClickBar,
    ClickReload,
    ClickLock,
    ClickSleep,
    SetEnabled { enabled: bool },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{MENU_ID}"], "bar": {{ "left": ["{MENU_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

pub struct MenuApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    panel_open: bool,
}

impl MenuApp {
    fn open() -> Result<Self, Failure> {
        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness =
            PluginHarness::boot("menu", &shell_config_json(true), platform, 4747, |_| Ok(()))?;
        let mut app = Self {
            harness,
            fake,
            enabled: true,
            panel_open: false,
        };
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            app.check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        Ok(app)
    }

    fn check_visual_matrix(&mut self) -> Result<(), Failure> {
        let opts = VisualOpts::panel(PANEL_SHADOW_PAD);
        let elements = self
            .harness
            .check_bar_and_panel_visuals(MENU_ID, Some("panel"), &opts)?;
        let card = elements
            .iter()
            .find(|e| {
                !e.exiting
                    && (e.rect[0] - PANEL_SHADOW_PAD).abs() <= 1.0
                    && (e.rect[1] - PANEL_SHADOW_PAD).abs() <= 1.0
                    && e.rect[2] > 100.0
            })
            .ok_or_else(|| Failure::assert("menu-card-missing", "panel card not found"))?;
        let first_row = elements
            .iter()
            .find(|e| !e.exiting && e.label.as_deref() == Some("Switch Theme…"))
            .ok_or_else(|| {
                Failure::assert("menu-switch-theme-missing", "Switch Theme… row missing")
            })?;
        let sleep_row = elements
            .iter()
            .find(|e| !e.exiting && e.label.as_deref() == Some("Sleep"))
            .ok_or_else(|| Failure::assert("menu-sleep-missing", "Sleep row missing"))?;
        let top_pad = first_row.rect[1] - card.rect[1];
        let bottom_pad = (card.rect[1] + card.rect[3]) - (sleep_row.rect[1] + sleep_row.rect[3]);
        if (top_pad - bottom_pad).abs() > 1.5 {
            return Err(Failure::assert(
                "menu-vertical-padding-asymmetry",
                format!("top_pad={top_pad:.2}pt vs bottom_pad={bottom_pad:.2}pt"),
            ));
        }
        Ok(())
    }

    fn assert_bar_matches(&mut self) -> Result<(), Failure> {
        let elements = self.harness.bar_elements()?;
        let has_pill = elements
            .iter()
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Gary Menu"));
        if has_pill != self.enabled {
            return Err(Failure::mismatch("menu-bar-pill", self.enabled, has_pill));
        }
        Ok(())
    }

    fn apply(&mut self, action: MenuAction) -> Result<Value, Failure> {
        match action {
            MenuAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Gary Menu".to_owned())?;
                if self.enabled {
                    self.panel_open = !self.panel_open;
                    if self.panel_open {
                        let elements = self.harness.surface_elements(PANEL_TARGET)?;
                        for label in [
                            "Switch Theme…",
                            "Next Wallpaper",
                            "Reload Config",
                            "Lock Screen",
                            "Sleep",
                        ] {
                            if !elements
                                .iter()
                                .any(|el| el.get("label").and_then(Value::as_str) == Some(label))
                            {
                                return Err(Failure::assert(
                                    "menu-row-missing",
                                    format!("missing {label:?}"),
                                ));
                            }
                        }
                    }
                }
                Ok(res)
            }
            MenuAction::ClickReload => {
                let res = self
                    .harness
                    .click(PANEL_TARGET, "Reload Config".to_owned())?;
                if self.enabled {
                    let was_open = self.panel_open;
                    let handled = res.get("handled").and_then(Value::as_bool) == Some(true);
                    if was_open && !handled {
                        return Err(Failure::assert(
                            "menu-reload-unhandled",
                            format!("expected Reload Config handled=true while open, got {res}"),
                        ));
                    }
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                    if was_open
                        && self
                            .harness
                            .driver()
                            .shell()
                            .surfaces()
                            .mounts()
                            .keys()
                            .any(|k| k.plugin.as_str() == MENU_ID && k.surface.as_str() == "panel")
                    {
                        return Err(Failure::assert(
                            "menu-reload-left-panel-open",
                            "expected Reload Config to hide gary.menu:panel",
                        ));
                    }
                    self.panel_open = false;
                }
                Ok(res)
            }
            MenuAction::ClickLock | MenuAction::ClickSleep => {
                let (label, want_power) = match action {
                    MenuAction::ClickLock => ("Lock Screen", PowerAction::Lock),
                    _ => ("Sleep", PowerAction::Sleep),
                };
                drop(self.fake.take_mutations());
                let res = self.harness.click(PANEL_TARGET, label.to_owned())?;
                let muts = self.fake.take_mutations();
                if self.enabled {
                    if !muts.contains(&FakeMutation::PowerAction(want_power)) {
                        return Err(Failure::assert(
                            "menu-power-mutation",
                            format!("expected {want_power:?}, got {muts:?}"),
                        ));
                    }
                    self.panel_open = false;
                } else if !muts.is_empty() {
                    return Err(Failure::assert(
                        "menu-disabled-mutation",
                        format!("unexpected mutations: {muts:?}"),
                    ));
                }
                Ok(res)
            }
            MenuAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                self.assert_bar_matches()?;
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct MenuHost;

impl Host for MenuHost {
    type App = MenuApp;
    type Action = MenuAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<MenuApp, Failure> {
        MenuApp::open()
    }

    fn act(&self, app: &mut MenuApp, action: MenuAction, _ctx: &HostCtx) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &MenuApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
        }))
    }
}

pub struct GaryMenuTest;

impl Test for GaryMenuTest {
    type State = ();
    type Action = MenuAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-menu".to_owned(),
            description: Some(
                "gary.menu bar pill and popover: Dark+Light Rune CPU layout + Metal GPU checks, vertical padding symmetry, reload/lock/sleep actions, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec!["menu".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("menu", MenuHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<MenuAction>> {
        vec![
            Choice::exact(MenuAction::ClickBar).weight(3),
            Choice::exact(MenuAction::ClickReload).weight(2),
            Choice::exact(MenuAction::ClickLock).weight(2),
            Choice::exact(MenuAction::ClickSleep).weight(2),
            Choice::exact(MenuAction::SetEnabled { enabled: false }),
            Choice::exact(MenuAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: MenuAction) -> Result<(), Failure> {
        w.send("menu", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<MenuApp>("menu");
        app.harness.check_plugin_invariants(MENU_ID, app.enabled)
    }
}
