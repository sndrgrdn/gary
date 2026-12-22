//! Pure JSON and timestamp parsers for Antigravity, Codex, Grok, and OpenCode Go quota APIs.

use std::collections::BTreeMap;

use gary_types::{AgentProblem, AgentProblemKind, AgentWindow};
use serde::Deserialize;

const HOUR_SECS: i64 = 3_600;
const DAY_SECS: i64 = 86_400;
const DAYS_IN_ERA: i64 = 146_097;
const EPOCH_SHIFT_DAYS: i64 = 719_468;

/// Normalized quota payload returned by a provider collector.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CollectedUsage {
    pub(crate) plan: Option<String>,
    pub(crate) windows: Vec<AgentWindow>,
}

pub(crate) fn problem(kind: AgentProblemKind, message: impl Into<String>) -> AgentProblem {
    AgentProblem {
        kind,
        message: message.into(),
        retry_at_unix: None,
    }
}

/// Parses an ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SS[.fff][Z|+HH:MM|-HH:MM]`) into Unix seconds.
pub(crate) fn parse_iso8601_utc(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 19 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    if s.as_bytes().get(4) != Some(&b'-') {
        return None;
    }
    let month: i64 = s.get(5..7)?.parse().ok()?;
    if s.as_bytes().get(7) != Some(&b'-') {
        return None;
    }
    let day: i64 = s.get(8..10)?.parse().ok()?;
    let sep = *s.as_bytes().get(10)?;
    if sep != b'T' && sep != b't' && sep != b' ' {
        return None;
    }
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    if s.as_bytes().get(13) != Some(&b':') {
        return None;
    }
    let minute: i64 = s.get(14..16)?.parse().ok()?;
    if s.as_bytes().get(16) != Some(&b':') {
        return None;
    }
    let second: i64 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut rest = s.get(19..)?;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        rest = after_dot.get(digits..)?;
    }
    let offset_secs: i64 = if rest.is_empty() || rest == "Z" || rest == "z" {
        0
    } else {
        let sign = rest
            .starts_with('+')
            .then_some(1_i64)
            .or_else(|| rest.starts_with('-').then_some(-1_i64))?;
        let off = rest.get(1..)?;
        let (hh_s, mm_s) = if let Some((h, m)) = off.split_once(':') {
            (h, m)
        } else if off.len() == 4 {
            (off.get(0..2)?, off.get(2..4)?)
        } else {
            return None;
        };
        let oh: i64 = hh_s.parse().ok()?;
        let om: i64 = mm_s.parse().ok()?;
        if oh > 23 || om > 59 {
            return None;
        }
        sign * (oh * HOUR_SECS + om * 60)
    };
    let days = days_from_civil(year, month, day);
    let secs = days
        .checked_mul(DAY_SECS)?
        .checked_add(hour * HOUR_SECS + minute * 60 + second)?
        .checked_sub(offset_secs)?;
    Some(secs)
}

const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * DAYS_IN_ERA + doe - EPOCH_SHIFT_DAYS
}

fn capitalize(raw: &str) -> String {
    let mut chars = raw.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(raw.len());
    for upper in first.to_uppercase() {
        out.push(upper);
    }
    out.push_str(chars.as_str());
    out
}

fn clamp_pct(v: f64) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 100.0) as f32
    } else {
        0.0
    }
}

#[derive(Deserialize)]
struct AgyResponse {
    command: Option<AgyCommand>,
}

#[derive(Deserialize)]
struct AgyCommand {
    data: Option<AgyData>,
}

#[derive(Deserialize)]
struct AgyData {
    #[serde(default)]
    groups: Vec<AgyGroup>,
}

#[derive(Deserialize)]
struct AgyGroup {
    name: String,
    #[serde(default)]
    buckets: Vec<AgyBucket>,
}

#[derive(Deserialize)]
struct AgyBucket {
    id: String,
    #[serde(default)]
    window: String,
    remaining_fraction: f64,
    #[serde(default)]
    reset_time: Option<String>,
}

/// Parses `agy usage --json` keeping **Gemini Models only**, converted to `% used`.
pub(crate) fn parse_antigravity_usage(raw: &str) -> Result<CollectedUsage, AgentProblem> {
    let parsed: AgyResponse = serde_json::from_str(raw)
        .map_err(|_| problem(AgentProblemKind::Unavailable, "Unexpected usage response"))?;
    let groups = parsed
        .command
        .and_then(|c| c.data)
        .map(|d| d.groups)
        .unwrap_or_default();

    let mut session = None;
    let mut weekly = None;
    for group in groups {
        let is_gemini_group = group.name.to_ascii_lowercase().contains("gemini");
        for bucket in group.buckets {
            if !is_gemini_group && !bucket.id.starts_with("gemini-") {
                continue;
            }
            let used_percent = clamp_pct((1.0 - bucket.remaining_fraction) * 100.0);
            let resets_at_unix = bucket.reset_time.as_deref().and_then(parse_iso8601_utc);
            match bucket.window.as_str() {
                "5h" => {
                    session = Some(AgentWindow {
                        label: "Session".to_owned(),
                        used_percent,
                        resets_at_unix,
                        period_secs: Some(5 * HOUR_SECS),
                    });
                }
                "weekly" => {
                    weekly = Some(AgentWindow {
                        label: "Weekly".to_owned(),
                        used_percent,
                        resets_at_unix,
                        period_secs: Some(7 * DAY_SECS),
                    });
                }
                _ => {}
            }
        }
    }

    let mut windows = Vec::with_capacity(2);
    if let Some(w) = session {
        windows.push(w);
    }
    if let Some(w) = weekly {
        windows.push(w);
    }
    if windows.is_empty() {
        return Err(problem(
            AgentProblemKind::Unavailable,
            "No Gemini quota reported",
        ));
    }
    Ok(CollectedUsage {
        plan: None,
        windows,
    })
}

#[derive(Deserialize)]
struct CodexReply {
    id: u64,
    #[serde(default)]
    result: Option<CodexResult>,
    #[serde(default)]
    error: Option<CodexError>,
}

#[derive(Deserialize)]
struct CodexError {
    message: String,
}

#[derive(Deserialize)]
struct CodexResult {
    #[serde(rename = "rateLimits", default)]
    rate_limits: Option<CodexRateLimits>,
}

#[derive(Deserialize)]
struct CodexRateLimits {
    #[serde(default)]
    primary: Option<CodexWindow>,
    #[serde(default)]
    secondary: Option<CodexWindow>,
    #[serde(rename = "planType", default)]
    plan_type: Option<String>,
}

#[derive(Deserialize)]
struct CodexWindow {
    #[serde(rename = "usedPercent")]
    used_percent: f64,
    #[serde(rename = "windowDurationMins", default)]
    window_duration_mins: Option<i64>,
    #[serde(rename = "resetsAt", default)]
    resets_at: Option<i64>,
}

/// Parses one line of `codex app-server` stdout, returning `Some` for JSON-RPC response `id == 2`.
pub(crate) fn parse_codex_reply_line(line: &str) -> Option<Result<CollectedUsage, AgentProblem>> {
    let reply: CodexReply = serde_json::from_str(line).ok()?;
    if reply.id != 2 {
        return None;
    }
    if let Some(err) = reply.error {
        return Some(Err(problem(AgentProblemKind::Unavailable, err.message)));
    }
    let Some(limits) = reply.result.and_then(|r| r.rate_limits) else {
        return Some(Ok(CollectedUsage {
            plan: None,
            windows: Vec::new(),
        }));
    };
    let mut windows = Vec::with_capacity(2);
    for win in [limits.primary, limits.secondary].into_iter().flatten() {
        let label = match win.window_duration_mins {
            Some(300) => "Session".to_owned(),
            Some(10_080) => "Weekly".to_owned(),
            Some(43_200) => "Monthly".to_owned(),
            Some(mins) if mins > 0 => format!("{}h", (mins + 30) / 60),
            _ => "Limit".to_owned(),
        };
        windows.push(AgentWindow {
            label,
            used_percent: clamp_pct(win.used_percent),
            resets_at_unix: win.resets_at,
            period_secs: win.window_duration_mins.map(|m| m.saturating_mul(60)),
        });
    }
    Some(Ok(CollectedUsage {
        plan: limits.plan_type.as_deref().map(capitalize),
        windows,
    }))
}

#[derive(Deserialize)]
struct GrokBillingResponse {
    config: GrokBillingConfig,
}

#[derive(Deserialize)]
struct GrokBillingConfig {
    #[serde(rename = "currentPeriod")]
    current_period: GrokPeriod,
    #[serde(rename = "creditUsagePercent")]
    credit_usage_percent: f64,
}

#[derive(Deserialize)]
struct GrokPeriod {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    start: Option<String>,
    #[serde(default)]
    end: Option<String>,
}

/// Parses Grok's `/v1/billing?format=credits` JSON payload.
pub(crate) fn parse_grok_billing(raw: &str) -> Result<CollectedUsage, AgentProblem> {
    let parsed: GrokBillingResponse = serde_json::from_str(raw)
        .map_err(|_| problem(AgentProblemKind::Unavailable, "Unexpected billing response"))?;
    let cfg = parsed.config;
    let normalized = cfg.current_period.kind.trim().to_ascii_uppercase();
    let trimmed = normalized
        .strip_prefix("USAGE_PERIOD_TYPE_")
        .unwrap_or(&normalized);
    let label = match trimmed {
        "DAILY" => "Daily".to_owned(),
        "WEEKLY" => "Weekly".to_owned(),
        "MONTHLY" => "Monthly".to_owned(),
        other => capitalize(&other.to_ascii_lowercase()),
    };
    let start = cfg
        .current_period
        .start
        .as_deref()
        .and_then(parse_iso8601_utc);
    let end = cfg
        .current_period
        .end
        .as_deref()
        .and_then(parse_iso8601_utc);
    let period_secs = match (start, end) {
        (Some(s), Some(e)) if e > s => Some(e - s),
        _ => None,
    };
    Ok(CollectedUsage {
        plan: None,
        windows: vec![AgentWindow {
            label,
            used_percent: clamp_pct(cfg.credit_usage_percent),
            resets_at_unix: end,
            period_secs,
        }],
    })
}

#[derive(Deserialize)]
struct OpenCodeResponse {
    usage: OpenCodeUsage,
}

#[derive(Deserialize)]
struct OpenCodeUsage {
    #[serde(default)]
    rolling: Option<OpenCodeWindow>,
    #[serde(default)]
    weekly: Option<OpenCodeWindow>,
    #[serde(default)]
    monthly: Option<OpenCodeWindow>,
}

#[derive(Deserialize)]
struct OpenCodeWindow {
    percent: f64,
    #[serde(rename = "resetsAt", default)]
    resets_at: Option<String>,
}

/// Parses OpenCode Go's `/zen/go/v1/usage` JSON payload.
pub(crate) fn parse_opencode_usage(raw: &str) -> Result<CollectedUsage, AgentProblem> {
    let parsed: OpenCodeResponse = serde_json::from_str(raw)
        .map_err(|_| problem(AgentProblemKind::Unavailable, "Unexpected usage response"))?;
    let u = parsed.usage;
    let mut windows = Vec::with_capacity(3);
    for (label, win, period) in [
        ("Session", u.rolling, 5 * HOUR_SECS),
        ("Weekly", u.weekly, 7 * DAY_SECS),
        ("Monthly", u.monthly, 30 * DAY_SECS),
    ] {
        if let Some(w) = win {
            windows.push(AgentWindow {
                label: label.to_owned(),
                used_percent: clamp_pct(w.percent),
                resets_at_unix: w.resets_at.as_deref().and_then(parse_iso8601_utc),
                period_secs: Some(period),
            });
        }
    }
    Ok(CollectedUsage {
        plan: None,
        windows,
    })
}

#[derive(Deserialize)]
pub(crate) struct GrokAuthEntry {
    #[serde(default)]
    pub(crate) auth_mode: Option<String>,
    #[serde(default)]
    pub(crate) key: Option<String>,
    #[serde(default)]
    pub(crate) expires_at: Option<String>,
    #[serde(default)]
    pub(crate) refresh_token: Option<String>,
    #[serde(default)]
    pub(crate) oidc_issuer: Option<String>,
    #[serde(default)]
    pub(crate) oidc_client_id: Option<String>,
}

pub(crate) fn parse_grok_auth(raw: &str) -> Option<BTreeMap<String, GrokAuthEntry>> {
    serde_json::from_str(raw).ok()
}

#[derive(Deserialize)]
pub(crate) struct OpenCodeCredential {
    #[serde(rename = "type")]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) access: Option<String>,
    #[serde(default)]
    pub(crate) key: Option<String>,
    #[serde(default)]
    pub(crate) expires: Option<i64>,
}

pub(crate) fn extract_opencode_token(cred: &OpenCodeCredential, now_unix: i64) -> Option<String> {
    if cred.kind == "oauth" {
        if let Some(exp_ms) = cred.expires
            && exp_ms / 1_000 <= now_unix + 60
        {
            return None;
        }
        cred.access.clone().filter(|s| !s.is_empty())
    } else {
        cred.key.clone().filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::*;

    #[tear_pbt::test]
    fn parsers_match_live_shapes_and_keep_antigravity_gemini_only() {
        property(gens::constant(()), |_cx, ()| {
            prop_assert_eq!(
                parse_iso8601_utc("2026-12-25T15:22:20Z"),
                Some(1_798_212_140)
            );
            prop_assert_eq!(
                parse_iso8601_utc("2026-12-25T16:22:20+01:00"),
                Some(1_798_212_140)
            );
            prop_assert_eq!(parse_iso8601_utc("not-a-date"), None);

            let agy_raw = r#"{
              "command": {
                "data": {
                  "groups": [
                    {"name": "Gemini Models", "buckets": [
                      {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.495, "reset_time": "2026-12-25T15:22:20Z"},
                      {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.844, "reset_time": "2026-12-22T20:10:40Z"}
                    ]},
                    {"name": "Claude and GPT models", "buckets": [
                      {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 0.1, "reset_time": "2026-12-25T15:12:21Z"}
                    ]}
                  ]
                }
              }
            }"#;
            let agy = parse_antigravity_usage(agy_raw).expect("agy");
            prop_assert_eq!(agy.windows.len(), 2);
            prop_assert_eq!(agy.windows[0].label.as_str(), "Session");
            prop_assert!((agy.windows[0].used_percent - 15.6).abs() < 0.2);
            prop_assert_eq!(agy.windows[1].label.as_str(), "Weekly");
            prop_assert!((agy.windows[1].used_percent - 50.5).abs() < 0.2);

            let codex_line = r#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":1,"windowDurationMins":43200,"resetsAt":1799670469},"secondary":null,"planType":"free"}}}"#;
            let codex = parse_codex_reply_line(codex_line)
                .expect("id 2")
                .expect("ok");
            prop_assert_eq!(codex.plan.as_deref(), Some("Free"));
            prop_assert_eq!(codex.windows.len(), 1);
            prop_assert_eq!(codex.windows[0].label.as_str(), "Monthly");
            prop_assert!((codex.windows[0].used_percent - 1.0).abs() < 0.01);
            prop_assert!(parse_codex_reply_line(r#"{"id":1,"result":{}}"#).is_none());

            let grok_raw = r#"{"config":{"currentPeriod":{"type":"MONTHLY","start":"2026-12-01T00:00:00Z","end":"2027-01-01T00:00:00Z"},"creditUsagePercent":42.5}}"#;
            let grok = parse_grok_billing(grok_raw).expect("grok");
            prop_assert_eq!(grok.windows[0].label.as_str(), "Monthly");
            prop_assert!((grok.windows[0].used_percent - 42.5).abs() < 0.01);

            prop_assert_eq!(
                serde_json::to_string(&gary_types::AgentProviderId::OpenCodeGo)
                    .ok()
                    .as_deref(),
                Some("\"opencode-go\"")
            );
            let grok_weekly_raw = r#"{"config":{"currentPeriod":{"type":"USAGE_PERIOD_TYPE_WEEKLY","start":"2026-12-22T00:00:00Z","end":"2026-12-29T00:00:00Z"},"creditUsagePercent":1.0}}"#;
            let grok_weekly = parse_grok_billing(grok_weekly_raw).expect("grok weekly");
            prop_assert_eq!(grok_weekly.windows[0].label.as_str(), "Weekly");
            prop_assert!((grok_weekly.windows[0].used_percent - 1.0).abs() < 0.01);

            let oc_raw = r#"{"usage":{"rolling":{"percent":12,"resetsAt":"2026-12-22T20:00:00Z"},"weekly":{"percent":34,"resetsAt":"2026-12-29T00:00:00Z"},"monthly":{"percent":56,"resetsAt":"2027-01-01T00:00:00Z"}}}"#;
            let oc = parse_opencode_usage(oc_raw).expect("opencode");
            prop_assert_eq!(oc.windows.len(), 3);
            prop_assert_eq!(oc.windows[0].label.as_str(), "Session");
            prop_assert_eq!(oc.windows[2].label.as_str(), "Monthly");
        })
        .check();
    }
}
