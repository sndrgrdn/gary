//! All 25 Gary NDJSON IPC requests, responses, and per-request timeout rules.

use std::error::Error;
use std::fmt;
use std::time::Duration;

use gary_types::{Permission, PluginId, SurfaceAddress};
use serde::{Deserialize, Serialize};

/// Hard maximum size for a single NDJSON IPC message (1 MiB).
pub const MAX_MESSAGE_BYTES: usize = 1 << 20;

/// Error decoding or encoding an IPC request or response line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    InvalidJson(String),
    NonFiniteNumber,
    TooLarge { limit: usize },
    EmbeddedNewline,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(msg) => write!(f, "invalid IPC JSON: {msg}"),
            Self::NonFiniteNumber => f.write_str("IPC payload contained a non-finite number"),
            Self::TooLarge { limit } => write!(f, "IPC line exceeded {limit} bytes"),
            Self::EmbeddedNewline => f.write_str("IPC line contained a newline or carriage return"),
        }
    }
}

impl Error for ProtocolError {}

/// Every IPC request accepted over `gary.sock`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Ping,
    Quit,
    Summon {
        target: SurfaceAddress,
    },
    Hide {
        target: SurfaceAddress,
    },
    Toggle {
        target: SurfaceAddress,
    },
    ReloadPlugins {
        #[serde(default)]
        plugin: Option<PluginId>,
    },
    RescanPlugins,
    ReloadConfig,
    ApplyTheme {
        theme_json: String,
    },
    ListPlugins,
    Doctor,
    Stats,
    Permissions,
    RequestPermission {
        permission: Permission,
    },
    Call {
        plugin: PluginId,
        method: String,
        #[serde(default)]
        args: Vec<String>,
    },
    Frames {
        seconds: u32,
    },
    Trace {
        #[serde(default)]
        cursor: u64,
    },
    Replay {
        jsonl: String,
        #[serde(default)]
        plugin: Option<PluginId>,
        #[serde(default)]
        span_ms: u64,
    },
    Action {
        target: SurfaceAddress,
        name: String,
    },
    Key {
        target: SurfaceAddress,
        key: String,
    },
    Scroll {
        target: SurfaceAddress,
        dx: f64,
        dy: f64,
    },
    Hover {
        target: SurfaceAddress,
        key: String,
    },
    Click {
        target: SurfaceAddress,
        key: String,
    },
    Tree {
        target: SurfaceAddress,
    },
    Capture {
        target: SurfaceAddress,
        output_path: String,
    },
}

impl Request {
    /// Expected server handling timeout matching Gary's protocol rules.
    #[must_use]
    pub fn timeout(&self) -> Duration {
        match self {
            Self::Call { .. } => Duration::from_secs(61),
            Self::Frames { seconds } => Duration::from_secs(u64::from(*seconds).saturating_add(5)),
            Self::Replay { span_ms, .. } => Duration::from_millis(span_ms.saturating_add(5_000)),
            Self::Doctor => Duration::from_secs(10),
            _ => Duration::from_secs(5),
        }
    }

    /// Encodes a single NDJSON line (without trailing `\n`) bounded by [`MAX_MESSAGE_BYTES`].
    pub fn encode_line(&self) -> Result<String, ProtocolError> {
        if let Self::Scroll { dx, dy, .. } = self
            && !(dx.is_finite() && dy.is_finite())
        {
            return Err(ProtocolError::NonFiniteNumber);
        }
        encode_json_line(self)
    }

    /// Decodes a single NDJSON request line (rejecting embedded line breaks and oversize frames).
    pub fn decode_line(line: &str) -> Result<Self, ProtocolError> {
        let req: Self = decode_json_line(line)?;
        if let Self::Scroll { dx, dy, .. } = req
            && !(dx.is_finite() && dy.is_finite())
        {
            return Err(ProtocolError::NonFiniteNumber);
        }
        Ok(req)
    }
}

/// NDJSON reply returned for every [`Request`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
pub enum Response {
    Ok {
        #[serde(default)]
        value: serde_json::Value,
    },
    Error {
        message: String,
    },
}

impl Response {
    #[must_use]
    pub fn ok_text(text: impl Into<String>) -> Self {
        Self::Ok {
            value: serde_json::Value::String(text.into()),
        }
    }

    #[must_use]
    pub fn ok_json(value: serde_json::Value) -> Self {
        Self::Ok { value }
    }

    #[must_use]
    pub fn err(message: impl Into<String>) -> Self {
        Self::Error {
            message: message.into(),
        }
    }

    pub fn encode_line(&self) -> Result<String, ProtocolError> {
        encode_json_line(self)
    }

    pub fn decode_line(line: &str) -> Result<Self, ProtocolError> {
        decode_json_line(line)
    }
}

fn encode_json_line<T: Serialize>(value: &T) -> Result<String, ProtocolError> {
    let json =
        serde_json::to_string(value).map_err(|e| ProtocolError::InvalidJson(e.to_string()))?;
    if json.len() > MAX_MESSAGE_BYTES {
        return Err(ProtocolError::TooLarge {
            limit: MAX_MESSAGE_BYTES,
        });
    }
    if json.contains('\n') || json.contains('\r') {
        return Err(ProtocolError::EmbeddedNewline);
    }
    Ok(json)
}

fn decode_json_line<T: serde::de::DeserializeOwned>(line: &str) -> Result<T, ProtocolError> {
    if line.len() > MAX_MESSAGE_BYTES {
        return Err(ProtocolError::TooLarge {
            limit: MAX_MESSAGE_BYTES,
        });
    }
    if line.contains('\n') || line.contains('\r') {
        return Err(ProtocolError::EmbeddedNewline);
    }
    serde_json::from_str(line).map_err(|e| ProtocolError::InvalidJson(e.to_string()))
}
