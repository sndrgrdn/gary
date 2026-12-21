mod actions;
mod fixture;
mod lifecycle;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::GaryPaths;
use gary_core::Event;
use gary_protocol::{Request, Response};
use gary_shell::{OverlayCommand, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    AwakeMode, DisplayId, DisplayInfo, Instant, Modifiers, NotchRange, Pid, Platform, PluginId,
    PluginKind, Rect, SlotKey, SurfaceAddress, WallTime,
};
use gary_wasm::wit::ui;
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use self::actions::{
    AwakeChoice, ManifestProfile, MediaKeyChoice, WasmDriverAction, driver_choices,
};
use self::fixture::load_probe_fixture;

const PLUGIN_ID_STR: &str = "user.probe";
pub(super) const CORRUPT_WASM_BYTES: &[u8] = b"corrupt-gary-wasm-component-bytes";

static NEXT_WASM_DRV_DIR: AtomicU64 = AtomicU64::new(1);

struct TempRootDir {
    path: PathBuf,
}

impl TempRootDir {
    fn new() -> Self {
        let id = NEXT_WASM_DRV_DIR.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("gary-tear-wasm-drv-{}-{id}", std::process::id()));
        drop(fs::remove_dir_all(&path));
        Self { path }
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TempRootDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

pub struct WasmDriverApp {
    pub(super) paths: GaryPaths,
    pub(super) plugin_id: PluginId,
    pub(super) fake: Arc<FakePlatform>,
    pub(super) driver: ShellDriver,
    _root: TempRootDir,
    pub(super) now_ms: u64,
    pub(super) enabled: bool,
    pub(super) disk_wasm_valid: bool,
    pub(super) disk_profile: ManifestProfile,
    pub(super) applied_profile: ManifestProfile,
    pub(super) expected_awake: AwakeMode,
    steps: u64,
}

impl WasmDriverApp {
    fn open() -> Result<Self, Failure> {
        let fixture = load_probe_fixture()?;
        let root = TempRootDir::new();
        let paths = GaryPaths::under_root(root.path());
        let pdir = paths.user_plugins_dir().join(PLUGIN_ID_STR);
        fs::create_dir_all(&pdir).map_err(|e| Failure::assert("mkdir-plugin", e.to_string()))?;
        fs::write(
            pdir.join("manifest.json"),
            ManifestProfile::Full.manifest_json(),
        )
        .map_err(|e| Failure::assert("write-manifest", e.to_string()))?;
        fs::write(pdir.join("probe.wasm"), &fixture.bytes)
            .map_err(|e| Failure::assert("write-wasm", e.to_string()))?;
        fs::write(
            paths.shell_config(),
            r#"{ "enabled": ["user.probe"], "bar": { "right": ["user.probe"] } }"#,
        )
        .map_err(|e| Failure::assert("write-config", e.to_string()))?;

        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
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
            drives_system: false,
            paths: paths.clone(),
            own_pid: Pid::new(4242).ok_or_else(|| Failure::assert("pid", "bad pid"))?,
            displays,
        })
        .map_err(|e| Failure::assert("boot", e.to_string()))?;
        drop(driver.drain_overlay_commands());

        let plugin_id =
            PluginId::parse(PLUGIN_ID_STR).map_err(|e| Failure::assert("pid", e.to_string()))?;
        let mut app = Self {
            paths,
            plugin_id,
            fake,
            driver,
            _root: root,
            now_ms: 1_000,
            enabled: true,
            disk_wasm_valid: true,
            disk_profile: ManifestProfile::Full,
            applied_profile: ManifestProfile::Full,
            expected_awake: AwakeMode::Off,
            steps: 0,
        };
        app.prime_guest_action_tables()?;
        app.check_all()?;
        Ok(app)
    }

    pub(super) fn now(&self) -> Instant {
        Instant::from_millis(self.now_ms)
    }

    pub(super) fn wall(&self) -> WallTime {
        WallTime::from_micros((self.now_ms as i64) * 1_000)
    }

    fn slot(&self, kind: PluginKind) -> SlotKey {
        SlotKey::new(self.plugin_id.clone(), kind)
    }

    pub(super) fn plugin_dir(&self) -> PathBuf {
        self.paths.user_plugins_dir().join(PLUGIN_ID_STR)
    }

    pub(super) fn send_ipc(&mut self, req: Request) -> Result<Response, Failure> {
        let line = req
            .encode_line()
            .map_err(|e| Failure::assert("ipc-encode", e.to_string()))?;
        let raw = self.driver.handle_ipc_line(self.now(), self.wall(), &line);
        Response::decode_line(&raw).map_err(|e| Failure::assert("ipc-decode", e.to_string()))
    }

    pub(super) fn prime_guest_action_tables(&mut self) -> Result<(), Failure> {
        if !self.driver.has_plugin_vm(&self.plugin_id) {
            return Ok(());
        }
        let bar_target = SurfaceAddress::parse("user.probe:bar")
            .map_err(|e| Failure::assert("bar-addr", e.to_string()))?;
        let main_target = SurfaceAddress::parse("user.probe:main")
            .map_err(|e| Failure::assert("main-addr", e.to_string()))?;

        let _ = self.send_ipc(Request::Tree { target: bar_target })?;
        let was_main_mounted = self.is_surface_mounted("main");
        if !was_main_mounted
            && self
                .driver
                .shell()
                .slots()
                .is_running(&self.slot(PluginKind::Menu))
        {
            let _ = self.send_ipc(Request::Summon {
                target: main_target.clone(),
            })?;
        }
        let _ = self.send_ipc(Request::Tree {
            target: main_target.clone(),
        })?;
        if !was_main_mounted && self.is_surface_mounted("main") {
            self.driver.dispatch(
                self.now(),
                self.wall(),
                Event::HideSurface {
                    address: main_target,
                },
            );
        }
        drop(self.driver.drain_overlay_commands());
        Ok(())
    }

    fn is_surface_mounted(&self, surface: &str) -> bool {
        self.driver
            .shell()
            .surfaces()
            .mounts()
            .iter()
            .any(|(k, state)| {
                k.slot.plugin == self.plugin_id
                    && k.surface.as_str() == surface
                    && matches!(state, gary_core::MountState::Mounted { .. })
            })
    }

    fn dispatch_ui(&mut self, kind: PluginKind, ev: ui::UiEvent) {
        let slot = self.slot(kind);
        self.driver.enqueue_wasm_ui_event(slot, ev);
        self.driver
            .flush_capability_commands(self.now(), self.wall());
    }

    fn apply_media_key(&mut self, key: MediaKeyChoice, fine: bool) -> Result<Value, Failure> {
        let overlay_running = self
            .driver
            .shell()
            .slots()
            .is_running(&self.slot(PluginKind::Overlay));
        let was_osd_mounted = self.is_surface_mounted("osd");
        drop(self.driver.drain_overlay_commands());
        let modifiers = if fine {
            Modifiers::SHIFT.union(Modifiers::ALT)
        } else {
            Modifiers::NONE
        };
        self.driver.dispatch(
            self.now(),
            self.wall(),
            Event::MediaKeyPressed {
                key: key.to_gary(),
                down: true,
                repeat: false,
                modifiers,
            },
        );
        let cmds = self.driver.drain_overlay_commands();
        if self.enabled && overlay_running {
            let mounted_now = self.is_surface_mounted("osd")
                || cmds.iter().any(|c| {
                    matches!(
                        c,
                        OverlayCommand::MountSurface { slot, surface, .. }
                            if slot.plugin == self.plugin_id && surface.as_str() == "osd"
                    )
                });
            if !mounted_now {
                return Err(Failure::assert(
                    "media-key-did-not-mount-osd",
                    format!(
                        "MediaKey({key:?}) did not mount osd (was_mounted={was_osd_mounted}, cmds={cmds:?})"
                    ),
                ));
            }
            if self.driver.next_timer_deadline().is_none() {
                return Err(Failure::assert(
                    "media-key-did-not-arm-osd-timer",
                    format!("MediaKey({key:?}) mounted osd without arming hide timer"),
                ));
            }
        }
        Ok(json!({ "op": "media_key", "key": key, "osd_mounted": self.is_surface_mounted("osd") }))
    }

    fn apply_select_awake(&mut self, mode: AwakeChoice) -> Result<Value, Failure> {
        let fixture = load_probe_fixture()?;
        let menu_running = self
            .driver
            .shell()
            .slots()
            .is_running(&self.slot(PluginKind::Menu));
        let before = self.fake.stay_awake_mode();
        self.dispatch_ui(
            PluginKind::Menu,
            ui::UiEvent::Select(ui::SelectEvent {
                action: fixture.awake_segmented,
                index: mode.index(),
            }),
        );
        let after = self.fake.stay_awake_mode();
        if menu_running && self.applied_profile.has_power() {
            if after != mode.mode() {
                return Err(Failure::mismatch(
                    "awake-select-mismatch",
                    format!("{:?}", mode.mode()),
                    format!("{after:?}"),
                ));
            }
            self.expected_awake = mode.mode();
        } else if !self.applied_profile.has_power() && after != before {
            return Err(Failure::assert(
                "reduced-profile-mutated-awake",
                format!("power-denied profile changed stay_awake from {before:?} to {after:?}"),
            ));
        }
        Ok(json!({ "op": "select_awake", "awake": format!("{after:?}") }))
    }

    fn apply_ipc_tree(&mut self, target: &str) -> Result<Value, Failure> {
        let addr =
            SurfaceAddress::parse(target).map_err(|e| Failure::assert("addr", e.to_string()))?;
        let resp = self.send_ipc(Request::Tree { target: addr })?;
        let Response::Ok { value } = resp else {
            return Err(Failure::assert(
                "ipc-tree-failed",
                format!("{target}: {resp:?}"),
            ));
        };
        if target == "user.probe:bar"
            && self
                .driver
                .shell()
                .slots()
                .is_running(&self.slot(PluginKind::BarWidget))
        {
            let elems = value
                .get("elements")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if elems == 0 {
                return Err(Failure::assert(
                    "ipc-tree-empty-bar",
                    "user.probe:bar returned zero elements while BarWidget VM is running",
                ));
            }
        }
        Ok(json!({ "op": "ipc_tree", "target": target }))
    }

    fn apply(&mut self, action: WasmDriverAction) -> Result<Value, Failure> {
        self.steps = self.steps.saturating_add(1);
        self.now_ms += 40;
        let fixture = load_probe_fixture()?;
        match action {
            WasmDriverAction::UiBarPress => {
                self.dispatch_ui(PluginKind::BarWidget, ui::UiEvent::Press(fixture.bar_press));
                drop(self.driver.drain_overlay_commands());
                Ok(json!({ "op": "ui_bar_press", "main": self.is_surface_mounted("main") }))
            }
            WasmDriverAction::UiBarMiddlePress => {
                self.dispatch_ui(
                    PluginKind::BarWidget,
                    ui::UiEvent::MiddlePress(fixture.bar_middle_press),
                );
                Ok(json!({ "op": "ui_bar_middle_press" }))
            }
            WasmDriverAction::UiBarScroll { dy } => {
                self.dispatch_ui(
                    PluginKind::BarWidget,
                    ui::UiEvent::Scroll(ui::ScrollEvent {
                        action: fixture.bar_scroll,
                        dy: dy as f32,
                    }),
                );
                drop(self.driver.drain_overlay_commands());
                Ok(json!({ "op": "ui_bar_scroll", "dy": dy }))
            }
            WasmDriverAction::UiMainToggleRadio { checked } => {
                self.dispatch_ui(
                    PluginKind::Menu,
                    ui::UiEvent::Toggle(ui::ToggleEvent {
                        action: fixture.radio_toggle,
                        checked,
                    }),
                );
                Ok(json!({ "op": "ui_toggle_radio", "checked": checked }))
            }
            WasmDriverAction::UiMainDragSlider {
                brightness,
                pct,
                phase,
            } => {
                let action_id = if brightness {
                    fixture.brightness_slider
                } else {
                    fixture.volume_slider
                };
                self.dispatch_ui(
                    PluginKind::Menu,
                    ui::UiEvent::Change(ui::ChangeEvent {
                        action: action_id,
                        value: f32::from(pct) / 100.0,
                        phase: phase.to_wit(),
                    }),
                );
                Ok(json!({ "op": "ui_drag_slider", "brightness": brightness, "phase": phase }))
            }
            WasmDriverAction::UiMainSelectAwake { mode } => self.apply_select_awake(mode),
            WasmDriverAction::UiMainPress { hide_all } => {
                let id = if hide_all {
                    fixture.hide_surfaces_press
                } else {
                    fixture.surface_timer_press
                };
                self.dispatch_ui(PluginKind::Menu, ui::UiEvent::Press(id));
                drop(self.driver.drain_overlay_commands());
                Ok(json!({ "op": "ui_main_press", "hide_all": hide_all }))
            }
            WasmDriverAction::MediaKey { key, fine } => self.apply_media_key(key, fine),
            WasmDriverAction::AdvanceAndFireTimers { dt_ms } => {
                self.now_ms += dt_ms;
                let fired = self.driver.fire_due_timers(self.now(), self.wall());
                drop(self.driver.drain_overlay_commands());
                if !self.driver.has_plugin_vm(&self.plugin_id) {
                    self.expected_awake = AwakeMode::Off;
                }
                Ok(json!({ "op": "fire_timers", "dt_ms": dt_ms, "fired": fired }))
            }
            WasmDriverAction::CancelOsdByClose => {
                let osd = SurfaceAddress::parse("user.probe:osd")
                    .map_err(|e| Failure::assert("osd-addr", e.to_string()))?;
                self.driver
                    .dispatch(self.now(), self.wall(), Event::HideSurface { address: osd });
                drop(self.driver.drain_overlay_commands());
                if self.is_surface_mounted("osd") {
                    return Err(Failure::assert(
                        "cancel-osd-still-mounted",
                        "osd remained mounted after HideSurface",
                    ));
                }
                Ok(json!({ "op": "cancel_osd_close", "osd_mounted": false }))
            }
            WasmDriverAction::WriteWasm { valid } => {
                self.disk_wasm_valid = valid;
                let bytes: &[u8] = if valid {
                    &fixture.bytes
                } else {
                    CORRUPT_WASM_BYTES
                };
                fs::write(self.plugin_dir().join("probe.wasm"), bytes)
                    .map_err(|e| Failure::assert("write-wasm", e.to_string()))?;
                Ok(json!({ "op": "write_wasm", "valid": valid }))
            }
            WasmDriverAction::ReloadPlugins => self.apply_reload_plugins(),
            WasmDriverAction::SwitchManifestProfile { profile } => {
                self.apply_switch_manifest(profile)
            }
            WasmDriverAction::ToggleEnabled { enabled } => self.apply_toggle_enabled(enabled),
            WasmDriverAction::ExhaustRestartBudget => self.apply_exhaust_restart_budget(),
            WasmDriverAction::ApplyTheme { bg } => {
                let resp = self.send_ipc(Request::ApplyTheme {
                    theme_json: format!(
                        r#"{{ "bar": {{ "height": 34, "paddingX": 10, "background": "{bg}", "glassyAlpha": 0.25 }} }}"#
                    ),
                })?;
                if !matches!(resp, Response::Ok { .. }) {
                    return Err(Failure::assert(
                        "apply-theme-failed",
                        format!("ApplyTheme({bg}) failed: {resp:?}"),
                    ));
                }
                drop(self.driver.drain_overlay_commands());
                Ok(json!({ "op": "apply_theme", "bg": bg }))
            }
            WasmDriverAction::IpcTree { target } => self.apply_ipc_tree(&target),
            WasmDriverAction::IpcClick { target, key } => {
                let addr = SurfaceAddress::parse(&target)
                    .map_err(|e| Failure::assert("click-addr", e.to_string()))?;
                let resp = self.send_ipc(Request::Click {
                    target: addr,
                    key: key.clone(),
                })?;
                if !matches!(resp, Response::Ok { .. }) {
                    return Err(Failure::assert(
                        "ipc-click-failed",
                        format!("Click({target}, {key}) failed: {resp:?}"),
                    ));
                }
                if self.driver.has_plugin_vm(&self.plugin_id)
                    && self.applied_profile.has_power()
                    && (key == "Display" || key == "Off")
                {
                    self.expected_awake = self.fake.stay_awake_mode();
                }
                drop(self.driver.drain_overlay_commands());
                Ok(json!({ "op": "ipc_click", "target": target, "key": key }))
            }
            WasmDriverAction::IpcScroll { dy } => {
                let addr = SurfaceAddress::parse("user.probe:bar")
                    .map_err(|e| Failure::assert("scroll-addr", e.to_string()))?;
                let resp = self.send_ipc(Request::Scroll {
                    target: addr,
                    dx: 0.0,
                    dy: f64::from(dy),
                })?;
                if !matches!(resp, Response::Ok { .. }) {
                    return Err(Failure::assert(
                        "ipc-scroll-failed",
                        format!("Scroll({dy}) failed: {resp:?}"),
                    ));
                }
                drop(self.driver.drain_overlay_commands());
                Ok(json!({ "op": "ipc_scroll", "dy": dy }))
            }
            WasmDriverAction::IpcAction { name } => {
                let addr = SurfaceAddress::parse("user.probe:main")
                    .map_err(|e| Failure::assert("action-addr", e.to_string()))?;
                let resp = self.send_ipc(Request::Action {
                    target: addr,
                    name: name.clone(),
                })?;
                if !matches!(resp, Response::Ok { .. }) {
                    return Err(Failure::assert(
                        "ipc-action-failed",
                        format!("Action({name}) failed: {resp:?}"),
                    ));
                }
                drop(self.driver.drain_overlay_commands());
                Ok(json!({ "op": "ipc_action", "name": name }))
            }
            WasmDriverAction::TickFeeds { dt_ms } => {
                self.now_ms += dt_ms;
                let updates = self.driver.tick_feeds(self.now(), self.wall());
                drop(self.driver.drain_overlay_commands());
                Ok(json!({ "op": "tick_feeds", "updates": updates }))
            }
        }
    }

    fn check_all(&self) -> Result<(), Failure> {
        self.driver
            .check_invariants()
            .map_err(|v| Failure::assert("shell-driver-wasm-invariants", v.to_string()))?;
        self.fake
            .check_invariants()
            .map_err(|v| Failure::assert("fake-platform-invariants", v.to_string()))?;
        let has_vm = self.driver.has_plugin_vm(&self.plugin_id);
        let awake = self.fake.stay_awake_mode();
        if !self.enabled {
            if self.driver.loaded_vm_count() != 0 {
                return Err(Failure::mismatch(
                    "disabled-zero-vms",
                    0usize,
                    self.driver.loaded_vm_count(),
                ));
            }
            if has_vm {
                return Err(Failure::assert(
                    "disabled-has-plugin-vm",
                    "disabled wasm plugin still has a loaded VM",
                ));
            }
        }
        if !has_vm {
            if awake != AwakeMode::Off {
                return Err(Failure::mismatch(
                    "no-vm-awake-released",
                    format!("{:?}", AwakeMode::Off),
                    format!("{awake:?}"),
                ));
            }
        } else if awake != self.expected_awake {
            return Err(Failure::mismatch(
                "live-vm-awake-tracking",
                format!("{:?}", self.expected_awake),
                format!("{awake:?}"),
            ));
        }
        Ok(())
    }
}

struct WasmDriverHost;

impl Host for WasmDriverHost {
    type App = WasmDriverApp;
    type Action = WasmDriverAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<WasmDriverApp, Failure> {
        WasmDriverApp::open()
    }

    fn act(
        &self,
        app: &mut WasmDriverApp,
        action: WasmDriverAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &WasmDriverApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "steps": app.steps,
            "enabled": app.enabled,
            "vms": app.driver.loaded_vm_count(),
            "disabled_slots": app.driver.shell().slots().disabled_slots().len(),
            "awake": format!("{:?}", app.fake.stay_awake_mode()),
            "profile": app.applied_profile,
        }))
    }
}

pub struct ShellDriverWasmTest;

impl Test for ShellDriverWasmTest {
    type State = ();
    type Action = WasmDriverAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "shell-driver-wasm".to_owned(),
            description: Some(
                "ShellDriver multi-kind Wasm probe model: all 6 UI events, media keys + OSD timer arm/fire/cancel, stay-awake reload survival & stop release, keep-last-good corrupt reload, manifest capability changes, RestartBudget exhaustion + recovery, theme, and headless IPC"
                    .to_owned(),
            ),
            max_steps: Some(20),
            bug: None,
            services: None,
            hosts: vec!["wdrv".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("wdrv", WasmDriverHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<WasmDriverAction>> {
        driver_choices()
    }

    fn act(&self, w: &mut World<'_, ()>, action: WasmDriverAction) -> Result<(), Failure> {
        w.send("wdrv", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        w.app::<WasmDriverApp>("wdrv").check_all()
    }
}
