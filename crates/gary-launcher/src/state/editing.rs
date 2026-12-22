//! UTF-8 safe query editing, caret movement, and selection helpers.

use super::QuerySelection;

/// Clamps `byte_idx` down to the nearest valid UTF-8 char boundary inside `s`.
#[must_use]
pub(crate) fn clamp_char_boundary(s: &str, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[must_use]
pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => s.get(..byte_idx).unwrap_or(s),
        None => s,
    }
}

pub(super) fn prev_char_boundary(s: &str, pos: usize) -> usize {
    let clamped = clamp_char_boundary(s, pos);
    s.get(..clamped)
        .and_then(|prefix| prefix.char_indices().next_back().map(|(idx, _)| idx))
        .unwrap_or(0)
}

pub(super) fn next_char_boundary(s: &str, pos: usize) -> usize {
    let clamped = clamp_char_boundary(s, pos);
    s.get(clamped..)
        .and_then(|suffix| suffix.chars().next().map(|ch| clamped + ch.len_utf8()))
        .unwrap_or(s.len())
}

pub(super) fn prev_word_boundary(s: &str, pos: usize) -> usize {
    let clamped = clamp_char_boundary(s, pos);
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

pub(super) fn delete_selection_or_range(
    query: &mut String,
    selection: &mut QuerySelection,
    range_for_caret: impl FnOnce(&str, usize) -> Option<(usize, usize, usize)>,
) -> bool {
    if query.is_empty() {
        *selection = QuerySelection::Caret(0);
        return false;
    }
    match *selection {
        QuerySelection::All => {
            query.clear();
            *selection = QuerySelection::Caret(0);
            true
        }
        QuerySelection::Caret(pos) => {
            let clamped = clamp_char_boundary(query, pos);
            let Some((start, end, next_caret)) = range_for_caret(query, clamped) else {
                return false;
            };
            query.drain(start..end);
            *selection = QuerySelection::Caret(next_caret);
            true
        }
    }
}

pub(super) fn sanitize_selection(query: &str, selection: QuerySelection) -> QuerySelection {
    match selection {
        QuerySelection::All if !query.is_empty() => QuerySelection::All,
        QuerySelection::All => QuerySelection::Caret(0),
        QuerySelection::Caret(pos) => QuerySelection::Caret(clamp_char_boundary(query, pos)),
    }
}

pub(super) fn wrap_index(selected: usize, delta: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let len_i64 = i64::try_from(len).unwrap_or(1);
    let sel_i64 = i64::try_from(selected).unwrap_or(0);
    let next = (sel_i64 + i64::from(delta)).rem_euclid(len_i64);
    usize::try_from(next).unwrap_or(0)
}
