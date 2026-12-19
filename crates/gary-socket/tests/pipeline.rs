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
    let dir =
        std::env::temp_dir().join(format!("gary-sock-pipe-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir.join("gary.sock")
}

#[test]
fn pipelined_multi_request_connection_receives_ordered_replies() {
    let sock = temp_socket_path("sync");
    let mut server = Server::start_exclusive(ServerConfig::new(&sock), |line: &str| {
        format!("echo:{line}")
    })
    .expect("start server");

    let stream = UnixStream::connect(&sock).expect("connect");
    assert!(
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .is_ok()
    );
    let mut writer = stream.try_clone().expect("clone");
    writer
        .write_all(b"first\nsecond\nthird\n")
        .expect("write pipelined lines");

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).expect("reply 1");
    assert_eq!(line, "echo:first\n");
    line.clear();
    reader.read_line(&mut line).expect("reply 2");
    assert_eq!(line, "echo:second\n");
    line.clear();
    reader.read_line(&mut line).expect("reply 3");
    assert_eq!(line, "echo:third\n");

    server.stop();
    drop(fs::remove_dir_all(sock.parent().expect("parent")));
}
