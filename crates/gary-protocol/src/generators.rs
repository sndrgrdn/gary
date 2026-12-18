//! Hegel generators covering all 25 IPC `Request` variants, `Response`, and `TopicRecord`.

use gary_types::generators as tg;
use hegel::{TestCase, generators as gs};

use crate::{Request, Response, TopicRecord};

#[hegel::composite]
pub fn requests(tc: &TestCase) -> Request {
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(24)) {
        0 => Request::Ping,
        1 => Request::Quit,
        2 => Request::Summon {
            target: tc.draw(tg::surface_addresses()),
        },
        3 => Request::Hide {
            target: tc.draw(tg::surface_addresses()),
        },
        4 => Request::Toggle {
            target: tc.draw(tg::surface_addresses()),
        },
        5 => Request::ReloadPlugins {
            plugin: if tc.draw(gs::booleans()) {
                Some(tc.draw(tg::plugin_ids()))
            } else {
                None
            },
        },
        6 => Request::RescanPlugins,
        7 => Request::ReloadConfig,
        8 => Request::ApplyTheme {
            theme_json: r#"{"colors":{}}"#.to_owned(),
        },
        9 => Request::ListPlugins,
        10 => Request::Doctor,
        11 => Request::Stats,
        12 => Request::Permissions,
        13 => Request::RequestPermission {
            permission: tc.draw(tg::permissions()),
        },
        14 => Request::Call {
            plugin: tc.draw(tg::plugin_ids()),
            method: tc
                .draw(gs::sampled_from(&["ping", "run", "refresh"][..]))
                .to_owned(),
            args: vec![tc.draw(gs::sampled_from(&["a", "b", "123"][..])).to_owned()],
        },
        15 => Request::Frames {
            seconds: tc.draw(gs::integers::<u32>().min_value(1).max_value(60)),
        },
        16 => Request::Trace {
            cursor: tc.draw(gs::integers::<u64>().max_value(10_000)),
        },
        17 => Request::Replay {
            jsonl: String::new(),
            plugin: if tc.draw(gs::booleans()) {
                Some(tc.draw(tg::plugin_ids()))
            } else {
                None
            },
            span_ms: tc.draw(gs::integers::<u64>().max_value(30_000)),
        },
        18 => Request::Action {
            target: tc.draw(tg::surface_addresses()),
            name: tc
                .draw(gs::sampled_from(&["open", "close", "select"][..]))
                .to_owned(),
        },
        19 => Request::Key {
            target: tc.draw(tg::surface_addresses()),
            key: tc
                .draw(gs::sampled_from(&["escape", "return", "tab"][..]))
                .to_owned(),
        },
        20 => Request::Scroll {
            target: tc.draw(tg::surface_addresses()),
            dx: f64::from(tc.draw(gs::integers::<i16>())),
            dy: f64::from(tc.draw(gs::integers::<i16>())),
        },
        21 => Request::Hover {
            target: tc.draw(tg::surface_addresses()),
            key: tc
                .draw(gs::sampled_from(&["item-0", "btn-ok"][..]))
                .to_owned(),
        },
        22 => Request::Click {
            target: tc.draw(tg::surface_addresses()),
            key: tc
                .draw(gs::sampled_from(&["item-0", "btn-ok"][..]))
                .to_owned(),
        },
        23 => Request::Tree {
            target: tc.draw(tg::surface_addresses()),
        },
        _ => Request::Capture {
            target: tc.draw(tg::surface_addresses()),
            output_path: "/tmp/capture.png".to_owned(),
        },
    }
}

#[hegel::composite]
pub fn responses(tc: &TestCase) -> Response {
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => Response::ok_text(tc.draw(gs::sampled_from(&["pong", "ok", "quitting"][..]))),
        1 => Response::ok_json(serde_json::json!({
            "count": tc.draw(gs::integers::<i64>().min_value(-50).max_value(50)),
            "ok": tc.draw(gs::booleans()),
        })),
        _ => Response::err(tc.draw(gs::sampled_from(&["not found", "timed out", "failed"][..]))),
    }
}

#[hegel::composite]
pub fn topic_records(tc: &TestCase) -> TopicRecord {
    TopicRecord {
        at_ms: tc.draw(gs::integers::<u64>().max_value(60_000)),
        topic: tc.draw(tg::topics()),
        value: serde_json::json!({ "n": tc.draw(gs::integers::<i64>().min_value(-100).max_value(100)) }),
    }
}
