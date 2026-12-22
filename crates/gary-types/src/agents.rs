//! Domain DTOs for AI agent subscription quota limits.

use serde::{Deserialize, Serialize};

/// Supported AI coding agent providers tracked by `gary.agents`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentProviderId {
    Antigravity,
    Codex,
    Grok,
    #[serde(rename = "opencode-go")]
    OpenCodeGo,
}

impl AgentProviderId {
    /// All supported providers in display order.
    pub const ALL: [Self; 4] = [Self::Antigravity, Self::Codex, Self::Grok, Self::OpenCodeGo];

    /// Stable kebab-case wire identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Codex => "codex",
            Self::Grok => "grok",
            Self::OpenCodeGo => "opencode-go",
        }
    }

    /// Human-readable provider title.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::Codex => "Codex",
            Self::Grok => "Grok",
            Self::OpenCodeGo => "OpenCode Go",
        }
    }
}

/// One quota usage window reported for an AI agent provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentWindow {
    pub label: String,
    pub used_percent: f32,
    #[serde(default)]
    pub resets_at_unix: Option<i64>,
    #[serde(default)]
    pub period_secs: Option<i64>,
}

/// Failure category recorded when a provider quota check fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentProblemKind {
    SignedOut,
    Unavailable,
    RateLimited,
}

/// User-facing failure status retained alongside the last good numbers for a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProblem {
    pub kind: AgentProblemKind,
    pub message: String,
    #[serde(default)]
    pub retry_at_unix: Option<i64>,
}

/// Latest quota snapshot and toggle state for one provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProviderSnapshot {
    pub id: AgentProviderId,
    pub enabled: bool,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub windows: Vec<AgentWindow>,
    #[serde(default)]
    pub fetched_at_unix: Option<i64>,
    #[serde(default)]
    pub problem: Option<AgentProblem>,
}

/// Combined snapshot published on the `agents` topic.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentsSnapshot {
    #[serde(default)]
    pub checked_at_unix: i64,
    #[serde(default)]
    pub providers: Vec<AgentProviderSnapshot>,
}
