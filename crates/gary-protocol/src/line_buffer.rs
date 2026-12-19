//! Bounded UTF-8 newline-delimited frame accumulator (`LineBuffer`).

use std::error::Error;
use std::fmt;

use gary_types::{InvariantViolation, ensure};

/// Error produced by [`LineBuffer`] when a frame exceeds the byte limit or is invalid UTF-8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineError {
    TooLarge { limit: usize },
    InvalidUtf8,
}

impl fmt::Display for LineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { limit } => write!(f, "message exceeded {limit}-byte limit"),
            Self::InvalidUtf8 => f.write_str("message is not valid UTF-8"),
        }
    }
}

impl Error for LineError {}

/// Incremental newline-delimited UTF-8 buffer with a hard per-line byte ceiling.
///
/// Guarantees exact chunk-splitting equivalence: splitting any byte stream into arbitrary chunks
/// produces the exact same sequence of `Ok(line)` and `Err(LineError)` outcomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineBuffer {
    limit: usize,
    buf: Vec<u8>,
    discarding: bool,
}

impl LineBuffer {
    /// Creates a buffer rejecting any line whose payload (excluding optional `\r` and `\n`)
    /// exceeds `limit` bytes.
    #[must_use]
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            buf: Vec::new(),
            discarding: false,
        }
    }

    /// Feeds raw bytes and returns one outcome per completed `\n`-terminated frame in stream order.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Result<String, LineError>> {
        let mut out = Vec::new();
        self.push_into(chunk, &mut out);
        out
    }

    /// Appends one outcome per completed frame in `chunk` to `out` without allocating an output vector.
    pub fn push_into(&mut self, chunk: &[u8], out: &mut Vec<Result<String, LineError>>) {
        self.push_each(chunk, |item| out.push(item));
    }

    /// Emits one outcome per completed frame in `chunk` to `emit` in stream order.
    pub fn push_each(&mut self, mut chunk: &[u8], mut emit: impl FnMut(Result<String, LineError>)) {
        while !chunk.is_empty() {
            if self.discarding {
                if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
                    self.discarding = false;
                    emit(Err(LineError::TooLarge { limit: self.limit }));
                    chunk = &chunk[pos + 1..];
                } else {
                    break;
                }
                continue;
            }

            if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
                let piece = &chunk[..pos];
                chunk = &chunk[pos + 1..];
                // Allow one extra byte before `\n` only if it is a trailing `\r` to be stripped.
                let ends_with_cr =
                    piece.last().copied().or_else(|| self.buf.last().copied()) == Some(b'\r');
                let raw_total = self.buf.len().saturating_add(piece.len());
                let payload_len = if ends_with_cr {
                    raw_total.saturating_sub(1)
                } else {
                    raw_total
                };
                if payload_len > self.limit {
                    self.buf.clear();
                    emit(Err(LineError::TooLarge { limit: self.limit }));
                    continue;
                }
                self.buf.extend_from_slice(piece);
                if self.buf.last() == Some(&b'\r') {
                    self.buf.pop();
                }
                let raw = std::mem::take(&mut self.buf);
                match String::from_utf8(raw) {
                    Ok(line) => emit(Ok(line)),
                    Err(_) => emit(Err(LineError::InvalidUtf8)),
                }
            } else {
                // Keep at most `limit + 1` bytes so a trailing `\r` right before `\n` in the next
                // chunk can still fit; anything exceeding `limit + 1` (or `limit + 1` where the
                // last byte is not `\r`) is guaranteed oversized.
                let new_len = self.buf.len().saturating_add(chunk.len());
                let max_pending = self.limit.saturating_add(1);
                if new_len > max_pending
                    || (new_len == max_pending && chunk.last().copied() != Some(b'\r'))
                {
                    self.buf.clear();
                    self.discarding = true;
                } else {
                    self.buf.extend_from_slice(chunk);
                }
                break;
            }
        }
    }

    /// Flushes any remaining unterminated bytes at EOF.
    pub fn finish(&mut self) -> Option<Result<String, LineError>> {
        if self.discarding {
            self.discarding = false;
            self.buf.clear();
            return Some(Err(LineError::TooLarge { limit: self.limit }));
        }
        if self.buf.is_empty() {
            return None;
        }
        if self.buf.len() > self.limit {
            self.buf.clear();
            return Some(Err(LineError::TooLarge { limit: self.limit }));
        }
        let raw = std::mem::take(&mut self.buf);
        Some(String::from_utf8(raw).map_err(|_| LineError::InvalidUtf8))
    }

    /// Verifies buffered bytes never exceed `limit + 1` (the `+1` only for a pending trailing `\r`).
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if self.discarding {
            ensure(self.buf.is_empty(), "LineBuffer", || {
                "buffer non-empty while discarding oversized line".into()
            })?;
        } else {
            let max_ok = if self.buf.last() == Some(&b'\r') {
                self.limit.saturating_add(1)
            } else {
                self.limit
            };
            ensure(self.buf.len() <= max_ok, "LineBuffer", || {
                format!("buffered {} bytes > max {max_ok}", self.buf.len())
            })?;
        }
        Ok(())
    }
}
