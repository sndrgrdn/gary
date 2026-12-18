#![forbid(unsafe_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gary_protocol::{MAX_MESSAGE_BYTES, Request, Response};
use gary_socket::{Server, ServerConfig, SocketError, request_line};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_socket_path(tag: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("gary-sock-test-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir.join("gary.sock")
}

#[test]
fn roundtrip_ping_and_exclusive_guard_and_permissions() {
    let sock = temp_socket_path("ping");
    let server =
        Server::start_exclusive(
            ServerConfig::new(&sock),
            |line: &str| match Request::decode_line(line) {
                Ok(Request::Ping) => Response::ok_text("pong").encode_line().unwrap(),
                Ok(_) => Response::err("unexpected").encode_line().unwrap(),
                Err(e) => Response::err(e.to_string()).encode_line().unwrap(),
            },
        )
        .expect("start server");

    let mode = fs::metadata(&sock).expect("stat").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let dup = Server::start_exclusive(ServerConfig::new(&sock), |_: &str| String::new());
    assert!(matches!(dup, Err(SocketError::AlreadyRunning(_))));

    let wire = Request::Ping.encode_line().expect("encode");
    let raw_reply =
        request_line(&sock, &wire, MAX_MESSAGE_BYTES, Duration::from_secs(2)).expect("request");
    let reply = Response::decode_line(&raw_reply).expect("decode");
    assert_eq!(reply, Response::ok_text("pong"));

    drop(server);
    assert!(!sock.exists());
    drop(fs::remove_dir_all(sock.parent().expect("parent")));
}

#[test]
fn rejects_oversize_request() {
    let sock = temp_socket_path("big");
    let server = Server::start(ServerConfig::new(&sock), |s: &str| s.to_owned()).expect("start");
    let huge = "x".repeat(64);
    let err = request_line(&sock, &huge, 16, Duration::from_secs(1));
    assert!(matches!(err, Err(SocketError::TooLarge { limit: 16 })));
    drop(server);
    drop(fs::remove_dir_all(sock.parent().expect("parent")));
}
