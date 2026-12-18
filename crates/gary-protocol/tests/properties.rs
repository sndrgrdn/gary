#![forbid(unsafe_code)]

use std::time::Duration;

use gary_protocol::{
    LineBuffer, LineError, MAX_MESSAGE_BYTES, ProcessExit, ProtocolError, Request, Response,
    generators, parse_replay_jsonl,
};
use gary_types::SurfaceAddress;
use hegel::{TestCase, generators as gs};

#[hegel::test]
fn request_ndjson_roundtrips_all_25_variants(tc: TestCase) {
    let req = tc.draw(generators::requests());
    let line = req.encode_line().expect("encode");
    assert!(!line.contains('\n') && !line.contains('\r'));
    let decoded = Request::decode_line(&line).expect("decode");
    assert_eq!(decoded, req);
}

#[hegel::test]
fn response_ndjson_roundtrips(tc: TestCase) {
    let resp = tc.draw(generators::responses());
    let line = resp.encode_line().expect("encode");
    assert!(!line.contains('\n') && !line.contains('\r'));
    let decoded = Response::decode_line(&line).expect("decode");
    assert_eq!(decoded, resp);
}

#[hegel::test]
fn line_buffer_arbitrary_chunking_equals_single_shot_even_with_oversize_and_crlf(tc: TestCase) {
    let limit = tc.draw(gs::integers::<usize>().min_value(0).max_value(16));
    let len = tc.draw(gs::integers::<usize>().min_value(0).max_value(64));
    let alphabet: &[u8] = b"ab12{}\r\n\xff";
    let mut wire = Vec::with_capacity(len);
    for _ in 0..len {
        wire.push(tc.draw(gs::sampled_from(alphabet)));
    }

    // Single-shot reference.
    let mut single = LineBuffer::new(limit);
    let mut expected = single.push(&wire);
    single.check_invariants().expect("single invariants");
    if let Some(tail) = single.finish() {
        expected.push(tail);
    }

    // Arbitrary random chunking.
    let mut chunked = LineBuffer::new(limit);
    let mut got = Vec::new();
    let mut pos = 0usize;
    while pos < wire.len() {
        let step = tc.draw(gs::integers::<usize>().min_value(1).max_value(7));
        let end = (pos + step).min(wire.len());
        got.extend(chunked.push(&wire[pos..end]));
        chunked.check_invariants().expect("chunked invariants");
        pos = end;
    }
    if let Some(tail) = chunked.finish() {
        got.push(tail);
    }
    assert_eq!(got, expected);
}

#[hegel::test]
fn topic_replay_jsonl_sorts_by_timestamp(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(10));
    let mut lines = Vec::new();
    for _ in 0..n {
        let rec = tc.draw(generators::topic_records());
        lines.push(serde_json::to_string(&rec).expect("json"));
    }
    let parsed = parse_replay_jsonl(&lines.join("\n")).expect("parse");
    assert_eq!(parsed.len(), n);
    for pair in parsed.windows(2) {
        assert!(pair[0].at_ms <= pair[1].at_ms);
    }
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
    let mut lb = gary_protocol::LineBuffer::new(16);
    assert!(lb.push(b"\r").is_empty());
    assert!(lb.check_invariants().is_ok());
    assert_eq!(lb.finish(), Some(Ok("\r".to_owned())));

    let mut lb2 = gary_protocol::LineBuffer::new(16);
    assert_eq!(lb2.push(b"abc\r\n"), vec![Ok("abc".to_owned())]);
    assert_eq!(lb2.finish(), None);
}
