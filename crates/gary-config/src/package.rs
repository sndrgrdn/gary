//! Plugin package source specifications (`git:`, `npm:`, `path:`).

use std::error::Error;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Validation error for a plugin package source string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageError {
    Empty,
    UnknownScheme(String),
    InvalidGit(String),
    InvalidNpm(String),
    InvalidPath(String),
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("package source must not be empty"),
            Self::UnknownScheme(s) => {
                write!(
                    f,
                    "unknown package source \"{s}\" (expected git:, npm:, or path:)"
                )
            }
            Self::InvalidGit(s) => write!(f, "invalid git package source \"{s}\""),
            Self::InvalidNpm(s) => write!(f, "invalid npm package source \"{s}\""),
            Self::InvalidPath(s) => write!(f, "invalid path package source \"{s}\""),
        }
    }
}

impl Error for PackageError {}

/// Stable identity key for deduplicating package installs and pruning.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct PackageIdentity(String);

impl PackageIdentity {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PackageIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Source from which a plugin package can be installed or updated.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PackageSource {
    Git {
        repo: String,
        reference: Option<String>,
    },
    Npm {
        name: String,
        version: Option<String>,
    },
    Path(String),
}

impl PackageSource {
    /// Parses `git:<host/owner/repo>[#<ref>]`, `npm:<pkg>[@<version>]`, or `path:<dir>`.
    pub fn parse(raw: &str) -> Result<Self, PackageError> {
        if raw.is_empty() {
            return Err(PackageError::Empty);
        }
        if raw.chars().any(char::is_control) {
            return Err(PackageError::UnknownScheme(raw.to_owned()));
        }
        if let Some(rest) = raw.strip_prefix("git:") {
            if rest.chars().any(char::is_whitespace) {
                return Err(PackageError::InvalidGit(raw.to_owned()));
            }
            let (repo, reference) = match rest.split_once('#') {
                Some((r, rf)) => {
                    if rf.is_empty() || rf.contains('#') || rf == "." || rf == ".." {
                        return Err(PackageError::InvalidGit(raw.to_owned()));
                    }
                    (r, Some(rf.to_owned()))
                }
                None => (rest, None),
            };
            let segments: Vec<&str> = repo.split('/').collect();
            if segments.len() < 3
                || segments
                    .iter()
                    .any(|s| s.is_empty() || *s == "." || *s == "..")
            {
                return Err(PackageError::InvalidGit(raw.to_owned()));
            }
            return Ok(Self::Git {
                repo: repo.to_owned(),
                reference,
            });
        }
        if let Some(rest) = raw.strip_prefix("npm:") {
            if rest.is_empty() || rest.chars().any(char::is_whitespace) {
                return Err(PackageError::InvalidNpm(raw.to_owned()));
            }
            let (name, version) =
                split_npm_spec(rest).ok_or_else(|| PackageError::InvalidNpm(raw.to_owned()))?;
            return Ok(Self::Npm {
                name: name.to_owned(),
                version: version.map(str::to_owned),
            });
        }
        if let Some(rest) = raw.strip_prefix("path:") {
            if rest.trim().is_empty() || rest != rest.trim() {
                return Err(PackageError::InvalidPath(raw.to_owned()));
            }
            return Ok(Self::Path(rest.to_owned()));
        }
        Err(PackageError::UnknownScheme(raw.to_owned()))
    }

    /// Deterministic storage identity independent of pinned git ref or npm version.
    #[must_use]
    pub fn identity(&self) -> PackageIdentity {
        match self {
            Self::Git { repo, .. } => PackageIdentity(format!("git:{repo}")),
            Self::Npm { name, .. } => PackageIdentity(format!("npm:{name}")),
            Self::Path(dir) => PackageIdentity(format!("path:{dir}")),
        }
    }
}

fn is_valid_npm_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && !seg.starts_with('.')
        && seg.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

fn is_valid_npm_version(ver: &str) -> bool {
    !ver.is_empty()
        && !ver.contains('/')
        && !ver.contains('@')
        && !ver.contains('\\')
        && ver != "."
        && ver != ".."
}

fn split_npm_spec(spec: &str) -> Option<(&str, Option<&str>)> {
    if let Some(after_at) = spec.strip_prefix('@') {
        let (scope_and_name, version) = match after_at.split_once('@') {
            Some((sn, v)) if is_valid_npm_version(v) => (sn, Some(v)),
            Some(_) => return None,
            None => (after_at, None),
        };
        let (scope, pkg) = scope_and_name.split_once('/')?;
        if !is_valid_npm_segment(scope) || !is_valid_npm_segment(pkg) {
            return None;
        }
        let name_len = 1 + scope_and_name.len();
        Some((&spec[..name_len], version))
    } else {
        let (name, version) = match spec.split_once('@') {
            Some((n, v)) if is_valid_npm_version(v) => (n, Some(v)),
            Some(_) => return None,
            None => (spec, None),
        };
        if !is_valid_npm_segment(name) {
            return None;
        }
        Some((name, version))
    }
}

impl fmt::Display for PackageSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Git {
                repo,
                reference: Some(r),
            } => write!(f, "git:{repo}#{r}"),
            Self::Git {
                repo,
                reference: None,
            } => write!(f, "git:{repo}"),
            Self::Npm {
                name,
                version: Some(v),
            } => write!(f, "npm:{name}@{v}"),
            Self::Npm {
                name,
                version: None,
            } => write!(f, "npm:{name}"),
            Self::Path(dir) => write!(f, "path:{dir}"),
        }
    }
}

impl Serialize for PackageSource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for PackageSource {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}
