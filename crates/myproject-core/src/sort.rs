use std::cmp::Ordering;

use crate::entry::Entry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Modified,
    Type,
    Size,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortSpec {
    pub key: SortKey,
    pub ascending: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            ascending: true,
        }
    }
}

impl SortSpec {
    /// Clicking a column header: same key flips direction, new key starts ascending.
    pub fn toggled(self, key: SortKey) -> Self {
        if self.key == key {
            Self {
                key,
                ascending: !self.ascending,
            }
        } else {
            Self {
                key,
                ascending: true,
            }
        }
    }
}

/// Natural ("human") order: digit runs compare numerically, so `file2` < `file10`.
/// Compares characters as given; pass pre-lowercased strings for case-insensitive order.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let da = take_digits(&mut a);
                let db = take_digits(&mut b);
                let (ta, tb) = (da.trim_start_matches('0'), db.trim_start_matches('0'));
                let ord = ta
                    .len()
                    .cmp(&tb.len())
                    .then_with(|| ta.cmp(tb))
                    .then_with(|| da.len().cmp(&db.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(&y);
                }
                a.next();
                b.next();
            }
        }
    }
}

fn take_digits(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut s = String::new();
    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
        s.push(c);
        it.next();
    }
    s
}

/// Folders always come first regardless of direction; ties fall back to name, then raw name for a total order.
pub fn compare(a: &Entry, b: &Entry, spec: SortSpec) -> Ordering {
    let by_name = || natural_cmp(&a.sort_name, &b.sort_name).then_with(|| a.name.cmp(&b.name));
    let primary = match spec.key {
        SortKey::Name => by_name(),
        SortKey::Modified => a.modified.cmp(&b.modified),
        SortKey::Type => a.extension.cmp(&b.extension),
        SortKey::Size => a.size.cmp(&b.size),
    };
    let primary = if spec.ascending {
        primary
    } else {
        primary.reverse()
    };
    b.is_dir.cmp(&a.is_dir).then(primary).then_with(by_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry(name: &str, is_dir: bool, size: u64) -> Entry {
        Entry {
            name: name.into(),
            display_name: name.into(),
            sort_name: name.to_lowercase(),
            extension: name
                .rsplit_once('.')
                .map(|(_, e)| e.to_lowercase())
                .unwrap_or_default(),
            path: PathBuf::from(name),
            is_dir,
            is_link: false,
            hidden: false,
            system: false,
            readonly: false,
            size: (!is_dir).then_some(size),
            modified: None,
        }
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["file10", "file2", "file1", "file02", "a", "file"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["a", "file", "file1", "file2", "file02", "file10"]);
    }

    #[test]
    fn folders_first_in_both_directions() {
        let mut v = [
            entry("b.txt", false, 5),
            entry("Zdir", true, 0),
            entry("a.txt", false, 9),
            entry("adir", true, 0),
        ];
        let spec = SortSpec {
            key: SortKey::Size,
            ascending: false,
        };
        v.sort_by(|a, b| compare(a, b, spec));
        let names: Vec<_> = v.iter().map(|e| e.display_name.as_str()).collect();
        assert_eq!(names, ["adir", "Zdir", "a.txt", "b.txt"]);
        let spec = spec.toggled(SortKey::Size);
        assert!(spec.ascending);
        v.sort_by(|a, b| compare(a, b, spec));
        assert_eq!(v[2].display_name, "b.txt");
    }
}
