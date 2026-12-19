#![forbid(unsafe_code)]

use std::fs;
use std::io::Write;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gary_socket::{SocketError, request_line};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_socket_path(tag: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("gary-sock-dead-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir.join("gary.sock")
}

#[test]
fn request_line_enforces_one_absolute_deadline_against_slowloris_trickle() {
    let sock = temp_socket_path("trickle");
    let listener = UnixListener::bind(&sock).expect("bind raw listener");
    let trickle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        for byte in b"{\"status\":\"ok\"}\n" {
            #[expect(
                clippy::disallowed_methods,
                reason = "raw slowloris peer trickles response bytes over time"
            )]
            thread::sleep(Duration::from_millis(25));
            if stream.write_all(&[*byte]).is_err() {
                break;
            }
        }
    });

    #[expect(
        clippy::disallowed_methods,
        reason = "test measures absolute request deadline"
    )]
    let started = Instant::now();
    let result = request_line(&sock, "ping", 1024, Duration::from_millis(120));
    let elapsed = started.elapsed();
    drop(trickle.join());

    assert!(
        matches!(result, Err(SocketError::TimedOut)),
        "expected TimedOut, got {result:?}"
    );
    assert!(
        elapsed < Duration::from_millis(350),
        "deadline reset per chunk: {elapsed:?}"
    );
    drop(fs::remove_dir_all(sock.parent().expect("parent")));
}

#[test]
fn request_line_returns_timed_out_when_peer_never_replies() {
    let sock = temp_socket_path("silent");
    let listener = UnixListener::bind(&sock).expect("bind raw listener");
    let silent = thread::spawn(move || {
        let (_stream, _) = listener.accept().expect("accept");
        #[expect(
            clippy::disallowed_methods,
            reason = "raw silent peer holds connection open"
        )]
        thread::sleep(Duration::from_millis(400));
    });

    #[expect(
        clippy::disallowed_methods,
        reason = "test measures absolute request deadline"
    )]
    let started = Instant::now();
    let result = request_line(&sock, "ping", 1024, Duration::from_millis(100));
    let elapsed = started.elapsed();
    drop(silent.join());
    assert!(
        matches!(result, Err(SocketError::TimedOut)),
        "expected TimedOut, got {result:?}"
    );
    assert!(elapsed < Duration::from_millis(300));
    drop(fs::remove_dir_all(sock.parent().expect("parent")));
}
