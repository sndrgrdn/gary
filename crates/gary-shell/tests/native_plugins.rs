#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::panic)]

//! End-to-end native `GaryPlugin` hosting tests for `ShellDriver`:
//! initial effects, topic seeding/updates, UI event dispatch (including `bar-pill:` scroll),
//! timers (fire/re-arm/cancel/stale drop), surface lifecycle events, media keys, async `Ok` & `Err`
//! delivery with correlated `RequestId`, invariant rollback + restart-budget exhaustion, reload,
//! and plugin log draining.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gary_config::GaryPaths;
use gary_core::Event;
use gary_plugin_sdk::{
    AsyncResult, CapabilityName, Effect, GaryPlugin, Input, InvariantViolation, Label, MediaKey,
    MenuBarItem, Millis, PluginPresence, RequestId, Runtime, Surface, SurfaceEvent, Topics, Ui,
    manifest_for,
};
use gary_protocol::{Request, Response};
use gary_shell::{BuiltinPlugin, OverlayCommand, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    DisplayId, DisplayInfo, Instant, MediaKeyEvent, Modifiers, Pid, Platform, PluginId, PluginKind,
    Rect, SlotKey, SurfaceAddress, Topic, TopicCapability, TopicPayload, WallTime,
};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temp_paths(tag: &str) -> GaryPaths {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "gary-native-plugins-{tag}-{}-{id}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&root));
    fs::create_dir_all(root.join("config")).expect("mkdir config");
    GaryPaths::under_root(&root)
}

fn builtin<P: GaryPlugin>() -> BuiltinPlugin {
    BuiltinPlugin {
        manifest: manifest_for::<P>().expect("valid manifest"),
        instantiate: || Ok(Box::new(Runtime::<P>::new_slot()?)),
    }
}

fn single_display() -> DisplayInfo {
    DisplayInfo {
        id: DisplayId::parse("cg-1").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: None,
        refresh_rate: 120,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum StatefulEv {
    TogglePopover,
    Scrolled(i32),
    ArmTimer,
    CancelTimer,
    TriggerWifiScan(u64),
    TriggerPowerAction(u64),
    BreakInvariant,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum StatefulTimer {
    Debounce,
}

#[derive(Clone, Debug, PartialEq)]
struct StatefulState {
    popover_open: bool,
    scrolls: i32,
    timer_fires: u32,
    last_async: String,
    last_wifi_power: bool,
    last_media: Option<MediaKey>,
    invariant_broken: bool,
}

struct StatefulWidget;

impl GaryPlugin for StatefulWidget {
    type State = StatefulState;
    type Event = StatefulEv;
    type Timer = StatefulTimer;

    const ID: &'static str = "test.stateful";
    const NAME: &'static str = "Stateful";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::WiFi, CapabilityName::Power];
    const SUBSCRIBES: &'static [TopicCapability] =
        &[TopicCapability::try_new(CapabilityName::WiFi).expect("wifi")];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;
    const MEDIA_KEYS: &'static [MediaKey] = &[MediaKey::Play];

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (
            StatefulState {
                popover_open: false,
                scrolls: 0,
                timer_fires: 0,
                last_async: "idle".to_owned(),
                last_wifi_power: false,
                last_media: None,
                invariant_broken: false,
            },
            vec![
                Effect::LogInfo("stateful-booted".to_owned()),
                Effect::TimerSet {
                    key: StatefulTimer::Debounce,
                    delay: Millis::from_clamped(500),
                },
            ],
        )
    }

    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation> {
        if state.invariant_broken {
            return Err(InvariantViolation::new(
                "StatefulWidget",
                "forced invariant failure",
            ));
        }
        Ok(())
    }

    fn step(
        mut state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        let mut effects = Vec::new();
        match input {
            Input::Action(StatefulEv::TogglePopover) => {
                effects.push(Effect::SurfaceToggle(Surface::Panel));
            }
            Input::Action(StatefulEv::Scrolled(delta)) => {
                state.scrolls += delta;
                effects.push(Effect::LogInfo(format!("scrolled:{}", state.scrolls)));
            }
            Input::Action(StatefulEv::ArmTimer) => {
                effects.push(Effect::TimerSet {
                    key: StatefulTimer::Debounce,
                    delay: Millis::from_clamped(200),
                });
            }
            Input::Action(StatefulEv::CancelTimer) => {
                effects.push(Effect::TimerCancel(StatefulTimer::Debounce));
            }
            Input::Action(StatefulEv::TriggerWifiScan(id)) => {
                state.last_async = "scanning".to_owned();
                effects.push(Effect::WifiScan(RequestId(id)));
            }
            Input::Action(StatefulEv::TriggerPowerAction(id)) => {
                state.last_async = "powering".to_owned();
                effects.push(Effect::PowerExecute {
                    id: RequestId(id),
                    action: gary_types::PowerAction::Sleep,
                });
            }
            Input::Action(StatefulEv::BreakInvariant) => {
                state.invariant_broken = true;
            }
            Input::Topic(TopicPayload::Wifi(snap)) => {
                state.last_wifi_power = snap.power.unwrap_or(false);
            }
            Input::Topic(_) => {}
            Input::MediaKey(ev) => {
                state.last_media = Some(ev.key);
                effects.push(Effect::LogInfo(format!("media-key:{}", ev.key.as_str())));
            }
            Input::Surface(SurfaceEvent::Opened(Surface::Panel)) => {
                state.popover_open = true;
                effects.push(Effect::LogInfo("popover-opened".to_owned()));
            }
            Input::Surface(SurfaceEvent::Closed(Surface::Panel)) => {
                state.popover_open = false;
                effects.push(Effect::LogInfo("popover-closed".to_owned()));
            }
            Input::Surface(_) => {}
            Input::TimerFired(StatefulTimer::Debounce) => {
                state.timer_fires += 1;
                effects.push(Effect::LogInfo(format!(
                    "timer-fired:{}",
                    state.timer_fires
                )));
            }
            Input::AsyncCompleted { id, result } => {
                match result {
                    Ok(AsyncResult::WifiScan(nets)) => {
                        state.last_async = format!("ok#{}({})", id.0, nets.len());
                    }
                    Ok(AsyncResult::Unit) => {
                        state.last_async = format!("unit#{}", id.0);
                    }
                    Ok(AsyncResult::AirplayTargets(targets)) => {
                        state.last_async = format!("airplay#{}({})", id.0, targets.len());
                    }
                    Err(err) => {
                        state.last_async = format!("err#{}:{err}", id.0);
                    }
                }
                effects.push(Effect::LogInfo(format!("async:{}", state.last_async)));
            }
        }
        (state, effects)
    }

    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                ui.menu_bar_item(
                    MenuBarItem::new("Stateful")
                        .active(state.popover_open)
                        .on_press(StatefulEv::TogglePopover)
                        .on_scroll(|dy| StatefulEv::Scrolled(if dy >= 0.0 { 1 } else { -1 })),
                    |ui| {
                        ui.label(Label::new(format!(
                            "s:{} t:{} w:{} a:{}",
                            state.scrolls,
                            state.timer_fires,
                            u8::from(state.last_wifi_power),
                            state.last_async
                        )));
                    },
                );
            }
            Surface::Panel => {
                ui.panel(260.0, |ui| {
                    ui.list_row(
                        gary_plugin_sdk::ListRow::new("arm-timer").on_press(StatefulEv::ArmTimer),
                    );
                    ui.list_row(
                        gary_plugin_sdk::ListRow::new("cancel-timer")
                            .on_press(StatefulEv::CancelTimer),
                    );
                    ui.list_row(
                        gary_plugin_sdk::ListRow::new("wifi-scan")
                            .on_press(StatefulEv::TriggerWifiScan(7)),
                    );
                    ui.list_row(
                        gary_plugin_sdk::ListRow::new("power-fail")
                            .on_press(StatefulEv::TriggerPowerAction(9)),
                    );
                    ui.list_row(
                        gary_plugin_sdk::ListRow::new("break-inv")
                            .on_press(StatefulEv::BreakInvariant),
                    );
                });
            }
            Surface::Osd => {}
        }
    }
}

struct BadBootWidget;

impl GaryPlugin for BadBootWidget {
    type State = ();
    type Event = ();
    type Timer = gary_plugin_sdk::Never;

    const ID: &'static str = "test.bad-boot";
    const NAME: &'static str = "Bad Boot";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] = &[];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ((), Vec::new())
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Err(InvariantViolation::new("BadBoot", "broken at init"))
    }

    fn step(
        state: Self::State,
        _input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        (state, Vec::new())
    }

    fn render(
        _state: &Self::State,
        _surface: Surface,
        _topics: &Topics,
        _ui: &mut Ui<Self::Event>,
    ) {
    }
}

#[derive(Clone, Debug)]
struct FloodTimerWidget;

impl GaryPlugin for FloodTimerWidget {
    type State = u32;
    type Event = ();
    type Timer = u32;

    const ID: &'static str = "test.flood";
    const NAME: &'static str = "Flood";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] = &[];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (0, Vec::new())
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }

    fn step(
        mut state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(()) => {
                let start = state * 63;
                state += 1;
                let mut effects: Vec<Effect<Self::Timer>> = (start..(start + 63))
                    .map(|key| Effect::TimerSet {
                        key,
                        delay: Millis::from_clamped(60_000),
                    })
                    .collect();
                effects.push(Effect::LogInfo(format!("trailing-after-batch-{state}")));
                (state, effects)
            }
            _ => (state, Vec::new()),
        }
    }

    fn render(_state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        if surface == Surface::MenuBarItem {
            ui.menu_bar_item(MenuBarItem::new("Flood").on_press(()), |ui| {
                ui.label(Label::new("flood"));
            });
        }
    }
}

fn bar_tree_texts(driver: &mut ShellDriver, now: Instant) -> Vec<String> {
    let req = Request::Tree {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
    }
    .encode_line()
    .expect("enc");
    let Response::Ok { value } =
        Response::decode_line(&driver.handle_ipc_line(now, WallTime::EPOCH, &req)).expect("dec")
    else {
        panic!("tree failed");
    };
    value["displays"][0]["elements"]
        .as_array()
        .expect("elements")
        .iter()
        .filter_map(|e| e.get("text").and_then(|v| v.as_str()).map(str::to_owned))
        .collect()
}

fn click(driver: &mut ShellDriver, target: &str, key: &str, now: Instant) {
    let req = Request::Click {
        target: SurfaceAddress::parse(target).expect("addr"),
        key: key.to_owned(),
    }
    .encode_line()
    .expect("enc");
    let Response::Ok { .. } =
        Response::decode_line(&driver.handle_ipc_line(now, WallTime::EPOCH, &req)).expect("dec")
    else {
        panic!("click {target} {key} failed");
    };
}

struct FailingPowerPlatform(FakePlatform);

impl Platform for FailingPowerPlatform {
    fn permissions(&self) -> &dyn gary_types::PermissionsPort {
        self.0.permissions()
    }
    fn window_level(&self, layer: gary_types::SurfaceLayer) -> isize {
        self.0.window_level(layer)
    }
    fn snapshot_displays(&self) -> Vec<DisplayInfo> {
        self.0.snapshot_displays()
    }
    fn read_clipboard_text(&self) -> Option<String> {
        self.0.read_clipboard_text()
    }
    fn write_clipboard_text(&self, text: &str) -> bool {
        self.0.write_clipboard_text(text)
    }
    fn get_brightness(&self, display: Option<&DisplayId>) -> Option<f32> {
        self.0.get_brightness(display)
    }
    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool {
        self.0.set_brightness(display, level)
    }
    fn set_menubar_hidden(&self, hidden: bool) -> bool {
        self.0.set_menubar_hidden(hidden)
    }
    fn get_dock_autohide(&self) -> Option<bool> {
        self.0.get_dock_autohide()
    }
    fn set_dock_autohide(&self, enabled: bool) -> bool {
        self.0.set_dock_autohide(enabled)
    }
    fn set_dock_reserve(&self, reserve: Option<(gary_types::DockEdge, f64)>) -> bool {
        self.0.set_dock_reserve(reserve)
    }
    fn rasterize_symbol(
        &self,
        name: &str,
        point_size: f64,
        scale: usize,
    ) -> Option<gary_types::RasterImage> {
        self.0.rasterize_symbol(name, point_size, scale)
    }
    fn system_snapshot(&self) -> gary_types::SystemSnapshot {
        self.0.system_snapshot()
    }
    fn diagnostics(&self) -> gary_types::DiagnosticsSnapshot {
        self.0.diagnostics()
    }
    fn wifi_scan(&self) -> Result<Vec<gary_types::WifiNetwork>, String> {
        self.0.wifi_scan()
    }
    fn power_action(&self, _action: gary_types::PowerAction) -> Result<(), String> {
        Err("simulated power failure".to_owned())
    }
}

#[test]
fn native_plugin_boot_topics_ui_timers_surface_media_async_and_reload() {
    let paths = temp_paths("lifecycle");
    fs::write(
        paths.shell_config(),
        r#"{
            "enabled": ["test.stateful"],
            "bar": { "left": ["test.stateful"] }
        }"#,
    )
    .expect("write shell.json");

    let fake = Arc::new(FailingPowerPlatform(FakePlatform::new()));
    let platform: Arc<dyn Platform> = fake.clone();
    let mut stateful_builtin = builtin::<StatefulWidget>();
    stateful_builtin
        .manifest
        .keep_loaded
        .insert(PluginKind::Panel);
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(1000).expect("pid"),
        displays: vec![single_display()],
        extra_builtins: vec![stateful_builtin],
    })
    .expect("boot");

    assert_eq!(driver.loaded_vm_count(), 2);
    driver.check_invariants().expect("boot invariants");

    // 1. Initial boot effect LogInfo drained to paths.log_path.
    driver.drain_plugin_logs();
    let boot_logs = fs::read_to_string(&paths.log_path).expect("read logs");
    assert!(boot_logs.contains("stateful-booted"), "logs: {boot_logs}");

    // 2. Boot TimerSet was actually scheduled and fires at deadline.
    assert!(driver.next_timer_deadline().is_some());
    assert_eq!(
        driver.fire_due_timers(Instant::from_millis(400), WallTime::EPOCH),
        0
    );
    let fired = driver.fire_due_timers(Instant::from_millis(600), WallTime::EPOCH);
    assert!(
        fired >= 2,
        "both bar-widget and panel boot timers must fire"
    );
    let texts = bar_tree_texts(&mut driver, Instant::from_millis(610));
    assert!(
        texts.iter().any(|t| t.contains("t:1")),
        "expected timer_fires=1 in {texts:?}"
    );

    // 3. Topic delivery updates state.
    let wifi_topic = Topic::Capability(TopicCapability::new(CapabilityName::WiFi).expect("wifi"));
    let mut snap = fake.0.wifi_snapshot();
    snap.power = Some(true);
    driver.dispatch(
        Instant::from_millis(700),
        WallTime::EPOCH,
        Event::TopicPublished {
            topic: wifi_topic,
            value: TopicPayload::Wifi(Arc::new(snap)),
        },
    );
    let texts = bar_tree_texts(&mut driver, Instant::from_millis(710));
    assert!(
        texts.iter().any(|t| t.contains("w:1")),
        "expected wifi power=1 in {texts:?}"
    );

    // 4. Scroll on bar-pill: routes through HeadlessEngine + ui_event_queue.
    let scroll_req = Request::Scroll {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
        dx: 0.0,
        dy: 12.0,
    }
    .encode_line()
    .expect("enc");
    let _ = driver.handle_ipc_line(Instant::from_millis(720), WallTime::EPOCH, &scroll_req);
    let texts = bar_tree_texts(&mut driver, Instant::from_millis(730));
    assert!(
        texts.iter().any(|t| t.contains("s:1")),
        "expected scroll count=1 in {texts:?}"
    );

    // 5. Clicking bar pill opens popover and delivers SurfaceEvent::Opened.
    drop(driver.drain_overlay_commands());
    click(
        &mut driver,
        "builtin.bar",
        "Stateful",
        Instant::from_millis(800),
    );
    let cmds = driver.drain_overlay_commands();
    assert!(
        cmds.iter()
            .any(|c| matches!(c, OverlayCommand::MountSurface { .. })),
        "expected MountSurface: {cmds:?}"
    );
    driver.drain_plugin_logs();
    let logs = fs::read_to_string(&paths.log_path).expect("logs");
    assert!(logs.contains("popover-opened"), "logs: {logs}");

    // 6. Arm + cancel timer: cancelled timer never fires.
    click(
        &mut driver,
        "test.stateful:main",
        "arm-timer",
        Instant::from_millis(850),
    );
    click(
        &mut driver,
        "test.stateful:main",
        "cancel-timer",
        Instant::from_millis(860),
    );
    let _ = driver.fire_due_timers(Instant::from_millis(1_500), WallTime::EPOCH);
    let texts = bar_tree_texts(&mut driver, Instant::from_millis(1_510));
    assert!(
        texts.iter().any(|t| t.contains("t:1")),
        "cancelled timer must not increment t: {texts:?}"
    );

    // 7. Re-arming timer cancels previous token cleanly; only new timer fires.
    click(
        &mut driver,
        "test.stateful:main",
        "arm-timer",
        Instant::from_millis(1_600),
    );
    click(
        &mut driver,
        "test.stateful:main",
        "arm-timer",
        Instant::from_millis(1_700),
    );
    let _ = driver.fire_due_timers(Instant::from_millis(1_850), WallTime::EPOCH);
    let texts = bar_tree_texts(&mut driver, Instant::from_millis(1_860));
    assert!(
        texts.iter().any(|t| t.contains("t:1")),
        "old timer must not fire after re-arm: {texts:?}"
    );
    let _ = driver.fire_due_timers(Instant::from_millis(2_000), WallTime::EPOCH);
    driver.drain_plugin_logs();
    let logs = fs::read_to_string(&paths.log_path).expect("logs");
    assert!(logs.contains("timer-fired:2"), "logs: {logs}");

    // 8. Async completions deliver BOTH Err (FakePlatform returns Err) with exact RequestId.
    click(
        &mut driver,
        "test.stateful:main",
        "power-fail",
        Instant::from_millis(2_100),
    );
    driver.flush_plugin_events(Instant::from_millis(2_110), WallTime::EPOCH);
    driver.drain_plugin_logs();
    let logs = fs::read_to_string(&paths.log_path).expect("logs");
    assert!(
        logs.contains("async:err#9:"),
        "expected correlated Err#9 delivered to plugin: {logs}"
    );

    // 9. Async Ok delivery (wifi_scan succeeds on FakePlatform).
    click(
        &mut driver,
        "test.stateful:main",
        "wifi-scan",
        Instant::from_millis(2_200),
    );
    driver.flush_plugin_events(Instant::from_millis(2_210), WallTime::EPOCH);
    driver.drain_plugin_logs();
    let logs = fs::read_to_string(&paths.log_path).expect("logs");
    assert!(
        logs.contains("async:ok#7("),
        "expected correlated Ok#7 delivered to plugin: {logs}"
    );

    // 10. Media key delivery.
    let handled = driver.handle_media_key_event(
        Instant::from_millis(2_300),
        WallTime::EPOCH,
        MediaKeyEvent {
            key: MediaKey::Play,
            down: true,
            is_repeat: false,
            modifiers: Modifiers::NONE,
        },
    );
    assert!(handled);
    driver.drain_plugin_logs();
    let logs = fs::read_to_string(&paths.log_path).expect("logs");
    assert!(logs.contains("media-key:play"), "logs: {logs}");

    // 11. Closing popover delivers SurfaceEvent::Closed.
    assert!(driver.handle_desktop_click(
        Instant::from_millis(2_400),
        WallTime::EPOCH,
        200.0,
        500.0
    ));
    driver.drain_plugin_logs();
    let logs = fs::read_to_string(&paths.log_path).expect("logs");
    assert!(logs.contains("popover-closed"), "logs: {logs}");

    // 12. Reload from disk preserves extra_builtins widgets.
    fs::write(paths.palette_config(), "accent = \"#2288ff\"\n").expect("write palette");
    driver
        .reload_from_disk(Instant::from_millis(2_500), WallTime::EPOCH)
        .expect("reload");
    assert_eq!(driver.loaded_vm_count(), 2);
    driver.check_invariants().expect("post-reload invariants");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn boot_invariant_failure_and_step_invariant_failure_evict_and_disable_slot() {
    let paths = temp_paths("invariants");
    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["test.bad-boot", "test.stateful"] }"#,
    )
    .expect("write shell.json");

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FakePlatform::new()),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(1001).expect("pid"),
        displays: vec![single_display()],
        extra_builtins: vec![builtin::<BadBootWidget>(), builtin::<StatefulWidget>()],
    })
    .expect("boot");

    let bad_slot = SlotKey::new(
        PluginId::parse("test.bad-boot").expect("id"),
        PluginKind::BarWidget,
    );
    assert!(!driver.has_plugin_vm(&bad_slot.plugin));
    driver.check_invariants().expect("invariants with bad boot");

    let panel_slot = SlotKey::new(
        PluginId::parse("test.stateful").expect("id"),
        PluginKind::Panel,
    );
    let mut now_ms = 100u64;
    for _ in 0..5 {
        if driver
            .shell()
            .slots()
            .disabled_slots()
            .contains(&panel_slot)
        {
            break;
        }
        let summon_req = Request::Summon {
            target: SurfaceAddress::parse("test.stateful:main").expect("addr"),
        }
        .encode_line()
        .expect("enc");
        let _ = driver.handle_ipc_line(Instant::from_millis(now_ms), WallTime::EPOCH, &summon_req);
        click(
            &mut driver,
            "test.stateful:main",
            "break-inv",
            Instant::from_millis(now_ms + 10),
        );
        driver.check_invariants().expect("invariants after fault");
        if driver
            .shell()
            .slots()
            .disabled_slots()
            .contains(&panel_slot)
        {
            break;
        }
        now_ms += 2_000;
        let _ = driver.fire_due_timers(Instant::from_millis(now_ms), WallTime::EPOCH);
        now_ms += 100;
    }

    assert!(
        driver
            .shell()
            .slots()
            .disabled_slots()
            .contains(&panel_slot),
        "repeated step invariant failures must disable slot"
    );
    assert!(
        !driver.toasts().is_empty(),
        "disabling faulted slot must emit toast"
    );
    driver.check_invariants().expect("final invariants");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn timer_cap_overflow_fails_slot_instead_of_silently_dropping_timer() {
    let paths = temp_paths("timer-cap");
    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["test.flood"], "bar": { "left": ["test.flood"] } }"#,
    )
    .expect("write shell.json");

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FakePlatform::new()),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(1002).expect("pid"),
        displays: vec![single_display()],
        extra_builtins: vec![builtin::<FloodTimerWidget>()],
    })
    .expect("boot");

    let flood_id = PluginId::parse("test.flood").expect("id");
    for step in 0..6u64 {
        if !driver.has_plugin_vm(&flood_id) {
            break;
        }
        click(
            &mut driver,
            "builtin.bar",
            "Flood",
            Instant::from_millis(100 + step * 10),
        );
    }
    assert!(
        !driver.has_plugin_vm(&flood_id),
        "slot exceeding timer cap must be evicted rather than silently dropping timers"
    );
    driver.drain_plugin_logs();
    let logs = fs::read_to_string(&paths.log_path).expect("read logs");
    assert!(
        !logs.contains("trailing-after-batch-5"),
        "trailing effect after mid-batch eviction must not execute: {logs}"
    );
    driver.check_invariants().expect("invariants after flood");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

struct OverBudgetWidget;

impl GaryPlugin for OverBudgetWidget {
    type State = ();
    type Event = ();
    type Timer = u32;

    const ID: &'static str = "test.over-budget";
    const NAME: &'static str = "Over Budget";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] = &[];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        let effects = (0..65u32)
            .map(|key| Effect::TimerSet {
                key,
                delay: Millis::from_clamped(60_000),
            })
            .collect();
        ((), effects)
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }

    fn step(
        state: Self::State,
        _input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        (state, Vec::new())
    }

    fn render(
        _state: &Self::State,
        _surface: Surface,
        _topics: &Topics,
        _ui: &mut Ui<Self::Event>,
    ) {
    }
}

#[test]
fn effect_budget_overflow_evicts_slot_instead_of_dropping_effects_silently() {
    let paths = temp_paths("effect-budget");
    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["test.over-budget"] }"#,
    )
    .expect("write shell.json");

    let driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FakePlatform::new()),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(1004).expect("pid"),
        displays: vec![single_display()],
        extra_builtins: vec![builtin::<OverBudgetWidget>()],
    })
    .expect("boot");

    let id = PluginId::parse("test.over-budget").expect("id");
    assert!(
        !driver.has_plugin_vm(&id),
        "slot exceeding MAX_EFFECTS_PER_TURN must be evicted rather than left running with dropped effects"
    );
    if let Some(deadline) = driver.next_timer_deadline() {
        assert!(
            deadline < Instant::from_millis(60_000),
            "up-front budget rejection must not schedule any 60s plugin timers, got {deadline:?}"
        );
    }
    driver
        .check_invariants()
        .expect("invariants after budget overflow");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn stale_ui_events_are_purged_on_disable_and_reload() {
    let paths = temp_paths("stale-ui");
    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["test.stateful"], "bar": { "left": ["test.stateful"] } }"#,
    )
    .expect("write shell.json");

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FakePlatform::new()),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(1005).expect("pid"),
        displays: vec![single_display()],
        extra_builtins: vec![builtin::<StatefulWidget>()],
    })
    .expect("boot");

    let bar_slot = SlotKey::new(
        PluginId::parse("test.stateful").expect("id"),
        PluginKind::BarWidget,
    );
    // Queue a UiEvent before disabling and re-enabling the plugin.
    driver.enqueue_ui_event(bar_slot, gary_plugin_sdk::UiEvent::Press(1));
    fs::write(paths.shell_config(), r#"{ "enabled": [] }"#).expect("disable");
    driver
        .reload_from_disk(Instant::from_millis(100), WallTime::EPOCH)
        .expect("reload disable");
    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["test.stateful"], "bar": { "left": ["test.stateful"] } }"#,
    )
    .expect("re-enable");
    driver
        .reload_from_disk(Instant::from_millis(200), WallTime::EPOCH)
        .expect("reload enable");
    driver.flush_plugin_events(Instant::from_millis(210), WallTime::EPOCH);
    driver.drain_plugin_logs();
    let logs = fs::read_to_string(&paths.log_path).expect("read logs");
    assert!(
        !logs.contains("popover-opened"),
        "stale UiEvent queued before disable/reload must not fire on new slot: {logs}"
    );
    driver.check_invariants().expect("invariants");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn background_async_mode_delivers_correlated_completions_with_request_id() {
    let paths = temp_paths("async-bg");
    fs::write(paths.shell_config(), r#"{ "enabled": ["test.stateful"] }"#)
        .expect("write shell.json");

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FailingPowerPlatform(FakePlatform::new())),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(1003).expect("pid"),
        displays: vec![single_display()],
        extra_builtins: vec![builtin::<StatefulWidget>()],
    })
    .expect("boot");
    let (wake_tx, wake_rx) = std::sync::mpsc::channel::<()>();
    driver.set_command_wake(Arc::new(move || {
        let _ignored = wake_tx.send(());
    }));

    let summon_req = Request::Summon {
        target: SurfaceAddress::parse("test.stateful:main").expect("addr"),
    }
    .encode_line()
    .expect("enc");
    let _ = driver.handle_ipc_line(Instant::from_millis(50), WallTime::EPOCH, &summon_req);
    click(
        &mut driver,
        "test.stateful:main",
        "power-fail",
        Instant::from_millis(60),
    );

    let mut found = false;
    let mut last_logs = String::new();
    for step in 0..8 {
        if wake_rx.recv_timeout(Duration::from_secs(2)).is_err() {
            break;
        }
        driver.flush_plugin_events(Instant::from_millis(100 + step), WallTime::EPOCH);
        driver.drain_plugin_logs();
        if let Ok(logs) = fs::read_to_string(&paths.log_path) {
            if logs.contains("async:err#9:") {
                found = true;
                break;
            }
            last_logs = logs;
        }
    }
    assert!(
        found,
        "background async Err#9 must be delivered to plugin; logs={last_logs:?}"
    );
    driver
        .check_invariants()
        .expect("invariants after bg async");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}
