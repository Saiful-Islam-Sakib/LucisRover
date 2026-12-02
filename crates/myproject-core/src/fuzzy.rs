//! Small fuzzy matcher for the command palette and go-to lists.

/// Scores `candidate` against `query`; `None` if it doesn't match. Higher is better.
///
/// Every whitespace-separated word of the query (in any order) must appear as a case-insensitive
/// subsequence. Matches at word starts and runs of consecutive characters score higher.
pub fn score(query: &str, candidate: &str) -> Option<i32> {
    let cand: Vec<char> = candidate.chars().flat_map(char::to_lowercase).collect();
    let mut total = 0;
    for word in query.split_whitespace() {
        total += score_word(word, &cand)?;
    }
    // Prefer shorter candidates when everything else is equal.
    Some(total * 4 - cand.len().min(200) as i32)
}

fn score_word(word: &str, cand: &[char]) -> Option<i32> {
    let word: Vec<char> = word.chars().flat_map(char::to_lowercase).collect();
    // Try each position where the first character occurs and keep the best greedy match,
    // so "doc" prefers "My Documents" (word start) over "a_d_o_c".
    let mut best = None;
    for start in (0..cand.len()).filter(|&i| cand[i] == word[0]) {
        if let Some(s) = greedy(&word, cand, start) {
            best = best.max(Some(s));
        }
    }
    best
}

fn greedy(word: &[char], cand: &[char], start: usize) -> Option<i32> {
    let mut score = 0;
    let mut pos = start;
    let mut prev: Option<usize> = None;
    for &c in word {
        while pos < cand.len() && cand[pos] != c {
            pos += 1;
        }
        if pos == cand.len() {
            return None;
        }
        score += 1;
        if is_boundary(cand, pos) {
            score += 8;
        }
        match prev {
            Some(p) if p + 1 == pos => score += 10,
            Some(p) => score -= ((pos - p - 1) as i32 + 3).min(10),
            None => score -= (pos as i32).min(10) / 2,
        }
        prev = Some(pos);
        pos += 1;
    }
    Some(score)
}

fn is_boundary(cand: &[char], i: usize) -> bool {
    i == 0 || matches!(cand[i - 1], ' ' | '\\' | '/' | '_' | '-' | '.' | ':' | '(')
}

/// Returns the indices of `candidates` that match, best first (stable for equal scores).
pub fn rank<'a>(query: &str, candidates: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
    let mut scored: Vec<(i32, usize)> = candidates
        .into_iter()
        .enumerate()
        .filter_map(|(i, c)| score(query, c).map(|s| (s, i)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_and_ranking() {
        assert!(score("", "anything").is_some());
        assert!(score("nt", "New tab").is_some());
        assert!(score("tn", "New tab").is_none());
        assert!(score("NEW", "new tab").is_some(), "case-insensitive");
        assert!(score("win sys", r"C:\Windows\System32").is_some());
        assert!(
            score("sys win", r"C:\Windows\System32").is_some(),
            "words in any order"
        );
        assert!(score("win xyz", r"C:\Windows\System32").is_none());

        let items = [
            "Close tab",
            "New tab",
            "Reopen closed tab",
            "Toggle hidden files",
        ];
        assert_eq!(rank("nt", items)[0], 1, "word starts win");
        assert_eq!(rank("tab", items).len(), 3);

        let paths = [r"C:\a_d_o_c", r"C:\Users\me\Documents"];
        assert_eq!(rank("doc", paths)[0], 1);
        assert_eq!(rank("hid", items), [3]);
    }
}
