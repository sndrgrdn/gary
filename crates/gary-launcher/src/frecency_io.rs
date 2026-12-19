//! Serde JSON codec and atomic file persistence for [`super::FrecencyStore`].

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::Path;

use gary_types::InvariantViolation;
use serde::{Deserialize, Serialize};

use crate::ranker::FrecencyRecord;

/// Error returned when loading, parsing, or atomically persisting a [`super::FrecencyStore`].
#[derive(Debug)]
pub enum FrecencyIoError {
    /// Filesystem I/O failure.
    Io(std::io::Error),
    /// Malformed or unexpected JSON structure.
    Json(serde_json::Error),
    /// Parsed data violated [`super::FrecencyStore::check_invariants`].
    Invariant(InvariantViolation),
}

impl fmt::Display for FrecencyIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "frecency I/O error: {err}"),
            Self::Json(err) => write!(f, "frecency JSON error: {err}"),
            Self::Invariant(err) => write!(f, "frecency invariant violation: {err}"),
        }
    }
}

impl Error for FrecencyIoError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::Invariant(err) => Some(err),
        }
    }
}

impl From<std::io::Error> for FrecencyIoError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for FrecencyIoError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

impl From<InvariantViolation> for FrecencyIoError {
    fn from(err: InvariantViolation) -> Self {
        Self::Invariant(err)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedStore {
    half_life_secs: u64,
    records: BTreeMap<String, PersistedRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedRecord {
    launches: u32,
    last_used_secs: u64,
    weight: f64,
}

pub(crate) fn read_file(path: &Path) -> Result<String, FrecencyIoError> {
    Ok(fs::read_to_string(path)?)
}

pub(crate) fn write_atomic(path: &Path, contents: &str) -> Result<(), FrecencyIoError> {
    gary_config::atomic::write_atomic(path, contents.as_bytes()).map_err(FrecencyIoError::Io)
}

pub(crate) fn encode_store(
    half_life_secs: u64,
    records: &BTreeMap<String, FrecencyRecord>,
) -> String {
    let persisted = PersistedStore {
        half_life_secs,
        records: records
            .iter()
            .map(|(id, rec)| {
                (
                    id.clone(),
                    PersistedRecord {
                        launches: rec.launches,
                        last_used_secs: rec.last_used_secs,
                        weight: rec.weight,
                    },
                )
            })
            .collect(),
    };
    serde_json::to_string(&persisted)
        .unwrap_or_else(|_| format!("{{\"halfLifeSecs\":{half_life_secs},\"records\":{{}}}}"))
}

pub(crate) fn decode_store(
    raw: &str,
) -> Result<(u64, BTreeMap<String, FrecencyRecord>), FrecencyIoError> {
    let persisted: PersistedStore = serde_json::from_str(raw)?;
    let records = persisted
        .records
        .into_iter()
        .map(|(id, rec)| {
            (
                id,
                FrecencyRecord {
                    launches: rec.launches,
                    last_used_secs: rec.last_used_secs,
                    weight: rec.weight,
                },
            )
        })
        .collect();
    Ok((persisted.half_life_secs, records))
}
