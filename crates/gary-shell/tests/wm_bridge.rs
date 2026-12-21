#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::panic)]

//! Hermetic end-to-end integration test for `gary.wm` over a real Unix socket.

use std::fs;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixListener;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use gary_config::GaryPaths;
use gary_protocol::{Request, Response};
use gary_shell::{ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{DisplayId, DisplayInfo, Instant, Pid, Rect, SurfaceAddress, WallTime};

#[test]
fn gary_wm_streams_workspaces_and_switches_over_unix_socket() {
    let root = std::env::temp_dir().join(format!("gary-wm-bridge-test-{}", std::process::id()));
    drop(fs::remove_dir_all(&root));
    fs::create_dir_all(root.join("config")).expect("mkdir config");
    let paths = GaryPaths::under_root(&root);
    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["gary.wm"], "bar": { "left": ["gary.wm"] } }"#,
    )
    .expect("write shell.json");

    let listener = UnixListener::bind(paths.wm_socket()).expect("bind mock gary-wm.sock");
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let (cmd_tx, cmd_rx) = mpsc::channel::<String>();

    let server = thread::spawn(move || {
        let (mut sub_stream, _) = listener.accept().expect("accept subscriber");
        let mut req = String::new();
        sub_stream.read_to_string(&mut req).expect("read subscribe");
        assert_eq!(req.trim(), "subscribe workspaces");
        sub_stream
            .write_all(
                concat!(
                    "ok\n",
                    r#"{"_event":"workspaces","_initial":"true","workspaces":["#,
                    r#"{"focused":false,"id":"1","monitor":"1","occupied":true,"visible":false},"#,
                    r#"{"focused":true,"id":"2","monitor":"1","occupied":true,"visible":true},"#,
                    r#"{"focused":false,"id":"3","monitor":"1","occupied":false,"visible":false}"#,
                    "]}\n"
                )
                .as_bytes(),
            )
            .expect("write initial snapshot");
        sub_stream.flush().expect("flush initial snapshot");

        let (mut cmd_stream, _) = listener.accept().expect("accept command");
        let mut cmd = String::new();
        cmd_stream.read_to_string(&mut cmd).expect("read command");
        cmd_stream.write_all(b"ok\n").expect("write ok");
        drop(cmd_stream.shutdown(Shutdown::Both));
        drop(cmd_tx.send(cmd.trim().to_owned()));

        let _ignored = done_rx.recv_timeout(Duration::from_secs(2));
        drop(sub_stream.shutdown(Shutdown::Both));
    });

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FakePlatform::new()),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: vec![DisplayInfo {
            id: DisplayId::parse("cg-1").expect("id"),
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: None,
            refresh_rate: 120,
        }],
        extra_builtins: Vec::new(),
    })
    .expect("boot driver");

    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    driver.set_command_wake(Arc::new(move || {
        let _ignored = wake_tx.send(());
    }));

    wake_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("wake on initial workspace snapshot");
    driver.flush_plugin_events(Instant::from_millis(50), WallTime::EPOCH);

    let tree_req = Request::Tree {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
    }
    .encode_line()
    .expect("encode tree");
    let Response::Ok { value } = Response::decode_line(&driver.handle_ipc_line(
        Instant::from_millis(60),
        WallTime::EPOCH,
        &tree_req,
    ))
    .expect("decode tree") else {
        panic!("tree failed");
    };
    let elements = value["displays"][0]["elements"]
        .as_array()
        .expect("elements array");
    let has_text = |needle: &str| {
        elements
            .iter()
            .any(|el| el.get("text").and_then(|v| v.as_str()) == Some(needle))
    };
    let has_label = |needle: &str| {
        elements
            .iter()
            .any(|el| el.get("label").and_then(|v| v.as_str()) == Some(needle))
    };
    assert!(has_text("1"), "expected workspace 1 label in {elements:?}");
    assert!(has_text("3"), "expected workspace 3 label in {elements:?}");
    assert!(
        has_label("Workspace 2"),
        "expected focused Workspace 2 pill in {elements:?}"
    );

    let click_req = Request::Click {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
        key: "Workspace 3".to_owned(),
    }
    .encode_line()
    .expect("encode click");
    let click_resp = Response::decode_line(&driver.handle_ipc_line(
        Instant::from_millis(70),
        WallTime::EPOCH,
        &click_req,
    ))
    .expect("decode click");
    assert!(matches!(click_resp, Response::Ok { .. }));

    let received = cmd_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("switch command received by mock gary-wm");
    assert_eq!(received, "workspace 3");

    driver.check_invariants().expect("driver invariants");
    let _ignored = done_tx.send(());
    drop(driver);
    server.join().expect("server thread joined");
    drop(fs::remove_dir_all(&root));
}
