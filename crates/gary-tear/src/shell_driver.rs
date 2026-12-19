use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::GaryPaths;
use gary_protocol::{Request, Response};
use gary_shell::{OverlayCommand, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    DisplayId, DisplayInfo, Instant, NotchRange, Pid, Platform, PluginId, Rect, SurfaceAddress,
    WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

static NEXT_DRV_DIR: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum DriverAction {
    CallMethod { method: String },
    CallMultiKindService,
    EditPluginSource { variant: String },
    ReloadPlugins,
    ReloadConfigFromDisk { enabled: bool },
    SummonSurface,
    ApplyTheme { bg: String },
    TickFeeds { dt_ms: u64 },
    FireDueTimers,
    InspectIpc { verb: String },
}

pub struct DriverApp {
    root: PathBuf,
    paths: GaryPaths,
    fake: Arc<FakePlatform>,
    driver: ShellDriver,
    now_ms: u64,
    enabled: bool,
    had_live_vm_on_enable: bool,
    last_source_valid: bool,
    live_hotkeys: usize,
}

const PLUGIN_V1: &str = r#"
const toast = require("@gary/toast");
const hk = require("@gary/hotkeys");
const hyper = require("@gary/hyperkey");
const mb = require("@gary/menubar");
const dock = require("@gary/dock");
let count = 0;
export function saveHotState() { return { count }; }
export function loadHotState(s) { if (s && typeof s.count === "number") count = s.count; }
export function ping() { count += 1; return { v: 1, count }; }
export function claimAll() {
  toast.show("Hi", "Body", "info", 400);
  hk.register("k1", "hyper+m");
  hyper.start({ shift: false, tap: "escape" });
  mb.hide();
  dock.reserve("bottom", 48);
  return true;
}
export function releaseAll() {
  hk.unregister("k1");
  hyper.stop();
  mb.show();
  dock.release();
  return true;
}
"#;

const PLUGIN_V2: &str = r#"
const toast = require("@gary/toast");
const hk = require("@gary/hotkeys");
const hyper = require("@gary/hyperkey");
let count = 0;
export function saveHotState() { return { count }; }
export function loadHotState(s) { if (s && typeof s.count === "number") count = s.count; }
export function ping() { count += 1; return { v: 2, count }; }
export function claimAll() {
  toast.show("Hi2", "Body2", "success", 400);
  hk.register("k1", "cmd+k");
  hyper.start({ shift: true, tap: null });
  return true;
}
export function releaseAll() {
  hk.unregister("k1");
  hyper.stop();
  return true;
}
"#;

const PLUGIN_BROKEN: &str = "export function ping( { syntax error !!!";

impl DriverApp {
    fn open() -> Result<Self, Failure> {
        let id = NEXT_DRV_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("gary-tear-drv-{}-{id}", std::process::id()));
        let paths = GaryPaths::under_root(&root);
        let pdir = paths.user_plugins_dir().join("user.test");
        fs::create_dir_all(&pdir).map_err(|e| Failure::assert("mkdir", e.to_string()))?;
        fs::write(
            pdir.join("manifest.json"),
            r#"{
                "schemaVersion": 2,
                "id": "user.test",
                "name": "User Test",
                "kinds": ["service", "overlay"],
                "entryPoints": { "service": "svc.ts", "overlay": "svc.ts" },
                "surfaces": { "overlay": ["main"] },
                "uses": {
                    "service": ["toast", "hotkeys", "hyperkey", "menubar", "dock"],
                    "overlay": ["toast"]
                },
                "subscribes": ["clock"]
            }"#,
        )
        .map_err(|e| Failure::assert("write-mf", e.to_string()))?;
        fs::write(pdir.join("svc.ts"), PLUGIN_V1)
            .map_err(|e| Failure::assert("write-src", e.to_string()))?;
        let mdir = paths.user_plugins_dir().join("user.multi");
        fs::create_dir_all(&mdir).map_err(|e| Failure::assert("mkdir-m", e.to_string()))?;
        fs::write(
            mdir.join("manifest.json"),
            r#"{
                "schemaVersion": 2,
                "id": "user.multi",
                "name": "Multi Kind",
                "kinds": ["bar-widget", "service"],
                "entryPoints": { "bar-widget": "bar.ts", "service": "svc.ts" }
            }"#,
        )
        .map_err(|e| Failure::assert("write-m-mf", e.to_string()))?;
        fs::write(
            mdir.join("bar.ts"),
            "export default function Bar() { return null; }",
        )
        .map_err(|e| Failure::assert("write-m-bar", e.to_string()))?;
        fs::write(
            mdir.join("svc.ts"),
            "export function serviceOnly() { return 42; }",
        )
        .map_err(|e| Failure::assert("write-m-svc", e.to_string()))?;
        fs::write(
            paths.shell_config(),
            r#"{ "enabled": ["user.test", "user.multi"] }"#,
        )
        .map_err(|e| Failure::assert("write-cfg", e.to_string()))?;

        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = fake.clone();
        let displays = vec![DisplayInfo {
            id: DisplayId::parse("cg-1").map_err(|e| Failure::assert("disp", e.to_string()))?,
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: Some(
                NotchRange::new(656.0, 856.0)
                    .ok_or_else(|| Failure::assert("notch", "bad notch"))?,
            ),
            refresh_rate: 120,
        }];
        let mut driver = ShellDriver::boot(ShellDriverConfig {
            platform,
            drives_system: true,
            paths: paths.clone(),
            own_pid: Pid::new(4242).ok_or_else(|| Failure::assert("pid", "bad pid"))?,
            displays,
        })
        .map_err(|e| Failure::assert("boot", e.to_string()))?;
        drop(driver.drain_overlay_commands());

        let had_live = driver.loaded_vm_count() > 0;
        Ok(Self {
            root,
            paths,
            fake,
            driver,
            now_ms: 1_000,
            enabled: true,
            had_live_vm_on_enable: had_live,
            last_source_valid: true,
            live_hotkeys: 0,
        })
    }

    fn now(&self) -> Instant {
        Instant::from_millis(self.now_ms)
    }

    fn wall(&self) -> WallTime {
        WallTime::from_micros((self.now_ms as i64) * 1_000)
    }

    fn drain_hotkey_accounting(&mut self) {
        for cmd in self.driver.drain_overlay_commands() {
            match cmd {
                OverlayCommand::RegisterHotkey { .. } => self.live_hotkeys = 1,
                OverlayCommand::UnregisterHotkey { .. } => {
                    self.live_hotkeys = self.live_hotkeys.saturating_sub(1);
                }
                _ => {}
            }
        }
    }

    fn send_ipc(&mut self, req: Request) -> Result<Response, Failure> {
        let line = req
            .encode_line()
            .map_err(|e| Failure::assert("enc", e.to_string()))?;
        let raw = self.driver.handle_ipc_line(self.now(), self.wall(), &line);
        self.drain_hotkey_accounting();
        Response::decode_line(&raw).map_err(|e| Failure::assert("dec", e.to_string()))
    }

    fn apply(&mut self, action: DriverAction) -> Result<Value, Failure> {
        self.now_ms += 25;
        match action {
            DriverAction::CallMethod { method } => {
                let plugin = PluginId::parse("user.test")
                    .map_err(|e| Failure::assert("id", e.to_string()))?;
                let resp = self.send_ipc(Request::Call {
                    plugin,
                    method: method.clone(),
                    args: Vec::new(),
                })?;
                if self.enabled
                    && self.had_live_vm_on_enable
                    && method == "ping"
                    && matches!(resp, Response::Error { .. })
                {
                    return Err(Failure::assert(
                        "keep-last-good-ping-failed",
                        format!(
                            "ping failed even though a live VM existed before reload: {resp:?}"
                        ),
                    ));
                }
                Ok(json!({ "ok": matches!(resp, Response::Ok { .. }) }))
            }
            DriverAction::CallMultiKindService => {
                let plugin = PluginId::parse("user.multi")
                    .map_err(|e| Failure::assert("id", e.to_string()))?;
                let resp = self.send_ipc(Request::Call {
                    plugin,
                    method: "serviceOnly".to_owned(),
                    args: Vec::new(),
                })?;
                if self.enabled && matches!(resp, Response::Error { .. }) {
                    return Err(Failure::assert(
                        "call-multi-kind-hits-wrong-slot",
                        format!("Call(user.multi, serviceOnly) failed: {resp:?}"),
                    ));
                }
                Ok(json!({ "ok": matches!(resp, Response::Ok { .. }) }))
            }
            DriverAction::EditPluginSource { variant } => {
                self.last_source_valid = matches!(variant.as_str(), "v1" | "v2");
                let src = match variant.as_str() {
                    "v1" => PLUGIN_V1,
                    "v2" => PLUGIN_V2,
                    _ => PLUGIN_BROKEN,
                };
                fs::write(
                    self.paths
                        .user_plugins_dir()
                        .join("user.test")
                        .join("svc.ts"),
                    src,
                )
                .map_err(|e| Failure::assert("edit-src", e.to_string()))?;
                Ok(json!({ "variant": variant }))
            }
            DriverAction::ReloadPlugins => {
                let had_hk = self.live_hotkeys > 0;
                let resp = self.send_ipc(Request::ReloadPlugins { plugin: None })?;
                // Only assert cleanup when reload actually succeeded (failed reload keeps v1 alive!).
                if had_hk && self.last_source_valid && self.live_hotkeys > 0 {
                    return Err(Failure::assert(
                        "hot-reload-leaks-registered-hotkeys",
                        "hotkeys from v1 remained registered after successful reload",
                    ));
                }
                Ok(json!({ "ok": matches!(resp, Response::Ok { .. }) }))
            }
            DriverAction::ReloadConfigFromDisk { enabled } => {
                self.enabled = enabled;
                let cfg = if enabled {
                    r#"{ "enabled": ["user.test", "user.multi"] }"#
                } else {
                    r#"{ "enabled": [] }"#
                };
                fs::write(self.paths.shell_config(), cfg)
                    .map_err(|e| Failure::assert("write-cfg", e.to_string()))?;
                self.driver
                    .reload_from_disk(self.now(), self.wall())
                    .map_err(|e| Failure::assert("reload-disk", e.to_string()))?;
                self.drain_hotkey_accounting();
                self.had_live_vm_on_enable =
                    enabled && (self.had_live_vm_on_enable || self.last_source_valid);
                Ok(json!({ "enabled": enabled, "vms": self.driver.loaded_vm_count() }))
            }
            DriverAction::SummonSurface => {
                let target = SurfaceAddress::parse("user.test:main")
                    .map_err(|e| Failure::assert("addr", e.to_string()))?;
                let resp = self.send_ipc(Request::Summon { target })?;
                if !self.enabled && matches!(resp, Response::Ok { .. }) {
                    return Err(Failure::assert(
                        "summon-disabled-plugin-returned-ok",
                        format!("Summon returned Ok for disabled plugin: {resp:?}"),
                    ));
                }
                Ok(json!({ "ok": matches!(resp, Response::Ok { .. }) }))
            }
            DriverAction::ApplyTheme { bg } => {
                let resp = self.send_ipc(Request::ApplyTheme {
                    theme_json: format!(
                        r#"{{ "bar": {{ "height": 32, "paddingX": 10, "background": "{bg}", "glassyAlpha": 0.28 }} }}"#
                    ),
                })?;
                if !matches!(resp, Response::Ok { .. }) {
                    return Err(Failure::assert(
                        "apply-theme-failed",
                        format!("apply-theme({bg}) failed: {resp:?}"),
                    ));
                }
                Ok(json!({ "bg": bg }))
            }
            DriverAction::TickFeeds { dt_ms } => {
                self.now_ms += dt_ms;
                let n = self.driver.tick_feeds(self.now(), self.wall());
                self.drain_hotkey_accounting();
                Ok(json!({ "updates": n }))
            }
            DriverAction::FireDueTimers => {
                let n = self.driver.fire_due_timers(self.now(), self.wall());
                self.drain_hotkey_accounting();
                Ok(json!({ "fired": n }))
            }
            DriverAction::InspectIpc { verb } => {
                let req = match verb.as_str() {
                    "list" => Request::ListPlugins,
                    "stats" => Request::Stats,
                    "frames" => Request::Frames { seconds: 1 },
                    "doctor" => Request::Doctor,
                    _ => Request::Permissions,
                };
                let resp = self.send_ipc(req)?;
                if !matches!(resp, Response::Ok { .. }) {
                    return Err(Failure::assert(
                        "inspect-ipc-failed",
                        format!("{verb} failed: {resp:?}"),
                    ));
                }
                Ok(json!({ "verb": verb }))
            }
        }
    }
}

impl Drop for DriverApp {
    fn drop(&mut self) {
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
            "vms": app.driver.loaded_vm_count(),
            "toasts": app.driver.toasts().len(),
            "feeds": app.driver.active_feed_count(),
            "live_hotkeys": app.live_hotkeys,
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
                "ShellDriver with real PsychoScript VMs: keep-last-good reload, summon disabled, claims, toasts, hotkeys"
                    .to_owned(),
            ),
            max_steps: Some(12),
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
            Choice::exact(DriverAction::CallMethod {
                method: "ping".to_owned(),
            })
            .weight(3),
            Choice::exact(DriverAction::CallMultiKindService),
            Choice::exact(DriverAction::CallMethod {
                method: "claimAll".to_owned(),
            })
            .weight(2),
            Choice::exact(DriverAction::CallMethod {
                method: "releaseAll".to_owned(),
            }),
            Choice::exact(DriverAction::EditPluginSource {
                variant: "v1".to_owned(),
            }),
            Choice::exact(DriverAction::EditPluginSource {
                variant: "v2".to_owned(),
            }),
            Choice::exact(DriverAction::EditPluginSource {
                variant: "broken".to_owned(),
            })
            .weight(2),
            Choice::exact(DriverAction::ReloadPlugins).weight(2),
            Choice::exact(DriverAction::ReloadConfigFromDisk { enabled: false }),
            Choice::exact(DriverAction::ReloadConfigFromDisk { enabled: true }),
            Choice::exact(DriverAction::SummonSurface).weight(2),
            Choice::exact(DriverAction::ApplyTheme {
                bg: "solid".to_owned(),
            }),
            Choice::exact(DriverAction::ApplyTheme {
                bg: "none".to_owned(),
            }),
            Choice::exact(DriverAction::TickFeeds { dt_ms: 600 }),
            Choice::exact(DriverAction::FireDueTimers),
            Choice::exact(DriverAction::InspectIpc {
                verb: "frames".to_owned(),
            }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: DriverAction) -> Result<(), Failure> {
        w.send("drv", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<DriverApp>("drv");
        app.driver
            .shell()
            .check_invariants()
            .map_err(|v| Failure::assert("driver-shell-invariants", v.to_string()))?;

        if !app.enabled {
            if app.driver.loaded_vm_count() != 0 {
                return Err(Failure::mismatch(
                    "disabled-zero-vms",
                    0usize,
                    app.driver.loaded_vm_count(),
                ));
            }
            if app.driver.shell().claims().has_any_applied_claim() {
                return Err(Failure::assert(
                    "disabled-zero-claims",
                    "system claims remained after disabling sole plugin",
                ));
            }
            if app.live_hotkeys != 0 {
                return Err(Failure::mismatch(
                    "disabled-zero-hotkeys",
                    0usize,
                    app.live_hotkeys,
                ));
            }
            let _ = &app.fake;
        }
        Ok(())
    }
}
