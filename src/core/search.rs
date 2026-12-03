//! Fuzzy, case-insensitive application search.
//!
//! Matching is a subsequence match over the display name. Scores reward
//! consecutive characters and matches at word starts, so `chr` ranks
//! `Chrome` above a name where the same letters are scattered.

use crate::core::app_index::AppEntry;

const MATCH: i64 = 1;
const CONSECUTIVE: i64 = 5;
const WORD_START: i64 = 10;
const GAP: i64 = 1;

/// Returns the indices of every application whose display name fuzzy-matches
/// `query`, paired with its score, highest score first. Ties are ordered by
/// name. Indices point into `apps`, so the caller never clones the index.
///
/// An empty query matches every application with a score of 0.
pub fn filter(apps: &[AppEntry], query: &str) -> Vec<(usize, i64)> {
    let query: Vec<char> = query.chars().collect();

    let mut matches: Vec<(usize, i64)> = apps
        .iter()
        .enumerate()
        .filter_map(|(index, app)| {
            let name: Vec<char> = app.display_name.chars().collect();
            score_name(&name, &query).map(|score| (index, score))
        })
        .collect();

    // A stable sort by score keeps the app index's name order for ties, and
    // the explicit name comparison makes the tie rule independent of caller
    // ordering.
    matches.sort_by(|(a_index, a_score), (b_index, b_score)| {
        b_score.cmp(a_score).then_with(|| {
            apps[*a_index]
                .display_name
                .to_lowercase()
                .cmp(&apps[*b_index].display_name.to_lowercase())
        })
    });
    matches
}

/// Returns the best score for matching `query` as a subsequence of `name`.
fn score_name(name: &[char], query: &[char]) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    if query.len() > name.len() {
        return None;
    }

    // `previous[i]` is the best score for matching the query prefix consumed
    // so far with its last character matched at `name[i]`.
    let mut previous = vec![i64::MIN; name.len()];
    for (i, &name_char) in name.iter().enumerate() {
        if chars_eq_ignore_case(name_char, query[0]) {
            previous[i] = MATCH + word_start_bonus(name, i);
        }
    }

    for &query_char in &query[1..] {
        let mut current = vec![i64::MIN; name.len()];
        // Best `previous[p] + (p + 1) * GAP` for positions p <= i - 2. This
        // lets non-adjacent matches reuse the best earlier alignment while
        // paying one penalty per skipped character.
        let mut best_gapped = i64::MIN;

        for i in 0..name.len() {
            if i >= 2 && previous[i - 2] != i64::MIN {
                best_gapped = best_gapped.max(previous[i - 2] + (i as i64 - 1) * GAP);
            }
            if !chars_eq_ignore_case(name[i], query_char) {
                continue;
            }

            let mut best = i64::MIN;
            if i >= 1 && previous[i - 1] != i64::MIN {
                best = previous[i - 1] + MATCH + CONSECUTIVE;
            }
            if best_gapped != i64::MIN {
                best = best.max(best_gapped - i as i64 * GAP + MATCH);
            }
            if best != i64::MIN {
                current[i] = best + word_start_bonus(name, i);
            }
        }

        previous = current;
    }

    previous
        .into_iter()
        .filter(|score| *score != i64::MIN)
        .max()
}

fn chars_eq_ignore_case(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

fn word_start_bonus(name: &[char], index: usize) -> i64 {
    if is_word_start(name, index) {
        WORD_START
    } else {
        0
    }
}

/// A position starts a word at the beginning of the name, after a separator,
/// or at a camelCase boundary.
fn is_word_start(name: &[char], index: usize) -> bool {
    if index == 0 {
        return true;
    }

    let previous = name[index - 1];
    let current = name[index];
    previous.is_whitespace()
        || matches!(
            previous,
            '-' | '_'
                | '.'
                | '/'
                | '\\'
                | ','
                | ';'
                | ':'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '+'
                | '&'
                | '@'
                | '#'
        )
        || (previous.is_lowercase() && current.is_uppercase())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::core::app_index::{AppSource, LaunchTarget};

    fn app(name: &str) -> AppEntry {
        AppEntry {
            display_name: name.to_string(),
            launch: LaunchTarget::Path(PathBuf::from(format!(r"C:\Apps\{name}.exe"))),
            source: AppSource::StartMenu,
        }
    }

    fn names<'a>(apps: &'a [AppEntry], matches: &[(usize, i64)]) -> Vec<&'a str> {
        matches
            .iter()
            .map(|(index, _)| apps[*index].display_name.as_str())
            .collect()
    }

    #[test]
    fn finds_a_subsequence_within_a_name() {
        let apps = [app("Chrome"), app("Firefox")];

        let results = filter(&apps, "chr");

        assert_eq!(names(&apps, &results), ["Chrome"]);
    }

    #[test]
    fn matching_ignores_case() {
        let apps = [app("Chrome")];

        let results = filter(&apps, "CHR");

        assert_eq!(names(&apps, &results), ["Chrome"]);
    }

    #[test]
    fn chinese_names_match_by_substring() {
        let apps = [app("计算器"), app("记事本")];

        let results = filter(&apps, "计算");

        assert_eq!(names(&apps, &results), ["计算器"]);
    }

    #[test]
    fn no_match_returns_empty() {
        let apps = [app("Chrome")];

        let results = filter(&apps, "xyz");

        assert!(results.is_empty());
    }

    #[test]
    fn consecutive_matches_rank_above_scattered_ones() {
        let apps = [app("Catch Her"), app("Chrome")];

        let results = filter(&apps, "chr");

        assert_eq!(names(&apps, &results), ["Chrome", "Catch Her"]);
    }

    #[test]
    fn word_start_matches_rank_above_mid_word_matches() {
        let apps = [app("School"), app("Chrome")];

        let results = filter(&apps, "ch");

        assert_eq!(names(&apps, &results), ["Chrome", "School"]);
    }

    #[test]
    fn equal_scores_are_ordered_by_name() {
        let apps = [app("Alpine"), app("Alpha")];

        let results = filter(&apps, "al");

        assert_eq!(names(&apps, &results), ["Alpha", "Alpine"]);
    }

    #[test]
    fn results_reference_positions_in_the_source_index() {
        let apps = [app("Chrome"), app("Firefox")];

        let results = filter(&apps, "chr");

        assert_eq!(results[0].0, 0);
    }

    #[test]
    fn an_empty_query_returns_every_app() {
        let apps = [app("Chrome"), app("Firefox")];

        let results = filter(&apps, "");

        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|(_, score)| *score == 0));
    }
}
