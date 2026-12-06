//! Line-by-line file comparison for the file diff window: decoding (UTF-8/UTF-16, BOM, line
//! endings), an aligned side-by-side row model with change blocks ("hunks"), word-level
//! highlights inside changed lines, and copying blocks from one side to the other.

use std::ops::Range;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffTag};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eol {
    CrLf,
    Lf,
    Cr,
}

impl Eol {
    pub fn label(self) -> &'static str {
        match self {
            Self::CrLf => "CRLF",
            Self::Lf => "LF",
            Self::Cr => "CR",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::CrLf => "\r\n",
            Self::Lf => "\n",
            Self::Cr => "\r",
        }
    }
}

/// A decoded text file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text {
    pub lines: Vec<String>,
    pub encoding: Encoding,
    /// The most common line ending; used for every line when saving.
    pub eol: Eol,
    /// More than one kind of line ending was found.
    pub mixed_eol: bool,
    pub final_newline: bool,
    /// Some bytes weren't valid in the encoding and were replaced, so saving would change them.
    pub lossy: bool,
}

/// True when the bytes look like a binary file rather than text.
pub fn is_binary(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return false;
    }
    bytes.iter().take(8192).any(|&b| b == 0)
}

pub fn decode(bytes: &[u8]) -> Text {
    let (encoding, text, lossy) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let s = String::from_utf8_lossy(rest);
        let lossy = matches!(s, std::borrow::Cow::Owned(_));
        (Encoding::Utf8Bom, s.into_owned(), lossy)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (s, lossy) = utf16(rest, u16::from_le_bytes);
        (Encoding::Utf16Le, s, lossy)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (s, lossy) = utf16(rest, u16::from_be_bytes);
        (Encoding::Utf16Be, s, lossy)
    } else {
        let s = String::from_utf8_lossy(bytes);
        let lossy = matches!(s, std::borrow::Cow::Owned(_));
        (Encoding::Utf8, s.into_owned(), lossy)
    };
    let mut lines = Vec::new();
    let (mut crlf, mut lf, mut cr) = (0usize, 0usize, 0usize);
    let mut start = 0;
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\r' if b.get(i + 1) == Some(&b'\n') => {
                crlf += 1;
                lines.push(text[start..i].to_owned());
                i += 2;
                start = i;
            }
            b'\r' => {
                cr += 1;
                lines.push(text[start..i].to_owned());
                i += 1;
                start = i;
            }
            b'\n' => {
                lf += 1;
                lines.push(text[start..i].to_owned());
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    let final_newline = start == b.len() && !b.is_empty();
    if start < b.len() {
        lines.push(text[start..].to_owned());
    }
    let eol = if crlf >= lf && crlf >= cr && crlf > 0 {
        Eol::CrLf
    } else if lf >= cr && lf > 0 {
        Eol::Lf
    } else if cr > 0 {
        Eol::Cr
    } else if cfg!(windows) {
        Eol::CrLf
    } else {
        Eol::Lf
    };
    let mixed_eol = [crlf, lf, cr].iter().filter(|&&n| n > 0).count() > 1;
    Text {
        lines,
        encoding,
        eol,
        mixed_eol,
        final_newline,
        lossy,
    }
}

fn utf16(bytes: &[u8], f: fn([u8; 2]) -> u16) -> (String, bool) {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|&c| f(c)).collect();
    let mut lossy = bytes.len() % 2 == 1;
    let s = char::decode_utf16(units)
        .map(|r| {
            r.unwrap_or_else(|_| {
                lossy = true;
                char::REPLACEMENT_CHARACTER
            })
        })
        .collect();
    (s, lossy)
}

/// The bytes to write back: same encoding, the file's main line ending, and the final newline
/// kept as it was.
pub fn encode(t: &Text) -> Vec<u8> {
    let mut s = t.lines.join(t.eol.as_str());
    if t.final_newline && !t.lines.is_empty() {
        s.push_str(t.eol.as_str());
    }
    match t.encoding {
        Encoding::Utf8 => s.into_bytes(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], s.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFF, 0xFE]
            .into_iter()
            .chain(s.encode_utf16().flat_map(u16::to_le_bytes))
            .collect(),
        Encoding::Utf16Be => [0xFE, 0xFF]
            .into_iter()
            .chain(s.encode_utf16().flat_map(u16::to_be_bytes))
            .collect(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Leading/trailing whitespace is ignored and runs of spaces/tabs count as one.
    pub ignore_whitespace: bool,
    pub ignore_case: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Same,
    /// The line exists on both sides but differs.
    Changed,
    LeftOnly,
    RightOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub kind: Kind,
    /// Byte ranges that differ inside a changed line, per side. Empty when the lines are too
    /// different for a word-level highlight to help (the whole line is marked instead).
    pub inline: [Vec<Range<usize>>; 2],
}

/// One block of consecutive differences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub left: Range<usize>,
    pub right: Range<usize>,
    /// Rows of [`Diff::rows`] the block covers.
    pub rows: Range<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    pub rows: Vec<Row>,
    pub hunks: Vec<Hunk>,
    /// The time limit was hit, so the alignment may not be minimal.
    pub approximate: bool,
}

impl Diff {
    /// (lines only on the left, only on the right, changed on both)
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut c = (0, 0, 0);
        for r in &self.rows {
            match r.kind {
                Kind::LeftOnly => c.0 += 1,
                Kind::RightOnly => c.1 += 1,
                Kind::Changed => c.2 += 1,
                Kind::Same => {}
            }
        }
        c
    }
}

const LINE_DEADLINE: Duration = Duration::from_secs(2);
/// Changed lines longer than this aren't diffed word by word.
const INLINE_MAX: usize = 4000;

fn key(line: &str, o: &Options) -> String {
    let s = if o.ignore_whitespace {
        line.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        line.to_owned()
    };
    if o.ignore_case { s.to_lowercase() } else { s }
}

pub fn diff(left: &[String], right: &[String], o: &Options) -> Diff {
    let start = Instant::now();
    let (a, b): (Vec<String>, Vec<String>) = if *o == Options::default() {
        (left.to_vec(), right.to_vec())
    } else {
        (
            left.iter().map(|l| key(l, o)).collect(),
            right.iter().map(|l| key(l, o)).collect(),
        )
    };
    let ops = similar::capture_diff_slices_deadline(
        Algorithm::Patience,
        &a,
        &b,
        Some(start + LINE_DEADLINE),
    );
    let approximate = start.elapsed() >= LINE_DEADLINE;
    let mut d = Diff {
        approximate,
        ..Diff::default()
    };
    // Merge neighbouring non-equal operations into one block.
    let mut pending: Option<(Range<usize>, Range<usize>)> = None;
    let flush = |d: &mut Diff, p: &mut Option<(Range<usize>, Range<usize>)>| {
        if let Some((l, r)) = p.take() {
            let first = d.rows.len();
            let n = l.len().max(r.len());
            for k in 0..n {
                let li = (k < l.len()).then(|| l.start + k);
                let ri = (k < r.len()).then(|| r.start + k);
                let (kind, inline) = match (li, ri) {
                    (Some(x), Some(y)) => (Kind::Changed, inline(&left[x], &right[y], o)),
                    (Some(_), None) => (Kind::LeftOnly, Default::default()),
                    _ => (Kind::RightOnly, Default::default()),
                };
                d.rows.push(Row {
                    left: li,
                    right: ri,
                    kind,
                    inline,
                });
            }
            d.hunks.push(Hunk {
                left: l,
                right: r,
                rows: first..d.rows.len(),
            });
        }
    };
    for op in ops {
        let (l, r) = (op.old_range(), op.new_range());
        if op.tag() == DiffTag::Equal {
            flush(&mut d, &mut pending);
            for (x, y) in l.zip(r) {
                d.rows.push(Row {
                    left: Some(x),
                    right: Some(y),
                    kind: Kind::Same,
                    inline: Default::default(),
                });
            }
        } else {
            pending = Some(match pending {
                Some((pl, pr)) => (pl.start..l.end, pr.start..r.end),
                None => (l, r),
            });
        }
    }
    flush(&mut d, &mut pending);
    d
}

/// Splits a line into words, runs of whitespace and single punctuation characters, as byte
/// ranges.
fn tokens(s: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let class = |c: char| {
            if c.is_alphanumeric() || c == '_' {
                0
            } else if c.is_whitespace() {
                1
            } else {
                2
            }
        };
        let k = class(c);
        let mut end = i + c.len_utf8();
        if k != 2 {
            while let Some(&(j, d)) = it.peek() {
                if class(d) != k {
                    break;
                }
                end = j + d.len_utf8();
                it.next();
            }
        }
        out.push(i..end);
    }
    out
}

fn inline(a: &str, b: &str, o: &Options) -> [Vec<Range<usize>>; 2] {
    if a.len() > INLINE_MAX || b.len() > INLINE_MAX {
        return Default::default();
    }
    let (ta, tb) = (tokens(a), tokens(b));
    let norm = |s: &str, r: &Range<usize>| {
        let t = &s[r.clone()];
        if o.ignore_whitespace && t.trim().is_empty() {
            " ".to_owned()
        } else if o.ignore_case {
            t.to_lowercase()
        } else {
            t.to_owned()
        }
    };
    let ka: Vec<String> = ta.iter().map(|r| norm(a, r)).collect();
    let kb: Vec<String> = tb.iter().map(|r| norm(b, r)).collect();
    let ops = similar::capture_diff_slices_deadline(
        Algorithm::Myers,
        &ka,
        &kb,
        Some(Instant::now() + Duration::from_millis(20)),
    );
    let mut out: [Vec<Range<usize>>; 2] = Default::default();
    let mut same = 0usize;
    let push = |v: &mut Vec<Range<usize>>, r: Range<usize>| match v.last_mut() {
        Some(last) if last.end == r.start => last.end = r.end,
        _ => v.push(r),
    };
    for op in ops {
        let (l, r) = (op.old_range(), op.new_range());
        if op.tag() == DiffTag::Equal {
            same += ta[l].iter().map(|r| r.len()).sum::<usize>();
            continue;
        }
        if !l.is_empty() {
            push(&mut out[0], ta[l.start].start..ta[l.end - 1].end);
        }
        if !r.is_empty() {
            push(&mut out[1], tb[r.start].start..tb[r.end - 1].end);
        }
    }
    // Highlighting most of the line says less than marking the whole line.
    if same * 3 < a.len().max(b.len()) {
        return Default::default();
    }
    out
}

/// Replaces the lines of hunk `h` on one side with the other side's lines. `to_right` copies
/// left → right.
pub fn copy_hunk(left: &mut Vec<String>, right: &mut Vec<String>, h: &Hunk, to_right: bool) {
    if to_right {
        let src: Vec<String> = left[h.left.clone()].to_vec();
        right.splice(h.right.clone(), src);
    } else {
        let src: Vec<String> = right[h.right.clone()].to_vec();
        left.splice(h.left.clone(), src);
    }
}

/// Offset of the first differing byte, or `None` when the bytes are the same.
pub fn first_difference(a: &[u8], b: &[u8]) -> Option<usize> {
    let n = a.len().min(b.len());
    (0..n)
        .find(|&i| a[i] != b[i])
        .or((a.len() != b.len()).then_some(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_owned).collect()
    }

    #[test]
    fn decode_keeps_encoding_and_line_endings() {
        let t = decode(b"a\r\nb\r\nc");
        assert_eq!(t.lines, ["a", "b", "c"]);
        assert_eq!(
            (t.eol, t.final_newline, t.mixed_eol),
            (Eol::CrLf, false, false)
        );
        assert_eq!(encode(&t), b"a\r\nb\r\nc");

        let t = decode(b"\xEF\xBB\xBFx\ny\n");
        assert_eq!(
            (t.encoding, t.eol, t.final_newline),
            (Encoding::Utf8Bom, Eol::Lf, true)
        );
        assert_eq!(encode(&t), b"\xEF\xBB\xBFx\ny\n");

        let bytes: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("hé\r\nz".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert!(!is_binary(&bytes));
        let t = decode(&bytes);
        assert_eq!(
            (t.encoding, t.lines.clone()),
            (Encoding::Utf16Le, lines("hé\nz"))
        );
        assert_eq!(encode(&t), bytes);

        let t = decode(b"a\r\nb\nc\n");
        assert!(t.mixed_eol);
        assert!(decode(b"\xFFab").lossy);
        assert!(is_binary(b"MZ\0\0"));
    }

    #[test]
    fn rows_align_blocks() {
        let l = lines("a\nb\nc\nd");
        let r = lines("a\nB\nc\nd\ne");
        let d = diff(&l, &r, &Options::default());
        let kinds: Vec<Kind> = d.rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Same,
                Kind::Changed,
                Kind::Same,
                Kind::Same,
                Kind::RightOnly
            ]
        );
        assert_eq!(d.hunks.len(), 2);
        assert_eq!(d.hunks[0].left, 1..2);
        assert_eq!(d.hunks[1].right, 4..5);
        assert_eq!(d.counts(), (0, 1, 1));
    }

    #[test]
    fn options_ignore_whitespace_and_case() {
        let l = lines("  Foo  bar");
        let r = lines("foo bar");
        assert_eq!(diff(&l, &r, &Options::default()).hunks.len(), 1);
        let o = Options {
            ignore_whitespace: true,
            ignore_case: true,
        };
        assert!(diff(&l, &r, &o).hunks.is_empty());
    }

    #[test]
    fn inline_marks_changed_words() {
        let l = lines("let total = price * count;");
        let r = lines("let total = price * amount;");
        let d = diff(&l, &r, &Options::default());
        let [a, b] = &d.rows[0].inline;
        assert_eq!(&l[0][a[0].clone()], "count");
        assert_eq!(&r[0][b[0].clone()], "amount");
        // Completely different lines aren't highlighted word by word.
        let d = diff(&lines("abc def"), &lines("xyz uvw"), &Options::default());
        assert!(d.rows[0].inline[0].is_empty());
    }

    #[test]
    fn copy_hunk_makes_sides_equal() {
        let mut l = lines("a\nb\nc");
        let mut r = lines("a\nx\ny\nc");
        let d = diff(&l, &r, &Options::default());
        copy_hunk(&mut l, &mut r, &d.hunks[0], true);
        assert_eq!(l, r);
        let mut l = lines("a\nb\nc");
        let mut r = lines("a\nc");
        let d = diff(&l, &r, &Options::default());
        copy_hunk(&mut l, &mut r, &d.hunks[0], false);
        assert_eq!(l, r);
    }

    #[test]
    fn first_difference_finds_offset() {
        assert_eq!(first_difference(b"abc", b"abc"), None);
        assert_eq!(first_difference(b"abc", b"abd"), Some(2));
        assert_eq!(first_difference(b"ab", b"abc"), Some(2));
    }
}
