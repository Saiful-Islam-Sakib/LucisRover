//! Everything-style search syntax.
//!
//! - Space = AND, `|` = OR (binds tighter than AND), `!` = NOT, `< >` = grouping, `"…"` = literal.
//! - Plain text matches anywhere in the name; text with `\` matches the full path.
//! - `*` and `?` wildcards match the whole name (or path).
//! - Modifiers: `case:`, `nocase:`, `path:`, `wfn:`/`wholefilename:`, `regex:`, `file:`, `folder:`.
//! - Functions: `ext:a;b`, `size:`, `dm:`/`datemodified:`, `dc:`/`datecreated:`,
//!   `parent:`/`infolder:`.
//! - Sizes: `size:>1mb`, `size:10kb..2mb`, `size:empty|tiny|small|medium|large|huge|gigantic`.
//! - Dates: `dm:today`, `dm:lastweek`, `dm:2024`, `dm:2024-03..2024-05`, `dm:>2024-01-15`,
//!   `dm:last3days`.

use std::borrow::Cow;

use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone};
use regex::Regex;

/// What a query looks at. Implementations compute paths and metadata lazily.
pub trait Item {
    fn name(&self) -> &str;
    fn is_dir(&self) -> bool;
    /// The full path, e.g. `C:\Users\me\file.txt`.
    fn path(&mut self) -> &str;
    fn size(&mut self) -> Option<u64>;
    /// Seconds since 1970 (UTC).
    fn modified(&mut self) -> Option<i64>;
    fn created(&mut self) -> Option<i64>;
}

#[derive(Debug)]
pub struct Query {
    root: Node,
}

#[derive(Debug)]
enum Node {
    All,
    And(Vec<Node>),
    Or(Vec<Node>),
    Not(Box<Node>),
    Term(Term),
}

#[derive(Debug)]
struct Term {
    pred: Pred,
    case: bool,
    path: bool,
}

#[derive(Debug)]
enum Pred {
    Text(String),
    Whole(String),
    Wild(Wild),
    Regex(Regex),
    Ext(Vec<String>),
    Size(Option<u64>, Option<u64>),
    Modified(Option<i64>, Option<i64>),
    Created(Option<i64>, Option<i64>),
    Kind { dir: bool },
    Parent(String),
}

impl Query {
    pub fn parse(text: &str) -> Result<Query, String> {
        let tokens = lex(text);
        let mut p = Parser { tokens, pos: 0 };
        let root = p.and()?;
        if p.pos < p.tokens.len() {
            return Err("Unmatched '>'".into());
        }
        Ok(Query { root })
    }

    /// True when the query has no conditions (matches everything).
    pub fn is_empty(&self) -> bool {
        matches!(self.root, Node::All)
    }

    pub fn matches(&self, item: &mut impl Item) -> bool {
        eval(&self.root, item)
    }
}

// ---- lexer ------------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Tok {
    Word(String),
    Or,
    Not,
    Open,
    Close,
}

fn lex(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut has_word = false;
    let flush = |word: &mut String, has_word: &mut bool, out: &mut Vec<Tok>| {
        if *has_word {
            out.push(Tok::Word(std::mem::take(word)));
            *has_word = false;
        }
    };
    for c in text.chars() {
        if quoted {
            if c == '"' {
                quoted = false;
            } else {
                word.push(c);
            }
            continue;
        }
        // `<` and `>` right after `:` or another comparison sign belong to the word (size:>1mb).
        let comparison = matches!(word.chars().last(), Some(':' | '<' | '>' | '='));
        match c {
            '"' => {
                quoted = true;
                has_word = true;
            }
            c if c.is_whitespace() => flush(&mut word, &mut has_word, &mut out),
            '|' => {
                flush(&mut word, &mut has_word, &mut out);
                out.push(Tok::Or);
            }
            '!' if !has_word => out.push(Tok::Not),
            '<' if !has_word => out.push(Tok::Open),
            '>' if has_word && !comparison => {
                flush(&mut word, &mut has_word, &mut out);
                out.push(Tok::Close);
            }
            '>' if !has_word => out.push(Tok::Close),
            c => {
                word.push(c);
                has_word = true;
            }
        }
    }
    flush(&mut word, &mut has_word, &mut out);
    out
}

// ---- parser -----------------------------------------------------------------------------------

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    fn and(&mut self) -> Result<Node, String> {
        let mut parts = Vec::new();
        while let Some(t) = self.peek() {
            if *t == Tok::Close {
                break;
            }
            if *t == Tok::Or {
                // A stray `|` (e.g. at the start) is ignored, like Everything does.
                self.pos += 1;
                continue;
            }
            parts.push(self.or()?);
        }
        Ok(simplify(parts, Node::And))
    }

    fn or(&mut self) -> Result<Node, String> {
        let mut parts = vec![self.unary()?];
        while self.peek() == Some(&Tok::Or) {
            self.pos += 1;
            match self.peek() {
                None | Some(Tok::Close) => break,
                _ => parts.push(self.unary()?),
            }
        }
        Ok(simplify(parts, Node::Or))
    }

    fn unary(&mut self) -> Result<Node, String> {
        match self.tokens.get(self.pos) {
            Some(Tok::Not) => {
                self.pos += 1;
                if self.peek().is_none() {
                    return Ok(Node::All);
                }
                Ok(Node::Not(Box::new(self.unary()?)))
            }
            Some(Tok::Open) => {
                self.pos += 1;
                let inner = self.and()?;
                if self.peek() == Some(&Tok::Close) {
                    self.pos += 1;
                }
                Ok(inner)
            }
            Some(Tok::Word(w)) => {
                let w = w.clone();
                self.pos += 1;
                term(&w)
            }
            _ => Ok(Node::All),
        }
    }
}

fn simplify(mut parts: Vec<Node>, wrap: fn(Vec<Node>) -> Node) -> Node {
    parts.retain(|n| !matches!(n, Node::All));
    match parts.len() {
        0 => Node::All,
        1 => parts.pop().unwrap(),
        _ => {
            // Cheap name tests first so expensive path/metadata checks run on fewer items.
            parts.sort_by_key(cost);
            wrap(parts)
        }
    }
}

fn cost(n: &Node) -> u8 {
    match n {
        Node::Term(t) => match (&t.pred, t.path) {
            (Pred::Kind { .. }, _) => 0,
            (Pred::Ext(_), _) => 1,
            (_, true) | (Pred::Parent(_), _) => 4,
            (Pred::Size(..) | Pred::Modified(..) | Pred::Created(..), _) => 5,
            _ => 2,
        },
        _ => 3,
    }
}

fn term(word: &str) -> Result<Node, String> {
    let mut case = false;
    let mut path = false;
    let mut whole = false;
    let mut regex = false;
    let mut kind = None;
    let mut rest = word;
    while let Some((head, tail)) = rest.split_once(':') {
        let head_l = head.to_ascii_lowercase();
        match head_l.as_str() {
            "case" => case = true,
            "nocase" => case = false,
            "path" => path = true,
            "nopath" => path = false,
            "wfn" | "wholefilename" => whole = true,
            "regex" => regex = true,
            "file" | "files" => kind = Some(false),
            "folder" | "folders" => kind = Some(true),
            "ext" => return Ok(and_kind(kind, Pred::Ext(ext_list(tail)), case, path)),
            "size" => {
                let (lo, hi) = size_range(tail)?;
                return Ok(and_kind(kind, Pred::Size(lo, hi), case, path));
            }
            "dm" | "datemodified" => {
                let (lo, hi) = date_range(tail)?;
                return Ok(and_kind(kind, Pred::Modified(lo, hi), case, path));
            }
            "dc" | "datecreated" => {
                let (lo, hi) = date_range(tail)?;
                return Ok(and_kind(kind, Pred::Created(lo, hi), case, path));
            }
            "parent" | "infolder" => {
                let p = tail.trim_end_matches('\\').to_lowercase();
                return Ok(and_kind(kind, Pred::Parent(p), case, path));
            }
            _ => break,
        }
        rest = tail;
    }
    if rest.is_empty() {
        return Ok(match kind {
            Some(dir) => Node::Term(Term {
                pred: Pred::Kind { dir },
                case,
                path,
            }),
            None => Node::All,
        });
    }
    let pred = if regex {
        let re = regex::RegexBuilder::new(rest)
            .case_insensitive(!case)
            .build()
            .map_err(|e| format!("Invalid regex: {e}"))?;
        Pred::Regex(re)
    } else {
        if rest.contains('\\') {
            path = true;
        }
        let text = if case {
            rest.to_owned()
        } else {
            rest.to_lowercase()
        };
        if text.contains(['*', '?']) {
            // A relative path pattern may match below any folder: src\*.rs finds C:\x\src\a.rs.
            let text = if path && !is_absolute(&text) && !text.starts_with('*') {
                if text.starts_with('\\') {
                    format!("*{text}")
                } else {
                    format!("*\\{text}")
                }
            } else {
                text
            };
            Pred::Wild(Wild::new(&text))
        } else if whole {
            Pred::Whole(text)
        } else {
            Pred::Text(text)
        }
    };
    Ok(and_kind(kind, pred, case, path))
}

fn and_kind(kind: Option<bool>, pred: Pred, case: bool, path: bool) -> Node {
    let t = Node::Term(Term { pred, case, path });
    match kind {
        Some(dir) => Node::And(vec![
            Node::Term(Term {
                pred: Pred::Kind { dir },
                case: false,
                path: false,
            }),
            t,
        ]),
        None => t,
    }
}

fn ext_list(s: &str) -> Vec<String> {
    s.split([';', ','])
        .map(|e| e.trim().trim_start_matches('.').to_lowercase())
        .filter(|e| !e.is_empty())
        .collect()
}

// ---- values -----------------------------------------------------------------------------------

/// `>`, `>=`, `<`, `<=`, `=`, or a range `a..b` / `a-b` around values parsed by `f`.
/// `f` returns the inclusive start and exclusive end of what a single value covers.
fn range<T: Copy>(
    s: &str,
    f: impl Fn(&str) -> Result<(T, T), String>,
) -> Result<(Option<T>, Option<T>), String> {
    let s = s.trim();
    if let Some(v) = s.strip_prefix(">=") {
        return Ok((Some(f(v)?.0), None));
    }
    if let Some(v) = s.strip_prefix("<=") {
        return Ok((None, Some(f(v)?.1)));
    }
    if let Some(v) = s.strip_prefix('>') {
        return Ok((Some(f(v)?.1), None));
    }
    if let Some(v) = s.strip_prefix('<') {
        return Ok((None, Some(f(v)?.0)));
    }
    let s = s.strip_prefix('=').unwrap_or(s);
    if let Some((a, b)) = s.split_once("..") {
        let lo = if a.is_empty() { None } else { Some(f(a)?.0) };
        let hi = if b.is_empty() { None } else { Some(f(b)?.1) };
        return Ok((lo, hi));
    }
    let (lo, hi) = f(s)?;
    Ok((Some(lo), Some(hi)))
}

fn size_range(s: &str) -> Result<(Option<u64>, Option<u64>), String> {
    const K: u64 = 1024;
    const M: u64 = K * K;
    let named = match s.trim().to_ascii_lowercase().as_str() {
        "empty" => Some((0, 1)),
        "tiny" => Some((0, 10 * K + 1)),
        "small" => Some((10 * K + 1, 100 * K + 1)),
        "medium" => Some((100 * K + 1, M + 1)),
        "large" => Some((M + 1, 16 * M + 1)),
        "huge" => Some((16 * M + 1, 128 * M + 1)),
        "gigantic" => Some((128 * M + 1, u64::MAX)),
        _ => None,
    };
    if let Some((lo, hi)) = named {
        return Ok((Some(lo), Some(hi)));
    }
    // Sizes are exact numbers: a single value covers [n, n + 1).
    range(s, |v| size_value(v).map(|n| (n, n.saturating_add(1))))
}

fn size_value(v: &str) -> Result<u64, String> {
    let v = v.trim().to_ascii_lowercase();
    let split = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let n: f64 = num.parse().map_err(|_| format!("Invalid size: {v}"))?;
    let mult: u64 = match unit.trim() {
        "" | "b" | "bytes" => 1,
        "k" | "kb" => 1 << 10,
        "m" | "mb" => 1 << 20,
        "g" | "gb" => 1 << 30,
        "t" | "tb" => 1 << 40,
        other => return Err(format!("Unknown size unit: {other}")),
    };
    Ok((n * mult as f64) as u64)
}

fn date_range(s: &str) -> Result<(Option<i64>, Option<i64>), String> {
    range(s, date_value)
}

fn local_ts(d: NaiveDate) -> i64 {
    Local
        .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .map(|t| t.timestamp())
        .unwrap_or_else(|| d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp())
}

fn month_start(y: i32, m: u32) -> NaiveDate {
    let (y, m) = if m > 12 { (y + 1, m - 12) } else { (y, m) };
    NaiveDate::from_ymd_opt(y, m, 1).unwrap()
}

/// A date keyword or literal as `[start, end)` in seconds.
fn date_value(v: &str) -> Result<(i64, i64), String> {
    let v = v.trim().to_ascii_lowercase();
    let now = Local::now();
    let today = now.date_naive();
    let day = |d: NaiveDate, n: i64| (local_ts(d), local_ts(d + Duration::days(n)));
    let week_start = today - Duration::days(today.weekday().num_days_from_monday() as i64);
    let this_month = month_start(today.year(), today.month());
    let last_month = if today.month() == 1 {
        month_start(today.year() - 1, 12)
    } else {
        month_start(today.year(), today.month() - 1)
    };
    let year = |y: i32| {
        (
            local_ts(NaiveDate::from_ymd_opt(y, 1, 1).unwrap()),
            local_ts(NaiveDate::from_ymd_opt(y + 1, 1, 1).unwrap()),
        )
    };
    let tomorrow = local_ts(today + Duration::days(1));
    let past = |d: Duration| ((now - d).timestamp(), tomorrow);
    Ok(match v.as_str() {
        "today" => day(today, 1),
        "yesterday" => day(today - Duration::days(1), 1),
        "thisweek" => day(week_start, 7),
        "lastweek" => day(week_start - Duration::days(7), 7),
        "thismonth" => (
            local_ts(this_month),
            local_ts(month_start(today.year(), today.month() + 1)),
        ),
        "lastmonth" => (local_ts(last_month), local_ts(this_month)),
        "thisyear" => year(today.year()),
        "lastyear" => year(today.year() - 1),
        "pastweek" => past(Duration::days(7)),
        "pastmonth" => past(Duration::days(30)),
        "pastyear" => past(Duration::days(365)),
        _ => {
            if let Some(n) = v.strip_prefix("last").or_else(|| v.strip_prefix("past")) {
                let split = n.find(|c: char| !c.is_ascii_digit()).unwrap_or(n.len());
                let (num, unit) = n.split_at(split);
                let num: i64 = num.parse().map_err(|_| format!("Invalid date: {v}"))?;
                let d = match unit.trim_end_matches('s') {
                    "min" | "minute" => Duration::minutes(num),
                    "hour" => Duration::hours(num),
                    "day" => Duration::days(num),
                    "week" => Duration::weeks(num),
                    "month" => Duration::days(30 * num),
                    "year" => Duration::days(365 * num),
                    _ => return Err(format!("Invalid date: {v}")),
                };
                return Ok(past(d));
            }
            let parts: Vec<&str> = v.split(['-', '/', '.']).collect();
            let num = |i: usize| -> Result<u32, String> {
                parts[i].parse().map_err(|_| format!("Invalid date: {v}"))
            };
            match parts.len() {
                1 => year(num(0)? as i32),
                2 => {
                    let (y, m) = (num(0)? as i32, num(1)?);
                    if !(1..=12).contains(&m) {
                        return Err(format!("Invalid date: {v}"));
                    }
                    (local_ts(month_start(y, m)), local_ts(month_start(y, m + 1)))
                }
                3 => {
                    let d = NaiveDate::from_ymd_opt(num(0)? as i32, num(1)?, num(2)?)
                        .ok_or_else(|| format!("Invalid date: {v}"))?;
                    day(d, 1)
                }
                _ => return Err(format!("Invalid date: {v}")),
            }
        }
    })
}

// ---- evaluation -------------------------------------------------------------------------------

fn eval(node: &Node, item: &mut impl Item) -> bool {
    match node {
        Node::All => true,
        Node::And(v) => v.iter().all(|n| eval(n, item)),
        Node::Or(v) => v.iter().any(|n| eval(n, item)),
        Node::Not(n) => !eval(n, item),
        Node::Term(t) => eval_term(t, item),
    }
}

fn lower(s: &str) -> Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase() || !b.is_ascii()) {
        Cow::Owned(s.to_lowercase())
    } else {
        Cow::Borrowed(s)
    }
}

fn in_range<T: PartialOrd>(v: Option<T>, lo: &Option<T>, hi: &Option<T>) -> bool {
    v.is_some_and(|v| lo.as_ref().is_none_or(|lo| v >= *lo) && hi.as_ref().is_none_or(|hi| v < *hi))
}

fn eval_term(t: &Term, item: &mut impl Item) -> bool {
    match &t.pred {
        Pred::Kind { dir } => item.is_dir() == *dir,
        Pred::Ext(list) => {
            !item.is_dir()
                && item
                    .name()
                    .rsplit_once('.')
                    .is_some_and(|(_, e)| list.iter().any(|x| x.eq_ignore_ascii_case(e)))
        }
        Pred::Size(lo, hi) => !item.is_dir() && in_range(item.size(), lo, hi),
        Pred::Modified(lo, hi) => in_range(item.modified(), lo, hi),
        Pred::Created(lo, hi) => in_range(item.created(), lo, hi),
        Pred::Parent(p) => {
            let path = item.path();
            path.rsplit_once('\\')
                .is_some_and(|(parent, _)| lower(parent.trim_end_matches('\\')) == p.as_str())
        }
        Pred::Regex(re) => {
            let s = if t.path { item.path() } else { item.name() };
            re.is_match(s)
        }
        pred => {
            let case = t.case;
            let hay: &str = if t.path { item.path() } else { item.name() };
            let hay = if case { Cow::Borrowed(hay) } else { lower(hay) };
            match pred {
                Pred::Text(n) => hay.contains(n.as_str()),
                Pred::Whole(n) => *hay == **n,
                Pred::Wild(w) => w.matches(&hay),
                _ => false,
            }
        }
    }
}

fn is_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with(r"\\") || b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// A compiled wildcard pattern. Without `?` it's matched as literal pieces between the stars
/// (prefix, in-order middles, suffix) — no per-item allocation.
#[derive(Debug)]
pub(crate) struct Wild {
    chars: Vec<char>,
    parts: Option<Vec<String>>,
}

impl Wild {
    fn new(pattern: &str) -> Self {
        Self {
            chars: pattern.chars().collect(),
            parts: (!pattern.contains('?'))
                .then(|| pattern.split('*').map(str::to_owned).collect()),
        }
    }

    fn matches(&self, text: &str) -> bool {
        let Some(parts) = &self.parts else {
            return wildcard(&self.chars, text);
        };
        let (first, last) = (&parts[0], &parts[parts.len() - 1]);
        if parts.len() == 1 {
            return text == first;
        }
        if text.len() < first.len() + last.len()
            || !text.starts_with(first.as_str())
            || !text.ends_with(last.as_str())
        {
            return false;
        }
        let mut rest = &text[first.len()..text.len() - last.len()];
        for mid in &parts[1..parts.len() - 1] {
            match rest.find(mid.as_str()) {
                Some(i) => rest = &rest[i + mid.len()..],
                None => return false,
            }
        }
        true
    }
}

/// `*` matches any run of characters, `?` exactly one; the whole text must match.
fn wildcard(pattern: &[char], text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((sp, st)) = star {
            p = sp + 1;
            t = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    struct F {
        path: String,
        dir: bool,
        size: u64,
        mtime: i64,
    }

    impl Item for F {
        fn name(&self) -> &str {
            self.path.rsplit('\\').next().unwrap()
        }
        fn is_dir(&self) -> bool {
            self.dir
        }
        fn path(&mut self) -> &str {
            &self.path
        }
        fn size(&mut self) -> Option<u64> {
            Some(self.size)
        }
        fn modified(&mut self) -> Option<i64> {
            Some(self.mtime)
        }
        fn created(&mut self) -> Option<i64> {
            Some(self.mtime)
        }
    }

    fn f(path: &str) -> F {
        F {
            path: path.into(),
            dir: false,
            size: 2048,
            mtime: Local::now().timestamp(),
        }
    }

    fn m(q: &str, item: &mut F) -> bool {
        Query::parse(q).unwrap().matches(item)
    }

    #[test]
    fn text_and_or_not() {
        let mut a = f(r"C:\src\Main.rs");
        assert!(m("main", &mut a));
        assert!(m("MAIN rs", &mut a));
        assert!(!m("main txt", &mut a));
        assert!(m("txt|rs", &mut a));
        assert!(m("!txt", &mut a));
        assert!(!m("!main", &mut a));
        assert!(m("<foo|main> <rs|bar>", &mut a));
        assert!(m("", &mut a));
    }

    #[test]
    fn wildcards_match_whole_name() {
        let mut a = f(r"C:\src\main.rs");
        assert!(m("*.rs", &mut a));
        assert!(m("m?in.*", &mut a));
        assert!(!m("*.r", &mut a));
        assert!(m(r"c:\src\*", &mut a));
        assert!(m(r"src\*.rs", &mut a));
        assert!(m(r"\src\m*", &mut a));
        assert!(!m(r"rc\*.rs", &mut a));
        assert!(m("*a*n.rs", &mut a));
        assert!(!m("*n*a.rs", &mut a));
        assert!(!m("main.rs*x", &mut a));
    }

    #[test]
    fn modifiers_and_functions() {
        let mut a = f(r"C:\Program Files\App\Read Me.TXT");
        assert!(m("case:Read", &mut a));
        assert!(!m("case:read", &mut a));
        assert!(m("\"read me\"", &mut a));
        assert!(m("path:program", &mut a));
        assert!(!m("program", &mut a));
        assert!(m("ext:txt;md", &mut a));
        assert!(m("wfn:\"read me.txt\"", &mut a));
        assert!(!m("wfn:read", &mut a));
        assert!(m("regex:^read\\s", &mut a));
        assert!(m("file:", &mut a));
        assert!(!m("folder:", &mut a));
        assert!(m(r#"parent:"c:\program files\app""#, &mut a));
        assert!(m(r#"infolder:"C:\Program Files\App\""#, &mut a));
        assert!(!m(r#"parent:"c:\program files""#, &mut a));
    }

    #[test]
    fn sizes() {
        let mut a = f(r"C:\a.bin");
        assert!(m("size:>1kb", &mut a));
        assert!(m("size:>=2kb", &mut a));
        assert!(!m("size:>2kb", &mut a));
        assert!(m("size:1kb..3kb", &mut a));
        assert!(m("size:2048", &mut a));
        assert!(m("size:tiny", &mut a));
        assert!(!m("size:<1kb", &mut a));
        assert!(m("<size:<1kb|size:>1kb>", &mut a));
        assert!(Query::parse("size:>1qb").is_err());
    }

    #[test]
    fn dates() {
        let mut a = f(r"C:\a.txt");
        assert!(m("dm:today", &mut a));
        assert!(m("dm:thisweek", &mut a));
        assert!(m("dm:thisyear", &mut a));
        assert!(!m("dm:yesterday", &mut a));
        assert!(m("dm:last2days", &mut a));
        assert!(m("dm:>2000-01-01", &mut a));
        assert!(!m("dm:<2000", &mut a));
        assert!(m("dm:2000..", &mut a));
        let y = Local::now().year();
        assert!(m(&format!("dc:{y}"), &mut a));
        assert!(Query::parse("dm:2024-13").is_err());
    }

    #[test]
    fn folders() {
        let mut d = F {
            path: r"C:\Users".into(),
            dir: true,
            size: 0,
            mtime: 0,
        };
        assert!(m("folder:user", &mut d));
        assert!(!m("ext:users", &mut d));
        assert!(!m("size:<1kb", &mut d));
        assert!(!m("file:user", &mut d));
    }
}
