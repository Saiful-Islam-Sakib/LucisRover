//! Plain text out of documents: text and source files (any common encoding), Office Open XML
//! (docx/xlsx/pptx), OpenDocument (odt/ods/odp), PDF, RTF and HTML. Every reader is bounded in
//! the bytes it reads and the text it returns; corrupt documents report explicit errors.

use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

use quick_xml::{Reader, events::Event};

/// Text kept per file; the rest isn't indexed.
pub const MAX_CHARS: usize = 2_000_000;
/// Larger plain-text files are skipped (logs and dumps, not documents).
pub const MAX_TEXT_BYTES: u64 = 16 * 1024 * 1024;
/// Larger documents (PDF, Office) are skipped.
pub const MAX_DOC_BYTES: u64 = 64 * 1024 * 1024;
/// Uncompressed size cap for a single XML part inside an Office/OpenDocument zip.
const MAX_PART_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PARTS: usize = 1_024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Docx,
    Xlsx,
    Pptx,
    OpenDoc,
    Pdf,
    Rtf,
    Html,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Extracted {
    Text(String),
    TooLarge,
    Binary,
}

impl Extracted {
    pub fn into_text(self) -> Option<String> {
        match self {
            Self::Text(text) => Some(text),
            Self::TooLarge | Self::Binary => None,
        }
    }
}

const TEXT_EXTS: &[&str] = &[
    "txt",
    "text",
    "md",
    "markdown",
    "rst",
    "adoc",
    "org",
    "tex",
    "log",
    "csv",
    "tsv",
    "json",
    "jsonc",
    "json5",
    "xml",
    "xaml",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "conf",
    "config",
    "properties",
    "env",
    "rs",
    "py",
    "pyw",
    "js",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "jsx",
    "vue",
    "svelte",
    "c",
    "h",
    "cc",
    "cpp",
    "cxx",
    "hpp",
    "hh",
    "cs",
    "fs",
    "vb",
    "java",
    "kt",
    "kts",
    "scala",
    "groovy",
    "gradle",
    "go",
    "rb",
    "php",
    "pl",
    "pm",
    "lua",
    "r",
    "jl",
    "dart",
    "swift",
    "m",
    "mm",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "psm1",
    "psd1",
    "bat",
    "cmd",
    "sql",
    "css",
    "scss",
    "sass",
    "less",
    "svg",
    "proto",
    "graphql",
    "gql",
    "tf",
    "hcl",
    "nix",
    "cmake",
    "mk",
    "make",
    "dockerfile",
    "gitignore",
    "editorconfig",
    "srt",
    "vtt",
    "sub",
    "nfo",
    "diff",
    "patch",
    "asm",
    "s",
    "hs",
    "ml",
    "ex",
    "exs",
    "erl",
    "clj",
    "elm",
    "zig",
    "v",
    "sv",
    "vhd",
    "bib",
    "ipynb",
    "csproj",
    "vbproj",
    "sln",
    "props",
    "targets",
    "manifest",
    "reg",
    "inf",
];

/// How to read a file with this extension (lower-case, no dot), if it can be read at all.
pub fn kind_of(ext: &str) -> Option<Kind> {
    Some(match ext {
        "docx" | "docm" | "dotx" | "dotm" => Kind::Docx,
        "xlsx" | "xlsm" | "xltx" | "xltm" => Kind::Xlsx,
        "pptx" | "pptm" | "potx" | "ppsx" => Kind::Pptx,
        "odt" | "ods" | "odp" | "odg" | "ott" | "ots" | "otp" => Kind::OpenDoc,
        "pdf" => Kind::Pdf,
        "rtf" => Kind::Rtf,
        "htm" | "html" | "xhtml" | "mht" | "mhtml" => Kind::Html,
        e if TEXT_EXTS.contains(&e) => Kind::Text,
        _ => return None,
    })
}

/// The lower-cased extension of a file name, without the dot.
pub fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        // Dotfiles such as `.gitignore` and extension-less `Dockerfile`/`Makefile`.
        Some((_, ext)) => ext.to_ascii_lowercase(),
        None => name.to_ascii_lowercase(),
    }
}

/// Whether a file of this name and size would be read.
pub fn wanted(name: &str, size: u64) -> bool {
    kind_of(&ext_of(name)).is_some_and(|k| size <= max_bytes(k))
}

/// The maximum encoded input for this document format.
pub fn max_bytes(kind: Kind) -> u64 {
    match kind {
        Kind::Text | Kind::Rtf | Kind::Html => MAX_TEXT_BYTES,
        _ => MAX_DOC_BYTES,
    }
}

/// The text of `path`, or `None` when the type isn't supported or the file looks binary.
pub fn extract(path: &Path) -> io::Result<Option<String>> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let Some(kind) = kind_of(&ext_of(&name)) else {
        return Ok(None);
    };
    extract_reader(kind, File::open(path)?)
}

/// Extracts from an already-open source, preserving the caller's file identity and read policy.
pub fn extract_reader(kind: Kind, reader: impl Read) -> io::Result<Option<String>> {
    Ok(extract_reader_with_limit(kind, reader, max_bytes(kind))?.into_text())
}

/// Applies the smaller of the caller's byte limit and the existing format limit.
pub fn extract_reader_with_limit(
    kind: Kind,
    reader: impl Read,
    limit: u64,
) -> io::Result<Extracted> {
    let limit = limit.min(max_bytes(kind));
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Ok(Extracted::TooLarge);
    }
    let text = match kind {
        Kind::Text => decode_text(&bytes),
        Kind::Html => decode_text(&bytes).map(|t| html_text(&t)),
        Kind::Rtf => Some(rtf_text(&bytes)),
        Kind::Docx => ooxml(&bytes, |n| {
            n == "word/document.xml"
                || is_part(n, "word/header")
                || is_part(n, "word/footer")
                || n == "word/footnotes.xml"
        })?,
        Kind::Xlsx => ooxml(&bytes, |n| {
            n == "xl/sharedStrings.xml" || is_part(n, "xl/worksheets/sheet")
        })?,
        Kind::Pptx => ooxml(&bytes, |n| {
            is_part(n, "ppt/slides/slide") || is_part(n, "ppt/notesSlides/notesSlide")
        })?,
        Kind::OpenDoc => opendoc(&bytes)?,
        Kind::Pdf => pdf_text(&bytes)?,
    };
    Ok(text.map_or(Extracted::Binary, |mut t| {
        if t.len() > MAX_CHARS {
            let mut end = MAX_CHARS;
            while !t.is_char_boundary(end) {
                end -= 1;
            }
            t.truncate(end);
        }
        Extracted::Text(t)
    }))
}

fn is_part(name: &str, prefix: &str) -> bool {
    name.starts_with(prefix) && name.ends_with(".xml") && !name.contains("/_rels/")
}

/// Text in any common encoding: BOM-marked UTF-8/UTF-16, plain UTF-8, BOM-less UTF-16, or
/// Windows-1252. `None` for binary data.
pub fn decode_text(b: &[u8]) -> Option<String> {
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some(String::from_utf8_lossy(rest).into_owned());
    }
    if let Some(rest) = b.strip_prefix(&[0xFF, 0xFE]) {
        return Some(utf16(rest, u16::from_le_bytes));
    }
    if let Some(rest) = b.strip_prefix(&[0xFE, 0xFF]) {
        return Some(utf16(rest, u16::from_be_bytes));
    }
    let head = &b[..b.len().min(8192)];
    let nuls = head.iter().filter(|&&c| c == 0).count();
    if nuls > 0 {
        // BOM-less UTF-16 (mostly ASCII): every other byte is zero.
        let odd = head.iter().skip(1).step_by(2).filter(|&&c| c == 0).count();
        let even = head.iter().step_by(2).filter(|&&c| c == 0).count();
        let half = head.len() / 2;
        if half > 0 && odd * 10 >= half * 9 && even * 10 < half {
            return Some(utf16(b, u16::from_le_bytes));
        }
        if half > 0 && even * 10 >= half * 9 && odd * 10 < half {
            return Some(utf16(b, u16::from_be_bytes));
        }
        return None;
    }
    match std::str::from_utf8(b) {
        Ok(s) => Some(s.to_owned()),
        // A cut-off multi-byte character at the end is still UTF-8.
        Err(e) if e.error_len().is_none() => Some(String::from_utf8_lossy(b).into_owned()),
        Err(_) => Some(b.iter().map(|&c| cp1252(c)).collect()),
    }
}

fn utf16(b: &[u8], f: fn([u8; 2]) -> u16) -> String {
    let units = b.as_chunks::<2>().0.iter().map(|&c| f(c));
    char::decode_utf16(units)
        .map(|r| r.unwrap_or('\u{FFFD}'))
        .collect()
}

fn cp1252(c: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    match c {
        0x80..=0x9F => HIGH[(c - 0x80) as usize],
        _ => c as char,
    }
}

/// A zip member's name and bytes.
type Part = (String, Vec<u8>);

fn zip_parts(bytes: &[u8], want: impl Fn(&str) -> bool) -> io::Result<Vec<Part>> {
    let mut zip = zip::ZipArchive::new(io::Cursor::new(bytes))
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut names: Vec<String> = zip
        .file_names()
        .filter(|n| want(n))
        .take(MAX_PARTS + 1)
        .map(str::to_owned)
        .collect();
    if names.len() > MAX_PARTS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The document exceeds the 1,024 XML-part extraction limit.",
        ));
    }
    // slide2 before slide10.
    names.sort_by_key(|a| natural_key(a));
    let mut parts = Vec::new();
    let mut remaining = MAX_DOC_BYTES;
    for name in names {
        let file = zip
            .by_name(&name)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let limit = MAX_PART_BYTES.min(remaining);
        if file.size() > limit {
            return Err(xml_size_error());
        }
        let mut data = Vec::new();
        file.take(limit + 1).read_to_end(&mut data)?;
        if data.len() as u64 > limit {
            return Err(xml_size_error());
        }
        remaining -= data.len() as u64;
        parts.push((name, data));
    }
    Ok(parts)
}

fn xml_size_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The document exceeds the 64 MiB total decompressed XML extraction limit.",
    )
}

fn natural_key(s: &str) -> (String, u64) {
    let stem = s.trim_end_matches(".xml");
    let digits = stem.len() - stem.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (head, num) = stem.split_at(stem.len() - digits);
    (head.to_owned(), num.parse().unwrap_or(0))
}

/// Office Open XML: the text of `<…:t>` runs, one line per paragraph/row.
fn ooxml(bytes: &[u8], want: impl Fn(&str) -> bool) -> io::Result<Option<String>> {
    let parts = zip_parts(bytes, want)?;
    let mut out = String::new();
    for (_, data) in parts {
        xml_text(&data, true, &mut out)?;
        out.push('\n');
    }
    Ok(Some(out))
}

/// OpenDocument: all character data in `content.xml`, one line per paragraph/heading.
fn opendoc(bytes: &[u8]) -> io::Result<Option<String>> {
    let parts = zip_parts(bytes, |n| n == "content.xml")?;
    let mut out = String::new();
    for (_, data) in parts {
        xml_text(&data, false, &mut out)?;
    }
    Ok(Some(out))
}

/// Appends the text of an XML document. With `only_t`, only text inside elements named `t`
/// counts (Office Open XML runs); otherwise all text does. Paragraph-like elements end a line.
fn xml_text(data: &[u8], only_t: bool, out: &mut String) -> io::Result<()> {
    let mut r = Reader::from_reader(data);
    let mut buf = Vec::new();
    let mut in_t = 0usize;
    let mut depth = 0usize;
    let mut root_seen = false;
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                root_seen = true;
                depth += 1;
                if e.local_name().as_ref() == "t" {
                    in_t += 1;
                }
            }
            Ok(Event::End(e)) => {
                depth = depth.checked_sub(1).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Unmatched document XML end tag.",
                    )
                })?;
                match e.local_name().as_ref() {
                    "t" => in_t = in_t.saturating_sub(1),
                    "p" | "h" | "row" | "si" | "tr" => out.push('\n'),
                    "c" | "tc" | "table-cell" => out.push('\t'),
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                root_seen = true;
                match e.local_name().as_ref() {
                    "tab" => out.push('\t'),
                    "br" | "line-break" | "cr" => out.push('\n'),
                    "s" => out.push(' '),
                    _ => {}
                }
            }
            Ok(Event::Text(e)) if !only_t || in_t > 0 => out.push_str(&e.xml10_content()),
            Ok(Event::CData(e)) if !only_t || in_t > 0 => {
                out.push_str(&e.xml10_content());
            }
            Ok(Event::GeneralRef(e)) if !only_t || in_t > 0 => {
                if e.is_char_ref() {
                    let c = e
                        .resolve_char_ref()
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Invalid document XML character reference.",
                            )
                        })?;
                    out.push(c);
                } else {
                    out.push_str(match e.xml10_content().as_ref() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Unsupported document XML entity.",
                            ));
                        }
                    });
                }
            }
            Ok(Event::Eof) => {
                if depth != 0 || !root_seen {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "The document XML is empty or unfinished.",
                    ));
                }
                break;
            }
            Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
            _ => {}
        }
        if out.len() > MAX_CHARS {
            break;
        }
        buf.clear();
    }
    Ok(())
}

fn pdf_text(bytes: &[u8]) -> io::Result<Option<String>> {
    match std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(bytes)) {
        Ok(result) => result
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
        Err(payload) => Err(io::Error::other(format!(
            "PDF text extraction panicked: {}",
            lucis_rover_core::tasks::panic_message(payload)
        ))),
    }
}

/// Visible text of an HTML page: no tags, scripts or styles; common entities decoded.
pub fn html_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    let b = html.as_bytes();
    while i < b.len() {
        if b[i] == b'<' {
            let skip_to = ["script", "style", "noscript"]
                .iter()
                .find(|t| lower[i + 1..].starts_with(*t))
                .and_then(|t| lower[i..].find(&format!("</{t}")).map(|e| i + e));
            let from = skip_to.unwrap_or(i);
            let Some(end) = lower[from..].find('>') else {
                break;
            };
            let tag = &lower[i + 1..(from + end).min(lower.len())];
            if [
                "p", "/p", "br", "div", "/div", "li", "tr", "h1", "h2", "h3", "h4", "/h",
            ]
            .iter()
            .any(|t| tag.starts_with(t))
            {
                out.push('\n');
            }
            i = from + end + 1;
        } else if b[i] == b'&' {
            let rest = &html[i..];
            let end = rest[..rest.len().min(12)].find(';');
            let (ch, len) = match end.map(|e| &rest[1..e]) {
                Some("amp") => ("&".to_owned(), 5),
                Some("lt") => ("<".to_owned(), 4),
                Some("gt") => (">".to_owned(), 4),
                Some("quot") => ("\"".to_owned(), 6),
                Some("apos") => ("'".to_owned(), 6),
                Some("nbsp") => (" ".to_owned(), 6),
                Some(n) if n.starts_with('#') => {
                    let v = n[1..]
                        .strip_prefix(['x', 'X'])
                        .map_or_else(|| n[1..].parse().ok(), |h| u32::from_str_radix(h, 16).ok());
                    match v.and_then(char::from_u32) {
                        Some(c) => (c.to_string(), n.len() + 2),
                        None => ("&".to_owned(), 1),
                    }
                }
                _ => ("&".to_owned(), 1),
            };
            out.push_str(&ch);
            i += len;
        } else {
            let next = html[i..].find(['<', '&']).map_or(html.len(), |n| i + n);
            out.push_str(&html[i..next]);
            i = next;
        }
    }
    out
}

/// Plain text of an RTF document: control words dropped, `\par` as new lines, `\'hh` and `\uN`
/// characters decoded, and non-text groups (fonts, colors, pictures, `\*` extras) skipped.
pub fn rtf_text(b: &[u8]) -> String {
    let mut out = String::new();
    // Per group: whether its text is skipped, and the `\ucN` fallback count.
    let mut stack: Vec<(bool, usize)> = vec![(false, 1)];
    let mut skip_fallback = 0usize;
    let mut i = 0;
    while i < b.len() {
        let skipping = stack.last().is_some_and(|s| s.0);
        match b[i] {
            b'{' => {
                let top = *stack.last().unwrap_or(&(false, 1));
                stack.push(top);
                i += 1;
            }
            b'}' => {
                if stack.len() > 1 {
                    stack.pop();
                }
                i += 1;
            }
            b'\\' => {
                i += 1;
                let Some(&c) = b.get(i) else { break };
                if c == b'\'' {
                    let hex = b
                        .get(i + 1..i + 3)
                        .and_then(|h| std::str::from_utf8(h).ok());
                    if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                        if skip_fallback > 0 {
                            skip_fallback -= 1;
                        } else if !skipping {
                            out.push(cp1252(v));
                        }
                    }
                    i += 3;
                    continue;
                }
                if !c.is_ascii_alphabetic() {
                    if c == b'*' {
                        if let Some(s) = stack.last_mut() {
                            s.0 = true;
                        }
                    } else if !skipping && matches!(c, b'\\' | b'{' | b'}') {
                        out.push(c as char);
                    } else if !skipping && c == b'~' {
                        out.push(' ');
                    }
                    i += 1;
                    continue;
                }
                let start = i;
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = std::str::from_utf8(&b[start..i]).unwrap_or("");
                let num_start = i;
                if i < b.len() && (b[i] == b'-' || b[i].is_ascii_digit()) {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let num: Option<i32> = std::str::from_utf8(&b[num_start..i])
                    .ok()
                    .and_then(|s| s.parse().ok());
                if i < b.len() && b[i] == b' ' {
                    i += 1;
                }
                match word {
                    "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "object"
                    | "header" | "footer" | "listtable" | "listoverridetable" | "themedata"
                    | "datastore" | "xmlnstbl" | "latentstyles" | "rsidtbl" | "generator" => {
                        if let Some(s) = stack.last_mut() {
                            s.0 = true;
                        }
                    }
                    "uc" => {
                        if let Some(s) = stack.last_mut() {
                            s.1 = num.unwrap_or(1).max(0) as usize;
                        }
                    }
                    "u" if !skipping => {
                        let v = num.unwrap_or(0);
                        let v = if v < 0 { v + 65536 } else { v } as u32;
                        out.push(char::from_u32(v).unwrap_or('\u{FFFD}'));
                        skip_fallback = stack.last().map_or(1, |s| s.1);
                    }
                    "par" | "line" | "row" | "sect" | "page" if !skipping => out.push('\n'),
                    "tab" | "cell" if !skipping => out.push('\t'),
                    _ => {}
                }
            }
            b'\r' | b'\n' => i += 1,
            c => {
                if skip_fallback > 0 {
                    skip_fallback -= 1;
                } else if !skipping {
                    out.push(c as char);
                }
                i += 1;
            }
        }
    }
    out
}

/// The first line of `text` containing every term (case-insensitive), cut to about `width`
/// characters around the first match. Falls back to the first line with any term.
pub fn snippet(text: &str, terms: &[String], width: usize) -> Option<String> {
    let terms: Vec<String> = terms
        .iter()
        .map(|t| t.trim_matches('*').to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    if terms.is_empty() {
        return None;
    }
    let mut any = None;
    for line in text.lines() {
        let lower = line.to_lowercase();
        let hits: Vec<usize> = terms
            .iter()
            .filter_map(|t| lower.find(t.as_str()))
            .collect();
        if hits.len() == terms.len() {
            return Some(cut(line, &lower, hits[0], width));
        }
        if any.is_none() && !hits.is_empty() {
            any = Some(cut(line, &lower, hits[0], width));
        }
    }
    any
}

/// `line` trimmed to `width` characters around byte offset `at` of its lower-cased copy.
fn cut(line: &str, lower: &str, at: usize, width: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    // Lower-casing can change lengths; map the byte offset through a char count.
    let at_char = lower[..at.min(lower.len())]
        .chars()
        .count()
        .min(chars.len());
    let start = at_char.saturating_sub(width / 3);
    let end = (start + width).min(chars.len());
    let start = end.saturating_sub(width).min(start);
    let mut s: String = chars[start..end].iter().collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if start > 0 {
        s.insert(0, '…');
    }
    if end < chars.len() {
        s.push('…');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            for (name, data) in files {
                z.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                z.write_all(data.as_bytes()).unwrap();
            }
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn decodes_encodings_and_rejects_binary() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFhi").as_deref(), Some("hi"));
        assert_eq!(decode_text(b"\xFF\xFEh\0i\0").as_deref(), Some("hi"));
        assert_eq!(decode_text(b"h\0e\0l\0l\0o\0").as_deref(), Some("hello"));
        assert_eq!(
            decode_text(b"caf\xE9 \x93q\x94").as_deref(),
            Some("café “q”")
        );
        assert_eq!(
            decode_text(b"\x7FELF\x02\x01\x00\x00\x00\x00\x03\x00"),
            None
        );
    }

    #[test]
    fn reads_office_and_opendocument() {
        let docx = zip_of(&[(
            "word/document.xml",
            r#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Quarterly</w:t></w:r><w:r><w:t xml:space="preserve"> report &amp; plan</w:t></w:r></w:p><w:p><w:r><w:instrText>HIDDEN</w:instrText><w:t>Second</w:t></w:r></w:p></w:body></w:document>"#,
        )]);
        let t = ooxml(&docx, |n| n == "word/document.xml").unwrap().unwrap();
        assert!(t.contains("Quarterly report & plan\nSecond"), "{t:?}");
        assert!(!t.contains("HIDDEN"));

        let pptx = zip_of(&[
            (
                "ppt/slides/slide10.xml",
                "<p:sld><a:p><a:t>ten</a:t></a:p></p:sld>",
            ),
            (
                "ppt/slides/slide2.xml",
                "<p:sld><a:p><a:t>two</a:t></a:p></p:sld>",
            ),
            ("ppt/slides/_rels/slide2.xml.rels", "<r><a:t>no</a:t></r>"),
        ]);
        let t = ooxml(&pptx, |n| is_part(n, "ppt/slides/slide"))
            .unwrap()
            .unwrap();
        assert_eq!(t.split_whitespace().collect::<Vec<_>>(), ["two", "ten"]);

        let odt = zip_of(&[(
            "content.xml",
            "<office:document-content><office:body><text:h>Title</text:h><text:p>Body<text:s/>text &#233;</text:p></office:body></office:document-content>",
        )]);
        let t = opendoc(&odt).unwrap().unwrap();
        assert!(t.contains("Title\nBody text é"), "{t:?}");
    }

    #[test]
    fn caller_limits_bound_actual_reads_and_keep_binary_distinct() {
        let mut reader = io::Cursor::new(b"readable text beyond the caller's bound");
        assert_eq!(
            extract_reader_with_limit(Kind::Text, &mut reader, 8).unwrap(),
            Extracted::TooLarge
        );
        assert_eq!(reader.position(), 9);
        assert_eq!(
            extract_reader_with_limit(Kind::Text, b"exact".as_slice(), 5).unwrap(),
            Extracted::Text("exact".into())
        );
        assert_eq!(
            extract_reader_with_limit(Kind::Text, [0u8; 32].as_slice(), 32).unwrap(),
            Extracted::Binary
        );
    }

    #[test]
    fn corrupt_documents_are_errors_not_successful_empty_extraction() {
        let broken_xml = zip_of(&[(
            "word/document.xml",
            "<w:document><w:p><w:t>partial text</w:p>",
        )]);
        let unfinished_xml = zip_of(&[("content.xml", "<office:body>partial text")]);
        for (kind, bytes) in [
            (Kind::Docx, b"not a zip archive".as_slice()),
            (Kind::Docx, broken_xml.as_slice()),
            (Kind::OpenDoc, unfinished_xml.as_slice()),
            (Kind::Pdf, b"%PDF-1.7\nnot a real PDF".as_slice()),
        ] {
            assert!(
                extract_reader(kind, bytes).is_err(),
                "Corrupt {kind:?} must not be cached as successfully empty text"
            );
        }
    }

    #[test]
    fn oversized_document_xml_is_rejected_before_partial_text_can_escape() {
        for count in [1, 2] {
            let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
            for part in 0..count {
                zip.start_file(
                    format!("word/header{part}.xml"),
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
                zip.write_all(b"<w:document><w:t>readable prefix</w:t>")
                    .unwrap();
                io::copy(&mut io::repeat(b' ').take(MAX_PART_BYTES / count), &mut zip).unwrap();
                zip.write_all(b"</w:document>").unwrap();
            }
            let bytes = zip.finish().unwrap().into_inner();
            assert!(extract_reader(Kind::Docx, bytes.as_slice()).is_err());
        }
    }

    #[test]
    fn strips_rtf_and_html() {
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\*\generator Word;}\f0 Hello \b bold\b0\par caf\'e9 \u8364?5}";
        assert_eq!(rtf_text(rtf), "Hello bold\ncafé €5");
        let html = "<html><head><style>p{x}</style><script>var a=1;</script></head><body><p>Fish &amp; chips&nbsp;&#x41;</p></body></html>";
        let t = html_text(html);
        assert_eq!(
            t.split_whitespace().collect::<Vec<_>>().join(" "),
            "Fish & chips A"
        );
    }

    #[test]
    fn snippets_centre_on_the_match() {
        let text = "intro line\nthe budget for 2025 is approved by the board\nother";
        let s = snippet(text, &["Budget".into(), "board".into()], 200).unwrap();
        assert_eq!(s, "the budget for 2025 is approved by the board");
        let long = format!("{} needle {}", "a".repeat(100), "b".repeat(100));
        let s = snippet(&long, &["needle".into()], 30).unwrap();
        assert!(
            s.starts_with('…') && s.ends_with('…') && s.contains("needle"),
            "{s}"
        );
        assert_eq!(snippet(text, &["zebra".into()], 50), None);
    }

    #[test]
    fn knows_supported_types() {
        assert_eq!(kind_of(&ext_of("Report.DOCX")), Some(Kind::Docx));
        assert_eq!(kind_of(&ext_of(".gitignore")), Some(Kind::Text));
        assert_eq!(kind_of(&ext_of("photo.jpg")), None);
        assert!(wanted("a.pdf", 1000) && !wanted("a.txt", MAX_TEXT_BYTES + 1));
    }
}
