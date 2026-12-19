#![forbid(unsafe_code)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gary_socket::{Server, ServerConfig};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_socket_path(tag: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("gary-sock-cap-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir.join("gary.sock")
}

#[expect(
    clippy::expect_used,
    reason = "integration test helper asserts socket roundtrip succeeds"
)]
fn send_and_read(stream: &UnixStream, payload: &str) -> String {
    let mut writer = stream.try_clone().expect("clone");
    writer
        .write_all(format!("{payload}\n").as_bytes())
        .expect("write request");
    let mut reader = BufReader::new(stream.try_clone().expect("clone2"));
    let mut line = String::new();
    reader.read_line(&mut line).expect("read reply");
    line
}

#[test]
fn full_capacity_pauses_accepts_without_spinning_and_resumes_when_slot_frees() {
    let sock = temp_socket_path("full");
    let mut server =
        Server::start_exclusive(ServerConfig::new(&sock), |line: &str| format!("ok:{line}"))
            .expect("start server");

    let mut clients = Vec::with_capacity(64);
    for i in 0..64 {
        let stream = UnixStream::connect(&sock).expect("connect");
        assert!(
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .is_ok()
        );
        assert_eq!(
            send_and_read(&stream, &format!("c{i}")),
            format!("ok:c{i}\n")
        );
        clients.push(stream);
    }

    let extra = UnixStream::connect(&sock).expect("connect 65th");
    assert!(
        extra
            .set_read_timeout(Some(Duration::from_millis(120)))
            .is_ok()
    );
    let mut extra_writer = extra.try_clone().expect("clone extra");
    extra_writer.write_all(b"extra\n").expect("write extra");
    let mut extra_reader = BufReader::new(extra);
    let mut line = String::new();
    assert!(
        extra_reader.read_line(&mut line).is_err(),
        "65th client must wait while capacity is full"
    );

    drop(clients.remove(0));
    extra_reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    line.clear();
    extra_reader.read_line(&mut line).expect("extra accepted");
    assert_eq!(line, "ok:extra\n");

    server.stop();
    drop(fs::remove_dir_all(sock.parent().expect("parent")));
}
