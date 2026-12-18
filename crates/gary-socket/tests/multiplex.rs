#![forbid(unsafe_code)]

use std::fs;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gary_socket::{Server, ServerConfig, SocketError, request_line};

static NEXT_SOCK: AtomicU64 = AtomicU64::new(1);

#[test]
fn multiplexed_server_never_hol_blocks_behind_stalled_client_and_flock_is_exclusive() {
    let id = NEXT_SOCK.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("gary-sock-mux-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    let sock = dir.join("gary.sock");

    let mut cfg = ServerConfig::new(&sock);
    cfg.receive_timeout = Duration::from_secs(2);
    let mut server = Server::start_exclusive(cfg.clone(), |line: &str| format!("echo:{line}"))
        .expect("start server");

    // Second exclusive server on the same socket must fail with AlreadyRunning via flock.
    let dup = Server::start_exclusive(cfg, |line: &str| line.to_owned());
    assert!(matches!(dup, Err(SocketError::AlreadyRunning(_))));

    // Open a stalled client that connects and NEVER sends a newline.
    let _stalled = UnixStream::connect(&sock).expect("stalled connect");

    // Another client must still complete 20 requests rapidly with zero HOL blocking!
    #[expect(
        clippy::disallowed_methods,
        reason = "integration test measures HOL latency bound"
    )]
    let t0 = Instant::now();
    for i in 0..20 {
        let reply = request_line(&sock, &format!("ping-{i}"), 1024, Duration::from_secs(1))
            .expect("fast request while stalled client connected");
        assert_eq!(reply, format!("echo:ping-{i}"));
    }
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "fast client was head-of-line blocked: {:?}",
        t0.elapsed()
    );

    server.stop();
    drop(fs::remove_dir_all(dir));
}
