//! Feature state and non-rendering logic.

use crate::services::wake::Wake;

use crate::services::highlight::{self, Span};
use lucis_rover_core::format::format_size;
use lucis_rover_ops::{
    osfs,
    textdiff::{self, Diff, Options, Text},
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

pub(super) const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Unchanged lines kept around each block when only differences are shown.
pub(super) const CONTEXT: usize = 3;

pub(super) const HEX_ROW: usize = 16;

pub(super) struct File {
    pub(super) path: PathBuf,
    pub(super) text: Text,
    pub(super) spans: Vec<Vec<Span>>,
    pub(super) size: u64,
    pub(super) modified: Option<SystemTime>,
    pub(super) dirty: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Disp {
    Row(usize),
    /// Hidden unchanged rows: (first row, count).
    Gap(usize, usize),
}

pub(super) struct TextView {
    pub(super) files: [File; 2],
    pub(super) diff: Diff,
    pub(super) disp: Vec<Disp>,
    /// Display index of every row (a hidden row maps to its gap).
    pub(super) disp_of_row: Vec<usize>,
    /// Longest line, in characters, for sideways scrolling.
    pub(super) widest: usize,
}

pub(super) struct Binary {
    pub(super) data: [Vec<u8>; 2],
    pub(super) meta: [(u64, Option<SystemTime>); 2],
    /// Hex rows containing a difference.
    pub(super) diff_rows: Vec<usize>,
    pub(super) differing: u64,
    pub(super) first: Option<usize>,
}

pub(super) enum Loaded {
    Text(Box<[File; 2]>, Diff),
    Binary(Binary),
    Error(String),
}

pub(super) enum Content {
    Empty,
    Loading(Arc<Mutex<Option<Loaded>>>),
    Text(Box<TextView>),
    Binary(Binary),
    Error(String),
}

pub(super) struct Snap {
    pub(super) lines: [Vec<String>; 2],
    pub(super) spans: [Vec<Vec<Span>>; 2],
    pub(super) dirty: [bool; 2],
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pending {
    Close,
    Reload,
}

pub(crate) struct FileDiff {
    pub(super) paths: [String; 2],
    pub(super) content: Content,
    pub(super) opts: Options,
    pub(super) only_diffs: bool,
    pub(super) expanded: HashSet<usize>,
    /// Current block (text) or difference row index (binary).
    pub(super) current: Option<usize>,
    /// Display row to scroll to next frame.
    pub(super) jump: Option<usize>,
    pub(super) hscroll: f32,
    pub(super) undo: Vec<Snap>,
    pub(super) confirm: Option<Pending>,
    pub(super) status: Option<String>,
    /// Opened from "Compare folders": go back there when closed.
    pub(crate) back_to_compare: bool,
    /// A file was saved, so a folder comparison is out of date.
    pub(crate) saved: bool,
}

impl FileDiff {
    pub(super) fn new(a: Option<PathBuf>, b: Option<PathBuf>, wake: &Wake, dark: bool) -> Self {
        let s = |p: Option<PathBuf>| p.map(|p| p.display().to_string()).unwrap_or_default();
        let mut d = Self {
            paths: [s(a), s(b)],
            content: Content::Empty,
            opts: Options::default(),
            only_diffs: false,
            expanded: HashSet::new(),
            current: None,
            jump: None,
            hscroll: 0.0,
            undo: Vec::new(),
            confirm: None,
            status: None,
            back_to_compare: false,
            saved: false,
        };
        if d.paths.iter().all(|p| !p.trim().is_empty()) {
            d.load(wake, dark);
        }
        d
    }

    pub(super) fn dirty(&self) -> bool {
        matches!(&self.content, Content::Text(v) if v.files.iter().any(|f| f.dirty))
    }

    pub(super) fn load(&mut self, wake: &Wake, dark: bool) {
        let paths = self
            .paths
            .clone()
            .map(|p| PathBuf::from(p.trim().trim_matches('"')));
        let slot = Arc::new(Mutex::new(None));
        let (out, opts, wake) = (slot.clone(), self.opts, wake.clone());
        std::thread::spawn(move || {
            let r = load(&paths, opts, dark);
            *out.lock().expect("not poisoned") = Some(r);
            wake.request();
        });
        self.content = Content::Loading(slot);
        self.undo.clear();
        self.current = None;
        self.expanded.clear();
        self.hscroll = 0.0;
        self.status = None;
    }

    pub(super) fn poll(&mut self) {
        let Content::Loading(slot) = &self.content else {
            return;
        };
        let Some(r) = slot.lock().expect("not poisoned").take() else {
            return;
        };
        self.content = match r {
            Loaded::Text(files, diff) => {
                let mut v = TextView {
                    files: *files,
                    diff,
                    disp: Vec::new(),
                    disp_of_row: Vec::new(),
                    widest: 0,
                };
                v.rebuild(self.only_diffs, &self.expanded);
                Content::Text(Box::new(v))
            }
            Loaded::Binary(b) => Content::Binary(b),
            Loaded::Error(e) => Content::Error(e),
        };
        self.jump_to(0);
    }

    /// Moves to block `i` (or the first difference) and scrolls it into view.
    pub(super) fn jump_to(&mut self, i: usize) {
        match &self.content {
            Content::Text(v) if !v.diff.hunks.is_empty() => {
                let i = i.min(v.diff.hunks.len() - 1);
                self.current = Some(i);
                self.jump = Some(v.disp_of_row[v.diff.hunks[i].rows.start]);
            }
            Content::Binary(b) if !b.diff_rows.is_empty() => {
                let i = i.min(b.diff_rows.len() - 1);
                self.current = Some(i);
                self.jump = Some(b.diff_rows[i]);
            }
            _ => self.current = None,
        }
    }

    pub(super) fn count(&self) -> usize {
        match &self.content {
            Content::Text(v) => v.diff.hunks.len(),
            Content::Binary(b) => b.diff_rows.len(),
            _ => 0,
        }
    }

    pub(super) fn rediff(&mut self) {
        if let Content::Text(v) = &mut self.content {
            v.diff = textdiff::diff(&v.files[0].text.lines, &v.files[1].text.lines, &self.opts);
            v.rebuild(self.only_diffs, &self.expanded);
            let n = v.diff.hunks.len();
            self.current = self.current.filter(|_| n > 0).map(|c| c.min(n - 1));
        }
    }

    pub(super) fn copy(&mut self, h: usize, to_right: bool) {
        let Content::Text(v) = &mut self.content else {
            return;
        };
        let Some(hunk) = v.diff.hunks.get(h).cloned() else {
            return;
        };
        let target = usize::from(to_right);
        if v.files[target].text.lossy {
            self.status = Some(
                "That file has characters that can't be saved back unchanged, so it's read-only."
                    .into(),
            );
            return;
        }
        self.undo.push(Snap {
            lines: [0, 1].map(|k| v.files[k].text.lines.clone()),
            spans: [0, 1].map(|k| v.files[k].spans.clone()),
            dirty: [0, 1].map(|k| v.files[k].dirty),
        });
        let [l, r] = &mut v.files;
        textdiff::copy_hunk(&mut l.text.lines, &mut r.text.lines, &hunk, to_right);
        if to_right {
            let src = l.spans[hunk.left.clone()].to_vec();
            r.spans.splice(hunk.right.clone(), src);
        } else {
            let src = r.spans[hunk.right.clone()].to_vec();
            l.spans.splice(hunk.left.clone(), src);
        }
        v.files[target].dirty = true;
        self.rediff();
        // Stay on the next block where this one was.
        if let Content::Text(v) = &self.content
            && !v.diff.hunks.is_empty()
        {
            self.current = Some(h.min(v.diff.hunks.len() - 1));
        }
    }

    pub(super) fn undo(&mut self) {
        let Content::Text(v) = &mut self.content else {
            return;
        };
        let Some(s) = self.undo.pop() else { return };
        let [l0, l1] = s.lines;
        let [s0, s1] = s.spans;
        for (f, (lines, spans, dirty)) in v
            .files
            .iter_mut()
            .zip([(l0, s0, s.dirty[0]), (l1, s1, s.dirty[1])])
        {
            f.text.lines = lines;
            f.spans = spans;
            f.dirty = dirty;
        }
        self.rediff();
    }

    pub(super) fn save(&mut self, side: usize) {
        let Content::Text(v) = &mut self.content else {
            return;
        };
        let f = &mut v.files[side];
        if !f.dirty {
            return;
        }
        // Don't overwrite changes made by another program since the file was opened.
        let now = osfs::metadata(&f.path).and_then(|m| m.modified()).ok();
        if now.is_some() && now != f.modified {
            self.status = Some(format!(
                "{} was changed by another program after it was opened. Reload it before saving.",
                name(&f.path)
            ));
            return;
        }
        match osfs::write(&f.path, textdiff::encode(&f.text)) {
            Ok(()) => {
                f.dirty = false;
                let md = osfs::metadata(&f.path).ok();
                f.modified = md.as_ref().and_then(|m| m.modified().ok());
                f.size = md.map_or(f.size, |m| m.len());
                self.saved = true;
                self.status = Some(format!("Saved {}", name(&f.path)));
            }
            Err(e) => self.status = Some(format!("Couldn't save {}: {e}", name(&f.path))),
        }
    }
}

impl TextView {
    pub(super) fn rebuild(&mut self, only_diffs: bool, expanded: &HashSet<usize>) {
        let rows = &self.diff.rows;
        let mut keep = vec![!only_diffs || self.diff.hunks.is_empty(); rows.len()];
        if !keep.first().copied().unwrap_or(true) {
            for h in &self.diff.hunks {
                let a = h.rows.start.saturating_sub(CONTEXT);
                let b = (h.rows.end + CONTEXT).min(rows.len());
                keep[a..b].iter_mut().for_each(|k| *k = true);
            }
        }
        self.disp.clear();
        self.disp_of_row = vec![0; rows.len()];
        let mut i = 0;
        while i < rows.len() {
            if keep[i] {
                self.disp_of_row[i] = self.disp.len();
                self.disp.push(Disp::Row(i));
                i += 1;
                continue;
            }
            let start = i;
            while i < rows.len() && !keep[i] {
                i += 1;
            }
            if expanded.contains(&start) {
                for r in start..i {
                    self.disp_of_row[r] = self.disp.len();
                    self.disp.push(Disp::Row(r));
                }
            } else {
                self.disp_of_row[start..i].fill(self.disp.len());
                self.disp.push(Disp::Gap(start, i - start));
            }
        }
        self.widest = self
            .files
            .iter()
            .flat_map(|f| f.text.lines.iter())
            .map(|l| l.chars().count() + 3 * l.matches('\t').count())
            .max()
            .unwrap_or(0);
    }
}

pub(super) fn name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

pub(super) fn load(paths: &[PathBuf; 2], opts: Options, dark: bool) -> Loaded {
    let mut raw = Vec::new();
    for p in paths {
        let md = match osfs::metadata(p) {
            Ok(m) => m,
            Err(e) => return Loaded::Error(format!("Can't open {}: {e}", p.display())),
        };
        if md.is_dir() {
            return Loaded::Error(format!(
                "{} is a folder. Use \"Compare folders\" for folders.",
                p.display()
            ));
        }
        if md.len() > MAX_BYTES {
            return Loaded::Error(format!(
                "{} is {}, too big to compare here (the limit is 64 MB).",
                name(p),
                format_size(md.len())
            ));
        }
        match osfs::read(p) {
            Ok(b) => raw.push((b, md.len(), md.modified().ok())),
            Err(e) => return Loaded::Error(format!("Can't read {}: {e}", p.display())),
        }
    }
    let Ok([(a, sa, ma), (b, sb, mb)]) = <[_; 2]>::try_from(raw) else {
        return Loaded::Error("Pick two files.".into());
    };
    if textdiff::is_binary(&a) || textdiff::is_binary(&b) {
        return Loaded::Binary(Binary::new([a, b], [(sa, ma), (sb, mb)]));
    }
    let file = |p: &Path, bytes: &[u8], size, modified| {
        let text = textdiff::decode(bytes);
        let spans = highlight::line_spans(p, &text.lines, dark)
            .unwrap_or_else(|| vec![Vec::new(); text.lines.len()]);
        File {
            path: p.to_path_buf(),
            text,
            spans,
            size,
            modified,
            dirty: false,
        }
    };
    let files = [file(&paths[0], &a, sa, ma), file(&paths[1], &b, sb, mb)];
    let diff = textdiff::diff(&files[0].text.lines, &files[1].text.lines, &opts);
    Loaded::Text(Box::new(files), diff)
}

impl Binary {
    pub(super) fn new(data: [Vec<u8>; 2], meta: [(u64, Option<SystemTime>); 2]) -> Self {
        let [a, b] = &data;
        let n = a.len().max(b.len());
        let mut diff_rows = Vec::new();
        let mut differing = 0u64;
        for row in 0..n.div_ceil(HEX_ROW) {
            let r = row * HEX_ROW..((row + 1) * HEX_ROW).min(n);
            let d = r.filter(|&i| a.get(i) != b.get(i)).count();
            if d > 0 {
                differing += d as u64;
                diff_rows.push(row);
            }
        }
        let first = textdiff::first_difference(a, b);
        Self {
            data,
            meta,
            diff_rows,
            differing,
            first,
        }
    }

    pub(super) fn rows(&self) -> usize {
        self.data[0].len().max(self.data[1].len()).div_ceil(HEX_ROW)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comparison(left: &str, right: &str) -> FileDiff {
        let file = |path: &str, source: &str, color| {
            let text = textdiff::decode(source.as_bytes());
            let spans = text
                .lines
                .iter()
                .map(|line| {
                    vec![Span {
                        range: 0..line.len(),
                        color,
                        italic: false,
                    }]
                })
                .collect();
            File {
                path: path.into(),
                text,
                spans,
                size: source.len() as u64,
                modified: None,
                dirty: false,
            }
        };
        let mut comparison = FileDiff::new(None, None, &Wake::new(|_| {}), true);
        comparison.content = Content::Text(Box::new(TextView {
            files: [
                file("left.rs", left, [10, 20, 30]),
                file("right.rs", right, [40, 50, 60]),
            ],
            diff: textdiff::diff(&[], &[], &Options::default()),
            disp: Vec::new(),
            disp_of_row: Vec::new(),
            widest: 0,
        }));
        comparison.rediff();
        comparison
    }

    #[test]
    fn copy_and_undo_restore_target_lines_syntax_and_dirty_flags() {
        for to_right in [false, true] {
            let mut comparison = comparison("same\nleft\nlast\n", "same\nright\nlast\n");
            comparison.copy(0, to_right);
            let Content::Text(view) = &comparison.content else {
                panic!("expected text comparison");
            };
            let target = usize::from(to_right);
            let source = 1 - target;
            assert_eq!(view.files[target].text.lines, view.files[source].text.lines);
            assert!(view.files[target].dirty);
            assert_eq!(
                view.files[target].spans[1][0].color,
                view.files[source].spans[1][0].color
            );
            assert_eq!(comparison.count(), 0);
            comparison.undo();
            let Content::Text(view) = &comparison.content else {
                panic!("expected text comparison");
            };
            assert_eq!(view.files[0].text.lines[1], "left");
            assert_eq!(view.files[1].text.lines[1], "right");
            assert_eq!(view.files[0].spans[1][0].color, [10, 20, 30]);
            assert_eq!(view.files[1].spans[1][0].color, [40, 50, 60]);
            assert!(view.files.iter().all(|file| !file.dirty));
            assert_eq!(comparison.count(), 1);
        }
    }

    #[test]
    fn expanding_hidden_context_preserves_difference_scroll_mapping() {
        let lines: Vec<_> = (0..20).map(|line| format!("line {line}")).collect();
        let left = lines.join("\n");
        let mut right = lines;
        right[10] = "changed".into();
        let mut comparison = comparison(&left, &right.join("\n"));
        comparison.only_diffs = true;
        comparison.rediff();
        let Content::Text(view) = &comparison.content else {
            panic!("expected text comparison");
        };
        assert!(matches!(view.disp[0], Disp::Gap(0, _)));
        comparison.expanded.insert(0);
        comparison.rediff();
        comparison.jump_to(0);
        let Content::Text(view) = &comparison.content else {
            panic!("expected text comparison");
        };
        assert!(matches!(view.disp[0], Disp::Row(0)));
        let start = view.diff.hunks[0].rows.start;
        assert_eq!(comparison.jump, Some(view.disp_of_row[start]));
        assert!(matches!(view.disp[view.disp_of_row[start]], Disp::Row(row) if row == start));
    }
}
