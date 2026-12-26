//! Subprocess and HTTP quota collectors for Antigravity, Codex, Grok, and OpenCode Go.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gary_types::{AgentProblem, AgentProblemKind, AgentProviderId};
use serde::Deserialize;

use super::parse::{
    CollectedUsage, GrokAuthEntry, OpenCodeCredential, extract_opencode_token,
    parse_antigravity_usage, parse_codex_reply_line, parse_grok_auth, parse_grok_billing,
    parse_iso8601_utc, parse_opencode_usage, problem,
};

const RATE_LIMIT_BACKOFF_SECS: i64 = 5 * 60;
const EXPIRY_MARGIN_SECS: i64 = 60;
const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(12);
const GROK_SIGN_IN: &str = "Run `grok login`";
const OPENCODE_SIGN_IN: &str = "Run `opencode` and /connect";

fn home_dir() -> Option<PathBuf> {
    #[expect(
        clippy::disallowed_methods,
        reason = "AgentsBridge resolves user CLI credential paths from HOME"
    )]
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn resolve_binary(name: &str) -> Option<PathBuf> {
    if let Some(home) = home_dir() {
        for rel in [
            ".local/bin",
            ".grok/bin",
            ".local/share/mise/shims",
            ".local/share/mise/installs/opencode/2",
        ] {
            let p = home.join(rel).join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let p = Path::new(dir).join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "AgentsBridge falls back to PATH when locating agent CLIs"
    )]
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn rate_limited(now_unix: i64) -> AgentProblem {
    AgentProblem {
        kind: AgentProblemKind::RateLimited,
        message: "Rate limited, retrying soon".to_owned(),
        retry_at_unix: Some(now_unix.saturating_add(RATE_LIMIT_BACKOFF_SECS)),
    }
}

fn kill_and_reap(child: &mut Child) {
    drop(child.kill());
    drop(child.wait());
}

fn run_command_with_timeout(
    bin: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<(bool, String), AgentProblem> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| problem(AgentProblemKind::Unavailable, format!("spawn failed: {e}")))?;
    let stdout = child.stdout.take();
    let (tx, rx) = mpsc::channel();
    let reader = thread::Builder::new()
        .name("gary-agent-read".to_owned())
        .spawn(move || {
            let mut buf = String::new();
            if let Some(mut out) = stdout {
                drop(std::io::Read::read_to_string(&mut out, &mut buf));
            }
            drop(tx.send(buf));
        })
        .ok();
    let body = match rx.recv_timeout(timeout) {
        Ok(b) => b,
        Err(_) => {
            kill_and_reap(&mut child);
            return Err(problem(AgentProblemKind::Unavailable, "Timed out"));
        }
    };
    let ok = child.wait().is_ok_and(|s| s.success());
    if let Some(h) = reader {
        drop(h.join());
    }
    Ok((ok, body))
}

fn curl_get_json(
    url: &str,
    bearer: &str,
    sign_in_msg: &str,
    now_unix: i64,
    forbidden_is_signed_out: bool,
) -> Result<String, AgentProblem> {
    let output = Command::new("/usr/bin/curl")
        .args([
            "-sS",
            "--max-time",
            "10",
            "-w",
            "\n%{http_code}",
            "-H",
            &format!("Authorization: Bearer {bearer}"),
            "-H",
            "Accept: application/json",
            url,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| problem(AgentProblemKind::Unavailable, format!("curl failed: {e}")))?;
    if !output.status.success() {
        return Err(problem(AgentProblemKind::Unavailable, "Request failed"));
    }
    let raw = String::from_utf8(output.stdout)
        .map_err(|_| problem(AgentProblemKind::Unavailable, "Invalid UTF-8 response"))?;
    let (body, code_s) = raw
        .rsplit_once('\n')
        .ok_or_else(|| problem(AgentProblemKind::Unavailable, "Unexpected HTTP response"))?;
    let status: u16 = code_s.trim().parse().unwrap_or(0);
    match status {
        200 => Ok(body.to_owned()),
        429 => Err(rate_limited(now_unix)),
        400 | 401 => Err(problem(AgentProblemKind::SignedOut, sign_in_msg)),
        403 if forbidden_is_signed_out => Err(problem(AgentProblemKind::SignedOut, sign_in_msg)),
        403 => Err(problem(AgentProblemKind::Unavailable, "No Go subscription")),
        _ => Err(problem(
            AgentProblemKind::Unavailable,
            format!("HTTP {status}"),
        )),
    }
}

fn collect_antigravity() -> Result<CollectedUsage, AgentProblem> {
    let Some(bin) = resolve_binary("agy") else {
        return Err(problem(AgentProblemKind::SignedOut, "Install `agy` CLI"));
    };
    let (ok, body) = run_command_with_timeout(&bin, &["usage", "--json"], SUBPROCESS_TIMEOUT)?;
    if !ok && body.trim().is_empty() {
        return Err(problem(AgentProblemKind::SignedOut, "Run `agy login`"));
    }
    parse_antigravity_usage(&body)
}

fn collect_codex() -> Result<CollectedUsage, AgentProblem> {
    let Some(bin) = resolve_binary("codex") else {
        return Err(problem(AgentProblemKind::SignedOut, "Install `codex` CLI"));
    };
    let mut child = Command::new(bin)
        .args(["-s", "read-only", "-a", "on-request", "app-server"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| problem(AgentProblemKind::Unavailable, format!("spawn codex: {e}")))?;
    let mut stdin_keepalive = child.stdin.take();
    if let Some(ref mut stdin) = stdin_keepalive {
        let msgs = concat!(
            "{\"id\":1,\"method\":\"initialize\",\"params\":{\"clientInfo\":{\"name\":\"gary-agents\",\"version\":\"1\"}}}\n",
            "{\"method\":\"initialized\",\"params\":{}}\n",
            "{\"id\":2,\"method\":\"account/rateLimits/read\",\"params\":{}}\n"
        );
        drop(stdin.write_all(msgs.as_bytes()));
        drop(stdin.flush());
    }
    let Some(stdout) = child.stdout.take() else {
        drop(stdin_keepalive);
        kill_and_reap(&mut child);
        return Err(problem(AgentProblemKind::Unavailable, "No codex stdout"));
    };
    let (tx, rx) = mpsc::channel();
    let reader = thread::Builder::new()
        .name("gary-codex-read".to_owned())
        .spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(parsed) = parse_codex_reply_line(&line) {
                    drop(tx.send(parsed));
                    return;
                }
            }
        })
        .ok();
    let result = match rx.recv_timeout(SUBPROCESS_TIMEOUT) {
        Ok(res) => res,
        Err(_) => Err(problem(
            AgentProblemKind::Unavailable,
            "Codex did not report limits",
        )),
    };
    drop(stdin_keepalive);
    kill_and_reap(&mut child);
    if let Some(h) = reader {
        drop(h.join());
    }
    result
}

#[derive(Deserialize)]
struct OidcDiscovery {
    token_endpoint: String,
}

#[derive(Deserialize)]
struct OAuthTokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    expires_in: i64,
}

fn grok_entry(entries: &BTreeMap<String, GrokAuthEntry>) -> Option<(&str, &GrokAuthEntry, &str)> {
    let (id, entry) = entries
        .iter()
        .find(|(_, v)| v.auth_mode.as_deref() == Some("oidc"))
        .or_else(|| entries.iter().next())?;
    let key = entry.key.as_deref().filter(|k| !k.is_empty())?;
    Some((id.as_str(), entry, key))
}

fn grok_token(now_unix: i64) -> Result<String, AgentProblem> {
    let home = home_dir().ok_or_else(|| problem(AgentProblemKind::SignedOut, GROK_SIGN_IN))?;
    let auth_path = home.join(".grok/auth.json");
    let lock_path = home.join(".grok/auth.json.lock");
    let raw = fs::read_to_string(&auth_path)
        .map_err(|_| problem(AgentProblemKind::SignedOut, GROK_SIGN_IN))?;
    let entries = parse_grok_auth(&raw)
        .ok_or_else(|| problem(AgentProblemKind::Unavailable, "Grok auth unreadable"))?;
    let (_, entry, key) =
        grok_entry(&entries).ok_or_else(|| problem(AgentProblemKind::SignedOut, GROK_SIGN_IN))?;
    let expired = entry
        .expires_at
        .as_deref()
        .and_then(parse_iso8601_utc)
        .is_some_and(|exp| exp <= now_unix + EXPIRY_MARGIN_SECS);
    if !expired {
        return Ok(key.to_owned());
    }
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|_| problem(AgentProblemKind::Unavailable, "Cannot open Grok lock"))?;
    if lock_file.try_lock().is_err() {
        return Err(problem(
            AgentProblemKind::Unavailable,
            "Grok is refreshing token",
        ));
    }
    let fresh_raw = fs::read_to_string(&auth_path)
        .map_err(|_| problem(AgentProblemKind::SignedOut, GROK_SIGN_IN))?;
    let fresh_entries = parse_grok_auth(&fresh_raw)
        .ok_or_else(|| problem(AgentProblemKind::Unavailable, "Grok auth unreadable"))?;
    let (id, fresh_entry, fresh_key) = grok_entry(&fresh_entries)
        .ok_or_else(|| problem(AgentProblemKind::SignedOut, GROK_SIGN_IN))?;
    let still_expired = fresh_entry
        .expires_at
        .as_deref()
        .and_then(parse_iso8601_utc)
        .is_some_and(|exp| exp <= now_unix + EXPIRY_MARGIN_SECS);
    if !still_expired {
        return Ok(fresh_key.to_owned());
    }
    let (Some(refresh_tok), Some(issuer), Some(client_id)) = (
        fresh_entry.refresh_token.as_deref(),
        fresh_entry.oidc_issuer.as_deref(),
        fresh_entry.oidc_client_id.as_deref(),
    ) else {
        return Err(problem(AgentProblemKind::SignedOut, GROK_SIGN_IN));
    };
    let disc_out = Command::new("/usr/bin/curl")
        .args([
            "-fsS",
            "--max-time",
            "10",
            &format!("{issuer}/.well-known/openid-configuration"),
        ])
        .output()
        .map_err(|_| problem(AgentProblemKind::Unavailable, "OIDC discovery failed"))?;
    if !disc_out.status.success() {
        return Err(problem(AgentProblemKind::SignedOut, GROK_SIGN_IN));
    }
    let disc: OidcDiscovery = serde_json::from_slice(&disc_out.stdout)
        .map_err(|_| problem(AgentProblemKind::Unavailable, "Invalid OIDC metadata"))?;
    let tok_out = Command::new("/usr/bin/curl")
        .args([
            "-fsS",
            "--max-time",
            "10",
            "-X",
            "POST",
            "-H",
            "Accept: application/json",
            "--data-urlencode",
            "grant_type=refresh_token",
            "--data-urlencode",
            &format!("refresh_token={refresh_tok}"),
            "--data-urlencode",
            &format!("client_id={client_id}"),
            &disc.token_endpoint,
        ])
        .output()
        .map_err(|_| problem(AgentProblemKind::Unavailable, "Token refresh failed"))?;
    if !tok_out.status.success() {
        return Err(problem(AgentProblemKind::SignedOut, GROK_SIGN_IN));
    }
    let tok: OAuthTokenResponse = serde_json::from_slice(&tok_out.stdout)
        .map_err(|_| problem(AgentProblemKind::Unavailable, "Unexpected token response"))?;
    if let Ok(mut doc) = serde_json::from_str::<serde_json::Value>(&fresh_raw)
        && let Some(slot) = doc.get_mut(id).and_then(serde_json::Value::as_object_mut)
    {
        slot.insert(
            "key".to_owned(),
            serde_json::Value::String(tok.access_token.clone()),
        );
        if let Some(rt) = tok.refresh_token {
            slot.insert("refresh_token".to_owned(), serde_json::Value::String(rt));
        }
        let exp_iso = format_unix_iso_utc(now_unix.saturating_add(tok.expires_in));
        slot.insert("expires_at".to_owned(), serde_json::Value::String(exp_iso));
        if let Ok(bytes) = serde_json::to_vec_pretty(&doc)
            && let Err(err) = gary_config::atomic::write_atomic(&auth_path, &bytes)
        {
            eprintln!("gary: failed to persist refreshed OAuth token: {err}");
        }
    }
    drop(lock_file);
    Ok(tok.access_token)
}

fn format_unix_iso_utc(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let sod = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!(
        "{year:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        sod / 3_600,
        (sod % 3_600) / 60,
        sod % 60
    )
}

fn collect_grok(now_unix: i64) -> Result<CollectedUsage, AgentProblem> {
    let key = grok_token(now_unix)?;
    let body = curl_get_json(
        "https://cli-chat-proxy.grok.com/v1/billing?format=credits",
        &key,
        GROK_SIGN_IN,
        now_unix,
        true,
    )?;
    parse_grok_billing(&body)
}

fn opencode_token(now_unix: i64) -> Result<String, AgentProblem> {
    let home = home_dir().ok_or_else(|| problem(AgentProblemKind::SignedOut, OPENCODE_SIGN_IN))?;
    let db_path = home.join(".local/share/opencode/opencode.db");
    if db_path.is_file()
        && let Some(sqlite) = resolve_binary("sqlite3")
        && let Some(db_str) = db_path.to_str()
    {
        let query = "select value from credential where integration_id = 'opencode' and active = 1 order by time_updated desc limit 1";
        if let Ok((true, out)) = run_command_with_timeout(
            &sqlite,
            &["-readonly", "-noheader", db_str, query],
            SUBPROCESS_TIMEOUT,
        ) && let Ok(cred) = serde_json::from_str::<OpenCodeCredential>(out.trim())
            && let Some(tok) = extract_opencode_token(&cred, now_unix)
        {
            return Ok(tok);
        }
    }
    let auth_path = home.join(".local/share/opencode/auth.json");
    if let Ok(raw) = fs::read_to_string(auth_path)
        && let Ok(map) = serde_json::from_str::<BTreeMap<String, OpenCodeCredential>>(&raw)
    {
        for key_name in ["opencode-go", "opencode"] {
            if let Some(cred) = map.get(key_name)
                && let Some(tok) = extract_opencode_token(cred, now_unix)
            {
                return Ok(tok);
            }
        }
    }
    Err(problem(AgentProblemKind::SignedOut, OPENCODE_SIGN_IN))
}

fn collect_opencode(now_unix: i64) -> Result<CollectedUsage, AgentProblem> {
    let key = opencode_token(now_unix)?;
    let body = curl_get_json(
        "https://opencode.ai/zen/go/v1/usage",
        &key,
        OPENCODE_SIGN_IN,
        now_unix,
        false,
    )?;
    parse_opencode_usage(&body)
}

pub(crate) fn collect_provider(
    id: AgentProviderId,
    now_unix: i64,
) -> Result<CollectedUsage, AgentProblem> {
    match id {
        AgentProviderId::Antigravity => collect_antigravity(),
        AgentProviderId::Codex => collect_codex(),
        AgentProviderId::Grok => collect_grok(now_unix),
        AgentProviderId::OpenCodeGo => collect_opencode(now_unix),
    }
}
