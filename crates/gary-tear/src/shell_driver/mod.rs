//! Tear model for `ShellDriver` hosting a synthetic stateful native `GaryPlugin` fixture via
//! `ShellDriverConfig.extra_builtins`, with zero dependence on shipped built-in widgets.

mod fixture;

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gary_config::GaryPaths;
use gary_core::Event;
use gary_plugin_sdk::MediaKey;
use gary_protocol::{Request, Response};
use gary_shell::{ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    BarBackground, Instant, MediaKeyEvent, Modifiers, Pid, Platform, PluginId, SurfaceAddress,
    Topic, TopicPayload, WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::ui_check::{BAR_VIEWPORT, SurfaceTarget, VisualOpts, check_surface_visuals};

use fixture::{
    BAR_TARGET, FIXTURE_BAR_KEY, FIXTURE_ID, FIXTURE_SURFACE, ToggleFailPlatform, WIFI_TOPIC,
    fixture_builtin, single_display,
};

static NEXT_DRV_DIR: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum IpcVerb {
    List,
    TreeBar,
    TreeSurface,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum DriverAction {
    ToggleBarPill,
    ScrollBar { dy: f64 },
    TriggerAction { name: String },
    ClickRow { key: String },
    PublishWifiTopic { power: bool },
    TickFeeds { dt_ms: u64 },
    FireDueTimers { dt_ms: u64 },
    PressMediaKey,
    SummonSurface,
    HideSurface,
    DesktopClick,
    EscapeKey,
    SetPowerFail { fail: bool },
    ApplyTheme { bg: String },
    ReloadConfigFromDisk { enabled: bool },
    InspectIpc { verb: IpcVerb },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{FIXTURE_ID}"], "bar": {{ "left": ["{FIXTURE_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn require_ok(resp: Response, label: &str) -> Result<Value, Failure> {
    match resp {
        Response::Ok { value } => Ok(value),
        other => Err(Failure::assert(label, format!("{label} failed: {other:?}"))),
    }
}

pub struct DriverApp {
    root: PathBuf,
    paths: GaryPaths,
    platform: Arc<ToggleFailPlatform>,
    fail_power: Arc<AtomicBool>,
    driver: Option<ShellDriver>,
    now_ms: u64,
    enabled: bool,
    last_overlay_cmds: usize,
    log_cursor: usize,
}

impl DriverApp {
    fn driver(&self) -> &ShellDriver {
        #[expect(clippy::expect_used, reason = "driver is only taken during Drop")]
        self.driver.as_ref().expect("driver alive")
    }

    fn driver_mut(&mut self) -> &mut ShellDriver {
        #[expect(clippy::expect_used, reason = "driver is only taken during Drop")]
        self.driver.as_mut().expect("driver alive")
    }

    fn drain_overlays(&mut self) -> usize {
        let cmds = self.driver_mut().drain_overlay_commands();
        let n = cmds.len();
        self.last_overlay_cmds = n;
        n
    }
    fn open() -> Result<Self, Failure> {
        let id = NEXT_DRV_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("gary-tear-drv-{}-{id}", std::process::id()));
        let paths = GaryPaths::under_root(&root);
        fs::create_dir_all(&paths.config_dir)
            .map_err(|e| Failure::assert("mkdir-cfg", e.to_string()))?;
        fs::write(paths.shell_config(), shell_config_json(true))
            .map_err(|e| Failure::assert("write-cfg", e.to_string()))?;

        let fail_power = Arc::new(AtomicBool::new(false));
        let wrapped = Arc::new(ToggleFailPlatform {
            inner: FakePlatform::new(),
            fail_power: Arc::clone(&fail_power),
        });
        let platform: Arc<dyn Platform> = wrapped.clone();
        let mut driver = ShellDriver::boot(ShellDriverConfig {
            platform,
            drives_system: true,
            paths: paths.clone(),
            own_pid: Pid::new(4242).ok_or_else(|| Failure::assert("pid", "bad pid"))?,
            displays: vec![single_display()?],
            extra_builtins: vec![fixture_builtin()?],
        })
        .map_err(|e| Failure::assert("boot", e.to_string()))?;

        driver.drain_plugin_logs();
        let boot_log = fs::read_to_string(&paths.log_path).unwrap_or_default();
        if !boot_log.contains("fixture:boot") {
            return Err(Failure::assert(
                "missing-boot-effect",
                format!("expected fixture:boot in log, got: {boot_log}"),
            ));
        }
        if driver.next_timer_deadline().is_none() {
            return Err(Failure::assert(
                "missing-boot-timer",
                "expected Heartbeat boot timer to be armed",
            ));
        }
        let boot_overlays = driver.drain_overlay_commands().len();

        Ok(Self {
            root,
            paths,
            platform: wrapped,
            fail_power,
            driver: Some(driver),
            now_ms: 1_000,
            enabled: true,
            last_overlay_cmds: boot_overlays,
            log_cursor: boot_log.len(),
        })
    }

    fn now(&self) -> Instant {
        Instant::from_millis(self.now_ms)
    }

    fn wall(&self) -> WallTime {
        WallTime::from_micros((self.now_ms as i64) * 1_000)
    }

    fn drain_new_logs(&mut self) -> String {
        self.driver_mut().drain_plugin_logs();
        let Ok(mut file) = File::open(&self.paths.log_path) else {
            return String::new();
        };
        if file.seek(SeekFrom::Start(self.log_cursor as u64)).is_err() {
            return String::new();
        }
        let mut delta = String::new();
        let _ignored = file.read_to_string(&mut delta);
        self.log_cursor = self.log_cursor.saturating_add(delta.len());
        delta
    }

    fn send_ipc(&mut self, req: Request) -> Result<Response, Failure> {
        let line = req
            .encode_line()
            .map_err(|e| Failure::assert("enc", e.to_string()))?;
        let now = self.now();
        let wall = self.wall();
        let raw = self.driver_mut().handle_ipc_line(now, wall, &line);
        let _ = self.drain_overlays();
        Response::decode_line(&raw).map_err(|e| Failure::assert("dec", e.to_string()))
    }

    fn parse_addr(raw: &str) -> Result<SurfaceAddress, Failure> {
        SurfaceAddress::parse(raw).map_err(|e| Failure::assert("addr", e.to_string()))
    }

    fn assert_async_roundtrip(&mut self, value: &Value, expected_ok: bool) -> Result<(), Failure> {
        if value["handled"].as_bool() != Some(true) {
            return Err(Failure::assert(
                "async-row-unhandled",
                format!("expected handled=true while enabled, got: {value}"),
            ));
        }
        let now = self.now();
        let wall = self.wall();
        self.driver_mut().flush_plugin_events(now, wall);
        let logs = self.drain_new_logs();
        let req_id = logs
            .lines()
            .find_map(|line| {
                let (_, rest) = line.split_once("fixture:async-req:")?;
                let (_, id_str) = rest.split_once('#')?;
                id_str.trim().parse::<u64>().ok()
            })
            .ok_or_else(|| {
                Failure::assert(
                    "missing-async-req-log",
                    format!("expected async-req marker in logs: {logs}"),
                )
            })?;
        let ok_tag = format!("fixture:async-done:ok#{req_id}(");
        let err_tag = format!("fixture:async-done:err#{req_id}:");
        if expected_ok && !logs.contains(&ok_tag) {
            return Err(Failure::assert(
                "missing-async-ok",
                format!("expected {ok_tag} in logs: {logs}"),
            ));
        }
        if !expected_ok && !logs.contains(&err_tag) {
            return Err(Failure::assert(
                "missing-async-err",
                format!("expected {err_tag} in logs: {logs}"),
            ));
        }
        Ok(())
    }

    fn assert_handled(&self, value: &Value, label: &str) -> Result<(), Failure> {
        if value["handled"].as_bool() != Some(true) {
            return Err(Failure::assert(
                label,
                format!("expected handled=true while enabled, got: {value}"),
            ));
        }
        Ok(())
    }

    fn run_row_ipc(&mut self, req: Request, row: &str) -> Result<(), Failure> {
        let resp = self.send_ipc(req)?;
        if !self.enabled {
            let _ = self.drain_new_logs();
            return Ok(());
        }
        let value = require_ok(resp, &format!("row({row})"))?;
        match row {
            "wifi-scan" => self.assert_async_roundtrip(&value, true),
            "power-sleep" => {
                let expect_ok = !self.fail_power.load(Ordering::Acquire);
                self.assert_async_roundtrip(&value, expect_ok)
            }
            "arm-debounce" => {
                self.assert_handled(&value, "arm-debounce-unhandled")?;
                let now = self.now();
                let wall = self.wall();
                self.driver_mut().flush_plugin_events(now, wall);
                let logs = self.drain_new_logs();
                if !logs.contains("fixture:debounce-armed") {
                    return Err(Failure::assert(
                        "missing-debounce-armed-log",
                        format!("expected fixture:debounce-armed in logs: {logs}"),
                    ));
                }
                Ok(())
            }
            "cancel-debounce" => {
                self.assert_handled(&value, "cancel-debounce-unhandled")?;
                let now = self.now();
                let wall = self.wall();
                self.driver_mut().flush_plugin_events(now, wall);
                let logs = self.drain_new_logs();
                if !logs.contains("fixture:debounce-cancelled") {
                    return Err(Failure::assert(
                        "missing-debounce-cancelled-log",
                        format!("expected fixture:debounce-cancelled in logs: {logs}"),
                    ));
                }
                Ok(())
            }
            "wifi-power" => {
                self.assert_handled(&value, "wifi-power-unhandled")?;
                let now = self.now();
                let wall = self.wall();
                self.driver_mut().flush_plugin_events(now, wall);
                let _ = self.drain_new_logs();
                Ok(())
            }
            _ => {
                let now = self.now();
                let wall = self.wall();
                self.driver_mut().flush_plugin_events(now, wall);
                let _ = self.drain_new_logs();
                Ok(())
            }
        }
    }

    fn apply(&mut self, action: DriverAction) -> Result<Value, Failure> {
        self.now_ms += 25;
        match action {
            DriverAction::ToggleBarPill => {
                let resp = self.send_ipc(Request::Click {
                    target: Self::parse_addr(BAR_TARGET)?,
                    key: FIXTURE_BAR_KEY.to_owned(),
                })?;
                let value = require_ok(resp, "toggle-bar-pill-failed")?;
                if self.enabled {
                    self.assert_handled(&value, "toggle-bar-pill-unhandled")?;
                }
                let now = self.now();
                let wall = self.wall();
                self.driver_mut().flush_plugin_events(now, wall);
                let _ = self.drain_new_logs();
                Ok(json!({ "ok": true }))
            }
            DriverAction::ScrollBar { dy } => {
                let resp = self.send_ipc(Request::Scroll {
                    target: Self::parse_addr(BAR_TARGET)?,
                    dx: 0.0,
                    dy,
                })?;
                let value = require_ok(resp, "scroll-bar-failed")?;
                if self.enabled {
                    self.assert_handled(&value, "scroll-bar-unhandled")?;
                }
                let logs = self.drain_new_logs();
                if self.enabled && !logs.contains("fixture:scroll:") {
                    return Err(Failure::assert(
                        "missing-scroll-log",
                        format!("expected fixture:scroll: in logs: {logs}"),
                    ));
                }
                Ok(json!({ "dy": dy }))
            }
            DriverAction::TriggerAction { name } => {
                let target = Self::parse_addr(FIXTURE_SURFACE)?;
                self.run_row_ipc(
                    Request::Action {
                        target,
                        name: name.clone(),
                    },
                    &name,
                )?;
                Ok(json!({ "action": name }))
            }
            DriverAction::ClickRow { key } => {
                let target = Self::parse_addr(FIXTURE_SURFACE)?;
                self.run_row_ipc(
                    Request::Click {
                        target,
                        key: key.clone(),
                    },
                    &key,
                )?;
                Ok(json!({ "key": key }))
            }
            DriverAction::PublishWifiTopic { power } => {
                let mut snap = self.platform.inner.wifi_snapshot();
                snap.power = Some(power);
                let topic = Topic::Capability(WIFI_TOPIC);
                let now = self.now();
                let wall = self.wall();
                self.driver_mut().dispatch(
                    now,
                    wall,
                    Event::TopicPublished {
                        topic,
                        value: TopicPayload::Wifi(Arc::new(snap)),
                    },
                );
                let _ = self.drain_new_logs();
                Ok(json!({ "power": power }))
            }
            DriverAction::TickFeeds { dt_ms } => {
                self.now_ms += dt_ms;
                let now = self.now();
                let wall = self.wall();
                let n = self.driver_mut().tick_feeds(now, wall);
                let _ = self.drain_new_logs();
                Ok(json!({ "updates": n }))
            }
            DriverAction::FireDueTimers { dt_ms } => {
                self.now_ms += dt_ms;
                let now = self.now();
                let wall = self.wall();
                let n = self.driver_mut().fire_due_timers(now, wall);
                let _ = self.drain_new_logs();
                Ok(json!({ "fired": n }))
            }
            DriverAction::PressMediaKey => {
                let now = self.now();
                let wall = self.wall();
                let handled = self.driver_mut().handle_media_key_event(
                    now,
                    wall,
                    MediaKeyEvent {
                        key: MediaKey::Play,
                        down: true,
                        is_repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                );
                if handled != self.enabled {
                    return Err(Failure::mismatch(
                        "media-key-claim-mismatch",
                        self.enabled,
                        handled,
                    ));
                }
                let logs = self.drain_new_logs();
                if self.enabled && !logs.contains("fixture:media:play:") {
                    return Err(Failure::assert(
                        "media-key-missing-log",
                        format!("expected fixture:media:play in logs: {logs}"),
                    ));
                }
                Ok(json!({ "handled": handled }))
            }
            DriverAction::SummonSurface => {
                let resp = self.send_ipc(Request::Summon {
                    target: Self::parse_addr(FIXTURE_SURFACE)?,
                })?;
                if !self.enabled && matches!(resp, Response::Ok { .. }) {
                    return Err(Failure::assert(
                        "summon-disabled-plugin-returned-ok",
                        format!("Summon returned Ok for disabled plugin: {resp:?}"),
                    ));
                }
                if self.enabled && !matches!(resp, Response::Ok { .. }) {
                    return Err(Failure::assert(
                        "summon-enabled-failed",
                        format!("Summon failed for enabled plugin: {resp:?}"),
                    ));
                }
                let _ = self.drain_new_logs();
                Ok(json!({ "ok": matches!(resp, Response::Ok { .. }) }))
            }
            DriverAction::HideSurface => {
                let resp = self.send_ipc(Request::Hide {
                    target: Self::parse_addr(FIXTURE_SURFACE)?,
                })?;
                let _ = self.drain_new_logs();
                Ok(json!({ "ok": matches!(resp, Response::Ok { .. }) }))
            }
            DriverAction::DesktopClick => {
                let now = self.now();
                let wall = self.wall();
                let dismissed = self
                    .driver_mut()
                    .handle_desktop_click(now, wall, 200.0, 500.0);
                let _ = self.drain_new_logs();
                Ok(json!({ "dismissed": dismissed }))
            }
            DriverAction::EscapeKey => {
                let resp = self.send_ipc(Request::Key {
                    target: Self::parse_addr(FIXTURE_SURFACE)?,
                    key: "escape".to_owned(),
                })?;
                let _ = self.drain_new_logs();
                Ok(json!({ "ok": matches!(resp, Response::Ok { .. }) }))
            }
            DriverAction::SetPowerFail { fail } => {
                self.fail_power.store(fail, Ordering::Release);
                Ok(json!({ "fail_power": fail }))
            }
            DriverAction::ApplyTheme { bg } => {
                let resp = self.send_ipc(Request::ApplyTheme {
                    theme_json: format!(
                        r#"{{ "bar": {{ "height": 32, "paddingX": 10, "background": "{bg}", "glassyAlpha": 0.28 }} }}"#
                    ),
                })?;
                require_ok(resp, &format!("apply-theme({bg})"))?;
                let expected_bg = if bg == "solid" {
                    BarBackground::Solid
                } else {
                    BarBackground::None
                };
                if self.driver().shell().theme().bar.background != expected_bg {
                    return Err(Failure::mismatch(
                        "apply-theme-did-not-update-bar-bg",
                        format!("{expected_bg:?}"),
                        format!("{:?}", self.driver().shell().theme().bar.background),
                    ));
                }
                let bar_opts = VisualOpts::bar().allow_empty(!self.enabled);
                let _ = check_surface_visuals(
                    &mut self.driver,
                    SurfaceTarget::Bar(0),
                    (BAR_VIEWPORT.0, 38.0),
                    &bar_opts,
                    "shell-driver/bar",
                )?;
                Ok(json!({ "bg": bg }))
            }
            DriverAction::ReloadConfigFromDisk { enabled } => {
                self.enabled = enabled;
                fs::write(self.paths.shell_config(), shell_config_json(enabled))
                    .map_err(|e| Failure::assert("write-cfg", e.to_string()))?;
                let now = self.now();
                let wall = self.wall();
                self.driver_mut()
                    .reload_from_disk(now, wall)
                    .map_err(|e| Failure::assert("reload-disk", e.to_string()))?;
                let _ = self.drain_overlays();
                let _ = self.drain_new_logs();
                Ok(json!({ "enabled": enabled, "plugins": self.driver().loaded_plugin_count() }))
            }
            DriverAction::InspectIpc { verb } => {
                let req = match verb {
                    IpcVerb::List => Request::ListPlugins,
                    IpcVerb::TreeBar => Request::Tree {
                        target: Self::parse_addr(BAR_TARGET)?,
                    },
                    IpcVerb::TreeSurface => Request::Tree {
                        target: Self::parse_addr(FIXTURE_SURFACE)?,
                    },
                };
                let value = require_ok(self.send_ipc(req)?, &format!("{verb:?}"))?;
                match verb {
                    IpcVerb::List => {
                        let has_fixture = value.to_string().contains(FIXTURE_ID);
                        if self.enabled && !has_fixture {
                            return Err(Failure::assert(
                                "list-missing-fixture",
                                format!("ListPlugins omitted {FIXTURE_ID}: {value}"),
                            ));
                        }
                        if !self.enabled && value.as_array().is_none_or(|arr| !arr.is_empty()) {
                            return Err(Failure::assert(
                                "list-not-empty-when-disabled",
                                format!("ListPlugins should be empty when disabled: {value}"),
                            ));
                        }
                    }
                    IpcVerb::TreeBar => {
                        if self.enabled && !value.to_string().contains(FIXTURE_BAR_KEY) {
                            return Err(Failure::assert(
                                "tree-bar-missing-fixture",
                                format!("Tree(bar) omitted {FIXTURE_BAR_KEY}: {value}"),
                            ));
                        }
                    }
                    IpcVerb::TreeSurface => {
                        if value["pluginLoaded"].as_bool() != Some(self.enabled) {
                            return Err(Failure::mismatch(
                                "tree-surface-plugin-loaded",
                                Some(self.enabled),
                                value["pluginLoaded"].as_bool(),
                            ));
                        }
                    }
                }
                Ok(json!({ "verb": format!("{verb:?}") }))
            }
        }
    }
}

impl Drop for DriverApp {
    fn drop(&mut self) {
        drop(self.driver.take());
        drop(fs::remove_dir_all(&self.root));
    }
}

struct DriverHost;

impl Host for DriverHost {
    type App = DriverApp;
    type Action = DriverAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<DriverApp, Failure> {
        DriverApp::open()
    }

    fn act(
        &self,
        app: &mut DriverApp,
        action: DriverAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &DriverApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "plugins": app.driver().loaded_plugin_count(),
            "feeds": app.driver().active_feed_count(),
            "fail_power": app.fail_power.load(Ordering::Acquire),
            "mounts": app.driver().shell().surfaces().mounts().len(),
            "last_overlay_cmds": app.last_overlay_cmds,
        }))
    }
}

pub struct ShellDriverTest;

impl Test for ShellDriverTest {
    type State = ();
    type Action = DriverAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "shell-driver".to_owned(),
            description: Some(
                "ShellDriver with synthetic native GaryPlugin fixture via extra_builtins: boot, topics, UI events, media keys, timers, surfaces, theme, reload, IPC, async Ok/Err, and check_invariants"
                    .to_owned(),
            ),
            max_steps: Some(16),
            bug: None,
            services: None,
            hosts: vec!["drv".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("drv", DriverHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<DriverAction>> {
        vec![
            Choice::exact(DriverAction::ToggleBarPill).weight(2),
            Choice::exact(DriverAction::ScrollBar { dy: 12.0 }),
            Choice::exact(DriverAction::ScrollBar { dy: -12.0 }),
            Choice::exact(DriverAction::TriggerAction {
                name: "arm-debounce".to_owned(),
            })
            .weight(2),
            Choice::exact(DriverAction::TriggerAction {
                name: "cancel-debounce".to_owned(),
            }),
            Choice::exact(DriverAction::TriggerAction {
                name: "wifi-scan".to_owned(),
            })
            .weight(2),
            Choice::exact(DriverAction::TriggerAction {
                name: "power-sleep".to_owned(),
            })
            .weight(2),
            Choice::exact(DriverAction::ClickRow {
                key: "wifi-power".to_owned(),
            }),
            Choice::exact(DriverAction::ClickRow {
                key: "power-sleep".to_owned(),
            }),
            Choice::exact(DriverAction::PublishWifiTopic { power: true }),
            Choice::exact(DriverAction::PublishWifiTopic { power: false }),
            Choice::exact(DriverAction::TickFeeds { dt_ms: 1_100 }),
            Choice::exact(DriverAction::FireDueTimers { dt_ms: 300 }).weight(2),
            Choice::exact(DriverAction::FireDueTimers { dt_ms: 600 }),
            Choice::exact(DriverAction::PressMediaKey),
            Choice::exact(DriverAction::SummonSurface).weight(2),
            Choice::exact(DriverAction::HideSurface),
            Choice::exact(DriverAction::DesktopClick),
            Choice::exact(DriverAction::EscapeKey),
            Choice::exact(DriverAction::SetPowerFail { fail: true }).weight(2),
            Choice::exact(DriverAction::SetPowerFail { fail: false }),
            Choice::exact(DriverAction::ApplyTheme {
                bg: "solid".to_owned(),
            }),
            Choice::exact(DriverAction::ApplyTheme {
                bg: "none".to_owned(),
            }),
            Choice::exact(DriverAction::ReloadConfigFromDisk { enabled: false }),
            Choice::exact(DriverAction::ReloadConfigFromDisk { enabled: true }),
            Choice::exact(DriverAction::InspectIpc {
                verb: IpcVerb::List,
            }),
            Choice::exact(DriverAction::InspectIpc {
                verb: IpcVerb::TreeBar,
            }),
            Choice::exact(DriverAction::InspectIpc {
                verb: IpcVerb::TreeSurface,
            }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: DriverAction) -> Result<(), Failure> {
        w.send("drv", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<DriverApp>("drv");
        app.driver()
            .check_invariants()
            .map_err(|v| Failure::assert("driver-invariants", v.to_string()))?;

        let fixture_id =
            PluginId::parse(FIXTURE_ID).map_err(|e| Failure::assert("id", e.to_string()))?;

        if app.enabled {
            if app.driver().loaded_plugin_count() != 1 {
                return Err(Failure::mismatch(
                    "enabled-one-plugin",
                    1usize,
                    app.driver().loaded_plugin_count(),
                ));
            }
            if !app.driver().has_plugin(&fixture_id) {
                return Err(Failure::assert(
                    "enabled-has-fixture-plugin",
                    "tear.fixture missing from loaded plugins while enabled",
                ));
            }
        } else {
            if app.driver().loaded_plugin_count() != 0 {
                return Err(Failure::mismatch(
                    "disabled-zero-plugins",
                    0usize,
                    app.driver().loaded_plugin_count(),
                ));
            }
            if app.driver().active_feed_count() != 0 {
                return Err(Failure::mismatch(
                    "disabled-zero-feeds",
                    0usize,
                    app.driver().active_feed_count(),
                ));
            }
        }
        Ok(())
    }
}
