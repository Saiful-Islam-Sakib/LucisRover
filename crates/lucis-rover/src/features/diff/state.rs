//! Feature state and non-rendering logic.

use crate::services::{
    file_edit::{self, Outcome, Request, Source},
    highlight::{self, Span},
    tasks::{self, CancelToken, Task},
    wake::Wake,
};
use lucis_rover_core::format::format_size;
use lucis_rover_core::path_draft::PathDraft;
use lucis_rover_ops::{
    osfs,
    textdiff::{self, Diff, Options, Text},
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::SystemTime,
};

pub(super) const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Unchanged lines kept around each block when only differences are shown.
pub(super) const CONTEXT: usize = 3;

pub(super) const HEX_ROW: usize = 16;

pub(super) struct File {
    pub(super) path: PathBuf,
    pub(super) text: Arc<Text>,
    pub(super) spans: Vec<Vec<Span>>,
    pub(super) size: u64,
    pub(super) modified: Option<SystemTime>,
    /// Loaded/saved content, or None after an uncertain write.
    original_hash: Option<[u8; 32]>,
    pub(super) dirty: bool,
}

impl File {
    fn source(&self) -> Source {
        Source {
            size: self.size,
            modified: self.modified,
            hash: self.original_hash,
        }
    }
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
    Loading(Task<Loaded>),
    Text(Box<TextView>),
    Binary(Binary),
    Error(String),
}

pub(super) struct Snap {
    pub(super) lines: [Vec<String>; 2],
    pub(super) spans: [Vec<Vec<Span>>; 2],
    pub(super) dirty: [bool; 2],
    saved_hashes: [Option<[u8; 32]>; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pending {
    Close,
    Reload,
}

#[derive(Clone)]
struct SaveIdentity {
    side: usize,
    path: PathBuf,
    source: Source,
    started: Arc<AtomicBool>,
}

#[derive(Debug)]
struct SideSave {
    side: usize,
    outcome: Outcome,
}

struct Saving {
    task: Task<()>,
    results: Receiver<SideSave>,
    requests: Vec<SaveIdentity>,
    completed: HashSet<usize>,
    failed: bool,
}

pub(crate) struct FileDiff {
    pub(super) paths: [PathDraft; 2],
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
    pub(super) after_save: Option<Pending>,
    saving: Option<Saving>,
    pub(super) status: Option<String>,
    /// Opened from "Compare folders": go back there when closed.
    pub(crate) back_to_compare: bool,
    /// A file was saved, so a folder comparison is out of date.
    pub(crate) saved: bool,
}

impl FileDiff {
    pub(super) fn new(a: Option<PathBuf>, b: Option<PathBuf>, wake: &Wake, dark: bool) -> Self {
        let s = |p: Option<PathBuf>| p.map(PathDraft::from).unwrap_or_default();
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
            after_save: None,
            saving: None,
            status: None,
            back_to_compare: false,
            saved: false,
        };
        if d.paths.iter().all(|p| !p.text().trim().is_empty()) {
            d.load(wake, dark);
        }
        d
    }

    pub(crate) fn dirty(&self) -> bool {
        matches!(&self.content, Content::Text(v) if v.files.iter().any(|f| f.dirty))
    }

    pub(crate) fn saving(&self) -> bool {
        self.saving.is_some()
    }

    fn block_while_saving(&mut self) -> bool {
        if self.saving() {
            self.status.get_or_insert_with(|| {
                "Saving file changes; wait before editing or replacing the comparison.".into()
            });
            true
        } else {
            false
        }
    }

    pub(super) fn take_after_save(&mut self) -> Option<Pending> {
        if self.saving() {
            return None;
        }
        self.after_save.take().filter(|_| !self.dirty())
    }

    pub(super) fn load(&mut self, wake: &Wake, dark: bool) {
        let paths = self.paths.each_ref().map(|p| p.value().into_owned());
        let opts = self.opts;
        self.start_worker(wake, move |cancel| load(&paths, opts, dark, cancel));
    }

    fn start_worker(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Loaded + Send + 'static,
    ) {
        if self.block_while_saving() {
            return;
        }
        self.content = Content::Empty;
        self.confirm = None;
        self.after_save = None;
        self.undo.clear();
        self.current = None;
        self.jump = None;
        self.expanded.clear();
        self.hscroll = 0.0;
        self.status = None;
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        self.content = match tasks::spawn("file-comparison", wake, cancel, move || {
            work(&worker_cancel)
        }) {
            Ok(task) => Content::Loading(task),
            Err(error) => Content::Error(error.to_string()),
        };
    }

    pub(super) fn poll(&mut self) {
        self.poll_saves();
        let Content::Loading(task) = &mut self.content else {
            return;
        };
        let Some(r) = task.try_take() else {
            return;
        };
        self.content = match r.unwrap_or_else(|error| Loaded::Error(error.to_string())) {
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
        if self.block_while_saving() {
            return;
        }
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
            saved_hashes: [0, 1].map(|k| v.files[k].original_hash),
        });
        let [l, r] = &mut v.files;
        textdiff::copy_hunk(
            &mut Arc::make_mut(&mut l.text).lines,
            &mut Arc::make_mut(&mut r.text).lines,
            &hunk,
            to_right,
        );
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
        if self.block_while_saving() {
            return;
        }
        let Content::Text(v) = &mut self.content else {
            return;
        };
        let Some(s) = self.undo.pop() else { return };
        let [l0, l1] = s.lines;
        let [s0, s1] = s.spans;
        for (side, (f, (lines, spans, dirty))) in v
            .files
            .iter_mut()
            .zip([(l0, s0, s.dirty[0]), (l1, s1, s.dirty[1])])
            .enumerate()
        {
            Arc::make_mut(&mut f.text).lines = lines;
            f.spans = spans;
            f.dirty = if f.original_hash.is_none() {
                true
            } else if f.original_hash == s.saved_hashes[side] {
                dirty
            } else {
                Some(<[u8; 32]>::from(Sha256::digest(textdiff::encode(&f.text)))) != f.original_hash
            };
        }
        self.rediff();
    }

    pub(super) fn save(&mut self, side: usize, wake: &Wake) {
        if side >= 2 {
            self.status = Some("Couldn't save: the comparison side is invalid.".into());
            return;
        }
        self.save_selected([side == 0, side == 1], wake);
    }

    pub(crate) fn save_all(&mut self, wake: &Wake) {
        self.save_selected([true, true], wake);
    }

    fn save_selected(&mut self, sides: [bool; 2], wake: &Wake) {
        if self.block_while_saving() {
            return;
        }
        let Content::Text(view) = &self.content else {
            return;
        };
        let requests: Vec<_> = view
            .files
            .iter()
            .enumerate()
            .filter(|(side, file)| sides[*side] && file.dirty)
            .map(|(side, file)| {
                let source = file.source();
                (
                    SaveIdentity {
                        side,
                        path: file.path.clone(),
                        source,
                        started: Arc::new(AtomicBool::new(false)),
                    },
                    Request {
                        path: file.path.clone(),
                        source,
                        text: file.text.clone(),
                    },
                )
            })
            .collect();
        if requests.is_empty() {
            return;
        }
        let identities = requests
            .iter()
            .map(|(identity, _)| identity.clone())
            .collect();
        let worker_wake = wake.clone();
        self.start_save_worker(wake, identities, move |cancel, results| {
            for (identity, request) in requests {
                let outcome = file_edit::save(&request, cancel, &identity.started);
                if let Err(lost) = results.send(SideSave {
                    side: identity.side,
                    outcome,
                }) {
                    eprintln!(
                        "File-comparison save owner closed: {}",
                        lost.0.outcome.message()
                    );
                    return;
                }
                worker_wake.request();
            }
        });
    }

    fn start_save_worker(
        &mut self,
        wake: &Wake,
        requests: Vec<SaveIdentity>,
        work: impl FnOnce(&CancelToken, Sender<SideSave>) + Send + 'static,
    ) {
        if self.block_while_saving() {
            return;
        }
        let (tx, results) = mpsc::channel();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        match tasks::spawn("file-comparison-save", wake, cancel, move || {
            work(&worker_cancel, tx)
        }) {
            Ok(task) => {
                self.status = None;
                self.saving = Some(Saving {
                    task,
                    results,
                    requests,
                    completed: HashSet::new(),
                    failed: false,
                });
            }
            Err(error) => self.status = Some(error.to_string()),
        }
    }

    fn poll_saves(&mut self) {
        let Some(saving) = &mut self.saving else {
            return;
        };
        // Exit is checked before draining, so terminal collection includes every queued result.
        let terminal = saving.task.try_take();
        let results: Vec<_> = saving.results.try_iter().collect();
        for result in results {
            let identity = self.saving.as_mut().and_then(|saving| {
                let identity = saving
                    .requests
                    .iter()
                    .find(|request| request.side == result.side)?;
                saving
                    .completed
                    .insert(result.side)
                    .then(|| identity.clone())
            });
            let (message, succeeded) = match identity {
                Some(identity) => self.apply_save(&identity, result.outcome),
                None => {
                    self.saved |= result.outcome.may_have_changed();
                    ("The file-comparison save returned an unexpected or duplicate result; your edits remain available.".into(), false)
                }
            };
            if let Some(saving) = &mut self.saving {
                saving.failed |= !succeeded;
            }
            self.append_status(message);
        }
        let Some(terminal) = terminal else { return };
        let Some(mut saving) = self.saving.take() else {
            return;
        };
        let missing: Vec<_> = saving
            .requests
            .iter()
            .filter(|request| !saving.completed.contains(&request.side))
            .collect();
        if terminal.is_err() || !missing.is_empty() {
            for request in missing {
                if request.started.load(Ordering::Acquire) {
                    self.saved = true;
                    if let Content::Text(view) = &mut self.content
                        && let Some(file) = view.files.get_mut(request.side)
                        && file.path == request.path
                        && file.source() == request.source
                    {
                        file.original_hash = None;
                        file.modified = None;
                        file.dirty = true;
                    }
                }
            }
            let error = match terminal {
                Err(error) => error.to_string(),
                Ok(()) => "File-comparison save stopped without all requested results.".into(),
            };
            self.append_status(format!("{error} Your unsaved comparison remains available; reload any uncertain files before saving again."));
            saving.failed = true;
        }
        if saving.failed {
            self.after_save = None;
        }
    }

    fn apply_save(&mut self, identity: &SaveIdentity, outcome: Outcome) -> (String, bool) {
        self.saved |= outcome.may_have_changed();
        if let Content::Text(view) = &mut self.content
            && let Some(file) = view.files.get_mut(identity.side)
            && file.path == identity.path
            && file.source() == identity.source
        {
            match outcome {
                Outcome::Saved { source, message } => {
                    file.size = source.size;
                    file.modified = source.modified;
                    file.original_hash = source.hash;
                    file.dirty = false;
                    return (message, true);
                }
                Outcome::Failed {
                    message,
                    may_have_changed,
                } => {
                    if may_have_changed {
                        file.original_hash = None;
                        file.modified = None;
                    }
                    return (message, false);
                }
            }
        }
        (
            format!(
                "{}; the comparison changed before the result arrived, so it was not applied. Your edits remain available.",
                outcome.message()
            ),
            false,
        )
    }

    fn append_status(&mut self, message: String) {
        match &mut self.status {
            Some(status) => {
                status.push_str("; ");
                status.push_str(&message);
            }
            None => self.status = Some(message),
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

pub(super) fn load(
    paths: &[PathBuf; 2],
    opts: Options,
    dark: bool,
    cancel: &CancelToken,
) -> Loaded {
    let cancelled = || Loaded::Error("File comparison cancelled.".into());
    let mut raw = Vec::new();
    for p in paths {
        if cancel.is_cancelled() {
            return cancelled();
        }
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
        let mut file = match osfs::open_snapshot(p) {
            Ok(file) => file,
            Err(error) => return Loaded::Error(format!("Can't read {}: {error}", p.display())),
        };
        let md = match file.metadata() {
            Ok(metadata) => metadata,
            Err(error) => return Loaded::Error(format!("Can't inspect {}: {error}", p.display())),
        };
        if md.len() > MAX_BYTES {
            return Loaded::Error(format!(
                "{} is {}, too big to compare here (the limit is 64 MB).",
                name(p),
                format_size(md.len())
            ));
        }
        let bytes = match osfs::read_bounded(&mut file, MAX_BYTES) {
            Ok(bytes) => bytes,
            Err(error) => return Loaded::Error(format!("Can't read {}: {error}", p.display())),
        };
        if cancel.is_cancelled() {
            return cancelled();
        }
        if bytes.len() as u64 > MAX_BYTES {
            return Loaded::Error(format!(
                "{} grew beyond the 64 MB comparison limit while it was being read.",
                name(p)
            ));
        }
        let after = match file.metadata() {
            Ok(metadata) => metadata,
            Err(error) => return Loaded::Error(format!("Can't inspect {}: {error}", p.display())),
        };
        if md.len() != bytes.len() as u64
            || after.len() != md.len()
            || after.modified().ok() != md.modified().ok()
        {
            return Loaded::Error(format!(
                "{} changed while it was being read. Reload it before comparing.",
                name(p)
            ));
        }
        raw.push((bytes, md.len(), md.modified().ok()));
    }
    let Ok([(a, sa, ma), (b, sb, mb)]) = <[_; 2]>::try_from(raw) else {
        return Loaded::Error("Pick two files.".into());
    };
    if cancel.is_cancelled() {
        return cancelled();
    }
    if textdiff::is_binary(&a) || textdiff::is_binary(&b) {
        let binary = Binary::new([a, b], [(sa, ma), (sb, mb)]);
        return if cancel.is_cancelled() {
            cancelled()
        } else {
            Loaded::Binary(binary)
        };
    }
    let file = |p: &Path, bytes: &[u8], size, modified| {
        let text = textdiff::decode(bytes);
        let spans = highlight::line_spans(p, &text.lines, dark)
            .unwrap_or_else(|| vec![Vec::new(); text.lines.len()]);
        File {
            path: p.to_path_buf(),
            text: Arc::new(text),
            spans,
            size,
            modified,
            original_hash: Some(Sha256::digest(bytes).into()),
            dirty: false,
        }
    };
    let left = file(&paths[0], &a, sa, ma);
    if cancel.is_cancelled() {
        return cancelled();
    }
    let right = file(&paths[1], &b, sb, mb);
    if cancel.is_cancelled() {
        return cancelled();
    }
    let files = [left, right];
    let diff = textdiff::diff(&files[0].text.lines, &files[1].text.lines, &opts);
    if cancel.is_cancelled() {
        cancelled()
    } else {
        Loaded::Text(Box::new(files), diff)
    }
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
    use std::{
        fs,
        sync::mpsc::{self, Receiver, Sender},
        time::{Duration, Instant},
    };

    type Controlled = (Sender<Loaded>, CancelToken, Receiver<()>);

    fn controlled(comparison: &mut FileDiff) -> Controlled {
        let (result, rx) = mpsc::channel();
        let (token, token_rx) = mpsc::channel();
        let (notified, notification) = mpsc::channel();
        comparison.start_worker(
            &Wake::new(move |_| {
                let _ = notified.send(());
            }),
            move |cancel| {
                token.send(cancel.clone()).unwrap();
                rx.recv_timeout(Duration::from_secs(3)).unwrap()
            },
        );
        (
            result,
            token_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            notification,
        )
    }

    fn finish(comparison: &mut FileDiff) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while matches!(comparison.content, Content::Loading(_)) {
            assert!(Instant::now() < deadline, "file comparison load timed out");
            comparison.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn finish_saves(comparison: &mut FileDiff) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while comparison.saving() {
            assert!(Instant::now() < deadline, "file comparison save timed out");
            comparison.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn controlled_save(comparison: &mut FileDiff) -> (Sender<SideSave>, Sender<()>, CancelToken) {
        let Content::Text(view) = &comparison.content else {
            panic!("expected text comparison");
        };
        let file = &view.files[1];
        let identity = SaveIdentity {
            side: 1,
            path: file.path.clone(),
            source: file.source(),
            started: Arc::new(AtomicBool::new(false)),
        };
        let (ready, worker) = mpsc::channel();
        let (release, finish) = mpsc::channel();
        comparison.start_save_worker(
            &Wake::new(|_| {}),
            vec![identity],
            move |cancel, results| {
                ready.send((results, cancel.clone())).unwrap();
                finish.recv_timeout(Duration::from_secs(3)).unwrap();
            },
        );
        let (results, cancel) = worker.recv_timeout(Duration::from_secs(3)).unwrap();
        (results, release, cancel)
    }

    fn on_disk(left: &str, right: &str) -> (crate::archive::tests::Temp, FileDiff) {
        let temp = crate::archive::tests::Temp::new("diff-io");
        let paths = ["left.rs", "right.rs"].map(|name| temp.0.join(name));
        fs::write(&paths[0], left).unwrap();
        fs::write(&paths[1], right).unwrap();
        let mut comparison = FileDiff::new(
            Some(paths[0].clone()),
            Some(paths[1].clone()),
            &Wake::new(|_| {}),
            true,
        );
        finish(&mut comparison);
        assert!(matches!(comparison.content, Content::Text(_)));
        (temp, comparison)
    }

    #[cfg(windows)]
    fn native_path_save_targets_the_selection_or_explicit_edit(
        name: std::ffi::OsString,
        alias: std::ffi::OsString,
        explicit_alias: bool,
    ) {
        let temp = crate::archive::tests::Temp::new("diff-native-path-save");
        let source = temp.0.join(name);
        let alias = temp.0.join(alias);
        let other = temp.0.join("other.txt");
        osfs::write(&source, b"native original\n").unwrap();
        osfs::write(&alias, b"foreign alias\n").unwrap();
        osfs::write(&other, b"replacement\n").unwrap();
        let wake = Wake::new(|_| {});
        let mut comparison = FileDiff::new(Some(source.clone()), Some(other), &wake, true);
        finish(&mut comparison);
        assert!(matches!(comparison.content, Content::Text(_)));
        if explicit_alias {
            comparison.paths[0].apply_edit();
            comparison.load(&wake, true);
            finish(&mut comparison);
        }
        comparison.copy(0, false);
        comparison.save(0, &wake);
        finish_saves(&mut comparison);
        assert!(!comparison.dirty(), "{:?}", comparison.status);
        if explicit_alias {
            assert_eq!(osfs::read(&alias).unwrap(), b"replacement\n");
            assert_eq!(osfs::read(&source).unwrap(), b"native original\n");
        } else {
            assert_eq!(osfs::read(&alias).unwrap(), b"foreign alias\n");
            assert_eq!(osfs::read(&source).unwrap(), b"replacement\n");
        }
    }

    #[cfg(windows)]
    #[test]
    fn saving_a_native_path_draft_never_overwrites_its_replacement_display_alias() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        native_path_save_targets_the_selection_or_explicit_edit(
            OsString::from_wide(&[0xd800]),
            OsString::from_wide(&[0xfffd]),
            false,
        );
    }

    #[cfg(windows)]
    #[test]
    fn saving_a_native_path_draft_keeps_a_literal_trailing_space() {
        native_path_save_targets_the_selection_or_explicit_edit(
            "source.txt ".into(),
            "source.txt".into(),
            false,
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_explicit_display_alias_edit_can_retarget_the_native_comparison() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        native_path_save_targets_the_selection_or_explicit_edit(
            OsString::from_wide(&[0xd800]),
            OsString::from_wide(&[0xfffd]),
            true,
        );
    }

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
                text: Arc::new(text),
                spans,
                size: source.len() as u64,
                modified: None,
                original_hash: Some(Sha256::digest(source.as_bytes()).into()),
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

    #[test]
    fn replacing_queued_loads_rejects_old_results_and_resets_request_navigation() {
        let mut comparison = comparison("left\n", "right\n");
        comparison.copy(0, true);
        comparison.current = Some(9);
        comparison.jump = Some(17);
        comparison.hscroll = 15.0;
        comparison.expanded.insert(3);
        comparison.status = Some("old".into());
        let (old, cancel, queued) = controlled(&mut comparison);
        old.send(Loaded::Error("old queued failure".into()))
            .unwrap();
        queued.recv_timeout(Duration::from_secs(3)).unwrap();
        let (current, _, _) = controlled(&mut comparison);
        assert!(cancel.is_cancelled());
        assert!(comparison.undo.is_empty() && comparison.expanded.is_empty());
        assert!(comparison.current.is_none() && comparison.jump.is_none());
        assert_eq!(comparison.hscroll, 0.0);
        assert!(comparison.status.is_none());
        comparison.poll();
        assert!(matches!(comparison.content, Content::Loading(_)));
        current
            .send(Loaded::Binary(Binary::new(
                [vec![1], vec![2]],
                [(1, None), (1, None)],
            )))
            .unwrap();
        finish(&mut comparison);
        assert!(matches!(comparison.content, Content::Binary(_)));
        assert_eq!(comparison.count(), 1);
        assert_eq!(comparison.jump, Some(0));
    }

    #[test]
    fn closing_retires_a_load_without_waiting_for_its_late_result() {
        let mut comparison = comparison("left\n", "right\n");
        let (result, cancel, queued) = controlled(&mut comparison);
        drop(comparison);
        assert!(cancel.is_cancelled());
        result
            .send(Loaded::Error("closed late result".into()))
            .unwrap();
        queued.recv_timeout(Duration::from_secs(3)).unwrap();
    }

    #[test]
    fn loader_panics_end_loading_with_an_explicit_named_error() {
        let mut comparison = comparison("left\n", "right\n");
        comparison.start_worker(&Wake::new(|_| {}), |_| {
            panic!("controlled file comparison failure")
        });
        finish(&mut comparison);
        assert!(matches!(
            comparison.content,
            Content::Error(error) if error.contains("file-comparison")
                && error.contains("controlled file comparison failure")
        ));
    }

    #[test]
    fn cancelled_loading_stops_before_opening_files() {
        let cancel = CancelToken::default();
        cancel.cancel();
        assert!(matches!(
            load(
                &[PathBuf::from("not-opened-left"), PathBuf::from("not-opened-right")],
                Options::default(),
                true,
                &cancel,
            ),
            Loaded::Error(error) if error == "File comparison cancelled."
        ));
    }

    #[test]
    fn save_does_not_recreate_deleted_files_or_trust_missing_original_metadata() {
        for deleted in [true, false] {
            let (temp, mut comparison) = on_disk("left\n", "right\n");
            let right = temp.0.join("right.rs");
            comparison.copy(0, true);
            if deleted {
                fs::remove_file(&right).unwrap();
            } else if let Content::Text(view) = &mut comparison.content {
                view.files[1].modified = None;
            }
            comparison.save(1, &Wake::new(|_| {}));
            finish_saves(&mut comparison);
            assert!(comparison.dirty());
            assert!(!comparison.saved);
            assert!(comparison.status.as_deref().unwrap().contains("Couldn't"));
            if deleted {
                assert!(
                    !right.exists(),
                    "saving recreated an externally deleted file"
                );
            } else {
                assert_eq!(fs::read(&right).unwrap(), b"right\n");
            }
        }
    }

    #[test]
    fn save_rejects_external_edits_with_identical_size_and_timestamp() {
        let (temp, mut comparison) = on_disk("left!\n", "right\n");
        let right = temp.0.join("right.rs");
        let Content::Text(view) = &comparison.content else {
            panic!("expected text comparison");
        };
        let original = view.files[1].modified.unwrap();
        comparison.copy(0, true);
        fs::write(&right, b"other\n").unwrap();
        let file = fs::OpenOptions::new().write(true).open(&right).unwrap();
        file.set_modified(original).unwrap();
        drop(file);
        assert_eq!(fs::metadata(&right).unwrap().modified().unwrap(), original);
        comparison.save(1, &Wake::new(|_| {}));
        finish_saves(&mut comparison);
        assert!(comparison.dirty() && !comparison.saved);
        assert!(
            comparison
                .status
                .as_deref()
                .unwrap()
                .contains("changed by another program")
        );
        assert_eq!(fs::read(&right).unwrap(), b"other\n");
    }

    #[test]
    fn save_all_keeps_partial_errors_and_refreshes_successful_save_metadata() {
        let (temp, mut comparison) = on_disk("left\n", "right\n");
        comparison.copy(0, true);
        let Content::Text(view) = &mut comparison.content else {
            panic!("expected text comparison");
        };
        view.files[0].dirty = true;
        fs::remove_file(temp.0.join("left.rs")).unwrap();
        comparison.save_all(&Wake::new(|_| {}));
        finish_saves(&mut comparison);
        let status = comparison.status.as_deref().unwrap();
        assert!(status.contains("Couldn't save left.rs") && status.contains("Saved right.rs"));
        assert!(comparison.dirty() && comparison.saved);
        let right = temp.0.join("right.rs");
        assert_eq!(fs::read(&right).unwrap(), b"left\n");
        let Content::Text(view) = &mut comparison.content else {
            panic!("expected text comparison");
        };
        assert!(view.files[0].dirty && !view.files[1].dirty);
        Arc::make_mut(&mut view.files[1].text).lines[0] = "second".into();
        view.files[1].dirty = true;
        comparison.save(1, &Wake::new(|_| {}));
        finish_saves(&mut comparison);
        assert!(
            comparison
                .status
                .as_deref()
                .unwrap()
                .starts_with("Saved right.rs")
        );
        assert_eq!(fs::read(right).unwrap(), b"second\n");
    }

    #[test]
    fn undoing_a_saved_copy_marks_the_restored_content_dirty_and_can_save_it() {
        let (temp, mut comparison) = on_disk("left\n", "right\n");
        let right = temp.0.join("right.rs");
        comparison.copy(0, true);
        comparison.save(1, &Wake::new(|_| {}));
        finish_saves(&mut comparison);
        assert!(!comparison.dirty());
        assert_eq!(fs::read(&right).unwrap(), b"left\n");
        comparison.undo();
        assert!(
            comparison.dirty(),
            "undo restored an obsolete pre-save clean flag"
        );
        comparison.save(1, &Wake::new(|_| {}));
        finish_saves(&mut comparison);
        assert!(!comparison.dirty());
        assert_eq!(fs::read(right).unwrap(), b"right\n");
    }

    #[test]
    fn undo_before_save_preserves_the_clean_state_of_mixed_line_endings() {
        let mut comparison = comparison("same\r\nleft\nlast\r\n", "same\r\nright\nlast\r\n");
        comparison.copy(0, true);
        comparison.undo();
        let Content::Text(view) = &comparison.content else {
            panic!("expected text comparison");
        };
        assert!(
            view.files
                .iter()
                .all(|file| file.text.mixed_eol && !file.dirty)
        );
    }

    #[test]
    fn saving_blocks_edits_and_replacement_and_defers_close_until_worker_exit() {
        let mut comparison = comparison("left\n", "right\n");
        comparison.copy(0, true);
        let (results, release, cancel) = controlled_save(&mut comparison);
        let generation = comparison.saving.as_ref().unwrap().task.generation();
        comparison.after_save = Some(Pending::Close);
        results
            .send(SideSave {
                side: 1,
                outcome: Outcome::Saved {
                    source: Source {
                        size: 5,
                        modified: Some(SystemTime::now()),
                        hash: Some(Sha256::digest(b"left\n").into()),
                    },
                    message: "Saved right.rs".into(),
                },
            })
            .unwrap();
        comparison.poll();
        assert!(!comparison.dirty());
        assert!(comparison.saving());
        assert_eq!(comparison.take_after_save(), None);
        comparison.undo();
        comparison.copy(0, false);
        comparison.load(&Wake::new(|_| {}), true);
        comparison.save_all(&Wake::new(|_| {}));
        assert!(matches!(comparison.content, Content::Text(_)));
        assert_eq!(comparison.undo.len(), 1);
        assert_eq!(
            comparison.saving.as_ref().unwrap().task.generation(),
            generation
        );
        assert!(!cancel.is_cancelled());
        release.send(()).unwrap();
        finish_saves(&mut comparison);
        assert_eq!(comparison.take_after_save(), Some(Pending::Close));
    }

    #[test]
    fn uncertain_write_results_keep_undo_dirty_and_cancel_deferred_close() {
        let mut comparison = comparison("left\n", "right\n");
        comparison.copy(0, true);
        let (results, release, _) = controlled_save(&mut comparison);
        comparison.after_save = Some(Pending::Close);
        results
            .send(SideSave {
                side: 1,
                outcome: Outcome::Failed {
                    message: "Controlled partial write; the file may have changed.".into(),
                    may_have_changed: true,
                },
            })
            .unwrap();
        release.send(()).unwrap();
        finish_saves(&mut comparison);
        assert!(comparison.saved && comparison.dirty());
        assert_eq!(comparison.take_after_save(), None);
        comparison.undo();
        assert!(comparison.dirty());
        let Content::Text(view) = &comparison.content else {
            panic!("expected text comparison");
        };
        assert_eq!(view.files[1].text.lines, ["right"]);
        assert!(view.files[1].original_hash.is_none() && view.files[1].modified.is_none());
        comparison.save(1, &Wake::new(|_| {}));
        finish_saves(&mut comparison);
        assert!(
            comparison
                .status
                .as_deref()
                .unwrap()
                .contains("Reload it before saving")
        );
        assert!(comparison.dirty());
    }

    #[test]
    fn save_results_require_the_original_side_source_version() {
        let mut comparison = comparison("left\n", "right\n");
        comparison.copy(0, true);
        let (results, release, _) = controlled_save(&mut comparison);
        comparison.after_save = Some(Pending::Reload);
        let Content::Text(view) = &mut comparison.content else {
            panic!("expected text comparison");
        };
        view.files[1].original_hash = Some([1; 32]);
        results
            .send(SideSave {
                side: 1,
                outcome: Outcome::Saved {
                    source: Source {
                        size: 5,
                        modified: None,
                        hash: Some([2; 32]),
                    },
                    message: "Saved right.rs".into(),
                },
            })
            .unwrap();
        release.send(()).unwrap();
        finish_saves(&mut comparison);
        assert!(comparison.dirty() && comparison.saved);
        assert_eq!(comparison.take_after_save(), None);
        assert!(
            comparison
                .status
                .as_deref()
                .unwrap()
                .contains("not applied")
        );
        let Content::Text(view) = &comparison.content else {
            panic!("expected text comparison");
        };
        assert_eq!(view.files[1].original_hash, Some([1; 32]));
    }

    #[test]
    fn a_later_worker_panic_retains_confirmed_side_saves_and_marks_unreported_writes_uncertain() {
        use std::io::Write;
        let (temp, mut comparison) = on_disk("left\n", "right\n");
        let Content::Text(view) = &mut comparison.content else {
            panic!("expected text comparison");
        };
        Arc::make_mut(&mut view.files[0].text).lines[0] = "changed".into();
        view.files.iter_mut().for_each(|file| file.dirty = true);
        let identities: Vec<_> = view
            .files
            .iter()
            .enumerate()
            .map(|(side, file)| SaveIdentity {
                side,
                path: file.path.clone(),
                source: file.source(),
                started: Arc::new(AtomicBool::new(false)),
            })
            .collect();
        let left = Request {
            path: view.files[0].path.clone(),
            source: view.files[0].source(),
            text: view.files[0].text.clone(),
        };
        let worker_identities = identities.clone();
        comparison.after_save = Some(Pending::Close);
        comparison.start_save_worker(&Wake::new(|_| {}), identities, move |cancel, results| {
            let outcome = file_edit::save(&left, cancel, &worker_identities[0].started);
            assert!(matches!(outcome, Outcome::Saved { .. }));
            results.send(SideSave { side: 0, outcome }).unwrap();
            worker_identities[1].started.store(true, Ordering::Release);
            osfs::open_for_update(&worker_identities[1].path)
                .unwrap()
                .write_all(b"X")
                .unwrap();
            panic!("controlled later save failure");
        });
        finish_saves(&mut comparison);
        assert_eq!(fs::read(temp.0.join("left.rs")).unwrap(), b"changed\n");
        assert_eq!(fs::read(temp.0.join("right.rs")).unwrap(), b"Xight\n");
        let Content::Text(view) = &comparison.content else {
            panic!("expected text comparison");
        };
        assert!(!view.files[0].dirty && view.files[0].original_hash.is_some());
        assert!(view.files[1].dirty && view.files[1].original_hash.is_none());
        let status = comparison.status.as_deref().unwrap();
        assert!(status.contains("Saved left.rs") && status.contains("file-comparison-save"));
        assert!(status.contains("controlled later save failure"));
        assert_eq!(comparison.take_after_save(), None);
    }

    #[cfg(windows)]
    #[test]
    fn loading_refuses_a_file_that_another_writer_still_owns() {
        let (temp, _) = on_disk("left\n", "right\n");
        let paths = ["left.rs", "right.rs"].map(|name| temp.0.join(name));
        let _writer = osfs::open_for_update(&paths[1]).unwrap();
        assert!(matches!(
            load(&paths, Options::default(), true, &CancelToken::default()),
            Loaded::Error(error) if error.contains("Can't read") && error.contains("right.rs")
        ));
    }
}
