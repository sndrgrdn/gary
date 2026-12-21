#![forbid(unsafe_code)]

//! NDJSON IPC protocol, bounded line framing, and process exit codes.

pub mod exit;
pub mod ipc;
pub mod line_buffer;

pub use exit::ProcessExit;
pub use ipc::{MAX_MESSAGE_BYTES, ProtocolError, Request, Response};
pub use line_buffer::{LineBuffer, LineError};
