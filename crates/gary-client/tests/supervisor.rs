#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::panic, clippy::disallowed_methods)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gary_client::{
    ClientError, ClientSupervisor, ConnectionState, MAX_HOTKEY_RETRIES, SupervisorConfig,
    SupervisorEvent,
};
use gary_types::{DisplayId, Hotkey};
use garyd_core::{BusMessage, BusRequest, BusTopic, ClientId, DisplayInsets, HotkeyBinding};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "gary-client-sup-{}-{label}-{seq}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

struct MockConn {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl MockConn {
    fn from_stream(stream: UnixStream) -> Self {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set read timeout");
        let writer = stream.try_clone().expect("clone stream");
        Self {
            reader: BufReader::new(stream),
            writer,
        }
    }

    fn read_request(&mut self) -> Option<BusRequest> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => serde_json::from_str(&line).ok(),
        }
    }

    fn send_message(&mut self, msg: &BusMessage) {
        let mut buf = serde_json::to_vec(msg).expect("serialize message");
        buf.push(b'\n');
        self.writer.write_all(&buf).expect("write message");
        self.writer.flush().expect("flush message");
    }

    fn complete_handshake(&mut self, id: u64) -> String {
        match self.read_request() {
            Some(BusRequest::Hello { name }) => {
                self.send_message(&BusMessage::Welcome {
                    client: ClientId(id),
                });
                name
            }
            other => panic!("expected Hello, got {other:?}"),
        }
    }
}

fn bind_listener(path: &Path) -> UnixListener {
    drop(fs::remove_file(path));
    UnixListener::bind(path).expect("bind mock unix socket")
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return;
        }
        thread::sleep(Duration::from_millis(15));
    }
    panic!("condition not met within {timeout:?}");
}

#[test]
fn supervisor_starts_before_server_then_connects_registers_and_stops_cleanly() {
    let dir = temp_dir("startup-race");
    let sock = dir.join("garyd.sock");

    let hk = Hotkey::parse("cmd+space").expect("parse hotkey");
    let binding = HotkeyBinding::new("toggle", hk);
    let config = SupervisorConfig::new(sock.clone(), "gary-launcher")
        .with_subscriptions(vec![BusTopic::Theme, BusTopic::Actions])
        .with_hotkeys(vec![binding.clone()]);

    let (ev_tx, ev_rx) = mpsc::channel();
    let mut supervisor = ClientSupervisor::start(config, move |ev| {
        drop(ev_tx.send(ev));
    });
    let sender = supervisor.sender();

    // Disconnected writes fail cleanly.
    assert!(!supervisor.is_connected());
    assert!(matches!(
        sender.send(&BusRequest::Ping),
        Err(ClientError::Closed)
    ));
    assert!(supervisor.check_invariants().is_ok());

    // Bind server after supervisor has already failed its initial attempt.
    thread::sleep(Duration::from_millis(150));
    let listener = bind_listener(&sock);
    let (stream, _) = listener.accept().expect("accept client");
    let mut conn = MockConn::from_stream(stream);
    assert_eq!(conn.complete_handshake(1), "gary-launcher");

    assert_eq!(
        conn.read_request(),
        Some(BusRequest::SetSubscriptions {
            topics: vec![BusTopic::Theme, BusTopic::Actions],
        })
    );
    assert_eq!(
        conn.read_request(),
        Some(BusRequest::SetHotkeys {
            bindings: vec![binding],
        })
    );
    assert_eq!(conn.read_request(), Some(BusRequest::Ping));
    conn.send_message(&BusMessage::Pong);

    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("connected event"),
        SupervisorEvent::Connected {
            client_id: ClientId(1),
        }
    );
    assert!(supervisor.is_connected());
    assert!(matches!(
        supervisor.state(),
        ConnectionState::Connected {
            client_id: ClientId(1),
            ..
        }
    ));

    // Active sender routes writes cleanly.
    let mut insets = BTreeMap::new();
    insets.insert(
        DisplayId::parse("cg-1").expect("display id"),
        DisplayInsets {
            top: 32.0,
            bottom: 0.0,
            left: 0.0,
            right: 0.0,
        },
    );
    sender.update_insets(insets.clone()).expect("send insets");
    assert_eq!(
        conn.read_request(),
        Some(BusRequest::UpdateInsets { insets })
    );

    // Server push arrives as SupervisorEvent::Message.
    let action = BusMessage::Action {
        action: "gary-launcher:toggle".to_owned(),
    };
    conn.send_message(&action);
    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("action msg"),
        SupervisorEvent::Message(action)
    );

    let stop_start = Instant::now();
    supervisor.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(1));
    assert_eq!(supervisor.state(), ConnectionState::Stopped);
    assert!(!supervisor.is_connected());
    assert!(supervisor.check_invariants().is_ok());

    drop(conn);
    drop(listener);
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn supervisor_reconnects_after_server_restart_and_resubscribes_and_reclaims_hotkeys() {
    let dir = temp_dir("restart");
    let sock = dir.join("garyd.sock");

    let hk = Hotkey::parse("cmd+space").expect("parse hotkey");
    let binding = HotkeyBinding::new("toggle", hk);
    let config = SupervisorConfig::new(sock.clone(), "gary-launcher")
        .with_subscriptions(vec![BusTopic::Actions])
        .with_hotkeys(vec![binding.clone()]);

    let (ev_tx, ev_rx) = mpsc::channel();
    let supervisor = ClientSupervisor::start(config, move |ev| {
        drop(ev_tx.send(ev));
    });

    // Generation 1 server.
    let listener1 = bind_listener(&sock);
    let (stream1, _) = listener1.accept().expect("accept gen1");
    let mut conn1 = MockConn::from_stream(stream1);
    assert_eq!(conn1.complete_handshake(10), "gary-launcher");
    assert_eq!(
        conn1.read_request(),
        Some(BusRequest::SetSubscriptions {
            topics: vec![BusTopic::Actions],
        })
    );
    assert_eq!(
        conn1.read_request(),
        Some(BusRequest::SetHotkeys {
            bindings: vec![binding.clone()],
        })
    );
    assert_eq!(conn1.read_request(), Some(BusRequest::Ping));
    conn1.send_message(&BusMessage::Pong);

    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("gen1 connected"),
        SupervisorEvent::Connected {
            client_id: ClientId(10),
        }
    );
    assert!(supervisor.is_connected());

    // Tear down generation 1 server to simulate garyd restart.
    drop(conn1);
    drop(listener1);

    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("disconnected"),
        SupervisorEvent::Disconnected
    );
    assert!(!supervisor.is_connected());

    // Generation 2 server binds on the same path.
    let listener2 = bind_listener(&sock);
    let (stream2, _) = listener2.accept().expect("accept gen2");
    let mut conn2 = MockConn::from_stream(stream2);
    assert_eq!(conn2.complete_handshake(20), "gary-launcher");
    assert_eq!(
        conn2.read_request(),
        Some(BusRequest::SetSubscriptions {
            topics: vec![BusTopic::Actions],
        })
    );
    assert_eq!(
        conn2.read_request(),
        Some(BusRequest::SetHotkeys {
            bindings: vec![binding],
        })
    );
    assert_eq!(conn2.read_request(), Some(BusRequest::Ping));
    conn2.send_message(&BusMessage::Pong);

    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("gen2 connected"),
        SupervisorEvent::Connected {
            client_id: ClientId(20),
        }
    );
    assert!(supervisor.is_connected());

    let drop_start = Instant::now();
    drop(supervisor);
    assert!(drop_start.elapsed() < Duration::from_secs(1));

    drop(conn2);
    drop(listener2);
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn supervisor_retries_hotkey_claim_on_transient_conflict_error() {
    let dir = temp_dir("hotkey-retry");
    let sock = dir.join("garyd.sock");
    let listener = bind_listener(&sock);

    let hk = Hotkey::parse("cmd+space").expect("parse hotkey");
    let binding = HotkeyBinding::new("toggle", hk);
    let expected_binding = binding.clone();

    let server_thread: JoinHandle<()> = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept client");
        let mut conn = MockConn::from_stream(stream);
        assert_eq!(conn.complete_handshake(1), "gary-launcher");

        // First claim fails with transient conflict error.
        assert_eq!(
            conn.read_request(),
            Some(BusRequest::SetHotkeys {
                bindings: vec![expected_binding.clone()],
            })
        );
        assert_eq!(conn.read_request(), Some(BusRequest::Ping));
        conn.send_message(&BusMessage::Error {
            message: "hotkey cmd+space already claimed by gary-launcher".to_owned(),
        });
        conn.send_message(&BusMessage::Pong);

        // Supervisor retries SetHotkeys after HOTKEY_RETRY_DELAY.
        assert_eq!(
            conn.read_request(),
            Some(BusRequest::SetHotkeys {
                bindings: vec![expected_binding],
            })
        );
        assert_eq!(conn.read_request(), Some(BusRequest::Ping));
        conn.send_message(&BusMessage::Pong);

        // Now deliver hotkey event to prove claim is active.
        conn.send_message(&BusMessage::Hotkey {
            id: "toggle".to_owned(),
            hotkey: hk,
        });
        // Keep connection open briefly until test finishes reading.
        let _ = conn.read_request();
    });

    let (ev_tx, ev_rx) = mpsc::channel();
    let config = SupervisorConfig::new(sock.clone(), "gary-launcher").with_hotkeys(vec![binding]);
    let supervisor = ClientSupervisor::connect_or_start(config, move |ev| {
        drop(ev_tx.send(ev));
    });

    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("connected"),
        SupervisorEvent::Connected {
            client_id: ClientId(1),
        }
    );
    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("hotkey delivered"),
        SupervisorEvent::Message(BusMessage::Hotkey {
            id: "toggle".to_owned(),
            hotkey: hk,
        })
    );

    drop(supervisor);
    server_thread.join().expect("server thread join");
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn supervisor_surfaces_error_after_exhausting_hotkey_retries() {
    let dir = temp_dir("hotkey-exhaust");
    let sock = dir.join("garyd.sock");
    let listener = bind_listener(&sock);

    let hk = Hotkey::parse("cmd+space").expect("parse hotkey");
    let binding = HotkeyBinding::new("toggle", hk);
    let stop_server = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop_server);

    let server_thread: JoinHandle<u32> = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept client");
        let mut conn = MockConn::from_stream(stream);
        let _ = conn.complete_handshake(1);
        let mut attempts = 0u32;
        while !stop_clone.load(Ordering::Relaxed) {
            match conn.read_request() {
                Some(BusRequest::SetHotkeys { .. }) => {
                    attempts += 1;
                    conn.send_message(&BusMessage::Error {
                        message: "hotkey cmd+space already claimed by built-in keys.toml"
                            .to_owned(),
                    });
                }
                Some(BusRequest::Ping) => {
                    conn.send_message(&BusMessage::Pong);
                    if attempts == MAX_HOTKEY_RETRIES + 1 {
                        conn.send_message(&BusMessage::Action {
                            action: "after-exhaust".to_owned(),
                        });
                    }
                }
                Some(_) => {}
                None => break,
            }
        }
        attempts
    });

    let (ev_tx, ev_rx) = mpsc::channel();
    let config = SupervisorConfig::new(sock.clone(), "gary-launcher").with_hotkeys(vec![binding]);
    let supervisor = ClientSupervisor::connect_or_start(config, move |ev| {
        drop(ev_tx.send(ev));
    });

    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("connected"),
        SupervisorEvent::Connected {
            client_id: ClientId(1),
        }
    );
    let final_msg = ev_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("final error");
    assert!(matches!(
        final_msg,
        SupervisorEvent::Message(BusMessage::Error { message })
            if message.contains("built-in keys.toml")
    ));
    let next_msg = ev_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("sentinel after exhausted fence pong");
    assert_eq!(
        next_msg,
        SupervisorEvent::Message(BusMessage::Action {
            action: "after-exhaust".to_owned(),
        })
    );

    stop_server.store(true, Ordering::Relaxed);
    drop(supervisor);
    let attempts = server_thread.join().expect("server thread join");
    assert_eq!(attempts, MAX_HOTKEY_RETRIES + 1);
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn supervisor_user_ping_during_hotkey_retry_does_not_break_fence() {
    let dir = temp_dir("hotkey-user-ping");
    let sock = dir.join("garyd.sock");
    let listener = bind_listener(&sock);

    let hk = Hotkey::parse("cmd+space").expect("parse hotkey");
    let binding = HotkeyBinding::new("toggle", hk);
    let expected_binding = binding.clone();

    let (attempt0_tx, attempt0_rx) = mpsc::channel();
    let (user_ping_tx, user_ping_rx) = mpsc::channel();

    let server_thread: JoinHandle<()> = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept client");
        let mut conn = MockConn::from_stream(stream);
        assert_eq!(conn.complete_handshake(1), "gary-launcher");

        // Attempt 0 fails with conflict.
        assert_eq!(
            conn.read_request(),
            Some(BusRequest::SetHotkeys {
                bindings: vec![expected_binding.clone()],
            })
        );
        assert_eq!(conn.read_request(), Some(BusRequest::Ping));
        conn.send_message(&BusMessage::Error {
            message: "hotkey cmd+space already claimed by old".to_owned(),
        });
        conn.send_message(&BusMessage::Pong);
        attempt0_tx.send(()).expect("notify attempt 0 pong sent");

        // Wait for caller's Ping while client is in RetryScheduled, then expect attempt 1 retry.
        user_ping_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("user ping sent");
        assert_eq!(conn.read_request(), Some(BusRequest::Ping));
        assert_eq!(
            conn.read_request(),
            Some(BusRequest::SetHotkeys {
                bindings: vec![expected_binding.clone()],
            })
        );
        assert_eq!(conn.read_request(), Some(BusRequest::Ping));

        // Send user Pong first, then attempt 1 conflict Error and fence Pong.
        conn.send_message(&BusMessage::Pong);
        conn.send_message(&BusMessage::Error {
            message: "hotkey cmd+space already claimed by old".to_owned(),
        });
        conn.send_message(&BusMessage::Pong);

        // Client must still retry attempt 2 rather than treating the user Pong as the fence.
        assert_eq!(
            conn.read_request(),
            Some(BusRequest::SetHotkeys {
                bindings: vec![expected_binding],
            })
        );
        assert_eq!(conn.read_request(), Some(BusRequest::Ping));
        conn.send_message(&BusMessage::Pong);
        conn.send_message(&BusMessage::Hotkey {
            id: "toggle".to_owned(),
            hotkey: hk,
        });
        let _ = conn.read_request();
    });

    let (ev_tx, ev_rx) = mpsc::channel();
    let config = SupervisorConfig::new(sock.clone(), "gary-launcher").with_hotkeys(vec![binding]);
    let supervisor = ClientSupervisor::connect_or_start(config, move |ev| {
        drop(ev_tx.send(ev));
    });
    let sender = supervisor.sender();

    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("connected"),
        SupervisorEvent::Connected {
            client_id: ClientId(1),
        }
    );
    attempt0_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("attempt 0 pong sent");
    sender.send(&BusRequest::Ping).expect("send user ping");
    user_ping_tx.send(()).expect("notify user ping sent");

    // User Pong must be forwarded while Hotkey arrives only after attempt 2 succeeds.
    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("user pong"),
        SupervisorEvent::Message(BusMessage::Pong)
    );
    assert_eq!(
        ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("hotkey delivered"),
        SupervisorEvent::Message(BusMessage::Hotkey {
            id: "toggle".to_owned(),
            hotkey: hk,
        })
    );

    drop(supervisor);
    server_thread.join().expect("server thread join");
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn supervisor_drop_during_backoff_exits_promptly() {
    let dir = temp_dir("drop-backoff");
    let missing_sock = dir.join("never-created.sock");

    let config = SupervisorConfig::new(missing_sock, "gary-bar");
    let supervisor = ClientSupervisor::connect_or_start(config, |_| {});
    wait_until(Duration::from_secs(1), || {
        matches!(supervisor.state(), ConnectionState::Reconnecting { .. })
    });

    let start = Instant::now();
    drop(supervisor);
    assert!(start.elapsed() < Duration::from_millis(500));
    drop(fs::remove_dir_all(&dir));
}
