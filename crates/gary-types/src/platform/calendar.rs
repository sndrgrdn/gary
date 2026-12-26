//! Pure-Rust calendar domain DTOs plus video-meeting URL extraction.

use serde::{Deserialize, Serialize};

use crate::permissions::PermissionState;

/// One upcoming or active calendar event returned by [`super::Platform::calendar_snapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub calendar_name: String,
    #[serde(default)]
    pub calendar_color: Option<[u8; 3]>,
    pub start_unix: i64,
    pub end_unix: i64,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub meeting_url: Option<String>,
}

impl CalendarEvent {
    /// Returns the video-meeting URL if detected, otherwise a `calshow:` link to the event.
    #[must_use]
    pub fn open_url(&self) -> String {
        if let Some(url) = &self.meeting_url {
            return url.clone();
        }
        // Apple Cocoa epoch (2001-01-01) is 978_307_200 seconds after Unix epoch.
        let apple_secs = self.start_unix.saturating_sub(978_307_200);
        format!("calshow:{apple_secs}")
    }
}

/// Snapshot of calendar access state and upcoming events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarSnapshot {
    pub permission: PermissionState,
    #[serde(default)]
    pub events: Vec<CalendarEvent>,
}

impl Default for CalendarSnapshot {
    fn default() -> Self {
        Self {
            permission: PermissionState::NotDetermined,
            events: Vec::new(),
        }
    }
}

const MEETING_HOSTS: &[&str] = &[
    "meet.google.com/",
    "zoom.us/j/",
    "zoom.us/my/",
    "teams.microsoft.com/l/meetup-join/",
    "teams.live.com/",
    "facetime.apple.com/",
    "webex.com/",
    "whereby.com/",
    "meet.jit.si/",
    "app.slack.com/huddle/",
    "tuple.app/",
];

const MEETING_SCHEMES: &[&str] = &["zoommtg://", "msteams://", "facetime://", "webex://"];

/// Extracts the first supported video-meeting link from event URL, location, or notes fields.
#[must_use]
pub fn extract_meeting_url(
    url: Option<&str>,
    location: Option<&str>,
    notes: Option<&str>,
) -> Option<String> {
    for field in [url, location, notes].into_iter().flatten() {
        if let Some(found) = find_meeting_url_in_text(field) {
            return Some(found);
        }
    }
    None
}

fn find_meeting_url_in_text(text: &str) -> Option<String> {
    for token in text.split(|c: char| {
        c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '(' | ')' | '[' | ']' | ',')
    }) {
        let candidate = token.trim_end_matches(['.', ';', ':']);
        if is_meeting_url(candidate) {
            return Some(candidate.to_owned());
        }
    }
    None
}

fn is_meeting_url(candidate: &str) -> bool {
    let lower = candidate.to_ascii_lowercase();
    if MEETING_SCHEMES.iter().any(|s| lower.starts_with(s)) {
        return lower.len() > 10;
    }
    let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    else {
        return false;
    };
    let host_and_path = rest.split(['?', '#']).next().unwrap_or(rest);
    MEETING_HOSTS.iter().any(|pat| {
        if let Some(pos) = host_and_path.find(pat) {
            if pos == 0 {
                return true;
            }
            host_and_path.as_bytes().get(pos - 1) == Some(&b'.')
        } else {
            false
        }
    })
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::extract_meeting_url;

    #[tear_pbt::test]
    fn extracts_supported_meeting_links_and_ignores_unrelated_urls() {
        let valid = gens::constant_from([
            "https://meet.google.com/abc-defg-hij",
            "https://us02web.zoom.us/j/1234567890?pwd=xyz",
            "zoommtg://zoom.us/join?confno=123",
            "https://teams.microsoft.com/l/meetup-join/19%3aabc",
            "https://acme.webex.com/meet/alice",
            "https://facetime.apple.com/join#v=1",
            "https://whereby.com/gary-team",
            "https://meet.jit.si/gary-room",
            "https://app.slack.com/huddle/T123/C456",
        ]);
        property(valid, |_cx, url| {
            let notes = format!("Join link: ({url}).");
            prop_assert_eq!(
                extract_meeting_url(None, None, Some(&notes)).as_deref(),
                Some(url)
            );
            prop_assert_eq!(
                extract_meeting_url(Some(url), None, None).as_deref(),
                Some(url)
            );
        })
        .check();

        let non_meetings = gens::constant_from([
            "https://example.com/meeting",
            "https://github.com/sndrgrdn/gary",
            "https://evilzoom.us/j/123",
            "Conference Room B",
            "mailto:alice@example.com",
        ]);
        property(non_meetings, |_cx, text| {
            prop_assert_eq!(extract_meeting_url(Some(text), None, Some(text)), None);
        })
        .check();
    }
}
