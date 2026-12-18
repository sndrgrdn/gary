#![forbid(unsafe_code)]

//! NDJSON IPC protocol, bounded line framing, topic replay records, and process exit codes.

pub mod exit;
#[cfg(feature = "hegel")]
pub mod generators;
pub mod ipc;
pub mod line_buffer;
pub mod replay;

pub use exit::ProcessExit;
pub use ipc::{MAX_MESSAGE_BYTES, ProtocolError, Request, Response};
pub use line_buffer::{LineBuffer, LineError};
pub use replay::{ReplayError, TopicRecord, parse_replay_jsonl};
