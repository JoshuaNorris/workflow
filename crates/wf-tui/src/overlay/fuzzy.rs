//! Subsequence matching for the jump list.
//!
//! Deliberately not a crate. The whole requirement is "type part of a session's
//! name and have it come up", over a list that is tens of items long, not
//! thousands — and a scoring function whose rules you can read in one screen is
//! worth more here than a better one you cannot. What it has to get right is the
//! *ordering*, because a jump list that finds the right row and puts it fourth
//! has not helped.
//!
//! The rules, in priority order:
//!
//! 1. a run of characters together beats the same characters scattered,
//! 2. a match at a word boundary beats one in the middle of a word,
//! 3. a match near the start beats one near the end,
//! 4. a short name beats a long one.

/// Where a query matched, and how well. Higher scores sort first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    /// Byte offset of each matched character, in order, for the highlight.
    pub at: Vec<usize>,
}

const RUN_BONUS: i32 = 12;
const BOUNDARY_BONUS: i32 = 9;
const GAP_PENALTY: i32 = 2;
const LEADING_PENALTY: i32 = 1;
/// The most one gap can cost, so two matches deep in a long name are still
/// separated by how well they matched rather than both bottoming out.
const GAP_MAX: i32 = 12;

/// Case-insensitive subsequence match. `None` when the query is not a
/// subsequence at all.
///
/// Every place the query's first character occurs is tried, and the best run
/// wins. Greedy from the left alone is the shortcut worth *not* taking: in
/// "light theme" it spends the `t` on `lighT` and then has to reach across the
/// word for the rest, scoring — and highlighting — the wrong thing entirely.
/// One pass per occurrence of one character is nothing at this list size.
///
/// An empty query matches everything at score zero, which is what makes the
/// list show everything before you type.
pub fn score(haystack: &str, needle: &str) -> Option<Match> {
    if needle.is_empty() {
        return Some(Match {
            score: 0,
            at: Vec::new(),
        });
    }
    let hay: Vec<(usize, char)> = haystack.char_indices().map(|(i, c)| (i, fold(c))).collect();
    let query: Vec<char> = needle.chars().map(fold).collect();
    let first = query[0];

    let mut best: Option<Match> = None;
    for start in 0..hay.len() {
        if hay[start].1 != first {
            continue;
        }
        let Some(m) = run_from(&hay, &query, start) else {
            // No start any further along can do better than a failed one:
            // the tail is only shorter. Stop rather than retry every `t`.
            break;
        };
        if best.as_ref().is_none_or(|b| m.score > b.score) {
            best = Some(m);
        }
    }
    best
}

/// Match the rest of the query greedily from `start`, scoring as it goes.
fn run_from(hay: &[(usize, char)], query: &[char], start: usize) -> Option<Match> {
    let mut at = Vec::with_capacity(query.len());
    // How far into the name the first character sits.
    let mut score = -(start as i32 * LEADING_PENALTY).min(GAP_MAX);
    let mut previous = None;
    let mut cursor = start;

    for &want in query {
        let found = hay[cursor..].iter().position(|&(_, c)| c == want)?;
        let index = cursor + found;
        at.push(hay[index].0);
        match previous {
            Some(p) if p + 1 == index => score += RUN_BONUS,
            Some(p) => score -= ((index - p - 1) as i32 * GAP_PENALTY).min(GAP_MAX),
            None => {}
        }
        if is_boundary(hay, index) {
            score += BOUNDARY_BONUS;
        }
        previous = Some(index);
        cursor = index + 1;
    }

    // Among names that matched equally well, the shorter one is more likely to
    // be the one meant: "main" over "maintenance-rerun".
    score -= hay.len() as i32 / 8;
    Some(Match { score, at })
}

/// One lowercase char. `to_lowercase` yields a sequence for a handful of
/// characters; taking the first is wrong for those and right for every name
/// anyone will type here, and it keeps the haystack one char per position.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The start of the string, or the first character after a separator, so
/// `TT-671`, `feat/palette` and `read the event loop` all offer their later
/// words as places a query can start cleanly.
fn is_boundary(hay: &[(usize, char)], index: usize) -> bool {
    index == 0 || !hay[index - 1].1.is_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(hay: &str, needle: &str) -> Option<i32> {
        score(hay, needle).map(|m| m.score)
    }

    /// The whole list, ranked by a query — what the overlay actually shows.
    fn rank<'a>(names: &[&'a str], needle: &str) -> Vec<&'a str> {
        let mut hits: Vec<(&str, i32)> = names
            .iter()
            .filter_map(|n| score(n, needle).map(|m| (*n, m.score)))
            .collect();
        hits.sort_by_key(|&(_, score)| -score);
        hits.into_iter().map(|(n, _)| n).collect()
    }

    #[test]
    fn a_query_that_is_not_a_subsequence_does_not_match() {
        assert!(s("light theme", "xyz").is_none());
        assert!(s("light theme", "tghil").is_none(), "order matters");
    }

    #[test]
    fn an_empty_query_matches_everything() {
        assert_eq!(s("anything", ""), Some(0));
    }

    #[test]
    fn matching_is_case_insensitive_both_ways() {
        assert!(s("TT-671 approvals", "tt671").is_some());
        assert!(s("light theme", "LIGHT").is_some());
    }

    #[test]
    fn a_run_beats_the_same_letters_scattered() {
        assert!(s("theme", "the") > s("t-h-e", "the"));
    }

    #[test]
    fn a_word_start_beats_the_middle_of_a_word() {
        assert!(s("feat/palette", "pal") > s("unpalatable", "pal"));
    }

    #[test]
    fn the_exact_name_comes_first() {
        let names = ["domain", "maintenance-rerun", "main"];
        assert_eq!(rank(&names, "main")[0], "main");
    }

    #[test]
    fn a_ticket_id_finds_its_session() {
        let names = ["TT-671 approvals", "TT-702 exports", "TT-688 timesheet"];
        assert_eq!(rank(&names, "702"), vec!["TT-702 exports"]);
    }

    #[test]
    fn initials_find_a_multi_word_name() {
        let names = ["read the event loop", "rollup ranks", "pacing notes"];
        assert_eq!(rank(&names, "rtel")[0], "read the event loop");
    }

    #[test]
    fn the_highlight_points_at_the_word_not_the_first_letter_that_fits() {
        let m = score("light theme", "the").expect("a match");
        assert_eq!(
            m.at,
            vec![6, 7, 8],
            "the word 'the', not the t in 'light' reaching across"
        );
    }

    #[test]
    fn a_multibyte_name_reports_byte_offsets_that_slice() {
        let name = "café notes";
        let m = score(name, "notes").expect("a match");
        let start = m.at[0];
        assert_eq!(&name[start..], "notes", "offsets must be byte indices");
    }
}
