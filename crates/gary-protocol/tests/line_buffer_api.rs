#![forbid(unsafe_code)]

use gary_protocol::{LineBuffer, LineError, MAX_MESSAGE_BYTES, ProtocolError, Request, Response};

#[test]
fn push_into_and_push_each_match_push_semantics() {
    let mut lb = LineBuffer::new(8);
    let mut out = Vec::with_capacity(4);
    lb.push_into(b"alpha\nbeta\ngamma", &mut out);
    assert_eq!(out, vec![Ok("alpha".to_owned()), Ok("beta".to_owned())]);
    out.clear();
    lb.push_into(b"\n", &mut out);
    assert_eq!(out, vec![Ok("gamma".to_owned())]);

    let mut lb2 = LineBuffer::new(4);
    let mut seen = Vec::new();
    lb2.push_each(b"ok\ntoolong\nx\n", |item| seen.push(item));
    assert_eq!(
        seen,
        vec![
            Ok("ok".to_owned()),
            Err(LineError::TooLarge { limit: 4 }),
            Ok("x".to_owned()),
        ]
    );

    let mut single = LineBuffer::new(8);
    let mut chunked = LineBuffer::new(8);
    let wire = b"one\r\ntwo\nthree";
    let mut expected = single.push(wire);
    if let Some(tail) = single.finish() {
        expected.push(tail);
    }
    let mut got = Vec::new();
    for chunk in wire.chunks(2) {
        chunked.push_into(chunk, &mut got);
    }
    if let Some(tail) = chunked.finish() {
        got.push(tail);
    }
    assert_eq!(got, expected);
}

#[test]
fn decode_line_rejects_oversized_input_before_scanning_newlines() {
    let oversized = "x".repeat(MAX_MESSAGE_BYTES + 1);
    assert_eq!(
        Request::decode_line(&oversized),
        Err(ProtocolError::TooLarge {
            limit: MAX_MESSAGE_BYTES
        })
    );
    assert_eq!(
        Response::decode_line(&oversized),
        Err(ProtocolError::TooLarge {
            limit: MAX_MESSAGE_BYTES
        })
    );
    let mut with_newline = oversized;
    with_newline.push('\n');
    assert_eq!(
        Request::decode_line(&with_newline),
        Err(ProtocolError::TooLarge {
            limit: MAX_MESSAGE_BYTES
        })
    );
    assert_eq!(
        Response::decode_line(&with_newline),
        Err(ProtocolError::TooLarge {
            limit: MAX_MESSAGE_BYTES
        })
    );
}
