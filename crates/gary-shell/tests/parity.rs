#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::GaryPaths;
use gary_core::Event;
use gary_plugin_sdk::{
    CapabilityName, Effect, GaryPlugin, Icon, Input, InvariantViolation, Label, MenuBarItem, Never,
    PluginPresence, Runtime, Surface, Topics, Ui, manifest_for,
};
use gary_protocol::{Request, Response};
use gary_shell::{BuiltinPlugin, OverlayCommand, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    DisplayId, DisplayInfo, Instant, NotchRange, Pid, Platform, PluginId, PluginKind, Rect,
    SlotKey, SurfaceAddress, SurfaceLayer, TopicCapability, TopicPayload, WallTime,
};

static NEXT_TMP: AtomicU64 = AtomicU64::new(1);

fn temp_paths() -> GaryPaths {
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("gary-shell-parity-{}-{n}", std::process::id()));
    drop(fs::create_dir_all(&root));
    GaryPaths::new(
        root.join("config"),
        root.join("data"),
        root.join("gary.sock"),
        root.join("gary.log"),
    )
}

fn sample_displays() -> Vec<DisplayInfo> {
    vec![DisplayInfo {
        id: DisplayId::parse("cg-1").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: Some(NotchRange::new(656.0, 856.0).expect("notch")),
        refresh_rate: 120,
    }]
}

struct ParityClock;

impl GaryPlugin for ParityClock {
    type State = String;
    type Event = ();
    type Timer = Never;

    const ID: &'static str = "test.clock";
    const NAME: &'static str = "Clock";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] =
        &[TopicCapability::try_new(CapabilityName::Clock).expect("clock")];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ("--:--".to_owned(), Vec::new())
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        let next = match input {
            Input::Topic(TopicPayload::Clock(snap)) => snap.text.to_string(),
            _ => state,
        };
        (next, Vec::new())
    }

    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        if surface == Surface::MenuBarItem {
            ui.menu_bar_item(MenuBarItem::new("Clock"), |ui| {
                ui.symbol(gary_plugin_sdk::Symbol::new(Icon::Clock).size(13.0));
                ui.label(Label::new(state));
            });
        }
    }
}

struct ParityBattery;

impl GaryPlugin for ParityBattery {
    type State = Option<u32>;
    type Event = ();
    type Timer = Never;

    const ID: &'static str = "test.battery";
    const NAME: &'static str = "Battery";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] =
        &[TopicCapability::try_new(CapabilityName::Battery).expect("battery")];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (Some(88), Vec::new())
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        let next = match input {
            Input::Topic(TopicPayload::Battery(snap)) => snap
                .present
                .then(|| snap.percent.unwrap_or(0.0).clamp(0.0, 100.0).round() as u32),
            _ => state,
        };
        (next, Vec::new())
    }

    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        if surface == Surface::MenuBarItem
            && let Some(pct) = state
        {
            ui.menu_bar_item(MenuBarItem::new("Battery"), |ui| {
                ui.symbol(gary_plugin_sdk::Symbol::new(Icon::BatteryFull).size(14.0));
                ui.label(Label::new(format!("{pct}%")));
            });
        }
    }
}

fn builtin<P: GaryPlugin>() -> BuiltinPlugin {
    BuiltinPlugin {
        manifest: manifest_for::<P>().expect("manifest"),
        instantiate: || Ok(Box::new(Runtime::<P>::new_slot()?)),
    }
}

#[test]
fn topic_feeds_deduplicate_and_overlay_commands_and_inspect_ipc_work_end_to_end() {
    let paths = temp_paths();
    drop(fs::create_dir_all(&paths.config_dir));
    fs::write(
        paths.shell_config(),
        r#"{
  "enabled": ["test.clock", "test.battery"],
  "bar": { "right": ["test.battery", "test.clock"] }
}"#,
    )
    .expect("write shell.json");
    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: true,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: sample_displays(),
        extra_builtins: vec![builtin::<ParityClock>(), builtin::<ParityBattery>()],
    })
    .expect("boot");

    assert!(driver.active_feed_count() >= 1);
    assert!(driver.next_wake_deadline().is_some());

    let boot_cmds = driver.drain_overlay_commands();
    assert!(
        boot_cmds
            .iter()
            .any(|c| matches!(c, OverlayCommand::SyncBuiltinBar { enabled: true, .. }))
    );

    let t1 = Instant::from_millis(5_000);
    let w1 = WallTime::from_micros(1_700_000_000_000_000);
    let first = driver.tick_feeds(t1, w1);
    assert!(first >= 1);
    let second = driver.tick_feeds(Instant::from_millis(6_000), w1);
    assert_eq!(second, 0, "unchanged wall/platform values must deduplicate");

    let third = driver.tick_feeds(
        Instant::from_millis(7_000),
        WallTime::from_micros(1_700_000_001_000_000),
    );
    assert!(third >= 1);

    driver.dispatch(
        Instant::from_millis(8_000),
        w1,
        Event::TopEdgeEntered {
            display: DisplayId::parse("cg-1").expect("id"),
            native_menu_bar_shown: true,
        },
    );
    let _ = driver.fire_due_timers(Instant::from_millis(9_000), w1);
    let reveal_cmds = driver.drain_overlay_commands();
    assert!(
        reveal_cmds
            .iter()
            .any(|c| matches!(c, OverlayCommand::SetBarOverlayReveal { aside: true, .. }))
            || driver.next_timer_deadline().is_some()
    );

    let bar_addr = SurfaceAddress::parse("builtin.bar:main").expect("addr");
    let tree_req = Request::Tree {
        target: bar_addr.clone(),
    }
    .encode_line()
    .expect("enc");
    let tree_resp = Response::decode_line(&driver.handle_ipc_line(t1, w1, &tree_req)).expect("dec");
    match tree_resp {
        Response::Ok { value } => {
            assert_eq!(value["kind"], "bar");
            assert_eq!(value["displays"].as_array().map(Vec::len), Some(1));
        }
        Response::Error { message } => panic!("tree failed: {message}"),
    }

    let frames_req = Request::Frames { seconds: 1 }.encode_line().expect("enc");
    let frames_resp =
        Response::decode_line(&driver.handle_ipc_line(t1, w1, &frames_req)).expect("dec");
    match frames_resp {
        Response::Ok { value } => {
            assert!(value["activeFeeds"].as_u64().unwrap_or(0) >= 1);
            assert_eq!(value["displays"], 1);
        }
        Response::Error { message } => panic!("frames failed: {message}"),
    }

    let cap_path = paths.config_dir.join("capture.png");
    let cap_req = Request::Capture {
        target: bar_addr.clone(),
        output_path: cap_path.display().to_string(),
    }
    .encode_line()
    .expect("enc");
    let cap_resp = Response::decode_line(&driver.handle_ipc_line(t1, w1, &cap_req)).expect("dec");
    assert!(matches!(cap_resp, Response::Ok { .. }));
    assert!(cap_path.is_file());

    driver.dispatch(
        Instant::from_millis(10_000),
        w1,
        Event::ShowSurface {
            address: bar_addr,
            origin: None,
            layer: SurfaceLayer::Overlay,
            focusable: true,
        },
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn symbol_cache_rejects_non_finite_and_bounds_entries_and_dock_restores_prior_autohide() {
    use gary_shell::PlatformSymbolProvider;

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();
    let provider = PlatformSymbolProvider::new(Arc::clone(&platform), 2);

    assert!(provider.resolve("clock", f32::NAN).is_none());
    assert!(provider.resolve("clock", f32::INFINITY).is_none());
    assert!(provider.resolve("clock", 0.0).is_none());
    assert!(provider.resolve("clock", -4.0).is_none());
    assert!(provider.resolve("", 14.0).is_none());
    assert_eq!(provider.cached_count(), 0);

    for i in 0..600 {
        drop(provider.resolve(&format!("sym.{i}"), 14.0));
        assert!(provider.cached_count() <= 512);
    }

    let paths = temp_paths();
    let _ = fake.set_dock_autohide(true);
    drop(fake.take_mutations());
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: true,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: sample_displays(),
        extra_builtins: Vec::new(),
    })
    .expect("boot");

    drop(driver.take_dirty_overlays());
    let _ = driver.tick_feeds(Instant::from_millis(2_000), WallTime::EPOCH);
    let clean = driver.take_dirty_overlays();
    assert!(!clean.bar_dirty);
    assert!(!clean.toasts_dirty);
    assert!(clean.dirty_surfaces.is_empty());

    let owner = SlotKey::new(
        PluginId::parse("user.dock").expect("id"),
        PluginKind::Service,
    );
    driver.dispatch(
        Instant::from_millis(3_000),
        WallTime::EPOCH,
        Event::ClaimDockReserve {
            owner: owner.clone(),
            edge: gary_types::DockEdge::Bottom,
            size: 48.0,
        },
    );
    driver.dispatch(
        Instant::from_millis(4_000),
        WallTime::EPOCH,
        Event::ReleaseDockReserve { owner },
    );
    assert_eq!(fake.get_dock_autohide(), Some(true));

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn disabling_plugin_releases_platform_resources() {
    let paths = temp_paths();
    drop(fs::create_dir_all(&paths.config_dir));
    fs::write(paths.shell_config(), r#"{ "enabled": ["test.clock"] }"#).expect("write shell.json");

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: true,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: sample_displays(),
        extra_builtins: vec![builtin::<ParityClock>()],
    })
    .expect("boot");
    assert_eq!(driver.loaded_vm_count(), 1);
    drop(fake.take_mutations());

    fs::write(paths.shell_config(), r#"{ "enabled": [] }"#).expect("disable plugin");
    driver
        .reload_from_disk(Instant::from_millis(1_000), WallTime::EPOCH)
        .expect("reload");
    assert_eq!(driver.loaded_vm_count(), 0);
    let muts = fake.take_mutations();
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::StopPluginResources(h) if h == "test.clock")),
        "expected StopPluginResources(test.clock), got {muts:?}"
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}
