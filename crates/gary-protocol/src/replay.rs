//! JSONL topic recording and replay records for deterministic `StateHub` replay.

use std::error::Error;
use std::fmt;

use gary_types::Topic;
use serde::{Deserialize, Serialize};

/// Error parsing a JSONL topic replay stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayError {
    Line { line: usize, message: String },
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Line { line, message } => write!(f, "replay line {line}: {message}"),
        }
    }
}

impl Error for ReplayError {}

/// One recorded topic publication at a relative offset in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TopicRecord {
    pub at_ms: u64,
    pub topic: Topic,
    pub value: serde_json::Value,
}

/// Parses a JSONL stream of [`TopicRecord`]s, ignoring blank lines, and sorts stably by `at_ms`.
pub fn parse_replay_jsonl(raw: &str) -> Result<Vec<TopicRecord>, ReplayError> {
    let mut records = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rec: TopicRecord = serde_json::from_str(trimmed).map_err(|e| ReplayError::Line {
            line: idx + 1,
            message: e.to_string(),
        })?;
        records.push(rec);
    }
    records.sort_by_key(|r| r.at_ms);
    Ok(records)
}
