//! Sub-view transitions for Emoji & Symbols, My Schedule, and Calculator History inside Launcher.

use gary_types::{CalendarEvent, PermissionState};

use super::{LauncherEffect, LauncherMachine, LauncherPhase, LauncherSubView, QuerySelection};
use crate::emoji::{emoji_sections, flatten_emoji_sections};

/// Filters calendar events for the `My Schedule` view (active or upcoming within 48h).
#[must_use]
pub fn schedule_events<'a>(
    events: &'a [CalendarEvent],
    query: &str,
    now_secs: u64,
) -> Vec<&'a CalendarEvent> {
    let now = now_secs as i64;
    let q = query.trim().to_lowercase();
    events
        .iter()
        .filter(|ev| ev.end_unix > now)
        .filter(|ev| {
            q.is_empty()
                || ev.title.to_lowercase().contains(&q)
                || ev.calendar_name.to_lowercase().contains(&q)
                || ev
                    .location
                    .as_deref()
                    .is_some_and(|loc| loc.to_lowercase().contains(&q))
        })
        .collect()
}

/// Formats a meeting link or fallback `calshow:` URL for opening in macOS.
#[must_use]
pub fn meeting_open_url(ev: &CalendarEvent) -> String {
    if let Some(url) = &ev.meeting_url {
        return url.clone();
    }
    // Apple Cocoa epoch (2001-01-01) is 978_307_200 seconds after Unix epoch.
    let apple_secs = ev.start_unix.saturating_sub(978_307_200);
    format!("calshow:{apple_secs}")
}

impl LauncherMachine {
    pub(super) fn open_subview(
        &mut self,
        view: LauncherSubView,
        direct: bool,
    ) -> Vec<LauncherEffect> {
        let was_hidden = matches!(self.phase, LauncherPhase::Hidden);
        self.sub_view = view;
        self.sub_view_direct = direct;
        self.phase = LauncherPhase::Open {
            query: String::new(),
            selection: QuerySelection::Caret(0),
            results: Vec::new(),
            selected: 0,
            confirming: None,
        };
        if was_hidden {
            vec![LauncherEffect::Show]
        } else {
            Vec::new()
        }
    }

    pub(super) fn back_or_dismiss(&mut self, now_secs: u64) -> Vec<LauncherEffect> {
        if self.sub_view != LauncherSubView::Root && !self.sub_view_direct {
            self.sub_view = LauncherSubView::Root;
            self.sub_view_direct = false;
            self.apply_query_change(String::new(), QuerySelection::Caret(0), now_secs);
            return Vec::new();
        }
        self.hide_reset();
        vec![LauncherEffect::Hide]
    }

    pub(super) fn submit_emoji(&mut self, paste: bool) -> Vec<LauncherEffect> {
        let LauncherPhase::Open {
            query, selected, ..
        } = &self.phase
        else {
            return Vec::new();
        };
        let sections = emoji_sections(query, &self.emoji_prefs);
        let flat = flatten_emoji_sections(&sections);
        let Some(item) = flat.get(*selected).copied() else {
            return Vec::new();
        };
        let base = item.base_symbol.clone();
        let glyph = item.display_symbol.clone();
        self.emoji_prefs.record_recent(&base);
        self.hide_reset();
        let delivery = if paste {
            LauncherEffect::PasteText(glyph)
        } else {
            LauncherEffect::CopyClipboard(glyph)
        };
        vec![
            LauncherEffect::Hide,
            LauncherEffect::SaveEmojiPrefs,
            delivery,
        ]
    }

    pub(super) fn toggle_pin_emoji(&mut self) -> Vec<LauncherEffect> {
        let LauncherPhase::Open {
            query, selected, ..
        } = &self.phase
        else {
            return Vec::new();
        };
        let sections = emoji_sections(query, &self.emoji_prefs);
        let flat = flatten_emoji_sections(&sections);
        let Some(item) = flat.get(*selected).copied() else {
            return Vec::new();
        };
        let base = item.base_symbol.clone();
        let _ = self.emoji_prefs.toggle_pin(&base);
        vec![LauncherEffect::SaveEmojiPrefs]
    }

    pub(super) fn submit_schedule(
        &mut self,
        copy_only: bool,
        now_secs: u64,
    ) -> Vec<LauncherEffect> {
        if self.calendar.permission != PermissionState::Granted {
            return vec![LauncherEffect::RequestCalendarAccess];
        }
        let LauncherPhase::Open {
            query, selected, ..
        } = &self.phase
        else {
            return Vec::new();
        };
        let list = schedule_events(&self.calendar.events, query, now_secs);
        let Some(ev) = list.get(*selected).copied() else {
            return Vec::new();
        };
        let target = if copy_only {
            ev.meeting_url.clone().unwrap_or_else(|| ev.title.clone())
        } else {
            meeting_open_url(ev)
        };
        self.hide_reset();
        let fx = if copy_only {
            LauncherEffect::CopyClipboard(target)
        } else {
            LauncherEffect::OpenUrl(target)
        };
        vec![LauncherEffect::Hide, fx]
    }

    pub(super) fn submit_calc_history(&mut self, paste: bool) -> Vec<LauncherEffect> {
        let LauncherPhase::Open {
            query, selected, ..
        } = &self.phase
        else {
            return Vec::new();
        };
        let filtered = self.calc_history.filter(query);
        let Some(entry) = filtered.get(*selected).copied() else {
            return Vec::new();
        };
        let value = entry.copy_value.clone();
        self.hide_reset();
        let fx = if paste {
            LauncherEffect::PasteText(value)
        } else {
            LauncherEffect::CopyClipboard(value)
        };
        vec![LauncherEffect::Hide, fx]
    }

    pub(super) fn delete_selected_history(&mut self) -> Vec<LauncherEffect> {
        let LauncherPhase::Open {
            query, selected, ..
        } = &mut self.phase
        else {
            return Vec::new();
        };
        let target = self
            .calc_history
            .filter(query)
            .get(*selected)
            .map(|e| e.query.clone());
        let Some(q) = target else {
            return Vec::new();
        };
        let _ = self.calc_history.remove_by_query(&q);
        let remaining = self.calc_history.filter(query).len();
        *selected = if remaining == 0 {
            0
        } else {
            (*selected).min(remaining - 1)
        };
        vec![LauncherEffect::SaveCalcHistory]
    }
}
