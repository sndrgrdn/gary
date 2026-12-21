#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use gary_protocol::{LineBuffer, Request, Response};
use gary_types::{Permission, PluginId, SurfaceAddress, SurfaceName};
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
        gens::u8_range(0..=21),
        surface_addr_gen(),
        gens::constant_from(Permission::ALL),
        gens::u32_range(1..=60),
        gens::i16_range(i16::MIN..=i16::MAX),
        gens::i16_range(i16::MIN..=i16::MAX),
    ))
    .map(|(tag, target, permission, secs, dx, dy)| match tag {
        0 => Request::Ping,
        1 => Request::Quit,
        2 => Request::Summon { target },
        3 => Request::Hide { target },
        4 => Request::Toggle { target },
        5 => Request::ReloadConfig,
        6 => Request::ApplyTheme {
            theme_json: r#"{"colors":{}}"#.to_owned(),
        },
        7 => Request::ListPlugins,
        8 => Request::Doctor,
        9 => Request::Stats,
        10 => Request::Permissions,
        11 => Request::RequestPermission { permission },
        12 => Request::Frames { seconds: secs },
        13 => Request::Trace {
            cursor: u64::from(secs),
        },
        14 => Request::Ping,
        15 => Request::Action {
            target,
            name: "open".to_owned(),
        },
        16 => Request::Key {
            target,
            key: "escape".to_owned(),
        },
        17 => Request::Scroll {
            target,
            dx: f64::from(dx),
            dy: f64::from(dy),
        },
        18 => Request::Hover {
            target,
            key: "item-0".to_owned(),
        },
        19 => Request::Click {
            target,
            key: "btn-ok".to_owned(),
        },
        20 => Request::Tree { target },
        _ => Request::Capture {
            target,
            output_path: "/tmp/capture.png".to_owned(),
        },
    })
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

#[tear_pbt::test]
fn request_ndjson_roundtrips_all_variants() {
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
