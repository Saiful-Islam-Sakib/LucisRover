//! Syntax highlighting for code previews (Sublime Text grammars via syntect). Runs on the preview
//! worker thread; only the first part of big files is coloured.

use std::{ops::Range, path::Path, sync::LazyLock};

use eframe::egui::{
    Color32, FontId,
    text::{LayoutJob, TextFormat},
};
use syntect::{
    easy::HighlightLines,
    highlighting::{FontStyle, ThemeSet},
    parsing::SyntaxSet,
    util::LinesWithEndings,
};

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

const MAX_BYTES: usize = 512 * 1024;
const MAX_LINES: usize = 10_000;

#[derive(Debug, Clone)]
pub(crate) struct Span {
    pub range: Range<usize>,
    pub color: Color32,
    pub italic: bool,
}

/// Colour spans for `text`, or `None` when the file type isn't recognised as code or markup.
pub(crate) fn spans(path: &Path, text: &str, dark: bool) -> Option<Vec<Span>> {
    let ss = &*SYNTAXES;
    let name = path.file_name()?.to_str()?;
    let syntax = path
        .extension()
        .and_then(|e| e.to_str())
        .and_then(|e| ss.find_syntax_by_extension(&e.to_ascii_lowercase()))
        // "Makefile", ".bashrc" and the like.
        .or_else(|| ss.find_syntax_by_extension(name))
        .or_else(|| ss.find_syntax_by_first_line(text.lines().next().unwrap_or("")))?;
    if syntax.name == "Plain Text" {
        return None;
    }
    let theme = &THEMES.themes[if dark {
        "base16-ocean.dark"
    } else {
        "InspiredGitHub"
    }];
    let mut h = HighlightLines::new(syntax, theme);
    let mut out = Vec::new();
    let mut offset = 0;
    for (n, line) in LinesWithEndings::from(text).enumerate() {
        if offset >= MAX_BYTES || n >= MAX_LINES {
            break;
        }
        let Ok(regions) = h.highlight_line(line, ss) else {
            break;
        };
        for (style, piece) in regions {
            let c = style.foreground;
            let range = offset..offset + piece.len();
            offset = range.end;
            let color = Color32::from_rgb(c.r, c.g, c.b);
            let italic = style.font_style.contains(FontStyle::ITALIC);
            // Neighbours with the same look are merged to keep the layout small.
            match out.last_mut() {
                Some(Span {
                    range: r,
                    color: pc,
                    italic: pi,
                }) if *pc == color && *pi == italic => r.end = range.end,
                _ => out.push(Span {
                    range,
                    color,
                    italic,
                }),
            }
        }
    }
    Some(out)
}

/// [`spans`] split per line, with ranges relative to each line; lines past the highlighting
/// limit get no spans (drawn plain).
pub(crate) fn line_spans(path: &Path, lines: &[String], dark: bool) -> Option<Vec<Vec<Span>>> {
    let text = lines.join("\n");
    let all = spans(path, &text, dark)?;
    let mut out = vec![Vec::new(); lines.len()];
    let mut start = 0;
    let mut it = all.into_iter().peekable();
    for (n, line) in lines.iter().enumerate() {
        let end = start + line.len();
        while let Some(s) = it.peek_mut() {
            if s.range.start >= end {
                break;
            }
            let (a, b) = (s.range.start.max(start), s.range.end.min(end));
            if a < b {
                out[n].push(Span {
                    range: a - start..b - start,
                    color: s.color,
                    italic: s.italic,
                });
            }
            if s.range.end <= end + 1 {
                it.next();
            } else {
                s.range.start = end + 1;
                break;
            }
        }
        start = end + 1;
    }
    Some(out)
}

/// A layout job for `text` coloured by `spans`; anything past the last span is `plain`.
pub(crate) fn job(text: &str, spans: &[Span], font: FontId, plain: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = |color, italics| TextFormat {
        font_id: font.clone(),
        color,
        italics,
        ..Default::default()
    };
    let mut end = 0;
    for s in spans {
        if let Some(piece) = text.get(s.range.clone()) {
            job.append(piece, 0.0, format(s.color, s.italic));
            end = s.range.end;
        }
    }
    if end < text.len() {
        job.append(&text[end..], 0.0, format(plain, false));
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_code_but_not_plain_text() {
        let code = "fn main() {\n    let x = \"hi\"; // note\n}\n";
        let found = spans(Path::new("main.rs"), code, true).unwrap();
        // Spans cover the text exactly, in order.
        assert_eq!(found.first().unwrap().range.start, 0);
        assert_eq!(found.last().unwrap().range.end, code.len());
        assert!(found.windows(2).all(|w| w[0].range.end == w[1].range.start));
        // Keyword, string and comment don't all share one colour.
        let colors: std::collections::HashSet<_> = found.iter().map(|s| s.color).collect();
        assert!(colors.len() >= 3, "{colors:?}");
        assert!(spans(Path::new("notes.txt"), "just words", true).is_none());
        assert!(spans(Path::new("script"), "#!/bin/bash\necho hi\n", true).is_some());
    }

    #[test]
    fn line_spans_cover_each_line() {
        let lines: Vec<String> = ["fn a() {", "    let s = \"x\";", "}"]
            .map(str::to_owned)
            .to_vec();
        let per = line_spans(Path::new("a.rs"), &lines, true).unwrap();
        assert_eq!(per.len(), 3);
        for (l, s) in lines.iter().zip(&per) {
            assert_eq!(s.first().unwrap().range.start, 0);
            assert_eq!(s.last().unwrap().range.end, l.len());
        }
    }
}
