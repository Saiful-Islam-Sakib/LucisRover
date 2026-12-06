/// Matches a lowercased name against a lowercased filter.
/// Plain text matches anywhere in the name; `*` and `?` switch to whole-name wildcard matching.
pub fn matches(name: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    if pattern.contains(['*', '?']) {
        wildcard(name, pattern)
    } else {
        name.contains(pattern)
    }
}

fn wildcard(name: &str, pattern: &str) -> bool {
    let (n, p): (Vec<char>, Vec<char>) = (name.chars().collect(), pattern.chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut backtrack: Option<(usize, usize)> = None;
    while i < n.len() {
        if j < p.len() && (p[j] == '?' || p[j] == n[i]) {
            i += 1;
            j += 1;
        } else if j < p.len() && p[j] == '*' {
            backtrack = Some((j, i));
            j += 1;
        } else if let Some((sj, si)) = backtrack {
            j = sj + 1;
            i = si + 1;
            backtrack = Some((sj, si + 1));
        } else {
            return false;
        }
    }
    p[j..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn substring_and_wildcards() {
        assert!(matches("report 2024.docx", "2024"));
        assert!(!matches("report.docx", "pdf"));
        assert!(matches("main.rs", "*.rs"));
        assert!(!matches("main.rs.bak", "*.rs"));
        assert!(matches("img_001.png", "img_??1.*"));
        assert!(matches("a", "*"));
        assert!(!matches("abc", "a?"));
    }
}
