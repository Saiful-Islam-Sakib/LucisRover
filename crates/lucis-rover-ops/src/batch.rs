//! Batch rename: turns rules (find/replace, template, case, numbering) into a previewed list of
//! new names, then into move steps that are safe even when names swap places.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regex::{Regex, RegexBuilder};

use crate::names::{invalid_name_reason, special_name_warning, split_ext};
use crate::step::Step;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Case {
    #[default]
    Keep,
    Lower,
    Upper,
    /// "Holiday Photos 2024"
    Title,
    /// "Holiday photos 2024"
    Sentence,
}

impl Case {
    pub const ALL: [Case; 5] = [
        Case::Keep,
        Case::Lower,
        Case::Upper,
        Case::Title,
        Case::Sentence,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Case::Keep => "Keep",
            Case::Lower => "lowercase",
            Case::Upper => "UPPERCASE",
            Case::Title => "Title Case",
            Case::Sentence => "Sentence case",
        }
    }

    fn apply(self, s: &str) -> String {
        match self {
            Case::Keep => s.to_owned(),
            Case::Lower => s.to_lowercase(),
            Case::Upper => s.to_uppercase(),
            Case::Title => {
                let mut out = String::with_capacity(s.len());
                let mut start = true;
                for c in s.chars() {
                    if start {
                        out.extend(c.to_uppercase());
                    } else {
                        out.extend(c.to_lowercase());
                    }
                    start = !c.is_alphanumeric() && c != '\'';
                }
                out
            }
            Case::Sentence => {
                let lower = s.to_lowercase();
                let mut chars = lower.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect(),
                    None => lower,
                }
            }
        }
    }
}

/// Which part of the name find/replace looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    Name,
    Extension,
    Both,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::Name, Scope::Extension, Scope::Both];

    pub fn label(self) -> &'static str {
        match self {
            Scope::Name => "Name only",
            Scope::Extension => "Extension only",
            Scope::Both => "Name and extension",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rules {
    pub find: String,
    pub replace: String,
    pub regex: bool,
    pub match_case: bool,
    pub scope: Scope,
    /// New name without extension; tokens `{name}`, `{n}`, `{n:3}` (zero-padded), `{date}`,
    /// `{parent}`. `{name}` is the name after find/replace.
    pub template: String,
    pub case: Case,
    /// Replaces the extension (without the dot) when set; empty removes it.
    pub new_ext: Option<String>,
    pub ext_lower: bool,
    pub start: i64,
    pub step: i64,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            find: String::new(),
            replace: String::new(),
            regex: false,
            match_case: false,
            scope: Scope::Name,
            template: "{name}".into(),
            case: Case::Keep,
            new_ext: None,
            ext_lower: false,
            start: 1,
            step: 1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub path: PathBuf,
    pub is_dir: bool,
    /// Modification date as `YYYY-MM-DD` for `{date}`.
    pub date: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Unchanged,
    Ok,
    Invalid(&'static str),
    /// Another item in the batch gets the same name.
    Duplicate,
    /// A file that isn't being renamed already has this name.
    Exists,
}

impl Status {
    pub fn message(&self) -> &'static str {
        match self {
            Status::Unchanged => "Unchanged",
            Status::Ok => "",
            Status::Invalid(r) => r,
            Status::Duplicate => "Two items would get this name",
            Status::Exists => "Something with this name already exists",
        }
    }

    pub fn is_problem(&self) -> bool {
        !matches!(self, Status::Unchanged | Status::Ok)
    }
}

#[derive(Debug, Clone)]
pub struct Preview {
    pub src: PathBuf,
    pub old: String,
    pub new: String,
    pub status: Status,
}

/// Compiles the find pattern. Errors are the regex message for the UI.
fn matcher(r: &Rules) -> Result<Option<Regex>, String> {
    if r.find.is_empty() {
        return Ok(None);
    }
    let pattern = if r.regex {
        r.find.clone()
    } else {
        regex::escape(&r.find)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!r.match_case)
        .build()
        .map(Some)
        .map_err(|e| e.to_string())
}

fn replace(re: &Option<Regex>, text: &str, with: &str, regex: bool) -> String {
    match re {
        Some(re) if regex => re.replace_all(text, with).into_owned(),
        Some(re) => re.replace_all(text, regex::NoExpand(with)).into_owned(),
        None => text.to_owned(),
    }
}

fn expand(template: &str, name: &str, n: i64, item: &Item) -> String {
    let mut out = String::with_capacity(template.len() + name.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let token = &after[..close];
        let parent = || {
            item.path
                .parent()
                .and_then(Path::file_name)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        match token {
            "name" => out.push_str(name),
            "n" => out.push_str(&n.to_string()),
            "date" => out.push_str(&item.date),
            "parent" => out.push_str(&parent()),
            t if t.starts_with("n:") && t[2..].parse::<usize>().is_ok() => {
                let width = t[2..].parse::<usize>().unwrap_or(0).min(12);
                let sign = if n < 0 { "-" } else { "" };
                out.push_str(&format!("{sign}{:0width$}", n.unsigned_abs()));
            }
            _ => out.push_str(&rest[open..open + close + 2]),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// New names for `items` in order. `exists` says whether a name is taken in the item's folder by
/// something outside the batch.
pub fn preview(
    items: &[Item],
    rules: &Rules,
    exists: &dyn Fn(&Path) -> bool,
) -> Result<Vec<Preview>, String> {
    let re = matcher(rules)?;
    let mut out: Vec<Preview> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let old = item
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (stem, ext) = split_ext(&old, item.is_dir);
            let ext = ext.strip_prefix('.').unwrap_or(ext);
            let (stem, mut ext) = match rules.scope {
                Scope::Name => (
                    replace(&re, stem, &rules.replace, rules.regex),
                    ext.to_owned(),
                ),
                Scope::Extension => (
                    stem.to_owned(),
                    replace(&re, ext, &rules.replace, rules.regex),
                ),
                Scope::Both => {
                    let whole = replace(&re, &old, &rules.replace, rules.regex);
                    let (s, e) = split_ext(&whole, item.is_dir);
                    (s.to_owned(), e.strip_prefix('.').unwrap_or(e).to_owned())
                }
            };
            let n = rules
                .start
                .saturating_add(rules.step.saturating_mul(i as i64));
            let template = if rules.template.trim().is_empty() {
                "{name}"
            } else {
                &rules.template
            };
            let stem = rules.case.apply(&expand(template, &stem, n, item));
            if !item.is_dir {
                if let Some(new_ext) = &rules.new_ext {
                    ext = new_ext.trim_start_matches('.').to_owned();
                }
                if rules.ext_lower {
                    ext = ext.to_lowercase();
                }
            }
            let new = if ext.is_empty() {
                stem
            } else {
                format!("{stem}.{ext}")
            };
            let status = if new == old {
                Status::Unchanged
            } else if let Some(r) = invalid_name_reason(&new).or_else(|| special_name_warning(&new))
            {
                Status::Invalid(r)
            } else {
                Status::Ok
            };
            Preview {
                src: item.path.clone(),
                old,
                new,
                status,
            }
        })
        .collect();

    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let sources: HashMap<String, usize> = out
        .iter()
        .enumerate()
        .map(|(i, p)| (key(&p.src), i))
        .collect();
    let mut targets: HashMap<String, usize> = HashMap::new();
    for p in &out {
        if !p.status.is_problem() {
            *targets.entry(key(&target(p))).or_default() += 1;
        }
    }
    for p in &mut out {
        if p.status != Status::Ok {
            continue;
        }
        let dst = target(p);
        let k = key(&dst);
        if targets.get(&k).copied().unwrap_or(0) > 1 {
            p.status = Status::Duplicate;
        } else if !sources.contains_key(&k) && exists(&dst) {
            p.status = Status::Exists;
        }
    }
    // An item whose target is the current name of a failing item can't proceed either.
    loop {
        let blocked: Vec<String> = out
            .iter()
            .filter(|p| p.status.is_problem())
            .map(|p| key(&p.src))
            .collect();
        let mut changed = false;
        for p in &mut out {
            if p.status == Status::Ok && blocked.contains(&key(&target(p))) {
                p.status = Status::Exists;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    Ok(out)
}

fn target(p: &Preview) -> PathBuf {
    p.src.with_file_name(&p.new)
}

/// Move steps for the renames marked `Ok`. When a new name is another item's current name, every
/// item first moves to a temporary name so swaps and shifts ("1→2, 2→3") work.
pub fn steps(previews: &[Preview], salt: u64) -> Vec<Step> {
    let ok: Vec<&Preview> = previews.iter().filter(|p| p.status == Status::Ok).collect();
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let sources: Vec<String> = ok.iter().map(|p| key(&p.src)).collect();
    let chained = ok.iter().any(|p| {
        let t = key(&target(p));
        t != key(&p.src) && sources.contains(&t)
    });
    let mv = |src: PathBuf, dst: PathBuf| Step::Move { src, dst, size: 0 };
    if !chained {
        return ok.iter().map(|p| mv(p.src.clone(), target(p))).collect();
    }
    let temp: Vec<PathBuf> = ok
        .iter()
        .enumerate()
        .map(|(i, p)| p.src.with_file_name(format!(".rename-{salt:x}-{i}.tmp")))
        .collect();
    ok.iter()
        .zip(&temp)
        .map(|(p, t)| mv(p.src.clone(), t.clone()))
        .chain(ok.iter().zip(&temp).map(|(p, t)| mv(t.clone(), target(p))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(names: &[&str]) -> Vec<Item> {
        names
            .iter()
            .map(|n| Item {
                path: PathBuf::from(r"C:\d").join(n),
                is_dir: !n.contains('.'),
                date: "2024-05-06".into(),
            })
            .collect()
    }

    fn names(items: &[Item], rules: &Rules) -> Vec<String> {
        preview(items, rules, &|_| false)
            .unwrap()
            .into_iter()
            .map(|p| p.new)
            .collect()
    }

    #[test]
    fn find_replace_template_and_numbering() {
        let it = items(&["IMG_001.JPG", "IMG_002.JPG"]);
        let rules = Rules {
            find: "img_".into(),
            replace: "".into(),
            template: "Trip {n:2} - {name} {date}".into(),
            ext_lower: true,
            start: 9,
            ..Rules::default()
        };
        assert_eq!(
            names(&it, &rules),
            [
                "Trip 09 - 001 2024-05-06.jpg",
                "Trip 10 - 002 2024-05-06.jpg"
            ]
        );
    }

    #[test]
    fn regex_groups_and_case() {
        let it = items(&["2024_report.txt"]);
        let rules = Rules {
            find: r"(\d+)_(\w+)".into(),
            replace: "$2 $1".into(),
            regex: true,
            case: Case::Title,
            ..Rules::default()
        };
        assert_eq!(names(&it, &rules), ["Report 2024.txt"]);
        let bad = Rules {
            find: "(".into(),
            regex: true,
            ..Rules::default()
        };
        assert!(preview(&it, &bad, &|_| false).is_err());
    }

    #[test]
    fn literal_replace_ignores_dollar_and_extension_scope() {
        let it = items(&["a.jpeg"]);
        let rules = Rules {
            find: "a".into(),
            replace: "$1x".into(),
            ..Rules::default()
        };
        assert_eq!(names(&it, &rules), ["$1x.jpeg"]);
        let ext = Rules {
            find: "jpeg".into(),
            replace: "jpg".into(),
            scope: Scope::Extension,
            ..Rules::default()
        };
        assert_eq!(names(&it, &ext), ["a.jpg"]);
    }

    #[test]
    fn detects_duplicates_existing_and_invalid() {
        let it = items(&["a.txt", "b.txt", "c.txt"]);
        let rules = Rules {
            template: "same".into(),
            ..Rules::default()
        };
        let p = preview(&it, &rules, &|_| false).unwrap();
        assert!(p.iter().all(|p| p.status == Status::Duplicate));
        let one = Rules {
            find: "a".into(),
            replace: "x".into(),
            ..Rules::default()
        };
        let p = preview(&it, &one, &|p| p.ends_with("x.txt")).unwrap();
        assert_eq!(p[0].status, Status::Exists);
        assert_eq!(p[1].status, Status::Unchanged);
        let bad = Rules {
            find: "a".into(),
            replace: "?".into(),
            ..Rules::default()
        };
        assert!(matches!(
            preview(&it, &bad, &|_| false).unwrap()[0].status,
            Status::Invalid(_)
        ));
    }

    #[test]
    fn swaps_go_through_temporary_names() {
        let it = items(&["a.txt", "b.txt"]);
        let rules = Rules {
            find: "^(a|b)$".into(),
            replace: "${1}x".into(),
            regex: true,
            ..Rules::default()
        };
        // No chain: direct moves.
        let p = preview(&it, &rules, &|_| false).unwrap();
        assert_eq!(steps(&p, 7).len(), 2);
        // a→b, b→a: the target of each is the other's current name.
        let mut p = p;
        p[0].new = "b.txt".into();
        p[1].new = "a.txt".into();
        let s = steps(&p, 7);
        assert_eq!(s.len(), 4);
        let Step::Move { dst, .. } = &s[0] else {
            panic!()
        };
        assert!(dst.to_string_lossy().contains(".rename-7-0.tmp"));
    }

    #[test]
    fn shift_onto_a_blocked_item_is_blocked() {
        let it = items(&["1.txt", "2.txt"]);
        let rules = Rules {
            template: "{n}".into(),
            start: 2,
            ..Rules::default()
        };
        let p = preview(&it, &rules, &|p| p.ends_with("3.txt")).unwrap();
        assert_eq!(p[1].status, Status::Exists);
        assert_eq!(p[0].status, Status::Exists);
        let p = preview(&it, &rules, &|_| false).unwrap();
        assert_eq!(steps(&p, 1).len(), 4);
    }
    #[test]
    fn case_only_change_is_ok() {
        let it = items(&["photo.JPG"]);
        let rules = Rules {
            case: Case::Upper,
            ..Rules::default()
        };
        let p = preview(&it, &rules, &|_| true).unwrap();
        assert_eq!(p[0].new, "PHOTO.JPG");
        assert_eq!(p[0].status, Status::Ok);
    }
}
