//! Raycast-style fuzzy ranker with word boundaries, transliteration, and 1-edit typo tolerance.

const MAX_SCORE: u32 = 100_000;
const PREFIX_BASE: u32 = 75_000;
const WORD_BASE: u32 = 50_000;
const SUBSTR_BASE: u32 = 30_000;
const SUBSEQ_BASE: u32 = 12_000;
const TYPO_BASE: u32 = 6_000;
const SUBTITLE_PENALTY: u32 = 18_000;

/// Normalizes Latin accents and common transliterations into ASCII-friendly lowercase text.
#[must_use]
pub fn fold_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped =
            match ch {
                'ß' | 'ẞ' => "ss",
                'æ' | 'Æ' => "ae",
                'ø' | 'Ø' => "o",
                'đ' | 'Đ' => "d",
                'ł' | 'Ł' => "l",
                'œ' | 'Œ' => "oe",
                'þ' | 'Þ' => "th",
                'ð' | 'Ð' => "d",
                'ı' => "i",
                'ħ' | 'Ħ' => "h",
                'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' | 'Á' | 'À' | 'Â' | 'Ä'
                | 'Ã' | 'Å' | 'Ā' | 'Ă' | 'Ą' => "a",
                'ç' | 'ć' | 'č' | 'Ç' | 'Ć' | 'Č' => "c",
                'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' | 'É' | 'È' | 'Ê' | 'Ë' | 'Ē'
                | 'Ė' | 'Ę' | 'Ě' => "e",
                'í' | 'ì' | 'î' | 'ï' | 'ī' | 'į' | 'Í' | 'Ì' | 'Î' | 'Ï' | 'Ī' | 'Į' => {
                    "i"
                }
                'ñ' | 'ń' | 'ň' | 'Ñ' | 'Ń' | 'Ň' => "n",
                'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ō' | 'ő' | 'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' | 'Ō'
                | 'Ő' => "o",
                'š' | 'ś' | 'ş' | 'Š' | 'Ś' | 'Ş' => "s",
                'ú' | 'ù' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'Ú' | 'Ù' | 'Û' | 'Ü' | 'Ū' | 'Ů'
                | 'Ű' => "u",
                'ý' | 'ÿ' | 'Ý' | 'Ÿ' => "y",
                'ž' | 'ź' | 'ż' | 'Ž' | 'Ź' | 'Ż' => "z",
                _ => {
                    for lower in ch.to_lowercase() {
                        out.push(lower);
                    }
                    continue;
                }
            };
        out.push_str(mapped);
    }
    out
}

/// Scores a single candidate title against a query (higher is better; `None` means no match).
#[must_use]
pub fn fuzzy_match_score(query_folded: &str, candidate_orig: &str) -> Option<u32> {
    if query_folded.is_empty() {
        return None;
    }
    let cand_folded = fold_text(candidate_orig);
    if cand_folded == query_folded {
        return Some(MAX_SCORE);
    }
    let len_penalty = u32::try_from(cand_folded.chars().count())
        .unwrap_or(500)
        .min(500);

    if cand_folded.starts_with(query_folded) {
        return Some(PREFIX_BASE.saturating_sub(len_penalty));
    }

    let q_chars: Vec<char> = query_folded.chars().collect();
    let c_chars: Vec<char> = cand_folded.chars().collect();
    let orig_chars: Vec<char> = candidate_orig.chars().collect();

    let boundaries = compute_boundaries(&orig_chars);

    // Acronym / initials match (e.g. "vsc" -> "Visual Studio Code").
    if q_chars.len() >= 2 && matches_initials(&c_chars, &boundaries, &q_chars) {
        return Some(WORD_BASE.saturating_add(5_000).saturating_sub(len_penalty));
    }

    // Word-boundary contiguous prefix match.
    if q_chars.len() <= c_chars.len() {
        for start in 0..=(c_chars.len() - q_chars.len()) {
            if boundaries.get(start).copied().unwrap_or(false)
                && c_chars.get(start..start + q_chars.len()) == Some(q_chars.as_slice())
            {
                let pos_penalty = u32::try_from(start).unwrap_or(500).min(500);
                return Some(
                    WORD_BASE
                        .saturating_sub(pos_penalty)
                        .saturating_sub(len_penalty),
                );
            }
        }
    }

    // Contiguous interior substring match.
    if let Some(byte_idx) = cand_folded.find(query_folded) {
        let pos_penalty = u32::try_from(byte_idx).unwrap_or(500).min(500);
        return Some(
            SUBSTR_BASE
                .saturating_sub(pos_penalty)
                .saturating_sub(len_penalty),
        );
    }

    // Ordered subsequence with word-boundary and adjacency bonuses.
    if let Some(sub_score) = subsequence_score(&q_chars, &c_chars, &boundaries, len_penalty) {
        return Some(sub_score);
    }

    // Single transposition or 1-edit typo tolerance against title words for queries >= 3 chars.
    if q_chars.len() >= 3 && has_one_edit_word_match(&q_chars, &c_chars, &boundaries) {
        return Some(TYPO_BASE.saturating_sub(len_penalty));
    }

    None
}

/// Scores an item across its primary title, optional aliases, and optional subtitle/keywords.
#[must_use]
pub fn score_candidate<'a>(
    query_folded: &str,
    title: &str,
    aliases: impl IntoIterator<Item = &'a str>,
    keywords: Option<&str>,
) -> Option<u32> {
    let mut best = fuzzy_match_score(query_folded, title);
    for alias in aliases {
        let alias_folded = fold_text(alias);
        let alias_score = if alias_folded == query_folded {
            Some(MAX_SCORE.saturating_sub(1))
        } else {
            fuzzy_match_score(query_folded, alias)
        };
        best = best.max(alias_score);
    }
    if let Some(kw) = keywords {
        let kw_score =
            fuzzy_match_score(query_folded, kw).map(|s| s.saturating_sub(SUBTITLE_PENALTY).max(50));
        best = best.max(kw_score);
    }
    best
}

fn is_sep(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t' | '-' | '_' | '.' | '/' | ':' | '(' | ')' | '[' | ']'
    )
}

fn compute_boundaries(orig_chars: &[char]) -> Vec<bool> {
    orig_chars
        .iter()
        .enumerate()
        .map(|(i, &curr)| {
            if i == 0 {
                return true;
            }
            let Some(&prev) = orig_chars.get(i - 1) else {
                return false;
            };
            is_sep(prev)
                || (prev.is_ascii_lowercase() && curr.is_ascii_uppercase())
                || (prev.is_ascii_digit() != curr.is_ascii_digit() && !is_sep(curr))
        })
        .collect()
}

fn matches_initials(c_chars: &[char], boundaries: &[bool], q_chars: &[char]) -> bool {
    let mut qi = 0usize;
    for (i, &ch) in c_chars.iter().enumerate() {
        if !boundaries.get(i).copied().unwrap_or(false) || is_sep(ch) {
            continue;
        }
        let Some(&want) = q_chars.get(qi) else {
            return true;
        };
        if ch == want {
            qi += 1;
            if qi == q_chars.len() {
                return true;
            }
        }
    }
    false
}

fn subsequence_score(
    q_chars: &[char],
    c_chars: &[char],
    boundaries: &[bool],
    len_penalty: u32,
) -> Option<u32> {
    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut bonus = 0u32;
    let mut gap_penalty = 0u32;

    for (ci, &ch) in c_chars.iter().enumerate() {
        let Some(&want) = q_chars.get(qi) else {
            break;
        };
        if ch == want {
            if boundaries.get(ci).copied().unwrap_or(false) {
                bonus = bonus.saturating_add(120);
            }
            if let Some(prev) = prev_match {
                let gap = ci.saturating_sub(prev + 1);
                if gap == 0 {
                    bonus = bonus.saturating_add(80);
                } else {
                    gap_penalty =
                        gap_penalty.saturating_add(u32::try_from(gap).unwrap_or(50).min(50));
                }
            }
            prev_match = Some(ci);
            qi += 1;
        }
    }
    if qi == q_chars.len() {
        Some(
            SUBSEQ_BASE
                .saturating_add(bonus)
                .saturating_sub(gap_penalty)
                .saturating_sub(len_penalty)
                .max(100),
        )
    } else {
        None
    }
}

fn has_one_edit_word_match(q_chars: &[char], c_chars: &[char], boundaries: &[bool]) -> bool {
    // Check full candidate prefix of matching length +/- 1, plus each word.
    if damerau_osa_le_one(q_chars, c_chars) {
        return true;
    }
    let prefix_len = q_chars.len().min(c_chars.len());
    if let Some(prefix) = c_chars.get(..prefix_len)
        && damerau_osa_le_one(q_chars, prefix)
    {
        return true;
    }
    for start in 0..c_chars.len() {
        if !boundaries.get(start).copied().unwrap_or(false) {
            continue;
        }
        let mut end = start;
        while let Some(&ch) = c_chars.get(end) {
            if is_sep(ch) {
                break;
            }
            end += 1;
        }
        if let Some(word) = c_chars.get(start..end) {
            if word.len() >= 3 && damerau_osa_le_one(q_chars, word) {
                return true;
            }
            let w_pref = q_chars.len().min(word.len());
            if q_chars.len() >= 4
                && let Some(wp) = word.get(..w_pref)
                && damerau_osa_le_one(q_chars, wp)
            {
                return true;
            }
        }
    }
    false
}

/// Returns `true` when Optimal String Alignment distance between `a` and `b` is at most `1`.
fn damerau_osa_le_one(a: &[char], b: &[char]) -> bool {
    let la = a.len();
    let lb = b.len();
    if la.abs_diff(lb) > 1 {
        return false;
    }
    if la == lb {
        let mut diffs = [0usize; 2];
        let mut count = 0usize;
        for i in 0..la {
            if a.get(i) != b.get(i) {
                if count >= 2 {
                    return false;
                }
                diffs[count] = i;
                count += 1;
            }
        }
        if count <= 1 {
            return true;
        }
        let (i, j) = (diffs[0], diffs[1]);
        return j == i + 1 && a.get(i) == b.get(j) && a.get(j) == b.get(i);
    }
    let (shorter, longer) = if la < lb { (a, b) } else { (b, a) };
    let mut si = 0usize;
    let mut li = 0usize;
    let mut skipped = false;
    while si < shorter.len() && li < longer.len() {
        if shorter.get(si) == longer.get(li) {
            si += 1;
            li += 1;
        } else if !skipped {
            skipped = true;
            li += 1;
        } else {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{fold_text, fuzzy_match_score, score_candidate};

    #[tear_pbt::test]
    fn ranker_tiers_initials_diacritics_and_typo_tolerance() {
        property(gens::constant(()), |_cx, ()| {
            let exact = fuzzy_match_score("code", "Code");
            let prefix = fuzzy_match_score("code", "Code Editor");
            let word = fuzzy_match_score("code", "Visual Studio Code");
            let substr = fuzzy_match_score("ode", "Code");
            prop_assert!(exact > prefix && prefix > word && word > substr);

            // Acronym initials.
            prop_assert!(fuzzy_match_score("vsc", "Visual Studio Code").is_some());
            // Diacritics & transliteration.
            prop_assert_eq!(fold_text("Café"), "cafe");
            prop_assert_eq!(fold_text("Straße"), "strasse");
            prop_assert!(fuzzy_match_score("cafe", "Café Notes").is_some());
            // 1-edit transposition and omission.
            prop_assert!(fuzzy_match_score("safr", "Safari").is_some());
            prop_assert!(fuzzy_match_score("sfaari", "Safari").is_some());
            prop_assert!(fuzzy_match_score("slakc", "Slack").is_some());
            // Completely unrelated query still misses.
            prop_assert!(fuzzy_match_score("zzzz", "Safari").is_none());
            // Exact alias beats ordinary title match.
            let alias_hit = score_candidate("ff", "Firefox", ["ff"], None);
            let title_hit = score_candidate("ff", "Final Fantasy", [], None);
            prop_assert!(alias_hit > title_hit);
        })
        .check();
    }
}
