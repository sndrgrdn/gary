//! Reference UTF-8 caret/selection editing helpers for the `gary-launcher` Tear model.

use gary_launcher::{LauncherEvent, LauncherRow, MAX_QUERY_CHARS, QuerySelection};
use tear_host::Failure;

pub(super) const INSERTS: [&str; 8] = ["a", "sa", " ", "€", "é", "日", "2+2", "x\ny"];

pub(super) fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => s.get(..byte_idx).unwrap_or(s),
        None => s,
    }
}

fn clamp_boundary(s: &str, pos: usize) -> usize {
    let mut i = pos.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn prev_boundary(s: &str, pos: usize) -> usize {
    let clamped = clamp_boundary(s, pos);
    s.get(..clamped)
        .and_then(|p| p.char_indices().next_back().map(|(i, _)| i))
        .unwrap_or(0)
}

fn next_boundary(s: &str, pos: usize) -> usize {
    let clamped = clamp_boundary(s, pos);
    s.get(clamped..)
        .and_then(|tail| tail.chars().next().map(|ch| clamped + ch.len_utf8()))
        .unwrap_or(s.len())
}

fn prev_word_boundary(s: &str, pos: usize) -> usize {
    let clamped = clamp_boundary(s, pos);
    let Some(prefix) = s.get(..clamped) else {
        return 0;
    };
    let mut saw_non_space = false;
    for (idx, ch) in prefix.char_indices().rev() {
        if ch.is_whitespace() {
            if saw_non_space {
                return idx + ch.len_utf8();
            }
        } else {
            saw_non_space = true;
        }
    }
    0
}

pub(super) fn apply_ref_edit(
    event: &LauncherEvent,
    query: &mut String,
    selection: &mut QuerySelection,
) -> Option<bool> {
    let changed = match event {
        LauncherEvent::InsertText(raw) => {
            let limit = match *selection {
                QuerySelection::All => MAX_QUERY_CHARS,
                QuerySelection::Caret(_) => MAX_QUERY_CHARS.saturating_sub(query.chars().count()),
            };
            if limit == 0 {
                false
            } else {
                let cleaned: String = raw
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(limit)
                    .collect();
                if cleaned.is_empty() {
                    false
                } else {
                    match *selection {
                        QuerySelection::All => {
                            *query = cleaned;
                            *selection = QuerySelection::Caret(query.len());
                        }
                        QuerySelection::Caret(pos) => {
                            let at = clamp_boundary(query, pos);
                            query.insert_str(at, &cleaned);
                            *selection = QuerySelection::Caret(at + cleaned.len());
                        }
                    }
                    true
                }
            }
        }
        LauncherEvent::Backspace | LauncherEvent::DeleteWordBackward => {
            if query.is_empty() {
                *selection = QuerySelection::Caret(0);
                false
            } else {
                match *selection {
                    QuerySelection::All => {
                        query.clear();
                        *selection = QuerySelection::Caret(0);
                        true
                    }
                    QuerySelection::Caret(pos) => {
                        let end = clamp_boundary(query, pos);
                        if end == 0 {
                            false
                        } else {
                            let start = if matches!(event, LauncherEvent::Backspace) {
                                prev_boundary(query, end)
                            } else {
                                prev_word_boundary(query, end)
                            };
                            query.drain(start..end);
                            *selection = QuerySelection::Caret(start);
                            true
                        }
                    }
                }
            }
        }
        LauncherEvent::MoveCaretLeft => {
            *selection = match *selection {
                QuerySelection::All => QuerySelection::Caret(0),
                QuerySelection::Caret(pos) => QuerySelection::Caret(prev_boundary(query, pos)),
            };
            return Some(false);
        }
        LauncherEvent::MoveCaretRight => {
            *selection = match *selection {
                QuerySelection::All => QuerySelection::Caret(query.len()),
                QuerySelection::Caret(pos) => QuerySelection::Caret(next_boundary(query, pos)),
            };
            return Some(false);
        }
        LauncherEvent::SelectAll => {
            *selection = if query.is_empty() {
                QuerySelection::Caret(0)
            } else {
                QuerySelection::All
            };
            return Some(false);
        }
        _ => return None,
    };
    Some(changed)
}

pub(super) fn check_selection_invariant(
    query: &str,
    selection: QuerySelection,
) -> Result<(), Failure> {
    match selection {
        QuerySelection::Caret(pos) => {
            if pos <= query.len() && query.is_char_boundary(pos) {
                Ok(())
            } else {
                Err(Failure::assert(
                    "utf8-caret-boundary",
                    format!("pos {pos} invalid for query {query:?}"),
                ))
            }
        }
        QuerySelection::All => {
            if query.is_empty() {
                Err(Failure::assert(
                    "select-all-empty-query",
                    "QuerySelection::All with empty query",
                ))
            } else {
                Ok(())
            }
        }
    }
}

pub(super) fn expected_copy_value(row: &LauncherRow) -> String {
    match row {
        LauncherRow::Math(m) => m.copy_value.clone(),
        LauncherRow::Meeting(ev) => ev.meeting_url.clone().unwrap_or_else(|| ev.title.clone()),
        LauncherRow::App(app) => app.path.clone(),
        LauncherRow::Command(cmd) => cmd.title().to_owned(),
    }
}
