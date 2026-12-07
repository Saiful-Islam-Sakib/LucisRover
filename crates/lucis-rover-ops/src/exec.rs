use crate::osfs;
use crate::{
    names::{UniqueStyle, same_path, unique_path},
    plan::{self, Kind, display_name},
    platform::{Platform, TrashError, copy_link, is_dir_link, remove_all},
    step::{LinkKind, Step},
    verify,
};
use lucis_rover_core::error::{FsError, FsErrorKind};
use lucis_rover_core::tasks::CancelToken;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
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
    cancel: CancelToken,
    pause: AtomicBool,
    planned: AtomicU64,
}

impl Control {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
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
    /// Post-mutation diagnostics that do not invalidate confirmed completion or its inverse.
    pub warnings: Vec<StepError>,
    /// Work not completed, excluding confirmed mutations and already-absent Trash targets.
    pub remaining: Vec<Step>,
    /// A permanent or unconfirmed mutation prevents safely reversing the whole run.
    pub irreversible: bool,
    pub cancelled: bool,
    pub bytes: u64,
    /// Top-level items created at the destination (to select them afterwards).
    pub results: Vec<PathBuf>,
    /// Native recycle changes without confirmation that the entire request was recycled.
    pub uncertain_trash: Vec<PathBuf>,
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
    Unchanged,
}

#[derive(Default)]
struct TrashState {
    confirmed: HashSet<PathBuf>,
    absent: HashSet<PathBuf>,
    uncertain: HashSet<PathBuf>,
}

impl TrashState {
    fn remaining(&self, step: &Step) -> Option<Step> {
        match step {
            Step::Trash(paths) => {
                let paths: Vec<_> = paths
                    .iter()
                    .filter(|path| !self.confirmed.contains(*path) && !self.absent.contains(*path))
                    .cloned()
                    .collect();
                (!paths.is_empty()).then_some(Step::Trash(paths))
            }
            _ => Some(step.clone()),
        }
    }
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
        let mut steps = steps.into_iter();
        while let Some(step) = steps.next() {
            if self.report.cancelled || !self.control.checkpoint() {
                self.report.cancelled = true;
                let remaining: Vec<_> = std::iter::once(step)
                    .chain(steps)
                    .map(|step| self.remap(step))
                    .collect();
                self.report.remaining.extend(remaining);
                break;
            }
            let step = self.remap(step);
            let base = self.progress.bytes_done;
            if self.in_skipped_dir(&step) {
                self.report.skipped += 1;
                self.report.remaining.push(step.clone());
            } else {
                if let Some(subject) = step.subject() {
                    self.progress.current = subject.to_path_buf();
                }
                self.report_progress(true);
                if let Some(remaining) = self.attempt_with_retry(&step) {
                    self.report.remaining.push(remaining);
                }
            }
            self.progress.bytes_done = self.progress.bytes_done.max(base + step.bytes());
            if top {
                self.progress.steps_done += 1;
            }
            self.report_progress(false);
        }
    }

    fn attempt_with_retry(&mut self, step: &Step) -> Option<Step> {
        let mut trash = TrashState::default();
        loop {
            if !self.control.checkpoint() {
                self.report.cancelled = true;
                return trash.remaining(step);
            }
            let failure = match self.attempt(step, &mut trash) {
                Ok(Outcome::Done) => {
                    self.report.done += 1;
                    return None;
                }
                Ok(Outcome::Skipped) => {
                    self.report.skipped += 1;
                    return trash.remaining(step);
                }
                Ok(Outcome::Unchanged) => {
                    self.report.skipped += 1;
                    return None;
                }
                Err(Failure::Cancelled) => {
                    self.report.cancelled = true;
                    return trash.remaining(step);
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
            return trash.remaining(step);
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

    fn attempt(&mut self, step: &Step, trash: &mut TrashState) -> Result<Outcome, Failure> {
        match step {
            Step::MkDir(dir) => self.mkdir(dir),
            Step::Copy { src, dst, .. } => {
                let Some(dst) = self.resolve(src, dst, trash)? else {
                    return Ok(Outcome::Skipped);
                };
                self.copy(src, &dst)?;
                self.undo.push(Step::Trash(vec![dst.clone()]));
                self.results.push(dst);
                Ok(Outcome::Done)
            }
            Step::Move { src, dst, size } => self.move_item(src, dst, *size, trash),
            Step::Link { src, dst } => {
                let Some(dst) = self.resolve(src, dst, trash)? else {
                    return Ok(Outcome::Skipped);
                };
                copy_link(src, &dst).map_err(fail("copy", src))?;
                self.undo.push(Step::Trash(vec![dst.clone()]));
                self.results.push(dst);
                Ok(Outcome::Done)
            }
            Step::RemoveDirIfEmpty(dir) => match osfs::remove_dir(dir) {
                Ok(()) => {
                    self.undo.push(Step::MkDir(dir.clone()));
                    Ok(Outcome::Done)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Outcome::Unchanged),
                Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {
                    Ok(Outcome::Skipped)
                }
                Err(error) => Err(fail("remove the empty folder", dir)(error)),
            },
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
                let mut existing = Vec::new();
                let mut seen = HashSet::new();
                for path in paths {
                    self.require_known_trash(path, trash)?;
                    if trash.confirmed.contains(path)
                        || trash.absent.contains(path)
                        || !seen.insert(path)
                    {
                        continue;
                    }
                    match osfs::symlink_metadata(path) {
                        Ok(_) => existing.push(path.clone()),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            trash.absent.insert(path.clone());
                        }
                        Err(error) => {
                            return Err(fail("move to the Recycle Bin", path)(error));
                        }
                    }
                }
                if !existing.is_empty() {
                    self.recycle(&existing, "move to the Recycle Bin", trash)?;
                } else if !paths.iter().any(|path| trash.confirmed.contains(path)) {
                    return Ok(Outcome::Unchanged);
                }
                Ok(Outcome::Done)
            }
            Step::Restore(tickets) => {
                for ticket in tickets {
                    let original = &ticket.original;
                    let parent = original.parent().unwrap_or(original);
                    osfs::create_dir_all(parent).map_err(fail("restore", original))?;
                    let dst = if osfs::symlink_metadata(original).is_ok() {
                        let name = original.file_name().unwrap_or(original.as_os_str());
                        unique_path(parent, name, false, UniqueStyle::Numbered)
                    } else {
                        original.clone()
                    };
                    let receipt = self
                        .platform
                        .restore(ticket, &dst)
                        .map_err(fail("restore", original))?;
                    self.undo.push(Step::Trash(vec![dst.clone()]));
                    self.results.push(dst);
                    if let Some(error) = receipt.cleanup_error {
                        let error = self.step_error(Failure::Io {
                            action: "clean up restored Recycle Bin metadata",
                            path: ticket.handle.clone(),
                            error,
                        });
                        self.report.warnings.push(error);
                    }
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
                let name = dir.file_name().unwrap_or(dir.as_os_str());
                let new = unique_path(parent, name, true, UniqueStyle::Numbered);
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
    fn resolve(
        &mut self,
        src: &Path,
        dst: &Path,
        trash: &mut TrashState,
    ) -> Result<Option<PathBuf>, Failure> {
        self.require_known_trash(dst, trash)?;
        let dst_meta = match osfs::symlink_metadata(dst) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Some(dst.to_path_buf()));
            }
            Err(error) => return Err(fail("read", dst)(error)),
        };
        if trash.confirmed.contains(dst) {
            return Err(fail("replace", dst)(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the destination was recreated after recycling; it was not replaced again",
            )));
        }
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
                dst.file_name().unwrap_or(dst.as_os_str()),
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
                self.replace(dst, trash)?;
                Ok(Some(dst.to_path_buf()))
            }
        }
    }

    /// Clears `dst` for an overwrite: to the Recycle Bin when possible, so undo can bring it back.
    fn replace(&mut self, dst: &Path, trash: &mut TrashState) -> Result<(), Failure> {
        if self.platform.can_trash(dst) {
            self.recycle(&[dst.to_path_buf()], "replace", trash)?;
        } else {
            remove_all(dst).map_err(fail("replace", dst))?;
            self.undoable = false;
        }
        Ok(())
    }

    fn require_known_trash(&self, path: &Path, trash: &TrashState) -> Result<(), Failure> {
        if trash.uncertain.contains(path) {
            Err(fail("retry recycling", path)(io::Error::other(
                "an earlier recycle has unconfirmed changes; refresh and inspect the path before starting another operation",
            )))
        } else {
            Ok(())
        }
    }

    fn recycle(
        &mut self,
        paths: &[PathBuf],
        action: &'static str,
        trash: &mut TrashState,
    ) -> Result<(), Failure> {
        let (receipts, uncertain, mut failure) =
            match self.platform.trash(paths, &self.control.cancel_token()) {
                Ok(receipts) => (receipts, Vec::new(), None),
                Err(TrashError {
                    receipts,
                    uncertain,
                    path,
                    error,
                }) => (receipts, uncertain, Some((path, error))),
            };
        let mut tickets = Vec::new();
        let mut partial = HashSet::new();
        for receipt in receipts {
            if receipt.complete {
                trash.confirmed.insert(receipt.requested);
            } else {
                partial.insert(receipt.requested);
            }
            tickets.push(receipt.ticket);
        }
        if !tickets.is_empty() {
            tickets.reverse();
            self.undo.push(Step::Restore(tickets));
        }
        for path in paths {
            if !trash.confirmed.contains(path) && failure.is_none() {
                failure = Some((
                    path.clone(),
                    io::Error::other("the Recycle Bin didn't confirm every requested item"),
                ));
                partial.extend(
                    paths
                        .iter()
                        .filter(|p| !trash.confirmed.contains(*p))
                        .cloned(),
                );
                break;
            }
        }
        for path in uncertain
            .into_iter()
            .chain(partial.into_iter().filter(|p| !trash.confirmed.contains(p)))
        {
            if trash.uncertain.insert(path.clone()) {
                self.report.uncertain_trash.push(path);
            }
            self.undoable = false;
        }
        if let Some((path, error)) = failure {
            if error.kind() == io::ErrorKind::Interrupted && !trash.uncertain.is_empty() {
                self.report.errors.push(self.step_error(Failure::Io {
                    action,
                    path: path.clone(),
                    error: io::Error::other(
                        "cancellation left unconfirmed Recycle Bin changes; inspect the affected paths before retrying",
                    ),
                }));
            }
            Err(fail(action, &path)(error))
        } else {
            Ok(())
        }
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

    fn move_item(
        &mut self,
        src: &Path,
        dst: &Path,
        size: u64,
        trash: &mut TrashState,
    ) -> Result<Outcome, Failure> {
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
        self.require_known_trash(dst, trash)?;
        let mut destination = dst.to_path_buf();
        let result = self.platform.move_no_replace(src, &destination);
        let result = match result {
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    || error.raw_os_error() == Some(17) =>
            {
                let Some(resolved) = self.resolve(src, dst, trash)? else {
                    return Ok(Outcome::Skipped);
                };
                destination = resolved;
                self.platform.move_no_replace(src, &destination)
            }
            result => result,
        };
        let dst = destination;
        match result {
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
        report.irreversible = !self.undoable;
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
    use crate::{
        journal::Journal,
        plan::plan,
        platform::{RestoreReceipt, TrashReceipt, TrashResult},
        step::Ticket,
        testutil::TempDir,
    };
    use std::cell::RefCell;
    use std::fs;

    /// Platform whose "Recycle Bin" is a folder, so undo flows can be tested.
    struct BinPlatform {
        bin: PathBuf,
        n: RefCell<u32>,
    }

    impl Platform for BinPlatform {
        fn move_no_replace(&self, src: &Path, dst: &Path) -> io::Result<()> {
            match osfs::symlink_metadata(dst) {
                Ok(_) if !same_path(src, dst) => Err(io::ErrorKind::AlreadyExists.into()),
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => osfs::rename(src, dst),
            }
        }
        fn can_trash(&self, _: &Path) -> bool {
            true
        }
        fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
            let mut receipts = Vec::new();
            for path in paths {
                let result = if cancel.is_cancelled() {
                    Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
                } else {
                    *self.n.borrow_mut() += 1;
                    let handle = self.bin.join(self.n.borrow().to_string());
                    fs::rename(path, &handle).map(|()| Ticket {
                        original: path.clone(),
                        handle,
                    })
                };
                match result {
                    Ok(ticket) => receipts.push(TrashReceipt {
                        requested: path.clone(),
                        ticket,
                        complete: true,
                    }),
                    Err(error) => {
                        let mut error = TrashError::new(path.clone(), error);
                        error.receipts = receipts;
                        return Err(error);
                    }
                }
            }
            Ok(receipts)
        }
        fn restore(&self, ticket: &Ticket, dst: &Path) -> io::Result<RestoreReceipt> {
            fs::rename(&ticket.handle, dst)?;
            Ok(RestoreReceipt::default())
        }
    }

    enum Fault {
        Fail,
        Cancel,
        MissingReceipt,
    }

    struct FaultBin<'a> {
        bin: &'a BinPlatform,
        fault: Fault,
        calls: RefCell<Vec<Vec<PathBuf>>>,
        expanded: Option<PathBuf>,
    }

    impl<'a> FaultBin<'a> {
        fn new(bin: &'a BinPlatform, fault: Fault) -> Self {
            Self {
                bin,
                fault,
                calls: RefCell::default(),
                expanded: None,
            }
        }
    }

    impl Platform for FaultBin<'_> {
        fn move_no_replace(&self, src: &Path, dst: &Path) -> io::Result<()> {
            self.bin.move_no_replace(src, dst)
        }

        fn can_trash(&self, _: &Path) -> bool {
            true
        }

        fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
            self.calls.borrow_mut().push(paths.to_vec());
            if self.calls.borrow().len() > 1 {
                return self.bin.trash(paths, cancel);
            }
            let mut receipts = self.bin.trash(&paths[..1], cancel)?;
            if let Some(expanded) = &self.expanded {
                receipts[0].ticket.original = expanded.clone();
            }
            let error = match self.fault {
                Fault::Fail => io::Error::other("a later native operation failed"),
                Fault::Cancel => {
                    cancel.cancel();
                    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
                }
                Fault::MissingReceipt => return Ok(Vec::new()),
            };
            let mut failure = TrashError::new(paths.last().unwrap().clone(), error);
            failure.receipts = receipts;
            Err(failure)
        }
    }

    struct RetryOnce {
        recreated: PathBuf,
        seen: usize,
    }

    impl Observer for RetryOnce {
        fn progress(&mut self, _: &Progress) {}

        fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
            (Resolution::Overwrite, false)
        }

        fn error(&mut self, _: &StepError) -> ErrorChoice {
            self.seen += 1;
            if self.seen == 1 {
                fs::write(&self.recreated, b"recreated").unwrap();
                ErrorChoice::Retry
            } else {
                ErrorChoice::Skip
            }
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
    fn unsupported_atomic_moves_never_delete_a_destination_before_failing() {
        let (temp, _) = setup("exec-unsupported-atomic-move");
        let source = temp.path().join("src/a.txt");
        let destination = temp.path().join("dst/a.txt");
        fs::write(&destination, b"existing destination").unwrap();
        let report = run(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 5,
            }],
            &crate::platform::StdPlatform,
            &mut Answers::default(),
        );
        assert_eq!(fs::read(&destination).unwrap(), b"existing destination");
        assert_eq!(fs::read(&source).unwrap(), b"new a");
        assert_eq!(report.done, 0);
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].detail.contains("no-replace"));
        assert!(report.undo.is_empty());
    }

    #[test]
    fn partial_history_records_recycled_items_even_without_a_completed_whole_step() {
        let (temp, bin) = setup("exec-partial-history-record");
        let first = temp.path().join("src/a.txt");
        let second = temp.path().join("src/sub/b.txt");
        let report = run(
            vec![Step::Trash(vec![first.clone(), second.clone()])],
            &FaultBin::new(&bin, Fault::Fail),
            &mut Answers::default(),
        );
        assert_eq!(report.done, 0);
        assert!(!first.exists() && second.exists());
        let mut journal = Journal::default();
        let id = journal.record("Partial recycle".into(), &report).unwrap();
        let entry = journal.next_undo().unwrap();
        assert_eq!(entry.id, id);
        let undo = run(entry.undo.clone(), &bin, &mut Answers::default());
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        journal.finish_undo(id, &undo);
        assert!(journal.next_undo().is_none());
        assert_eq!(fs::read(&first).unwrap(), b"new a");
        assert_eq!(fs::read(&second).unwrap(), b"b");
    }

    #[test]
    fn partial_history_undo_retries_only_unrestored_tickets_and_keeps_all_redo() {
        struct BlockedRestore<'a> {
            bin: &'a BinPlatform,
            blocked: PathBuf,
        }
        impl Platform for BlockedRestore<'_> {
            fn restore(&self, ticket: &Ticket, dst: &Path) -> io::Result<RestoreReceipt> {
                if ticket.original == self.blocked {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    self.bin.restore(ticket, dst)
                }
            }
        }
        let (temp, bin) = setup("exec-partial-history-undo");
        let first = temp.path().join("src/a.txt");
        let second = temp.path().join("src/sub/b.txt");
        let recycled = run(
            vec![Step::Trash(vec![first.clone(), second.clone()])],
            &bin,
            &mut Answers::default(),
        );
        let mut journal = Journal::default();
        let id = journal
            .record("Recycle two files".into(), &recycled)
            .unwrap();
        let partial = run(
            journal.next_undo().unwrap().undo.clone(),
            &BlockedRestore {
                bin: &bin,
                blocked: first.clone(),
            },
            &mut Answers::default(),
        );
        assert_eq!(partial.done, 1);
        assert_eq!(partial.errors.len(), 1);
        assert!(!first.exists());
        assert_eq!(fs::read(&second).unwrap(), b"b");
        journal.finish_undo(id, &partial);
        let mut journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        let [Step::Restore(tickets)] = journal.next_undo().unwrap().undo.as_slice() else {
            panic!("remaining restore tickets were lost");
        };
        assert_eq!(tickets.len(), 1, "already-restored data was queued again");
        assert_eq!(tickets[0].original, first);
        let new_path = temp.path().join("new-copy.txt");
        let new_copy = run(
            vec![Step::Copy {
                src: second.clone(),
                dst: new_path.clone(),
                size: 1,
            }],
            &bin,
            &mut Answers::default(),
        );
        let new_id = journal.record("New copy".into(), &new_copy).unwrap();
        let undo_new = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        journal.finish_undo(new_id, &undo_new);
        assert!(!new_path.exists());
        assert_eq!(journal.next_undo().unwrap().id, id);
        let complete = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(complete.errors.is_empty(), "{:?}", complete.errors);
        journal.finish_undo(id, &complete);
        assert!(journal.next_undo().is_none());
        let redo = run(
            journal.next_redo().unwrap().redo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(redo.errors.is_empty(), "{:?}", redo.errors);
        assert!(!first.exists() && !second.exists());
        assert!(journal.finish_redo(id, &redo));
        let restored = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(restored.errors.is_empty(), "{:?}", restored.errors);
        assert_eq!(fs::read(&first).unwrap(), b"new a");
        assert_eq!(fs::read(&second).unwrap(), b"b");
    }

    #[test]
    fn partial_history_redo_keeps_prior_receipts_and_retries_only_remaining_paths() {
        let (temp, bin) = setup("exec-partial-history-redo");
        let first = temp.path().join("src/a.txt");
        let second = temp.path().join("src/sub/b.txt");
        let recycled = run(
            vec![Step::Trash(vec![first.clone(), second.clone()])],
            &bin,
            &mut Answers::default(),
        );
        let mut journal = Journal::default();
        let id = journal
            .record("Recycle two files".into(), &recycled)
            .unwrap();
        let undo = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        journal.finish_undo(id, &undo);
        let partial = run(
            journal.next_redo().unwrap().redo.clone(),
            &FaultBin::new(&bin, Fault::Fail),
            &mut Answers::default(),
        );
        assert_eq!(partial.done, 0);
        assert_eq!(partial.errors.len(), 1);
        journal.finish_redo(id, &partial);
        assert!(
            journal.next_undo().is_none(),
            "partial Redo must not be skipped"
        );
        let mut journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        let [Step::Trash(paths)] = journal.next_redo().unwrap().redo.as_slice() else {
            panic!("remaining redo paths were lost");
        };
        assert_eq!(paths.len(), 1, "already-recycled paths were queued again");
        assert!(paths[0].exists());
        let complete = run(
            journal.next_redo().unwrap().redo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(complete.errors.is_empty(), "{:?}", complete.errors);
        assert!(journal.finish_redo(id, &complete));
        assert!(!first.exists() && !second.exists());
        let restored = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(restored.errors.is_empty(), "{:?}", restored.errors);
        assert_eq!(fs::read(&first).unwrap(), b"new a");
        assert_eq!(fs::read(&second).unwrap(), b"b");
    }

    #[test]
    fn partial_history_cancelled_undo_retains_unattempted_tickets() {
        struct CancelAfterRestore<'a> {
            bin: &'a BinPlatform,
            control: &'a Control,
        }
        impl Platform for CancelAfterRestore<'_> {
            fn restore(&self, ticket: &Ticket, dst: &Path) -> io::Result<RestoreReceipt> {
                let receipt = self.bin.restore(ticket, dst)?;
                self.control.cancel();
                Ok(receipt)
            }
        }
        let (temp, bin) = setup("exec-partial-history-cancel");
        let first = temp.path().join("src/a.txt");
        let second = temp.path().join("src/sub/b.txt");
        let recycled = run(
            vec![Step::Trash(vec![first.clone(), second.clone()])],
            &bin,
            &mut Answers::default(),
        );
        let mut journal = Journal::default();
        let id = journal
            .record("Recycle two files".into(), &recycled)
            .unwrap();
        let control = Control::default();
        let partial = execute(
            journal.next_undo().unwrap().undo.clone(),
            &CancelAfterRestore {
                bin: &bin,
                control: &control,
            },
            Options::default(),
            &control,
            &mut Answers::default(),
        );
        assert!(partial.cancelled && partial.errors.is_empty());
        assert_eq!(partial.done, 1);
        journal.finish_undo(id, &partial);
        let complete = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(complete.errors.is_empty(), "{:?}", complete.errors);
        journal.finish_undo(id, &complete);
        assert!(journal.next_undo().is_none());
        assert_eq!(fs::read(&first).unwrap(), b"new a");
        assert_eq!(fs::read(&second).unwrap(), b"b");
    }

    #[test]
    fn partial_history_new_change_keeps_the_inverse_of_a_partial_redo() {
        let (temp, bin) = setup("exec-partial-history-new-change");
        let first = temp.path().join("src/a.txt");
        let second = temp.path().join("src/sub/b.txt");
        let recycled = run(
            vec![Step::Trash(vec![first.clone(), second.clone()])],
            &bin,
            &mut Answers::default(),
        );
        let mut journal = Journal::default();
        let id = journal
            .record("Recycle two files".into(), &recycled)
            .unwrap();
        let undo = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        journal.finish_undo(id, &undo);
        let partial = run(
            journal.next_redo().unwrap().redo.clone(),
            &FaultBin::new(&bin, Fault::Fail),
            &mut Answers::default(),
        );
        journal.finish_redo(id, &partial);
        let source = if first.exists() { &first } else { &second };
        let copied = temp.path().join("new-copy.txt");
        let copy = run(
            vec![Step::Copy {
                src: source.clone(),
                dst: copied.clone(),
                size: 5,
            }],
            &bin,
            &mut Answers::default(),
        );
        let new_id = journal.record("New copy".into(), &copy).unwrap();
        let undo_copy = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        journal.finish_undo(new_id, &undo_copy);
        assert!(!copied.exists());
        let entry = journal.next_undo().unwrap();
        assert_eq!(entry.id, id);
        let restored = run(entry.undo.clone(), &bin, &mut Answers::default());
        assert!(restored.errors.is_empty(), "{:?}", restored.errors);
        assert_eq!(fs::read(&first).unwrap(), b"new a");
        assert_eq!(fs::read(&second).unwrap(), b"b");
    }

    #[test]
    fn partial_history_unknown_redo_effects_block_automatic_history_replay() {
        let (temp, bin) = setup("exec-partial-history-unknown");
        let first = temp.path().join("src/a.txt");
        let second = temp.path().join("src/sub/b.txt");
        let recycled = run(
            vec![Step::Trash(vec![first.clone(), second.clone()])],
            &bin,
            &mut Answers::default(),
        );
        let mut journal = Journal::default();
        let id = journal
            .record("Recycle two files".into(), &recycled)
            .unwrap();
        let undo = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        journal.finish_undo(id, &undo);
        let unknown = run(
            journal.next_redo().unwrap().redo.clone(),
            &FaultBin::new(&bin, Fault::MissingReceipt),
            &mut Answers::default(),
        );
        assert!(!unknown.uncertain_trash.is_empty());
        journal.finish_redo(id, &unknown);
        assert!(journal.next_redo().is_none());
        assert!(journal.next_undo().is_none());
        assert_eq!(
            usize::from(first.exists()) + usize::from(second.exists()),
            1
        );
    }

    #[test]
    fn retry_never_recycles_a_recreated_initially_absent_path() {
        let (temp, bin) = setup("exec-retry-absent-trash");
        let missing = temp.path().join("src/missing.txt");
        let first = temp.path().join("src/a.txt");
        let second = temp.path().join("src/sub/b.txt");
        let mut answers = RetryOnce {
            recreated: missing.clone(),
            seen: 0,
        };
        let report = execute(
            vec![Step::Trash(vec![
                missing.clone(),
                first.clone(),
                second.clone(),
            ])],
            &FaultBin::new(&bin, Fault::Fail),
            Options::default(),
            &Control::default(),
            &mut answers,
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(fs::read(&missing).unwrap(), b"recreated");
        assert!(!first.exists() && !second.exists());
        assert!(report.remaining.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn native_move_collision_keeps_the_replaced_bytes_for_undo() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let (t, platform) = setup("exec-native-move-collision");
        let source = t.path().join(OsString::from_wide(&[0xd800]));
        let destination = t.path().join(OsString::from_wide(&[0xfffd]));
        fs::write(&source, b"native source").unwrap();
        fs::write(&destination, b"foreign display alias").unwrap();
        let report = run(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 13,
            }],
            &platform,
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(fs::read(&destination).unwrap(), b"native source");
        assert!(
            report
                .undo
                .iter()
                .any(|step| matches!(step, Step::Restore(_))),
            "the existing display-alias file was replaced without a restore receipt"
        );
        let undo = run(report.undo, &platform, &mut Answers::default());
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert_eq!(fs::read(&source).unwrap(), b"native source");
        assert_eq!(fs::read(&destination).unwrap(), b"foreign display alias");
    }

    #[cfg(windows)]
    #[test]
    fn copying_into_the_same_folder_through_an_extended_alias_keeps_the_source() {
        use std::ffi::OsString;
        let (t, platform) = setup("exec-extended-copy-alias");
        let folder = t.path().join("src");
        let source = folder.join("a.txt");
        let mut extended = OsString::from(r"\\?\");
        extended.push(source.as_os_str());
        let planned = plan(
            Kind::Copy,
            &[PathBuf::from(extended)],
            &folder,
            &platform,
            &Control::default(),
        );
        let report = run(planned.steps, &platform, &mut Answers::default());
        assert_eq!(fs::read(&source).unwrap(), b"new a");
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(fs::read(folder.join("a - Copy.txt")).unwrap(), b"new a");
        assert!(fs::read_dir(&platform.bin).unwrap().next().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn duplicate_native_names_preserve_stems_extensions_and_existing_collisions() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let (t, platform) = setup("exec-native-copy-name");
        let folder = t.path().join("src");
        let name = |suffix: &str| {
            OsString::from_wide(
                &std::iter::once(0xd800)
                    .chain(suffix.encode_utf16())
                    .chain([u16::from(b'.'), 0xd801])
                    .collect::<Vec<_>>(),
            )
        };
        let source = folder.join(name(""));
        let first = folder.join(name(" - Copy"));
        let next = folder.join(name(" - Copy (2)"));
        let foreign = folder.join(name(" - Copy").to_string_lossy().as_ref());
        fs::write(&source, b"native source").unwrap();
        fs::write(&first, b"existing native copy").unwrap();
        fs::write(&foreign, b"foreign display alias").unwrap();
        let planned = plan(
            Kind::Copy,
            std::slice::from_ref(&source),
            &folder,
            &platform,
            &Control::default(),
        );
        let report = run(planned.steps, &platform, &mut Answers::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(fs::read(&next).unwrap(), b"native source");
        assert_eq!(fs::read(&source).unwrap(), b"native source");
        assert_eq!(fs::read(&first).unwrap(), b"existing native copy");
        assert_eq!(fs::read(&foreign).unwrap(), b"foreign display alias");
    }

    #[cfg(windows)]
    #[test]
    fn keep_both_restore_and_folder_collisions_preserve_native_destination_names() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let (t, platform) = setup("exec-native-collision-suffixes");
        let name = |suffix: &str| {
            OsString::from_wide(
                &std::iter::once(0xd800)
                    .chain(suffix.encode_utf16())
                    .collect::<Vec<_>>(),
            )
        };
        let source = t.path().join("src").join(name(".txt"));
        let destination = t.path().join("dst").join(name(".txt"));
        let kept = t.path().join("dst").join(name(" (2).txt"));
        fs::write(&source, b"source").unwrap();
        fs::write(&destination, b"existing destination").unwrap();
        let copied = run(
            vec![Step::Copy {
                src: source,
                dst: destination.clone(),
                size: 6,
            }],
            &platform,
            &mut Answers {
                conflict: Resolution::KeepBoth,
                ..Answers::default()
            },
        );
        assert!(copied.errors.is_empty(), "{:?}", copied.errors);
        assert_eq!(fs::read(&kept).unwrap(), b"source");
        let handle = platform.bin.join("owned-native-restore");
        fs::write(&handle, b"restorable item").unwrap();
        let restored = run(
            vec![Step::Restore(vec![Ticket {
                original: destination.clone(),
                handle,
            }])],
            &platform,
            &mut Answers::default(),
        );
        assert!(restored.errors.is_empty(), "{:?}", restored.errors);
        assert_eq!(
            fs::read(t.path().join("dst").join(name(" (3).txt"))).unwrap(),
            b"restorable item"
        );
        assert_eq!(fs::read(&destination).unwrap(), b"existing destination");
        let folder = t.path().join("dst").join(name(".folder"));
        fs::write(&folder, b"existing file").unwrap();
        let created = run(
            vec![Step::MkDir(folder.clone())],
            &platform,
            &mut Answers::default(),
        );
        assert!(created.errors.is_empty(), "{:?}", created.errors);
        assert!(t.path().join("dst").join(name(".folder (2)")).is_dir());
        assert_eq!(fs::read(folder).unwrap(), b"existing file");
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
    fn partial_recycle_failure_keeps_confirmed_undo() {
        struct Partial<'a>(&'a BinPlatform);
        impl Platform for Partial<'_> {
            fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
                let receipts = self.0.trash(&paths[..1], cancel)?;
                let mut error = TrashError::new(
                    paths[1].clone(),
                    io::Error::new(io::ErrorKind::PermissionDenied, "the next item is locked"),
                );
                error.receipts = receipts;
                Err(error)
            }
        }
        let (temp, bin) = setup("exec-partial-trash");
        let first = temp.path().join("src/a.txt");
        let next = temp.path().join("src/sub/b.txt");
        let report = run(
            vec![Step::Trash(vec![first.clone(), next.clone()])],
            &Partial(&bin),
            &mut Answers::default(),
        );
        assert!(!first.exists());
        assert!(next.exists());
        assert_eq!(report.errors.len(), 1);
        let [Step::Restore(tickets)] = report.undo.as_slice() else {
            panic!("confirmed recycling was lost: {:?}", report.undo);
        };
        assert_eq!(tickets.len(), 1);
        assert_eq!(tickets[0].original, first);
        assert_eq!(fs::read(&tickets[0].handle).unwrap(), b"new a");
    }

    #[test]
    fn cancelled_recycling_keeps_receipts_and_shares_the_control_token() {
        let (temp, bin) = setup("exec-cancelled-trash");
        let first = temp.path().join("src/a.txt");
        let next = temp.path().join("src/sub/b.txt");
        let control = Control::default();
        let mut answers = Answers::default();
        let report = execute(
            vec![Step::Trash(vec![first.clone(), next.clone()])],
            &FaultBin::new(&bin, Fault::Cancel),
            Options::default(),
            &control,
            &mut answers,
        );
        assert!(control.is_cancelled());
        assert!(report.cancelled && report.undoable);
        assert!(report.errors.is_empty());
        assert_eq!(answers.errors_seen, 0);
        assert!(!first.exists() && next.exists());
        let [Step::Restore(tickets)] = report.undo.as_slice() else {
            panic!("cancel lost confirmed recycling: {:?}", report.undo);
        };
        assert_eq!(fs::read(&tickets[0].handle).unwrap(), b"new a");
    }

    #[test]
    fn retry_excludes_confirmed_requested_aliases_even_if_the_path_was_recreated() {
        let (temp, bin) = setup("exec-retry-trash");
        let first = temp.path().join("src/a.txt");
        let next = temp.path().join("src/sub/b.txt");
        let mut platform = FaultBin::new(&bin, Fault::Fail);
        platform.expanded = Some(temp.path().join("src/expanded-native-name.txt"));
        let mut answers = RetryOnce {
            recreated: first.clone(),
            seen: 0,
        };
        let report = execute(
            vec![Step::Trash(vec![first.clone(), next.clone()])],
            &platform,
            Options::default(),
            &Control::default(),
            &mut answers,
        );
        assert!(report.errors.is_empty() && report.undoable);
        assert_eq!(answers.seen, 1);
        assert_eq!(report.done, 1);
        assert_eq!(
            *platform.calls.borrow(),
            vec![vec![first.clone(), next.clone()], vec![next.clone()]]
        );
        assert_eq!(fs::read(&first).unwrap(), b"recreated");
        assert!(!next.exists());
        let originals: Vec<_> = report
            .undo
            .iter()
            .flat_map(|step| match step {
                Step::Restore(tickets) => tickets.as_slice(),
                _ => &[],
            })
            .map(|ticket| ticket.original.clone())
            .collect();
        assert!(originals.contains(platform.expanded.as_ref().unwrap()));
        assert!(originals.contains(&next));
        assert_eq!(fs::read(bin.bin.join("1")).unwrap(), b"new a");
    }

    #[test]
    fn failed_overwrite_retains_the_old_target_and_never_recycles_a_recreated_target() {
        let (temp, bin) = setup("exec-partial-overwrite");
        let src = temp.path().join("src/a.txt");
        let dst = temp.path().join("dst/a.txt");
        fs::write(&dst, b"old target").unwrap();
        let platform = FaultBin::new(&bin, Fault::Fail);
        let mut answers = RetryOnce {
            recreated: dst.clone(),
            seen: 0,
        };
        let report = execute(
            vec![Step::Copy {
                src: src.clone(),
                dst: dst.clone(),
                size: 5,
            }],
            &platform,
            Options {
                policy: Policy::Overwrite,
                ..Options::default()
            },
            &Control::default(),
            &mut answers,
        );
        assert_eq!(answers.seen, 2);
        assert_eq!(platform.calls.borrow().len(), 1);
        assert_eq!(report.done, 0);
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].detail.contains("recreated"));
        assert_eq!(fs::read(&src).unwrap(), b"new a");
        assert_eq!(fs::read(&dst).unwrap(), b"recreated");
        let [Step::Restore(tickets)] = report.undo.as_slice() else {
            panic!("overwrite lost the old target: {:?}", report.undo);
        };
        assert_eq!(tickets[0].original, dst);
        assert_eq!(fs::read(&tickets[0].handle).unwrap(), b"old target");
    }

    #[test]
    fn an_already_missing_source_is_skipped_not_claimed_as_recycled() {
        let (temp, bin) = setup("exec-missing-trash-source");
        let path = temp.path().join("src/a.txt");
        fs::remove_file(&path).unwrap();
        let report = run(vec![Step::Trash(vec![path])], &bin, &mut Answers::default());
        assert_eq!(report.done, 0);
        assert_eq!(report.skipped, 1);
        assert!(report.errors.is_empty() && report.undo.is_empty());
        assert_eq!(*bin.n.borrow(), 0);
    }

    #[test]
    fn missing_receipts_are_not_success_and_uncertain_requests_are_not_retried() {
        let (temp, bin) = setup("exec-unconfirmed-trash");
        let path = temp.path().join("src/a.txt");
        let platform = FaultBin::new(&bin, Fault::MissingReceipt);
        let mut answers = RetryOnce {
            recreated: path.clone(),
            seen: 0,
        };
        let report = execute(
            vec![Step::Trash(vec![path.clone()])],
            &platform,
            Options::default(),
            &Control::default(),
            &mut answers,
        );
        assert_eq!(report.done, 0);
        assert!(!report.undoable);
        assert!(report.undo.is_empty());
        assert_eq!(report.uncertain_trash, vec![path.clone()]);
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].detail.contains("unconfirmed changes"));
        assert_eq!(answers.seen, 2);
        assert_eq!(platform.calls.borrow().len(), 1);
        assert_eq!(fs::read(&path).unwrap(), b"recreated");
    }

    #[test]
    fn recycled_descendants_keep_undo_without_claiming_the_whole_folder_was_recycled() {
        struct PartialFolder<'a>(&'a BinPlatform);
        impl Platform for PartialFolder<'_> {
            fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
                let root = &paths[0];
                let mut receipts = self.0.trash(&[root.join("a.txt")], cancel)?;
                receipts[0].requested = root.clone();
                receipts[0].complete = false;
                let mut failure = TrashError::new(
                    root.clone(),
                    io::Error::new(io::ErrorKind::Interrupted, "cancelled"),
                );
                failure.receipts = receipts;
                Err(failure)
            }
        }
        let (temp, bin) = setup("exec-partial-folder-trash");
        let root = temp.path().join("src");
        let report = run(
            vec![Step::Trash(vec![root.clone()])],
            &PartialFolder(&bin),
            &mut Answers::default(),
        );
        assert!(report.cancelled && !report.undoable);
        assert_eq!(report.uncertain_trash, vec![root.clone()]);
        assert_eq!(report.errors.len(), 1);
        assert!(root.join("sub/b.txt").exists());
        assert!(!root.join("a.txt").exists());
        let [Step::Restore(tickets)] = report.undo.as_slice() else {
            panic!("partial folder recycling lost its child: {:?}", report.undo);
        };
        assert_eq!(tickets[0].original, root.join("a.txt"));
    }

    #[test]
    fn undo_restores_the_parent_before_separately_recycled_children() {
        struct Nested<'a>(&'a BinPlatform);
        impl Platform for Nested<'_> {
            fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
                let root = &paths[0];
                let mut receipts = self.0.trash(&[root.join("a.txt")], cancel)?;
                receipts[0].requested = root.clone();
                receipts[0].complete = false;
                receipts.extend(self.0.trash(paths, cancel)?);
                Ok(receipts)
            }
        }
        let (temp, bin) = setup("exec-undo-nested-trash");
        let root = temp.path().join("src");
        let report = run(
            vec![Step::Trash(vec![root.clone()])],
            &Nested(&bin),
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty() && report.undoable);
        assert!(report.uncertain_trash.is_empty() && !root.exists());
        let restored = run(report.undo, &bin, &mut Answers::default());
        assert!(restored.errors.is_empty());
        assert_eq!(fs::read(root.join("a.txt")).unwrap(), b"new a");
        assert_eq!(fs::read(root.join("sub/b.txt")).unwrap(), b"b");
        assert!(!temp.path().join("src (2)").exists());
    }

    #[test]
    fn retry_protection_does_not_suppress_a_later_separate_recycle_step() {
        let (temp, bin) = setup("exec-trash-step-scope");
        let first = temp.path().join("src/a.txt");
        let source = temp.path().join("src/sub/b.txt");
        let report = run(
            vec![
                Step::Trash(vec![first.clone(), first.clone()]),
                Step::Copy {
                    src: source.clone(),
                    dst: first.clone(),
                    size: 1,
                },
                Step::Trash(vec![first.clone()]),
            ],
            &bin,
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty() && report.undoable);
        assert_eq!(report.done, 3);
        assert!(!first.exists());
        assert_eq!(fs::read(source).unwrap(), b"b");
        assert_eq!(fs::read(bin.bin.join("1")).unwrap(), b"new a");
        assert_eq!(fs::read(bin.bin.join("2")).unwrap(), b"b");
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
