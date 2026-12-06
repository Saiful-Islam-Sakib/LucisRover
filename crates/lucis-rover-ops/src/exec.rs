use crate::osfs;
use crate::{
    names::{UniqueStyle, same_path, unique_path},
    plan::{self, Kind, display_name},
    platform::{Platform, copy_link, is_dir_link, remove_all},
    step::{LinkKind, Step},
    verify,
};
use lucis_rover_core::error::{FsError, FsErrorKind};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime},
};

/// What to do when the destination already has an item with the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Policy {
    #[default]
    Ask,
    Skip,
    /// Replace (the replaced item goes to the Recycle Bin when the drive has one).
    Overwrite,
    /// Keep both by giving the new item a numbered name.
    KeepBoth,
    /// Replace only when the incoming item is newer.
    ReplaceOlder,
    /// Skip files already at the destination with the same size and date (what an
    /// interrupted copy left behind); ask about the rest.
    SkipSame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Skip,
    Overwrite,
    KeepBoth,
}

impl From<Resolution> for Policy {
    fn from(r: Resolution) -> Self {
        match r {
            Resolution::Skip => Policy::Skip,
            Resolution::Overwrite => Policy::Overwrite,
            Resolution::KeepBoth => Policy::KeepBoth,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorChoice {
    Retry,
    Skip,
    SkipAll,
    Cancel,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub policy: Policy,
    /// Re-read source and copy and compare checksums after each file.
    pub verify: bool,
}

/// Shared between the UI and a running job.
#[derive(Debug, Default)]
pub struct Control {
    cancel: AtomicBool,
    pause: AtomicBool,
    planned: AtomicU64,
}

impl Control {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.pause.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.pause.load(Ordering::Relaxed)
    }

    /// Items examined so far while planning.
    pub fn planned(&self) -> u64 {
        self.planned.load(Ordering::Relaxed)
    }

    pub(crate) fn count_planned(&self) {
        self.planned.fetch_add(1, Ordering::Relaxed);
    }

    /// Blocks while paused. Returns false once cancelled.
    pub fn checkpoint(&self) -> bool {
        while self.is_paused() && !self.is_cancelled() {
            std::thread::sleep(Duration::from_millis(50));
        }
        !self.is_cancelled()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub steps_done: u64,
    pub steps_total: u64,
    pub current: PathBuf,
    pub verifying: bool,
}

/// A name clash found while running, for the "replace or skip" question.
#[derive(Debug, Clone)]
pub struct Conflict {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub src_size: u64,
    pub dst_size: u64,
    pub src_modified: Option<SystemTime>,
    pub dst_modified: Option<SystemTime>,
    pub src_is_dir: bool,
    pub dst_is_dir: bool,
}

#[derive(Debug, Clone)]
pub struct StepError {
    /// Verb phrase: "copy", "move", "delete", ...
    pub action: &'static str,
    pub path: PathBuf,
    pub kind: FsErrorKind,
    pub reason: String,
    pub detail: String,
    /// Programs holding the file open (from the Restart Manager on Windows).
    pub holders: Vec<String>,
}

impl StepError {
    pub fn message(&self) -> String {
        let mut m = format!(
            "Couldn't {} \"{}\" because {}.",
            self.action,
            display_name(&self.path),
            self.reason
        );
        if !self.holders.is_empty() {
            m.push_str(&format!(" Open in: {}.", self.holders.join(", ")));
        }
        m
    }
}

/// Receives progress and answers questions. The UI implementation blocks on the user's reply.
pub trait Observer {
    fn progress(&mut self, progress: &Progress);
    /// Returns the choice and whether to apply it to all later conflicts.
    fn conflict(&mut self, conflict: &Conflict) -> (Resolution, bool);
    fn error(&mut self, error: &StepError) -> ErrorChoice;
}

#[derive(Debug, Default)]
pub struct Report {
    /// Steps that reverse what was done, in order.
    pub undo: Vec<Step>,
    /// False when something was deleted or replaced permanently.
    pub undoable: bool,
    pub done: u64,
    pub skipped: u64,
    pub errors: Vec<StepError>,
    pub cancelled: bool,
    pub bytes: u64,
    /// Top-level items created at the destination (to select them afterwards).
    pub results: Vec<PathBuf>,
}

pub fn execute(
    steps: Vec<Step>,
    platform: &dyn Platform,
    options: Options,
    control: &Control,
    observer: &mut dyn Observer,
) -> Report {
    // One Recycle Bin restore per item so a failure affects only that item.
    let steps: Vec<Step> = steps
        .into_iter()
        .flat_map(|s| match s {
            Step::Restore(tickets) if tickets.len() > 1 => tickets
                .into_iter()
                .map(|t| Step::Restore(vec![t]))
                .collect(),
            s => vec![s],
        })
        .collect();
    let mut ex = Executor {
        platform,
        control,
        observer,
        verify: options.verify,
        policy: options.policy,
        skip_errors: false,
        progress: Progress {
            bytes_total: steps.iter().map(Step::bytes).sum(),
            steps_total: steps.len() as u64,
            ..Progress::default()
        },
        last_report: None,
        undo: Vec::new(),
        undoable: true,
        remaps: Vec::new(),
        skipped_dirs: Vec::new(),
        results: Vec::new(),
        report: Report::default(),
    };
    ex.run(steps, true);
    ex.finish()
}

enum Outcome {
    Done,
    Skipped,
}

enum Failure {
    Cancelled,
    Io {
        action: &'static str,
        path: PathBuf,
        error: io::Error,
    },
    Verify(PathBuf),
}

fn fail(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> Failure {
    let path = path.to_path_buf();
    move |error| {
        if error.kind() == io::ErrorKind::Interrupted {
            Failure::Cancelled
        } else {
            Failure::Io {
                action,
                path,
                error,
            }
        }
    }
}

struct Executor<'a> {
    platform: &'a dyn Platform,
    control: &'a Control,
    observer: &'a mut dyn Observer,
    verify: bool,
    policy: Policy,
    skip_errors: bool,
    progress: Progress,
    last_report: Option<Instant>,
    undo: Vec<Step>,
    undoable: bool,
    /// Destination folders renamed while running (old → new); later steps follow them.
    remaps: Vec<(PathBuf, PathBuf)>,
    /// Destination folders that failed; their contents are skipped quietly.
    skipped_dirs: Vec<PathBuf>,
    results: Vec<PathBuf>,
    report: Report,
}

impl Executor<'_> {
    fn run(&mut self, steps: Vec<Step>, top: bool) {
        for step in steps {
            if self.report.cancelled || !self.control.checkpoint() {
                self.report.cancelled = true;
                break;
            }
            let step = self.remap(step);
            let base = self.progress.bytes_done;
            if self.in_skipped_dir(&step) {
                self.report.skipped += 1;
            } else {
                if let Some(subject) = step.subject() {
                    self.progress.current = subject.to_path_buf();
                }
                self.report_progress(true);
                self.attempt_with_retry(&step);
            }
            self.progress.bytes_done = self.progress.bytes_done.max(base + step.bytes());
            if top {
                self.progress.steps_done += 1;
            }
            self.report_progress(false);
        }
    }

    fn attempt_with_retry(&mut self, step: &Step) {
        loop {
            let failure = match self.attempt(step) {
                Ok(Outcome::Done) => {
                    self.report.done += 1;
                    return;
                }
                Ok(Outcome::Skipped) => {
                    self.report.skipped += 1;
                    return;
                }
                Err(Failure::Cancelled) => {
                    self.report.cancelled = true;
                    return;
                }
                Err(f) => f,
            };
            let error = self.step_error(failure);
            let choice = if self.skip_errors {
                ErrorChoice::Skip
            } else {
                self.observer.error(&error)
            };
            match choice {
                ErrorChoice::Retry => continue,
                ErrorChoice::Cancel => self.report.cancelled = true,
                ErrorChoice::Skip | ErrorChoice::SkipAll => {
                    self.skip_errors |= choice == ErrorChoice::SkipAll;
                    if let Step::MkDir(dir) = step {
                        self.skipped_dirs.push(dir.clone());
                    }
                    self.report.skipped += 1;
                }
            }
            self.report.errors.push(error);
            return;
        }
    }

    fn step_error(&self, failure: Failure) -> StepError {
        match failure {
            Failure::Io {
                action,
                path,
                error,
            } => {
                let e = FsError::from_io(&path, &error);
                let holders =
                    if matches!(e.kind, FsErrorKind::InUse | FsErrorKind::PermissionDenied) {
                        self.platform.lock_holders(&path)
                    } else {
                        Vec::new()
                    };
                StepError {
                    action,
                    kind: e.kind,
                    reason: e.reason().to_owned(),
                    detail: e.detail,
                    path,
                    holders,
                }
            }
            Failure::Verify(path) => StepError {
                action: "verify the copy of",
                path,
                kind: FsErrorKind::Other,
                reason: "the copy didn't match the original, so it was removed".to_owned(),
                detail: String::new(),
                holders: Vec::new(),
            },
            Failure::Cancelled => StepError {
                action: "finish",
                path: PathBuf::new(),
                kind: FsErrorKind::Cancelled,
                reason: "it was cancelled".to_owned(),
                detail: String::new(),
                holders: Vec::new(),
            },
        }
    }

    fn attempt(&mut self, step: &Step) -> Result<Outcome, Failure> {
        match step {
            Step::MkDir(dir) => self.mkdir(dir),
            Step::Copy { src, dst, .. } => {
                let Some(dst) = self.resolve(src, dst)? else {
                    return Ok(Outcome::Skipped);
                };
                self.copy(src, &dst)?;
                self.undo.push(Step::Trash(vec![dst.clone()]));
                self.results.push(dst);
                Ok(Outcome::Done)
            }
            Step::Move { src, dst, size } => self.move_item(src, dst, *size),
            Step::Link { src, dst } => {
                let Some(dst) = self.resolve(src, dst)? else {
                    return Ok(Outcome::Skipped);
                };
                copy_link(src, &dst).map_err(fail("copy", src))?;
                self.undo.push(Step::Trash(vec![dst.clone()]));
                self.results.push(dst);
                Ok(Outcome::Done)
            }
            Step::RemoveDirIfEmpty(dir) => {
                if osfs::remove_dir(dir).is_ok() {
                    self.undo.push(Step::MkDir(dir.clone()));
                }
                Ok(Outcome::Done)
            }
            Step::MakeLink { target, link, kind } => {
                if osfs::symlink_metadata(link).is_ok() {
                    return Err(fail("create a link at", link)(io::Error::from(
                        io::ErrorKind::AlreadyExists,
                    )));
                }
                self.platform
                    .create_link(*kind, target, link)
                    .map_err(fail("create a link at", link))?;
                // Undoing a hard link recycles that name; it may be the last one by then.
                self.undo.push(match kind {
                    LinkKind::Hard => Step::Trash(vec![link.clone()]),
                    _ => Step::Unlink(link.clone()),
                });
                self.results.push(link.clone());
                Ok(Outcome::Done)
            }
            Step::Unlink(link) => {
                let Some(kind) = self.platform.link_kind(link) else {
                    return Err(fail("remove the link", link)(io::Error::other(
                        "it is no longer a link",
                    )));
                };
                let target = osfs::read_link(link)
                    .map(osfs::plain)
                    .map_err(fail("read the link", link))?;
                let md = osfs::symlink_metadata(link).map_err(fail("remove the link", link))?;
                if is_dir_link(&md) {
                    osfs::remove_dir(link)
                } else {
                    osfs::remove_file(link)
                }
                .map_err(fail("remove the link", link))?;
                self.undo.push(Step::MakeLink {
                    target,
                    link: link.clone(),
                    kind,
                });
                Ok(Outcome::Done)
            }
            Step::Trash(paths) => {
                let existing: Vec<PathBuf> = paths
                    .iter()
                    .filter(|p| osfs::symlink_metadata(p).is_ok())
                    .cloned()
                    .collect();
                if let Some(first) = existing.first() {
                    let tickets = self
                        .platform
                        .trash(&existing)
                        .map_err(fail("move to the Recycle Bin", first))?;
                    self.undo.push(Step::Restore(tickets));
                }
                Ok(Outcome::Done)
            }
            Step::Restore(tickets) => {
                for ticket in tickets {
                    let original = &ticket.original;
                    let parent = original.parent().unwrap_or(original);
                    osfs::create_dir_all(parent).map_err(fail("restore", original))?;
                    let dst = if osfs::symlink_metadata(original).is_ok() {
                        let name = display_name(original);
                        unique_path(parent, &name, false, UniqueStyle::Numbered)
                    } else {
                        original.clone()
                    };
                    self.platform
                        .restore(ticket, &dst)
                        .map_err(fail("restore", original))?;
                    self.undo.push(Step::Trash(vec![dst.clone()]));
                    self.results.push(dst);
                }
                Ok(Outcome::Done)
            }
            Step::Delete(path) => {
                remove_all(path).map_err(fail("delete", path))?;
                self.undoable = false;
                Ok(Outcome::Done)
            }
        }
    }

    fn mkdir(&mut self, dir: &Path) -> Result<Outcome, Failure> {
        match osfs::symlink_metadata(dir) {
            Ok(meta) if meta.is_dir() => {
                // Merge into the existing folder.
                self.results.push(dir.to_path_buf());
            }
            Ok(_) => {
                // A file is in the way: create the folder under a numbered name instead.
                let parent = dir.parent().unwrap_or(dir);
                let new = unique_path(parent, &display_name(dir), true, UniqueStyle::Numbered);
                osfs::create_dir(&new).map_err(fail("create the folder", &new))?;
                self.remaps.push((dir.to_path_buf(), new.clone()));
                self.undo.push(Step::RemoveDirIfEmpty(new.clone()));
                self.results.push(new);
            }
            Err(_) => {
                osfs::create_dir(dir).map_err(fail("create the folder", dir))?;
                self.undo.push(Step::RemoveDirIfEmpty(dir.to_path_buf()));
                self.results.push(dir.to_path_buf());
            }
        }
        Ok(Outcome::Done)
    }

    /// Settles a name clash at `dst`. `None` means skip this item.
    fn resolve(&mut self, src: &Path, dst: &Path) -> Result<Option<PathBuf>, Failure> {
        let Ok(dst_meta) = osfs::symlink_metadata(dst) else {
            return Ok(Some(dst.to_path_buf()));
        };
        if same_path(src, dst) {
            return Ok(Some(dst.to_path_buf()));
        }
        let src_meta = osfs::symlink_metadata(src).map_err(fail("read", src))?;
        let conflict = Conflict {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            src_size: src_meta.len(),
            dst_size: dst_meta.len(),
            src_modified: src_meta.modified().ok(),
            dst_modified: dst_meta.modified().ok(),
            src_is_dir: src_meta.is_dir(),
            dst_is_dir: dst_meta.is_dir(),
        };
        let resolution = match self.policy {
            Policy::SkipSame if same_file(&conflict) => Resolution::Skip,
            Policy::Ask | Policy::SkipSame => {
                let (r, all) = self.observer.conflict(&conflict);
                if all {
                    self.policy = r.into();
                }
                r
            }
            Policy::Skip => Resolution::Skip,
            Policy::Overwrite => Resolution::Overwrite,
            Policy::KeepBoth => Resolution::KeepBoth,
            Policy::ReplaceOlder => match (conflict.src_modified, conflict.dst_modified) {
                (Some(s), Some(d)) if s > d => Resolution::Overwrite,
                _ => Resolution::Skip,
            },
        };
        let keep_both = || {
            let parent = dst.parent().unwrap_or(dst);
            unique_path(
                parent,
                &display_name(dst),
                conflict.src_is_dir,
                UniqueStyle::Numbered,
            )
        };
        match resolution {
            Resolution::Skip => Ok(None),
            Resolution::KeepBoth => Ok(Some(keep_both())),
            // Never replace a folder wholesale or swap a file for a folder: keep both instead.
            Resolution::Overwrite if conflict.src_is_dir || conflict.dst_is_dir => {
                Ok(Some(keep_both()))
            }
            Resolution::Overwrite => {
                self.replace(dst)?;
                Ok(Some(dst.to_path_buf()))
            }
        }
    }

    /// Clears `dst` for an overwrite: to the Recycle Bin when possible, so undo can bring it back.
    fn replace(&mut self, dst: &Path) -> Result<(), Failure> {
        if self.platform.can_trash(dst) {
            let tickets = self
                .platform
                .trash(&[dst.to_path_buf()])
                .map_err(fail("replace", dst))?;
            self.undo.push(Step::Restore(tickets));
        } else {
            remove_all(dst).map_err(fail("replace", dst))?;
            self.undoable = false;
        }
        Ok(())
    }

    fn copy(&mut self, src: &Path, dst: &Path) -> Result<(), Failure> {
        let platform = self.platform;
        let base = self.progress.bytes_done;
        let copied = platform
            .copy_file(src, dst, &mut |copied| {
                self.progress.bytes_done = base + copied;
                self.report_progress(false);
                self.control.checkpoint()
            })
            .map_err(fail("copy", src))?;
        self.report.bytes += copied;
        if self.verify {
            self.progress.verifying = true;
            self.report_progress(true);
            let control = self.control;
            let same = verify::same_contents(src, dst, &mut || control.checkpoint());
            self.progress.verifying = false;
            match same {
                Ok(true) => {}
                Ok(false) => {
                    let _ = osfs::remove_file(dst);
                    return Err(Failure::Verify(src.to_path_buf()));
                }
                Err(e) => {
                    let _ = osfs::remove_file(dst);
                    return Err(fail("verify the copy of", src)(e));
                }
            }
        }
        Ok(())
    }

    fn move_item(&mut self, src: &Path, dst: &Path, size: u64) -> Result<Outcome, Failure> {
        if src == dst {
            return Ok(Outcome::Done);
        }
        let src_meta = osfs::symlink_metadata(src).map_err(fail("move", src))?;
        let real_dir = src_meta.is_dir() && !is_dir_link(&src_meta);
        if real_dir && !same_path(src, dst) && osfs::symlink_metadata(dst).is_ok_and(|m| m.is_dir())
        {
            // Folder onto an existing folder: merge the contents.
            let mut steps = Vec::new();
            for entry in osfs::read_dir(src).map_err(fail("move", src))? {
                let entry = entry.map_err(fail("move", src))?;
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                steps.push(Step::Move {
                    src: entry.path(),
                    dst: dst.join(entry.file_name()),
                    size,
                });
            }
            steps.push(Step::RemoveDirIfEmpty(src.to_path_buf()));
            self.results.push(dst.to_path_buf());
            self.run(steps, false);
            return Ok(Outcome::Done);
        }
        let Some(dst) = self.resolve(src, dst)? else {
            return Ok(Outcome::Skipped);
        };
        match osfs::rename(src, &dst) {
            Ok(()) => {}
            // ERROR_NOT_SAME_DEVICE: different drives, so copy then delete.
            Err(e) if e.raw_os_error() == Some(17) => {
                if real_dir {
                    let steps = plan::walk_steps(Kind::Move, src, &dst, self.control);
                    self.run(steps, false);
                    return Ok(Outcome::Done);
                }
                if src_meta.file_type().is_symlink() {
                    copy_link(src, &dst).map_err(fail("move", src))?;
                } else {
                    self.copy(src, &dst)?;
                }
                remove_all(src).map_err(fail("remove the original of", src))?;
            }
            Err(e) => return Err(fail("move", src)(e)),
        }
        self.undo.push(Step::Move {
            src: dst.clone(),
            dst: src.to_path_buf(),
            size,
        });
        self.results.push(dst);
        Ok(Outcome::Done)
    }

    fn remap(&self, step: Step) -> Step {
        if self.remaps.is_empty() {
            return step;
        }
        let map = |p: PathBuf| -> PathBuf {
            for (old, new) in self.remaps.iter().rev() {
                if let Ok(rest) = p.strip_prefix(old) {
                    return new.join(rest);
                }
            }
            p
        };
        match step {
            Step::MkDir(d) => Step::MkDir(map(d)),
            Step::Copy { src, dst, size } => Step::Copy {
                src,
                dst: map(dst),
                size,
            },
            Step::Move { src, dst, size } => Step::Move {
                src,
                dst: map(dst),
                size,
            },
            Step::Link { src, dst } => Step::Link { src, dst: map(dst) },
            other => other,
        }
    }

    fn in_skipped_dir(&self, step: &Step) -> bool {
        let dst = match step {
            Step::MkDir(d) => d,
            Step::Copy { dst, .. } | Step::Move { dst, .. } | Step::Link { dst, .. } => dst,
            _ => return false,
        };
        self.skipped_dirs
            .iter()
            .any(|d| dst != d && dst.starts_with(d))
    }

    fn report_progress(&mut self, force: bool) {
        let due = self
            .last_report
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(50));
        if force || due {
            self.last_report = Some(Instant::now());
            self.observer.progress(&self.progress);
        }
    }

    fn finish(mut self) -> Report {
        let mut undo = std::mem::take(&mut self.undo);
        undo.reverse();
        compact_undo(&mut undo);
        let mut report = self.report;
        report.undoable = self.undoable && !undo.is_empty();
        report.undo = undo;
        report.results = top_level(self.results);
        report
    }
}

/// For undoing copies: recycle each folder this run created as a whole instead of file by file,
/// and do all recycling before restoring replaced items.
/// Both sides are files of the same size modified at the same time (within FAT's 2 s).
fn same_file(c: &Conflict) -> bool {
    if c.src_is_dir || c.dst_is_dir || c.src_size != c.dst_size {
        return false;
    }
    match (c.src_modified, c.dst_modified) {
        (Some(s), Some(d)) => {
            let gap = s.duration_since(d).or_else(|_| d.duration_since(s));
            gap.is_ok_and(|g| g <= Duration::from_secs(2))
        }
        _ => false,
    }
}

fn compact_undo(undo: &mut Vec<Step>) {
    if undo
        .iter()
        .any(|s| matches!(s, Step::Move { .. } | Step::MkDir(_)))
    {
        return;
    }
    let created: Vec<PathBuf> = undo
        .iter()
        .filter_map(|s| match s {
            Step::RemoveDirIfEmpty(p) => Some(p.clone()),
            _ => None,
        })
        .collect();
    let tops: Vec<PathBuf> = created
        .iter()
        .filter(|p| !created.iter().any(|q| q != *p && p.starts_with(q)))
        .cloned()
        .collect();
    let inside_top = |p: &Path| tops.iter().any(|t| p.starts_with(t));
    let mut trash = tops.clone();
    let mut rest = Vec::new();
    for step in undo.drain(..) {
        match step {
            Step::Trash(paths) => trash.extend(paths.into_iter().filter(|p| !inside_top(p))),
            Step::RemoveDirIfEmpty(p) if inside_top(&p) => {}
            other => rest.push(other),
        }
    }
    if !trash.is_empty() {
        undo.push(Step::Trash(trash));
    }
    undo.extend(rest);
}

fn top_level(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort();
    paths.dedup();
    let keep: Vec<bool> = paths
        .iter()
        .map(|p| !paths.iter().any(|q| q != p && p.starts_with(q)))
        .collect();
    paths
        .into_iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{plan::plan, step::Ticket, testutil::TempDir};
    use std::cell::RefCell;
    use std::fs;

    /// Platform whose "Recycle Bin" is a folder, so undo flows can be tested.
    struct BinPlatform {
        bin: PathBuf,
        n: RefCell<u32>,
    }

    impl Platform for BinPlatform {
        fn can_trash(&self, _: &Path) -> bool {
            true
        }
        fn trash(&self, paths: &[PathBuf]) -> io::Result<Vec<Ticket>> {
            paths
                .iter()
                .map(|p| {
                    *self.n.borrow_mut() += 1;
                    let handle = self.bin.join(self.n.borrow().to_string());
                    fs::rename(p, &handle)?;
                    Ok(Ticket {
                        original: p.clone(),
                        handle,
                    })
                })
                .collect()
        }
        fn restore(&self, ticket: &Ticket, dst: &Path) -> io::Result<()> {
            fs::rename(&ticket.handle, dst)
        }
    }

    struct Answers {
        conflict: Resolution,
        error: ErrorChoice,
        errors_seen: usize,
        cancel_on_progress: Option<std::sync::Arc<Control>>,
    }

    impl Default for Answers {
        fn default() -> Self {
            Self {
                conflict: Resolution::Overwrite,
                error: ErrorChoice::Skip,
                errors_seen: 0,
                cancel_on_progress: None,
            }
        }
    }

    impl Observer for Answers {
        fn progress(&mut self, _: &Progress) {
            if let Some(c) = &self.cancel_on_progress {
                c.cancel();
            }
        }
        fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
            (self.conflict, false)
        }
        fn error(&mut self, _: &StepError) -> ErrorChoice {
            self.errors_seen += 1;
            self.error
        }
    }

    fn setup(tag: &str) -> (TempDir, BinPlatform) {
        let t = TempDir::new(tag);
        fs::create_dir_all(t.path().join("src/sub")).unwrap();
        fs::create_dir_all(t.path().join("dst")).unwrap();
        fs::create_dir_all(t.path().join("bin")).unwrap();
        fs::write(t.path().join("src/a.txt"), "new a").unwrap();
        fs::write(t.path().join("src/sub/b.txt"), "b").unwrap();
        let platform = BinPlatform {
            bin: t.path().join("bin"),
            n: RefCell::new(0),
        };
        (t, platform)
    }

    fn run(steps: Vec<Step>, platform: &dyn Platform, obs: &mut Answers) -> Report {
        let options = Options {
            policy: Policy::Ask,
            verify: true,
        };
        execute(steps, platform, options, &Control::default(), obs)
    }

    #[test]
    fn hard_links_are_made_and_undone_by_recycling() {
        let (t, platform) = setup("exec-hardlink");
        let link = t.path().join("dst/a link.txt");
        let report = run(
            vec![Step::MakeLink {
                target: t.path().join("src/a.txt"),
                link: link.clone(),
                kind: LinkKind::Hard,
            }],
            &platform,
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty());
        assert_eq!(fs::read_to_string(&link).unwrap(), "new a");
        assert_eq!(report.undo, vec![Step::Trash(vec![link.clone()])]);
        // An existing name is never overwritten.
        let again = run(
            vec![Step::MakeLink {
                target: t.path().join("src/sub/b.txt"),
                link: link.clone(),
                kind: LinkKind::Hard,
            }],
            &platform,
            &mut Answers::default(),
        );
        assert_eq!(again.errors.len(), 1);
        assert_eq!(fs::read_to_string(&link).unwrap(), "new a");
    }

    #[test]
    fn symbolic_links_undo_and_redo_without_touching_the_target() {
        let (t, platform) = setup("exec-symlink");
        let target = t.path().join("src/sub");
        let link = t.path().join("dst/sub link");
        let make = vec![Step::MakeLink {
            target: target.clone(),
            link: link.clone(),
            kind: LinkKind::Symbolic,
        }];
        let report = run(make.clone(), &platform, &mut Answers::default());
        if report
            .errors
            .first()
            .is_some_and(|e| e.detail.contains("Developer Mode"))
        {
            eprintln!("skipped: this account can't create symbolic links");
            return;
        }
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(fs::read_to_string(link.join("b.txt")).unwrap(), "b");
        assert_eq!(report.undo, vec![Step::Unlink(link.clone())]);
        let undo = run(report.undo, &platform, &mut Answers::default());
        assert!(undo.errors.is_empty());
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(target.join("b.txt").exists());
        assert_eq!(undo.undo, make);
        // Unlink refuses real folders.
        let refuse = run(
            vec![Step::Unlink(target.clone())],
            &platform,
            &mut Answers::default(),
        );
        assert_eq!(refuse.errors.len(), 1);
        assert!(target.join("b.txt").exists());
    }

    #[test]
    fn copy_then_undo_restores_the_replaced_file() {
        let (t, platform) = setup("exec-copy");
        fs::write(t.path().join("dst/a.txt"), "old a").unwrap();
        let sources = [t.path().join("src/a.txt"), t.path().join("src/sub")];
        let p = plan(
            Kind::Copy,
            &sources,
            &t.path().join("dst"),
            &platform,
            &Control::default(),
        );
        let report = run(p.steps, &platform, &mut Answers::default());
        assert_eq!(report.errors.len(), 0);
        assert_eq!(
            fs::read_to_string(t.path().join("dst/a.txt")).unwrap(),
            "new a"
        );
        assert_eq!(
            fs::read_to_string(t.path().join("dst/sub/b.txt")).unwrap(),
            "b"
        );
        assert!(report.undoable);
        assert_eq!(report.results.len(), 2);

        let undo = run(report.undo, &platform, &mut Answers::default());
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert_eq!(
            fs::read_to_string(t.path().join("dst/a.txt")).unwrap(),
            "old a"
        );
        assert!(!t.path().join("dst/sub").exists());
        assert!(t.path().join("src/sub/b.txt").exists());
    }

    #[test]
    fn keep_both_and_skip() {
        let (t, platform) = setup("exec-keep");
        fs::write(t.path().join("dst/a.txt"), "old a").unwrap();
        let sources = [t.path().join("src/a.txt")];
        let steps = plan(
            Kind::Copy,
            &sources,
            &t.path().join("dst"),
            &platform,
            &Control::default(),
        )
        .steps;
        let mut answers = Answers {
            conflict: Resolution::KeepBoth,
            ..Answers::default()
        };
        run(steps.clone(), &platform, &mut answers);
        assert!(t.path().join("dst/a (2).txt").exists());
        answers.conflict = Resolution::Skip;
        let report = run(steps, &platform, &mut answers);
        assert_eq!((report.done, report.skipped), (0, 1));
        assert_eq!(
            fs::read_to_string(t.path().join("dst/a.txt")).unwrap(),
            "old a"
        );
    }

    #[test]
    fn skip_same_resumes_an_interrupted_copy() {
        let (t, platform) = setup("exec-skipsame");
        let sources = [t.path().join("src/a.txt"), t.path().join("src/sub")];
        let dest = t.path().join("dst");
        let steps = plan(Kind::Copy, &sources, &dest, &platform, &Control::default()).steps;
        run(steps.clone(), &platform, &mut Answers::default());
        fs::write(dest.join("sub/b.txt"), "half").unwrap();
        let options = Options {
            policy: Policy::SkipSame,
            verify: false,
        };
        let report = execute(
            steps,
            &platform,
            options,
            &Control::default(),
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.skipped, 1);
        assert_eq!(fs::read_to_string(dest.join("sub/b.txt")).unwrap(), "b");
    }

    #[test]
    fn move_merges_and_undoes() {
        let (t, platform) = setup("exec-move");
        fs::create_dir_all(t.path().join("dst/src")).unwrap();
        fs::write(t.path().join("dst/src/keep.txt"), "k").unwrap();
        let p = plan(
            Kind::Move,
            &[t.path().join("src")],
            &t.path().join("dst"),
            &platform,
            &Control::default(),
        );
        let report = run(p.steps, &platform, &mut Answers::default());
        assert!(report.errors.is_empty());
        assert!(!t.path().join("src").exists());
        assert!(t.path().join("dst/src/sub/b.txt").exists());
        assert!(t.path().join("dst/src/keep.txt").exists());

        let undo = run(report.undo, &platform, &mut Answers::default());
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert!(t.path().join("src/sub/b.txt").exists());
        assert!(t.path().join("src/a.txt").exists());
        assert!(t.path().join("dst/src/keep.txt").exists());
        assert!(!t.path().join("dst/src/a.txt").exists());
    }

    #[test]
    fn errors_are_reported_and_skipped() {
        let (t, platform) = setup("exec-err");
        let steps = vec![
            Step::Copy {
                src: t.path().join("missing.txt"),
                dst: t.path().join("dst/missing.txt"),
                size: 0,
            },
            Step::Copy {
                src: t.path().join("src/a.txt"),
                dst: t.path().join("dst/a.txt"),
                size: 5,
            },
        ];
        let mut answers = Answers::default();
        let report = run(steps, &platform, &mut answers);
        assert_eq!(answers.errors_seen, 1);
        assert_eq!((report.done, report.skipped), (1, 1));
        assert_eq!(report.errors[0].kind, FsErrorKind::NotFound);
        assert!(report.errors[0].message().contains("missing.txt"));
    }

    #[test]
    fn cancel_stops_the_job() {
        let (t, platform) = setup("exec-cancel");
        let control = std::sync::Arc::new(Control::default());
        let p = plan(
            Kind::Copy,
            &[t.path().join("src")],
            &t.path().join("dst"),
            &platform,
            &control,
        );
        let mut answers = Answers {
            cancel_on_progress: Some(control.clone()),
            ..Answers::default()
        };
        let report = execute(
            p.steps,
            &platform,
            Options::default(),
            &control,
            &mut answers,
        );
        assert!(report.cancelled);
        assert!(report.done < 3);
    }

    #[test]
    fn trash_and_restore() {
        let (t, platform) = setup("exec-trash");
        let a = t.path().join("src/a.txt");
        let report = run(
            vec![Step::Trash(vec![a.clone()])],
            &platform,
            &mut Answers::default(),
        );
        assert!(!a.exists() && report.undoable);
        // Something new took the name meanwhile: the restored file gets a numbered name.
        fs::write(&a, "other").unwrap();
        run(report.undo, &platform, &mut Answers::default());
        assert_eq!(
            fs::read_to_string(t.path().join("src/a (2).txt")).unwrap(),
            "new a"
        );
    }

    #[test]
    fn delete_is_not_undoable() {
        let (t, platform) = setup("exec-del");
        let report = run(
            vec![Step::Delete(t.path().join("src"))],
            &platform,
            &mut Answers::default(),
        );
        assert!(!t.path().join("src").exists());
        assert!(!report.undoable);
    }
}
