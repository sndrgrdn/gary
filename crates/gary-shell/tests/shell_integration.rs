#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use gary_config::GaryPaths;
use gary_core::Event;
use gary_protocol::{MAX_MESSAGE_BYTES, ProcessExit, Request, Response};
use gary_shell::driver::start_ipc_server;
use gary_shell::{ShellDriver, ShellDriverConfig};
use gary_socket::request_line;
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    CapabilityName, DisplayId, DisplayInfo, Instant, Permission, Pid, Platform, PluginId,
    PluginKind, Rect, SlotKey, Topic, TopicCapability, WallTime,
};
use rune::{Cx, El, Env, Runtime};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temp_root(tag: &str) -> PathBuf {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("gary-shell-test-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

struct BarViewState {
    driver: ShellDriver,
}

fn bar_view(state: &BarViewState, cx: &mut Cx<BarViewState>) -> El {
    state.driver.render_bar(0, cx)
}

#[test]
fn hermetic_shell_boots_builtins_renders_bar_in_rune_and_serves_ipc() {
    let root = temp_root("e2e");
    let paths = GaryPaths::under_root(&root);
    fs::create_dir_all(&paths.config_dir).expect("mkdir");
    fs::write(
        paths.shell_config(),
        r#"{
            "enabled": ["gary.clock", "gary.battery"],
            "bar": {
                "left": ["gary.clock"],
                "right": ["gary.battery"]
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
    })
    .expect("boot driver");

    assert_eq!(driver.loaded_vm_count(), 2);
    driver.shell().check_invariants().expect("invariants");

    let clock_slot = SlotKey::new(
        PluginId::builtin("clock").expect("id"),
        PluginKind::BarWidget,
    );
    let clock_topic = Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("t"));
    driver.dispatch(
        Instant::from_millis(2000),
        WallTime::EPOCH,
        Event::TopicPublished {
            topic: clock_topic,
            value: gary_types::TopicPayload::Json(Arc::new(serde_json::json!({ "text": "18:45" }))),
        },
    );
    assert_eq!(
        driver.call_slot_json(&clock_slot, "currentText", &[]),
        Some(serde_json::json!("18:45"))
    );

    let mut rt = Runtime::new(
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
        let perms = send(Request::Permissions);
        let req_perm = send(Request::RequestPermission {
            permission: Permission::Accessibility,
        });
        let call = send(Request::Call {
            plugin: PluginId::builtin("clock").expect("id"),
            method: "currentText".to_owned(),
            args: Vec::new(),
        });
        let quit = send(Request::Quit);
        (ping, list, perms, req_perm, call, quit)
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

    let (ping, list, perms, req_perm, call, quit) = client_thread.join().expect("client thread");
    assert_eq!(ping, Response::ok_text("pong"));
    assert!(matches!(list, Response::Ok { .. }));
    assert!(matches!(perms, Response::Ok { .. }));
    assert!(matches!(req_perm, Response::Ok { .. }));
    assert_eq!(call, Response::ok_text("18:45"));
    assert_eq!(quit, Response::ok_text("quitting"));
    assert_eq!(rt.state.driver.exited(), Some(ProcessExit::Ok));
    assert_eq!(rt.state.driver.loaded_vm_count(), 0);
    rt.state
        .driver
        .shell()
        .check_invariants()
        .expect("post-quit invariants");

    drop(server);
    assert!(!sock.exists());
    drop(fs::remove_dir_all(root));
}
