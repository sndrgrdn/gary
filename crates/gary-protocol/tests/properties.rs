#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::time::Duration;

use gary_protocol::{
    LineBuffer, LineError, MAX_MESSAGE_BYTES, ProcessExit, ProtocolError, Request, Response,
    TopicRecord, parse_replay_jsonl,
};
use gary_types::{
    CapabilityName, Permission, PluginId, SurfaceAddress, SurfaceName, Topic, TopicCapability,
};
use tear_pbt::prelude::*;

fn plugin_id_gen() -> Gen<PluginId> {
    gens::constant_from(["user.alpha", "user.panel", "gary.clock", "org1.widget"])
        .map(|s| PluginId::parse(s).expect("valid"))
}

fn surface_addr_gen() -> Gen<SurfaceAddress> {
    gens::tuple((
        plugin_id_gen(),
        gens::constant_from(["main", "panel", "picker"]),
    ))
    .map(|(p, s)| SurfaceAddress::new(p, SurfaceName::parse(s).expect("valid")))
}

fn request_gen() -> Gen<Request> {
    gens::tuple((
        gens::u8_range(0..=24),
        surface_addr_gen(),
        plugin_id_gen(),
        gens::option(plugin_id_gen()),
        gens::constant_from(Permission::ALL),
        gens::u32_range(1..=60),
        gens::i16_range(i16::MIN..=i16::MAX),
        gens::i16_range(i16::MIN..=i16::MAX),
    ))
    .map(
        |(tag, target, plugin, opt_plugin, permission, secs, dx, dy)| match tag {
            0 => Request::Ping,
            1 => Request::Quit,
            2 => Request::Summon { target },
            3 => Request::Hide { target },
            4 => Request::Toggle { target },
            5 => Request::ReloadPlugins { plugin: opt_plugin },
            6 => Request::RescanPlugins,
            7 => Request::ReloadConfig,
            8 => Request::ApplyTheme {
                theme_json: r#"{"colors":{}}"#.to_owned(),
            },
            9 => Request::ListPlugins,
            10 => Request::Doctor,
            11 => Request::Stats,
            12 => Request::Permissions,
            13 => Request::RequestPermission { permission },
            14 => Request::Call {
                plugin,
                method: "ping".to_owned(),
                args: vec!["a".to_owned(), "123".to_owned()],
            },
            15 => Request::Frames { seconds: secs },
            16 => Request::Trace {
                cursor: u64::from(secs),
            },
            17 => Request::Replay {
                jsonl: String::new(),
                plugin: opt_plugin,
                span_ms: u64::from(secs) * 100,
            },
            18 => Request::Action {
                target,
                name: "open".to_owned(),
            },
            19 => Request::Key {
                target,
                key: "escape".to_owned(),
            },
            20 => Request::Scroll {
                target,
                dx: f64::from(dx),
                dy: f64::from(dy),
            },
            21 => Request::Hover {
                target,
                key: "item-0".to_owned(),
            },
            22 => Request::Click {
                target,
                key: "btn-ok".to_owned(),
            },
            23 => Request::Tree { target },
            _ => Request::Capture {
                target,
                output_path: "/tmp/capture.png".to_owned(),
            },
        },
    )
}

fn response_gen() -> Gen<Response> {
    gens::tuple((
        gens::u8_range(0..=2),
        gens::constant_from(["pong", "ok", "quitting"]),
        gens::i64_range(-50..=50),
        gens::bool(),
    ))
    .map(|(tag, text, count, ok)| match tag {
        0 => Response::ok_text(text),
        1 => Response::ok_json(serde_json::json!({ "count": count, "ok": ok })),
        _ => Response::err(text),
    })
}

fn topic_record_gen() -> Gen<TopicRecord> {
    let caps = [
        CapabilityName::Clock,
        CapabilityName::Battery,
        CapabilityName::Apps,
        CapabilityName::WiFi,
    ];
    gens::tuple((
        gens::u64_range(0..=60_000),
        gens::constant_from(caps),
        gens::i64_range(-100..=100),
    ))
    .map(|(at_ms, cap, n)| TopicRecord {
        at_ms,
        topic: Topic::Capability(TopicCapability::new(cap).expect("topic cap")),
        value: serde_json::json!({ "n": n }),
    })
}

#[tear_pbt::test]
fn request_ndjson_roundtrips_all_25_variants() {
    property(request_gen(), |_cx, req| {
        let line = req.encode_line().expect("encode");
        prop_assert!(!line.contains('\n') && !line.contains('\r'));
        let decoded = Request::decode_line(&line).expect("decode");
        prop_assert_eq!(decoded, req);
    })
    .check();
}

#[tear_pbt::test]
fn response_ndjson_roundtrips() {
    property(response_gen(), |_cx, resp| {
        let line = resp.encode_line().expect("encode");
        prop_assert!(!line.contains('\n') && !line.contains('\r'));
        let decoded = Response::decode_line(&line).expect("decode");
        prop_assert_eq!(decoded, resp);
    })
    .check();
}

#[tear_pbt::test]
fn line_buffer_arbitrary_chunking_equals_single_shot_even_with_oversize_and_crlf() {
    let byte_gen = gens::constant_from([b'a', b'b', b'1', b'2', b'{', b'}', b'\r', b'\n', 0xffu8]);
    property(
        gens::tuple((
            gens::usize_range(0..=16),
            gens::vec(byte_gen, 0..=64),
            gens::vec(gens::usize_range(1..=7), 1..=64),
        )),
        |_cx, (limit, wire, chunk_sizes)| {
            let mut single = LineBuffer::new(limit);
            let mut expected = single.push(&wire);
            prop_assert!(single.check_invariants().is_ok());
            if let Some(tail) = single.finish() {
                expected.push(tail);
            }

            let mut chunked = LineBuffer::new(limit);
            let mut got = Vec::new();
            let mut pos = 0usize;
            let mut ci = 0usize;
            while pos < wire.len() {
                let step = chunk_sizes[ci % chunk_sizes.len()];
                ci += 1;
                let end = (pos + step).min(wire.len());
                got.extend(chunked.push(&wire[pos..end]));
                prop_assert!(chunked.check_invariants().is_ok());
                pos = end;
            }
            if let Some(tail) = chunked.finish() {
                got.push(tail);
            }
            prop_assert_eq!(got, expected);
        },
    )
    .check();
}

#[tear_pbt::test]
fn topic_replay_jsonl_sorts_by_timestamp() {
    property(gens::vec(topic_record_gen(), 0..=10), |_cx, recs| {
        let lines: Vec<String> = recs
            .iter()
            .map(|r| serde_json::to_string(r).expect("json"))
            .collect();
        let parsed = parse_replay_jsonl(&lines.join("\n")).expect("parse");
        prop_assert_eq!(parsed.len(), recs.len());
        for pair in parsed.windows(2) {
            prop_assert!(pair[0].at_ms <= pair[1].at_ms);
        }
    })
    .check();
}

#[test]
fn hostile_framing_scroll_nan_newlines_and_crlf_limit() {
    let mut lb = LineBuffer::new(3);
    assert_eq!(lb.push(b"abc\r\n"), vec![Ok("abc".to_owned())]);
    assert_eq!(lb.push(b"abcd"), Vec::<Result<String, LineError>>::new());
    assert_eq!(
        lb.push(b"ef\n"),
        vec![Err(LineError::TooLarge { limit: 3 })]
    );
    assert_eq!(
        lb.push(b"ok\ntoolong\nhi\n"),
        vec![
            Ok("ok".to_owned()),
            Err(LineError::TooLarge { limit: 3 }),
            Ok("hi".to_owned()),
        ]
    );

    let mut lb0 = LineBuffer::new(0);
    assert_eq!(lb0.push(b"\r\n"), vec![Ok(String::new())]);

    let target = SurfaceAddress::parse("user.panel").expect("addr");
    assert_eq!(
        Request::Scroll {
            target: target.clone(),
            dx: f64::NAN,
            dy: 0.0,
        }
        .encode_line(),
        Err(ProtocolError::NonFiniteNumber)
    );
    assert_eq!(
        Request::Scroll {
            target,
            dx: f64::INFINITY,
            dy: 1.0,
        }
        .encode_line(),
        Err(ProtocolError::NonFiniteNumber)
    );
    assert_eq!(
        Request::decode_line("{\"op\":\"ping\"}\n"),
        Err(ProtocolError::EmbeddedNewline)
    );
    assert_eq!(
        Response::decode_line("{\"status\":\"ok\"}\r"),
        Err(ProtocolError::EmbeddedNewline)
    );
    assert_eq!(
        Request::Frames { seconds: 10 }.timeout(),
        Duration::from_secs(15)
    );
    assert_eq!(
        ProcessExit::from_code(75),
        Some(ProcessExit::AlreadyRunning)
    );
    assert_eq!(ProcessExit::from_code(76), Some(ProcessExit::Restart));
    const { assert!(MAX_MESSAGE_BYTES == 1 << 20) };
}

#[test]
fn line_buffer_finish_preserves_lone_cr_without_newline() {
    let mut lb = LineBuffer::new(16);
    assert!(lb.push(b"\r").is_empty());
    assert!(lb.check_invariants().is_ok());
    assert_eq!(lb.finish(), Some(Ok("\r".to_owned())));

    let mut lb2 = LineBuffer::new(16);
    assert_eq!(lb2.push(b"abc\r\n"), vec![Ok("abc".to_owned())]);
    assert_eq!(lb2.finish(), None);
}
