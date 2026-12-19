#![forbid(unsafe_code)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gary_socket::{ReplyHandle, Server, ServerConfig, request_line};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_socket_path(tag: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("gary-sock-async-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir.join("gary.sock")
}

#[test]
fn async_slow_request_does_not_stall_fast_request_or_stop() {
    let sock = temp_socket_path("nonblocking");
    let (slow_tx, slow_rx) = mpsc::channel::<ReplyHandle>();
    let mut cfg = ServerConfig::new(&sock);
    cfg.receive_timeout = Duration::from_secs(5);
    cfg.send_timeout = Duration::from_secs(5);
    let mut server = Server::start_exclusive_async(cfg, move |line, reply| {
        if line == "slow" {
            drop(slow_tx.send(reply));
        } else {
            assert!(reply.send(format!("fast:{line}")));
        }
    })
    .expect("start async server");

    let stream = UnixStream::connect(&sock).expect("connect slow client");
    assert!(
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .is_ok()
    );
    let mut slow_writer = stream.try_clone().expect("clone");
    let mut slow_reader = BufReader::new(stream);
    slow_writer.write_all(b"slow\n").expect("write slow");
    let pending_reply = slow_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("slow request dispatched");

    #[expect(
        clippy::disallowed_methods,
        reason = "integration test measures fast-path latency"
    )]
    let fast_start = Instant::now();
    let reply = request_line(&sock, "fast", 1024, Duration::from_millis(500))
        .expect("fast request while slow pending");
    assert_eq!(reply, "fast:fast");
    assert!(fast_start.elapsed() < Duration::from_millis(500));

    assert!(pending_reply.send("slow-done"));
    let mut line = String::new();
    slow_reader.read_line(&mut line).expect("read slow reply");
    assert_eq!(line, "slow-done\n");

    let mut pending_writer = UnixStream::connect(&sock).expect("connect pending");
    pending_writer
        .write_all(b"slow\n")
        .expect("write second slow");
    let still_pending = slow_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("second slow dispatched");
    #[expect(
        clippy::disallowed_methods,
        reason = "integration test measures stop latency with in-flight reply"
    )]
    let stop_start = Instant::now();
    server.stop();
    assert!(
        stop_start.elapsed() < Duration::from_millis(200),
        "stop waited for pending reply: {:?}",
        stop_start.elapsed()
    );
    drop(still_pending);
    drop(fs::remove_dir_all(sock.parent().expect("parent")));
}

#[test]
fn async_pipelined_requests_receive_ordered_replies() {
    let sock = temp_socket_path("pipe");
    let mut server = Server::start_exclusive_async(ServerConfig::new(&sock), |line, reply| {
        assert!(reply.send(format!("async:{line}")));
    })
    .expect("start async server");

    let stream = UnixStream::connect(&sock).expect("connect");
    assert!(
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .is_ok()
    );
    let mut writer = stream.try_clone().expect("clone");
    writer.write_all(b"a\nb\n").expect("write pipelined");

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).expect("reply a");
    assert_eq!(line, "async:a\n");
    line.clear();
    reader.read_line(&mut line).expect("reply b");
    assert_eq!(line, "async:b\n");

    server.stop();
    drop(fs::remove_dir_all(sock.parent().expect("parent")));
}
