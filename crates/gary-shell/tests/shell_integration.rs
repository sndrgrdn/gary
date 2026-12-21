#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use gary_config::GaryPaths;
use gary_core::Event;
use gary_plugin_sdk::{
    CapabilityName, Effect, GaryPlugin, Icon, Input, InvariantViolation, Label, MenuBarItem,
    PluginPresence, Runtime, Surface, Topics, Ui, manifest_for,
};
use gary_protocol::{MAX_MESSAGE_BYTES, ProcessExit, Request, Response};
use gary_shell::driver::start_ipc_server;
use gary_shell::{BuiltinPlugin, ShellDriver, ShellDriverConfig};
use gary_socket::request_line;
use gary_types::platform::fake::FakePlatform;
use gary_types::topic_payload::ClockSnapshot;
use gary_types::{
    DisplayId, DisplayInfo, Instant, Permission, Pid, Platform, Rect, SurfaceAddress, Topic,
    TopicCapability, TopicPayload, WallTime,
};
use rune::{Cx, El, Env, Runtime as RuneRuntime};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temp_root(tag: &str) -> PathBuf {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("gary-shell-test-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

struct TestClock;

impl GaryPlugin for TestClock {
    type State = String;
    type Event = ();
    type Timer = gary_plugin_sdk::Never;

    const ID: &'static str = "test.clock";
    const NAME: &'static str = "Clock";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] =
        &[TopicCapability::try_new(CapabilityName::Clock).expect("clock topic")];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ("--:--".to_owned(), Vec::new())
    }

    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation> {
        if state.trim().is_empty() {
            return Err(InvariantViolation::new("TestClock", "empty label"));
        }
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

struct TestBattery;

impl GaryPlugin for TestBattery {
    type State = Option<(u32, bool)>;
    type Event = ();
    type Timer = gary_plugin_sdk::Never;

    const ID: &'static str = "test.battery";
    const NAME: &'static str = "Battery";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] =
        &[TopicCapability::try_new(CapabilityName::Battery).expect("battery topic")];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (Some((100, false)), Vec::new())
    }

    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation> {
        if let Some((pct, _)) = state
            && *pct > 100
        {
            return Err(InvariantViolation::new("TestBattery", "pct > 100"));
        }
        Ok(())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        let next = match input {
            Input::Topic(TopicPayload::Battery(snap)) => {
                if snap.present {
                    let pct = snap.percent.unwrap_or(0.0).clamp(0.0, 100.0).round() as u32;
                    Some((pct, snap.charging))
                } else {
                    None
                }
            }
            _ => state,
        };
        (next, Vec::new())
    }

    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        if surface == Surface::MenuBarItem
            && let Some((pct, charging)) = state
        {
            let icon = if *charging {
                Icon::BatteryCharging
            } else {
                Icon::BatteryFull
            };
            ui.menu_bar_item(MenuBarItem::new("Battery"), |ui| {
                ui.symbol(gary_plugin_sdk::Symbol::new(icon).size(14.0));
                ui.label(Label::new(format!("{pct}%")));
            });
        }
    }
}

fn builtin<P: GaryPlugin>() -> BuiltinPlugin {
    BuiltinPlugin {
        manifest: manifest_for::<P>().expect("valid manifest"),
        instantiate: || Ok(Box::new(Runtime::<P>::new_slot()?)),
    }
}

struct BarViewState {
    driver: ShellDriver,
}

fn bar_view(state: &BarViewState, cx: &mut Cx<BarViewState>) -> El {
    state.driver.render_bar(0, cx)
}

#[test]
fn hermetic_shell_boots_extra_builtins_renders_bar_in_rune_and_serves_ipc() {
    let root = temp_root("e2e");
    let paths = GaryPaths::under_root(&root);
    fs::create_dir_all(&paths.config_dir).expect("mkdir");
    fs::write(
        paths.shell_config(),
        r#"{
            "enabled": ["test.clock", "test.battery"],
            "bar": {
                "left": ["test.clock"],
                "right": ["test.battery"]
            }
        }"#,
    )
    .expect("write shell.json");

    let display = DisplayInfo {
        id: DisplayId::parse("display-0").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: gary_types::NotchRange::new(660.0, 852.0),
        refresh_rate: 120,
    };

    let fake = Arc::new(FakePlatform::new());
    fake.set_displays(vec![display.clone()]);
    let platform: Arc<dyn Platform> = fake.clone();

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(9999).expect("pid"),
        displays: vec![display],
        extra_builtins: vec![builtin::<TestClock>(), builtin::<TestBattery>()],
    })
    .expect("boot driver");

    assert_eq!(driver.loaded_plugin_count(), 2);
    driver.check_invariants().expect("invariants");

    let clock_topic = Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("t"));
    driver.dispatch(
        Instant::from_millis(2000),
        WallTime::EPOCH,
        Event::TopicPublished {
            topic: clock_topic,
            value: TopicPayload::Clock(ClockSnapshot {
                unix: 1_700_000_000,
                hour: 18,
                minute: 45,
                second: 0,
                text: Arc::from("18:45"),
                formatted: Arc::from("18:45"),
            }),
        },
    );

    let mut rt = RuneRuntime::new(
        BarViewState { driver },
        bar_view,
        (1512.0, 38.0),
        Env::new(true, 2.0),
    );
    let _rendered = rt.frame(0.0);

    let sock = root.join("gary.sock");
    let (server, inbox) = start_ipc_server(sock.clone()).expect("ipc server");
    let sock_client = sock.clone();
    let client_thread = thread::spawn(move || {
        let send = |req: Request| -> Response {
            let wire = req.encode_line().expect("encode");
            let raw = request_line(
                &sock_client,
                &wire,
                MAX_MESSAGE_BYTES,
                Duration::from_secs(2),
            )
            .expect("ipc");
            Response::decode_line(&raw).expect("decode")
        };
        let ping = send(Request::Ping);
        let list = send(Request::ListPlugins);
        let tree = send(Request::Tree {
            target: SurfaceAddress::parse("builtin.bar").expect("addr"),
        });
        let perms = send(Request::Permissions);
        let req_perm = send(Request::RequestPermission {
            permission: Permission::Accessibility,
        });
        let quit = send(Request::Quit);
        (ping, list, tree, perms, req_perm, quit)
    });

    let mut now_ms = 3_000u64;
    while rt.state.driver.exited().is_none() {
        now_ms += 10;
        let _ = rt.state.driver.wait_and_drain_ipc(
            &inbox,
            Duration::from_millis(50),
            Instant::from_millis(now_ms),
            WallTime::EPOCH,
        );
    }

    let (ping, list, tree, perms, req_perm, quit) = client_thread.join().expect("client thread");
    assert_eq!(ping, Response::ok_text("pong"));
    assert!(matches!(list, Response::Ok { .. }));
    let Response::Ok { value: tree_val } = tree else {
        panic!("tree failed: {tree:?}");
    };
    let elements = tree_val["displays"][0]["elements"]
        .as_array()
        .expect("elements");
    assert!(
        elements
            .iter()
            .any(|e| e.get("text").and_then(|v| v.as_str()) == Some("18:45")),
        "rendered bar tree must contain updated clock text: {elements:?}"
    );
    assert!(matches!(perms, Response::Ok { .. }));
    assert!(matches!(req_perm, Response::Ok { .. }));
    assert_eq!(quit, Response::ok_text("quitting"));
    assert_eq!(rt.state.driver.exited(), Some(ProcessExit::Ok));
    assert_eq!(rt.state.driver.loaded_plugin_count(), 0);
    rt.state
        .driver
        .check_invariants()
        .expect("post-quit invariants");

    drop(server);
    assert!(!sock.exists());
    drop(fs::remove_dir_all(root));
}
