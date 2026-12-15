use crate::osfs;
use crate::{
    names::{UniqueStyle, same_entry, unique_path},
    plan::{self, display_name},
    platform::{
        CopyError, CopyReceipt, CopyResult, Platform, TrashError, TrashResult, copy_link,
        is_dir_link, remove_all,
    },
    step::{LinkKind, OwnedFile, Step},
    verify,
};
use lucis_rover_core::error::{FsError, FsErrorKind};
use lucis_rover_core::tasks::{CancelToken, panic_message};
use lucis_rover_platform::fs::{FileIdentity, FileReference};
use serde::{Deserialize, Serialize};
use std::{
    any::Any,
    collections::{HashMap, HashSet},
    io,
    panic::{AssertUnwindSafe, catch_unwind},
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
    /// Copy effects whose cleanup or destination identity could not be confirmed.
    pub uncertain_copy: Vec<PathBuf>,
    /// Operation paths whose producer could not confirm its outcome or cleanup.
    pub uncertain_paths: Vec<PathBuf>,
    /// Copy-only inverses superseded when their matching source removal finally completed.
    pub superseded_copies: Vec<OwnedFile>,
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
        observer_failed: false,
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
    uncertain_copy: HashSet<PathBuf>,
    copy_replaced: HashSet<PathBuf>,
    copy_created: HashSet<PathBuf>,
    continuation: Option<Step>,
    copy_inverse: Option<usize>,
}

impl TrashState {
    fn remaining(&self, step: &Step) -> Option<Step> {
        if let Some(continuation) = &self.continuation {
            return Some(continuation.clone());
        }
        match step {
            Step::Trash(paths) => {
                let paths: Vec<_> = paths
                    .iter()
                    .filter(|path| !self.confirmed.contains(*path) && !self.absent.contains(*path))
                    .cloned()
                    .collect();
                (!paths.is_empty()).then_some(Step::Trash(paths))
            }
            Step::TrashOwned(files) => {
                let files: Vec<_> = files
                    .iter()
                    .filter(|file| {
                        !self.confirmed.contains(&file.path) && !self.absent.contains(&file.path)
                    })
                    .cloned()
                    .collect();
                (!files.is_empty()).then_some(Step::TrashOwned(files))
            }
            _ => Some(step.clone()),
        }
    }
}

enum Failure {
    Cancelled,
    Read(FsError),
    Io {
        action: &'static str,
        path: PathBuf,
        error: io::Error,
    },
    Verify(PathBuf),
}

impl From<FsError> for Failure {
    fn from(error: FsError) -> Self {
        if error.kind == FsErrorKind::Cancelled {
            Self::Cancelled
        } else {
            Self::Read(error)
        }
    }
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
    observer_failed: bool,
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
            let active = trash.continuation.clone().unwrap_or_else(|| step.clone());
            let attempted = match catch_unwind(AssertUnwindSafe(|| {
                self.attempt(&active, &mut trash)
            })) {
                Ok(attempted) => attempted,
                Err(payload) => {
                    self.control.cancel();
                    self.report.cancelled = true;
                    self.undoable = false;
                    let mut known: HashSet<_> =
                        self.report.uncertain_paths.iter().cloned().collect();
                    active.visit_paths(|path| {
                        if known.insert(path.to_path_buf()) {
                            self.report.uncertain_paths.push(path.to_path_buf());
                        }
                    });
                    let failure = Failure::Io {
                        action: "complete the file operation",
                        path: active.subject().unwrap_or(Path::new("")).to_path_buf(),
                        error: io::Error::other(format!(
                            "The operation panicked before returning its outcome; changes are unconfirmed: {}",
                            panic_message(payload)
                        )),
                    };
                    let mut error = self.step_error(failure);
                    error.reason =
                        "the operation worker panicked before confirming its changes".into();
                    self.report.errors.push(error);
                    return trash.remaining(step);
                }
            };
            let failure = match attempted {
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
            let choice = if self.observer_failed {
                ErrorChoice::Cancel
            } else if self.skip_errors {
                ErrorChoice::Skip
            } else {
                match catch_unwind(AssertUnwindSafe(|| self.observer.error(&error))) {
                    Ok(choice) => choice,
                    Err(payload) => {
                        let failure = self.observer_panic(
                            "report the operation error",
                            error.path.clone(),
                            payload,
                        );
                        let error = self.step_error(failure);
                        self.report.errors.push(error);
                        ErrorChoice::Cancel
                    }
                }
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
            } => self.fs_error(action, FsError::from_io(&path, &error)),
            Failure::Read(error) => self.fs_error("read", error),
            Failure::Verify(path) => StepError {
                action: "verify the copy of",
                path,
                kind: FsErrorKind::Other,
                reason: "the copy didn't match the original".to_owned(),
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

    fn fs_error(&self, action: &'static str, error: FsError) -> StepError {
        let mut reason = error.reason().to_owned();
        let holders = if matches!(
            error.kind,
            FsErrorKind::InUse | FsErrorKind::PermissionDenied
        ) {
            match catch_unwind(AssertUnwindSafe(|| self.platform.lock_holders(&error.path))) {
                Ok(Ok(holders)) => holders,
                Ok(Err(error)) => {
                    reason.push_str(&format!("; lock-holder lookup failed: {error}"));
                    Vec::new()
                }
                Err(payload) => {
                    reason.push_str(&format!(
                        "; lock-holder lookup failed: {}",
                        panic_message(payload)
                    ));
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        StepError {
            action,
            kind: error.kind,
            reason,
            detail: error.detail,
            path: error.path,
            holders,
        }
    }

    fn attempt(&mut self, step: &Step, trash: &mut TrashState) -> Result<Outcome, Failure> {
        match step {
            Step::MkDir(dir) => self.mkdir(dir),
            Step::Copy { src, dst, .. } => {
                let Some(dst) = self.resolve(src, dst, trash)? else {
                    return Ok(Outcome::Skipped);
                };
                let receipt = self.copy(src, &dst, trash, self.verify)?;
                self.undo.push(Step::TrashOwned(vec![OwnedFile {
                    path: dst.clone(),
                    identity: receipt.destination.identity(),
                }]));
                self.results.push(dst);
                Ok(Outcome::Done)
            }
            Step::Move { src, dst, size } => self.move_item(src, dst, *size, trash, None),
            Step::MoveOwned { src, dst, size } => {
                self.move_item(&src.path, dst, *size, trash, Some(src.identity))
            }
            Step::FinishMove { src, dst, size } => self.finish_move(src, dst, *size, trash),
            Step::Link { src, dst } => {
                let Some(dst) = self.resolve(src, dst, trash)? else {
                    return Ok(Outcome::Skipped);
                };
                let kind = self.platform.link_kind(src);
                let owned = match kind {
                    Some(LinkKind::Junction) => Some(self.platform.copy_junction_owned(src, &dst)),
                    Some(LinkKind::Symbolic) => {
                        match self.platform.copy_symbolic_owned(src, &dst) {
                            // Adapters without owned symbolic copies keep the legacy copy;
                            // its path-only inverse is refused by history replay guards.
                            Err(error)
                                if !error.uncertain
                                    && error.destination.is_none()
                                    && error.error.kind() == io::ErrorKind::Unsupported =>
                            {
                                None
                            }
                            result => Some(result),
                        }
                    }
                    _ => None,
                };
                if let Some(result) = owned {
                    let noun = if kind == Some(LinkKind::Junction) {
                        "junction"
                    } else {
                        "symbolic link"
                    };
                    let receipt = self.copy_owned_link(src, &dst, trash, result, noun)?;
                    self.undo.push(Step::UnlinkOwned(OwnedFile {
                        path: dst.clone(),
                        identity: receipt.destination.identity(),
                    }));
                } else {
                    copy_link(src, &dst).map_err(fail("copy", src))?;
                    self.undo.push(Step::Trash(vec![dst.clone()]));
                }
                self.results.push(dst);
                Ok(Outcome::Done)
            }
            Step::RemoveDirIfEmpty(dir) => self.remove_empty_directory(dir, None),
            Step::RemoveDirOwnedIfEmpty(dir) => {
                self.remove_empty_directory(&dir.path, Some(dir.identity))
            }
            Step::MakeLink { target, link, kind } => {
                if osfs::symlink_metadata(link).is_ok() {
                    return Err(fail("create a link at", link)(io::Error::from(
                        io::ErrorKind::AlreadyExists,
                    )));
                }
                let owned = self.platform.create_link_owned(*kind, target, link);
                // Adapters without owned symbolic creation keep the legacy producer; its
                // path-only inverse is refused by history replay guards.
                let legacy = *kind == LinkKind::Symbolic
                    && matches!(&owned, Err(error) if !error.uncertain
                        && error.error.kind() == io::ErrorKind::Unsupported);
                if legacy {
                    self.platform
                        .create_link(*kind, target, link)
                        .map_err(fail("create a link at", link))?;
                    self.undo.push(Step::Unlink(link.clone()));
                } else {
                    let identity = owned.map_err(|error| {
                        if error.uncertain {
                            self.undoable = false;
                            self.control.cancel();
                            self.report.uncertain_paths.push(link.clone());
                        }
                        fail("create a link at", link)(error.error)
                    })?;
                    let created = OwnedFile {
                        path: link.clone(),
                        identity,
                    };
                    self.undo.push(match kind {
                        // This name may be the last hard link by the time Undo runs.
                        LinkKind::Hard => Step::TrashOwned(vec![created]),
                        _ => Step::UnlinkOwned(created),
                    });
                }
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
            Step::UnlinkOwned(link) => {
                let snapshot = self
                    .platform
                    .unlink_owned(link)
                    .map_err(fail("remove the confirmed link", &link.path))?;
                self.undo.push(Step::RestoreLink {
                    link: link.path.clone(),
                    snapshot,
                });
                Ok(Outcome::Done)
            }
            Step::RestoreLink { link, snapshot } => {
                let identity =
                    self.platform
                        .restore_link_owned(link, snapshot)
                        .map_err(|error| {
                            if error.uncertain {
                                self.undoable = false;
                                self.control.cancel();
                                self.report.uncertain_paths.push(link.clone());
                            }
                            fail("restore the link at", link)(error.error)
                        })?;
                self.undo.push(Step::UnlinkOwned(OwnedFile {
                    path: link.clone(),
                    identity,
                }));
                self.results.push(link.clone());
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
            Step::TrashOwned(files) => {
                let mut existing = Vec::new();
                let mut seen = HashMap::new();
                for file in files {
                    if let Some(identity) = seen.insert(&file.path, file.identity) {
                        if identity != file.identity {
                            return Err(fail("recycle the confirmed file", &file.path)(
                                io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    "the recycle guards disagree about the object at this path",
                                ),
                            ));
                        }
                        continue;
                    }
                    self.require_known_trash(&file.path, trash)?;
                    if trash.confirmed.contains(&file.path) || trash.absent.contains(&file.path) {
                        continue;
                    }
                    match osfs::symlink_metadata(&file.path) {
                        Ok(_) => existing.push(file.clone()),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            trash.absent.insert(file.path.clone());
                        }
                        Err(error) => {
                            return Err(fail("recycle the copied file", &file.path)(error));
                        }
                    }
                }
                if !existing.is_empty() {
                    let paths: Vec<_> = existing.iter().map(|file| file.path.clone()).collect();
                    let result = self
                        .platform
                        .trash_owned(&existing, &self.control.cancel_token());
                    self.recycle_result(&paths, "recycle the copied file", trash, result)?;
                } else if !files
                    .iter()
                    .any(|file| trash.confirmed.contains(&file.path))
                {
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
                    self.undo.push(match receipt.destination {
                        Some(identity) => Step::TrashOwned(vec![OwnedFile {
                            path: dst.clone(),
                            identity,
                        }]),
                        None => Step::Trash(vec![dst.clone()]),
                    });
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

    fn pending_removal_under(&self, dir: &Path) -> bool {
        self.report.remaining.iter().any(|step| match step {
            Step::Move { src, .. } => src.starts_with(dir),
            Step::MoveOwned { src, .. } | Step::FinishMove { src, .. } => src.path.starts_with(dir),
            Step::Trash(paths) => paths.iter().any(|path| path.starts_with(dir)),
            Step::TrashOwned(files) => files.iter().any(|file| file.path.starts_with(dir)),
            Step::RemoveDirOwnedIfEmpty(file) | Step::UnlinkOwned(file) => {
                file.path.starts_with(dir)
            }
            Step::RemoveDirIfEmpty(path) | Step::Delete(path) | Step::Unlink(path) => {
                path.starts_with(dir)
            }
            _ => false,
        })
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
                self.create_directory(&new)?;
                self.remaps.push((dir.to_path_buf(), new.clone()));
                self.results.push(new);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.create_directory(dir)?;
                self.results.push(dir.to_path_buf());
            }
            Err(error) => return Err(fail("read the destination folder", dir)(error)),
        }
        Ok(Outcome::Done)
    }

    fn create_directory(&mut self, dir: &Path) -> Result<(), Failure> {
        match self.platform.create_directory_owned(dir) {
            Ok(identity) => {
                self.undo.push(Step::RemoveDirOwnedIfEmpty(OwnedFile {
                    path: dir.to_path_buf(),
                    identity,
                }));
                Ok(())
            }
            Err(error) => {
                if error.uncertain {
                    self.undoable = false;
                    self.control.cancel();
                    self.report.cancelled = true;
                    if !self.report.uncertain_paths.iter().any(|path| path == dir) {
                        self.report.uncertain_paths.push(dir.to_path_buf());
                    }
                }
                Err(fail("create the folder", dir)(error.error))
            }
        }
    }

    fn remove_empty_directory(
        &mut self,
        dir: &Path,
        expected: Option<FileIdentity>,
    ) -> Result<Outcome, Failure> {
        let removal = match expected {
            None => osfs::remove_dir(dir),
            Some(expected) => (|| {
                let reference = FileReference::open(dir)?;
                if reference.identity() != expected {
                    return Err(io::Error::other(
                        "the confirmed folder was replaced; the current folder was not removed",
                    ));
                }
                if !reference.metadata()?.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::NotADirectory,
                        "the expected entry is not a directory",
                    ));
                }
                reference.remove_at(dir)
            })(),
        };
        match removal {
            Ok(()) => {
                self.undo.push(Step::MkDir(dir.to_path_buf()));
                Ok(Outcome::Done)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Outcome::Unchanged),
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {
                Ok(if self.pending_removal_under(dir) {
                    Outcome::Skipped
                } else {
                    Outcome::Unchanged
                })
            }
            Err(error) => Err(fail("remove the empty folder", dir)(error)),
        }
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
        if trash.copy_created.contains(dst) {
            return Err(fail("retry copying", dst)(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "an earlier copy created this destination; its current occupant was not replaced on retry",
            )));
        }
        if trash.confirmed.contains(dst) {
            return Err(fail("replace", dst)(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the destination was recreated after recycling; it was not replaced again",
            )));
        }
        if same_entry(src, dst) {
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
                let (r, all) =
                    match catch_unwind(AssertUnwindSafe(|| self.observer.conflict(&conflict))) {
                        Ok(answer) => answer,
                        Err(payload) => {
                            return Err(self.observer_panic(
                                "resolve the name conflict",
                                dst.to_path_buf(),
                                payload,
                            ));
                        }
                    };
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
        if !self.control.checkpoint() {
            return Err(Failure::Cancelled);
        }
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
        if trash.copy_replaced.contains(path) {
            Err(fail("retry copying", path)(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the destination was replaced after copying; it was not replaced again",
            )))
        } else if trash.uncertain_copy.contains(path) {
            Err(fail("retry copying", path)(io::Error::other(
                "an earlier copy left unconfirmed changes; inspect the destination before starting another operation",
            )))
        } else if trash.uncertain.contains(path) {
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
        let result = self.platform.trash(paths, &self.control.cancel_token());
        self.recycle_result(paths, action, trash, result)
    }

    fn recycle_result(
        &mut self,
        paths: &[PathBuf],
        action: &'static str,
        trash: &mut TrashState,
        result: TrashResult,
    ) -> Result<(), Failure> {
        let (receipts, uncertain, mut failure) = match result {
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

    fn discard_copy(
        &mut self,
        destination: &FileReference,
        dst: &Path,
        trash: &mut TrashState,
        link: bool,
    ) {
        if let Err(error) = destination.discard() {
            let error = self.step_error(Failure::Io {
                action: "clean up the owned copy",
                path: dst.to_path_buf(),
                error,
            });
            self.report.warnings.push(error);
            let retained = destination.matches_path(dst).is_ok_and(|matches| matches);
            if retained {
                let file = OwnedFile {
                    path: dst.to_path_buf(),
                    identity: destination.identity(),
                };
                self.undo.push(if link {
                    Step::UnlinkOwned(file)
                } else {
                    Step::TrashOwned(vec![file])
                });
            }
            self.uncertain_copy(dst, trash, !retained);
        }
    }

    fn uncertain_copy(&mut self, dst: &Path, trash: &mut TrashState, irreversible: bool) {
        self.undoable &= !irreversible;
        if trash.uncertain_copy.insert(dst.to_path_buf()) {
            self.report.uncertain_copy.push(dst.to_path_buf());
            let error = self.step_error(Failure::Io {
                action: "confirm copy cleanup",
                path: dst.to_path_buf(),
                error: io::Error::other(
                    "copy cleanup wasn't confirmed; inspect the destination before retrying",
                ),
            });
            self.report.warnings.push(error);
        }
    }

    fn copy(
        &mut self,
        src: &Path,
        dst: &Path,
        trash: &mut TrashState,
        verify: bool,
    ) -> Result<CopyReceipt, Failure> {
        let platform = self.platform;
        let base = self.progress.bytes_done;
        let result = platform.copy_file_owned(src, dst, &mut |copied| {
            self.progress.bytes_done = base + copied;
            self.report_progress(false);
            self.control.checkpoint()
        });
        let receipt = self.copy_result(src, dst, trash, result, false)?;
        self.report.bytes += receipt.bytes;
        let verification = (|| {
            let input = if verify {
                Some(
                    receipt
                        .source
                        .read_snapshot()
                        .map_err(fail("verify the copy of", src))?,
                )
            } else {
                None
            };
            let mut output = receipt
                .destination
                .read_snapshot()
                .map_err(fail("verify the destination of", src))?;
            if !receipt
                .destination
                .matches_path(dst)
                .map_err(fail("verify the destination of", src))?
            {
                trash.copy_replaced.insert(dst.to_path_buf());
                return Err(fail("verify the destination of", src)(io::Error::other(
                    "the copied destination was replaced; the replacement was not removed",
                )));
            }
            if let Some(mut input) = input {
                self.progress.verifying = true;
                self.report_progress(true);
                let control = self.control;
                if !verify::same_open_files(&mut input, &mut output, &mut || control.checkpoint())
                    .map_err(fail("verify the copy of", src))?
                {
                    return Err(Failure::Verify(src.to_path_buf()));
                }
            }
            Ok(())
        })();
        self.progress.verifying = false;
        if let Err(error) = verification {
            self.discard_copy(&receipt.destination, dst, trash, false);
            return Err(error);
        }
        Ok(receipt)
    }

    fn copy_result(
        &mut self,
        src: &Path,
        dst: &Path,
        trash: &mut TrashState,
        result: CopyResult,
        link: bool,
    ) -> Result<CopyReceipt, Failure> {
        match result {
            Ok(receipt) => {
                trash.copy_created.insert(dst.to_path_buf());
                Ok(receipt)
            }
            Err(CopyError {
                error,
                destination,
                uncertain,
            }) => {
                if let Some(destination) = destination {
                    trash.copy_created.insert(dst.to_path_buf());
                    self.discard_copy(&destination, dst, trash, link);
                }
                if uncertain {
                    self.uncertain_copy(dst, trash, true);
                }
                Err(fail("copy", src)(error))
            }
        }
    }

    fn copy_owned_link(
        &mut self,
        src: &Path,
        dst: &Path,
        trash: &mut TrashState,
        result: CopyResult,
        noun: &'static str,
    ) -> Result<CopyReceipt, Failure> {
        let receipt = self.copy_result(src, dst, trash, result, true)?;
        let action = if noun == "junction" {
            "verify the copied junction"
        } else {
            "verify the copied symbolic link"
        };
        let verification = (|| {
            let destination = FileReference::open_snapshot(dst).map_err(fail(action, dst))?;
            if destination.identity() != receipt.destination.identity() {
                trash.copy_replaced.insert(dst.to_path_buf());
                return Err(fail(action, dst)(io::Error::other(format!(
                    "the copied {noun} was replaced; the replacement was not removed"
                ))));
            }
            if !receipt
                .source
                .same_link_as(&destination)
                .map_err(fail(action, dst))?
            {
                return Err(Failure::Verify(src.to_path_buf()));
            }
            if !self.control.checkpoint() {
                return Err(Failure::Cancelled);
            }
            Ok(())
        })();
        if let Err(error) = verification {
            self.discard_copy(&receipt.destination, dst, trash, true);
            return Err(error);
        }
        Ok(receipt)
    }

    fn move_item(
        &mut self,
        src: &Path,
        dst: &Path,
        size: u64,
        trash: &mut TrashState,
        expected: Option<FileIdentity>,
    ) -> Result<Outcome, Failure> {
        if src == dst {
            return Ok(Outcome::Done);
        }
        let source = plan::MoveSource::open(src).map_err(Failure::from)?;
        if expected.is_some_and(|expected| source.reference.identity() != expected) {
            return Err(fail("move the confirmed file", src)(io::Error::other(
                "the source path now identifies a different file; it was not moved",
            )));
        }
        let src_meta = &source.metadata;
        let real_dir = src_meta.is_dir() && !is_dir_link(src_meta);
        if expected.is_none() && real_dir {
            trash.continuation = Some(Step::MoveOwned {
                src: source.owned(),
                dst: dst.to_path_buf(),
                size,
            });
        }
        if real_dir
            && !same_entry(src, dst)
            && osfs::symlink_metadata(dst).is_ok_and(|m| m.is_dir())
        {
            // Folder onto an existing folder: merge the contents.
            let mut steps = Vec::new();
            source
                .for_each_child(self.control, |child| {
                    steps.push(Step::MoveOwned {
                        src: child.owned(),
                        dst: dst.join(child.path.file_name().expect("child has a name")),
                        size: child.metadata.len(),
                    });
                })
                .map_err(Failure::from)?;
            steps.push(Step::RemoveDirOwnedIfEmpty(source.owned()));
            self.results.push(dst.to_path_buf());
            self.run(steps, false);
            return Ok(Outcome::Done);
        }
        self.require_known_trash(dst, trash)?;
        let mut destination = dst.to_path_buf();
        let owned = (expected.is_some() || real_dir).then(|| source.owned());
        let move_file = |destination: &Path| match &owned {
            Some(owned) => self
                .platform
                .move_owned_no_replace(owned, destination)
                .map(|()| owned.identity),
            None => self.platform.move_no_replace(src, destination),
        };
        let result = move_file(&destination);
        let result = match result {
            Err(error)
                if error.raw_os_error() == Some(17)
                    && src_meta.file_type().is_symlink()
                    && self.platform.link_kind(src) != Some(LinkKind::Junction) =>
            {
                return Err(fail("move the link", src)(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "this link kind cannot yet be moved safely across volumes; the original link was not removed",
                )));
            }
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    || error.raw_os_error() == Some(17) =>
            {
                let Some(resolved) = self.resolve(src, dst, trash)? else {
                    return Ok(Outcome::Skipped);
                };
                destination = resolved;
                match &owned {
                    Some(owned) => self
                        .platform
                        .move_owned_no_replace(owned, &destination)
                        .map(|()| owned.identity),
                    None => self.platform.move_no_replace(src, &destination),
                }
            }
            result => result,
        };
        let dst = destination;
        let identity = match result {
            Ok(identity) => identity,
            // ERROR_NOT_SAME_DEVICE: different drives, so copy then delete.
            Err(e) if e.raw_os_error() == Some(17) => {
                if real_dir {
                    let steps = plan::walk_move_steps(&source, &dst, self.control)
                        .map_err(Failure::from)?;
                    self.run(steps, false);
                    return Ok(Outcome::Done);
                }
                let link = src_meta.file_type().is_symlink();
                let receipt = if link {
                    let result = self.platform.copy_junction_owned(src, &dst);
                    self.copy_owned_link(src, &dst, trash, result, "junction")?
                } else {
                    self.copy(src, &dst, trash, false)?
                };
                if expected.is_some_and(|expected| receipt.source.identity() != expected) {
                    self.discard_copy(&receipt.destination, &dst, trash, link);
                    return Err(fail("move the confirmed file", src)(io::Error::other(
                        "the source was replaced before copying; the replacement was not moved",
                    )));
                }
                let source = OwnedFile {
                    path: src.to_path_buf(),
                    identity: receipt.source.identity(),
                };
                let destination = OwnedFile {
                    path: dst.clone(),
                    identity: receipt.destination.identity(),
                };
                trash.copy_inverse = Some(self.undo.len());
                self.undo.push(if link {
                    Step::UnlinkOwned(destination.clone())
                } else {
                    Step::TrashOwned(vec![destination.clone()])
                });
                trash.continuation = Some(Step::FinishMove {
                    src: source.clone(),
                    dst: destination.clone(),
                    size,
                });
                self.results.push(dst);
                return self.finish_move(&source, &destination, size, trash);
            }
            Err(e) => return Err(fail("move", src)(e)),
        };
        self.undo.push(Step::MoveOwned {
            src: OwnedFile {
                path: dst.clone(),
                identity,
            },
            dst: src.to_path_buf(),
            size,
        });
        self.results.push(dst);
        Ok(Outcome::Done)
    }

    fn finish_move(
        &mut self,
        src: &OwnedFile,
        dst: &OwnedFile,
        size: u64,
        trash: &mut TrashState,
    ) -> Result<Outcome, Failure> {
        let source = FileReference::open_source(&src.path)
            .map_err(fail("remove the original of", &src.path))?;
        let destination = FileReference::open_snapshot(&dst.path)
            .map_err(fail("confirm the copied destination of", &src.path))?;
        if source.identity() != src.identity || destination.identity() != dst.identity {
            for file in [src, dst] {
                if !self.report.uncertain_copy.contains(&file.path) {
                    self.report.uncertain_copy.push(file.path.clone());
                }
            }
            return Err(fail("finish moving", &src.path)(io::Error::other(
                "the original or copied destination was replaced; neither replacement was removed",
            )));
        }
        self.progress.verifying = true;
        self.report_progress(true);
        let control = self.control;
        let matched = (|| {
            if source.metadata()?.file_type().is_symlink()
                || destination.metadata()?.file_type().is_symlink()
            {
                source.same_link_as(&destination)
            } else {
                let mut input = source.read_snapshot()?;
                let mut output = destination.read_snapshot()?;
                verify::same_open_files(&mut input, &mut output, &mut || control.checkpoint())
            }
        })();
        self.progress.verifying = false;
        if !matched.map_err(fail("verify the copy of", &src.path))? {
            return Err(Failure::Verify(src.path.clone()));
        }
        if !self.control.checkpoint() {
            return Err(Failure::Cancelled);
        }
        source
            .remove_at(&src.path)
            .map_err(fail("remove the original of", &src.path))?;
        if let Some(index) = trash.copy_inverse.take() {
            self.undo.remove(index);
        }
        self.report.superseded_copies.push(dst.clone());
        self.undo.push(Step::MoveOwned {
            src: dst.clone(),
            dst: src.path.clone(),
            size,
        });
        self.results.push(dst.path.clone());
        trash.continuation = None;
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
            Step::MoveOwned { src, dst, size } => Step::MoveOwned {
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
            Step::Copy { dst, .. }
            | Step::Move { dst, .. }
            | Step::MoveOwned { dst, .. }
            | Step::Link { dst, .. } => dst,
            _ => return false,
        };
        self.skipped_dirs
            .iter()
            .any(|d| dst != d && dst.starts_with(d))
    }

    fn report_progress(&mut self, force: bool) {
        if self.observer_failed {
            return;
        }
        let due = self
            .last_report
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(50));
        if force || due {
            self.last_report = Some(Instant::now());
            if let Err(payload) =
                catch_unwind(AssertUnwindSafe(|| self.observer.progress(&self.progress)))
            {
                let failure =
                    self.observer_panic("report progress", self.progress.current.clone(), payload);
                let error = self.step_error(failure);
                self.report.errors.push(error);
            }
        }
    }

    fn observer_panic(
        &mut self,
        action: &'static str,
        path: PathBuf,
        payload: Box<dyn Any + Send>,
    ) -> Failure {
        self.observer_failed = true;
        self.control.cancel();
        self.report.cancelled = true;
        Failure::Io {
            action,
            path,
            error: io::Error::other(format!(
                "The operation observer panicked: {}",
                panic_message(payload)
            )),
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
    let mut compacted = Vec::new();
    let mut group_paths = HashSet::new();
    for step in undo.drain(..) {
        match step {
            Step::TrashOwned(mut files) => {
                let append = matches!(compacted.last(), Some(Step::TrashOwned(_)))
                    && files.iter().all(|file| !group_paths.contains(&file.path));
                if append {
                    group_paths.extend(files.iter().map(|file| file.path.clone()));
                    if let Some(Step::TrashOwned(previous)) = compacted.last_mut() {
                        previous.append(&mut files);
                    }
                } else {
                    group_paths = files.iter().map(|file| file.path.clone()).collect();
                    compacted.push(Step::TrashOwned(files));
                }
            }
            Step::Trash(mut paths) => {
                let append = matches!(compacted.last(), Some(Step::Trash(_)))
                    && paths.iter().all(|path| !group_paths.contains(path));
                if append {
                    group_paths.extend(paths.iter().cloned());
                    if let Some(Step::Trash(previous)) = compacted.last_mut() {
                        previous.append(&mut paths);
                    }
                } else {
                    group_paths = paths.iter().cloned().collect();
                    compacted.push(Step::Trash(paths));
                }
            }
            other => {
                // Restores and folder cleanup are ordering barriers, not whole-folder recycle requests.
                group_paths.clear();
                compacted.push(other);
            }
        }
    }
    *undo = compacted;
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
        names::same_path,
        plan::{Kind, plan},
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

    #[derive(Default)]
    struct CrossDevice {
        copies: RefCell<u32>,
    }

    impl Platform for CrossDevice {
        fn move_no_replace(&self, _: &Path, _: &Path) -> io::Result<FileIdentity> {
            Err(io::Error::from_raw_os_error(17))
        }

        fn move_owned_no_replace(&self, _: &OwnedFile, _: &Path) -> io::Result<()> {
            Err(io::Error::from_raw_os_error(17))
        }

        fn copy_file_owned(
            &self,
            src: &Path,
            dst: &Path,
            progress: &mut dyn FnMut(u64) -> bool,
        ) -> crate::platform::CopyResult {
            *self.copies.borrow_mut() += 1;
            crate::platform::copy_file_chunked_owned(src, dst, progress)
        }

        fn copy_junction_owned(&self, src: &Path, dst: &Path) -> crate::platform::CopyResult {
            *self.copies.borrow_mut() += 1;
            lucis_rover_platform::fs::links::copy_junction(src, dst)
        }
    }

    impl Platform for BinPlatform {
        fn move_no_replace(&self, src: &Path, dst: &Path) -> io::Result<FileIdentity> {
            let reference = FileReference::open(src)?;
            match osfs::symlink_metadata(dst) {
                Ok(_) if !same_entry(src, dst) => return Err(io::ErrorKind::AlreadyExists.into()),
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            #[cfg(windows)]
            reference.move_at_no_replace(src, dst)?;
            #[cfg(not(windows))]
            osfs::rename(src, dst)?;
            Ok(reference.identity())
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
        fn trash_owned(&self, files: &[OwnedFile], cancel: &CancelToken) -> TrashResult {
            let mut receipts = Vec::new();
            for file in files {
                let result = (|| {
                    if cancel.is_cancelled() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    let reference = FileReference::open(&file.path)?;
                    if reference.identity() != file.identity {
                        return Err(io::Error::other("the copied file was replaced"));
                    }
                    *self.n.borrow_mut() += 1;
                    let handle = self.bin.join(self.n.borrow().to_string());
                    reference.move_at_no_replace(&file.path, &handle)?;
                    Ok(Ticket {
                        original: file.path.clone(),
                        handle,
                    })
                })();
                match result {
                    Ok(ticket) => receipts.push(TrashReceipt {
                        requested: file.path.clone(),
                        ticket,
                        complete: true,
                    }),
                    Err(error) => {
                        let mut error = TrashError::new(file.path.clone(), error);
                        error.receipts = receipts;
                        return Err(error);
                    }
                }
            }
            Ok(receipts)
        }
        fn restore(&self, ticket: &Ticket, dst: &Path) -> io::Result<RestoreReceipt> {
            let reference = FileReference::open(&ticket.handle)?;
            reference.move_at_no_replace(&ticket.handle, dst)?;
            Ok(RestoreReceipt {
                destination: Some(reference.identity()),
                cleanup_error: None,
            })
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

        fn fail_first(
            &self,
            paths: &[PathBuf],
            cancel: &CancelToken,
            mut receipts: Vec<TrashReceipt>,
        ) -> TrashResult {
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

    impl Platform for FaultBin<'_> {
        fn move_no_replace(&self, src: &Path, dst: &Path) -> io::Result<FileIdentity> {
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
            self.fail_first(paths, cancel, self.bin.trash(&paths[..1], cancel)?)
        }

        fn trash_owned(&self, files: &[OwnedFile], cancel: &CancelToken) -> TrashResult {
            let paths: Vec<_> = files.iter().map(|file| file.path.clone()).collect();
            self.calls.borrow_mut().push(paths.clone());
            if self.calls.borrow().len() > 1 {
                return self.bin.trash_owned(files, cancel);
            }
            self.fail_first(&paths, cancel, self.bin.trash_owned(&files[..1], cancel)?)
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

    #[cfg(windows)]
    #[test]
    fn case_only_move_renames_the_same_entry_without_a_conflict() {
        let (temp, platform) = setup("case-only-move");
        let source = temp.path().join("src/a.txt");
        let destination = temp.path().join("src/A.txt");
        // A conflict question would skip, leaving the old spelling in place.
        let mut answers = Answers {
            conflict: Resolution::Skip,
            ..Answers::default()
        };
        let report = run(
            vec![Step::Move {
                src: source,
                dst: destination.clone(),
                size: 0,
            }],
            &platform,
            &mut answers,
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let names: Vec<_> = fs::read_dir(temp.path().join("src"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(names.iter().any(|name| name == "A.txt"), "{names:?}");
        assert!(!names.iter().any(|name| name == "a.txt"), "{names:?}");
        assert_eq!(fs::read(&destination).unwrap(), b"new a");
        assert!(
            fs::read_dir(temp.path().join("bin"))
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "enables NTFS per-directory case sensitivity; requires LUCIS_ROVER_ALLOW_CASE_SENSITIVE_TESTS=1"]
    fn case_sensitive_folder_treats_a_differently_cased_sibling_as_a_conflict() {
        let (temp, platform) = setup("case-sensitive-move");
        let folder = temp.path().join("cs");
        crate::testutil::case_sensitive_dir(&folder);
        fs::write(folder.join("a.txt"), "new a").unwrap();
        let upper = folder.join("A.txt");
        fs::write(&upper, "upper").unwrap();
        let mut answers = Answers {
            conflict: Resolution::Skip,
            ..Answers::default()
        };
        let report = run(
            vec![Step::Move {
                src: folder.join("a.txt"),
                dst: upper.clone(),
                size: 0,
            }],
            &platform,
            &mut answers,
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(fs::read(folder.join("a.txt")).unwrap(), b"new a");
        assert_eq!(fs::read(&upper).unwrap(), b"upper");
        assert!(
            fs::read_dir(temp.path().join("bin"))
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[derive(PartialEq)]
    enum PanicWhen {
        AfterFirst,
        Verifying,
        Error,
        Conflict,
    }

    #[test]
    fn cancelling_while_answering_cannot_permanently_replace_the_existing_target() {
        struct CancelAnswer<'a>(&'a Control);
        impl Observer for CancelAnswer<'_> {
            fn progress(&mut self, _: &Progress) {}

            fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
                self.0.cancel();
                (Resolution::Overwrite, true)
            }

            fn error(&mut self, _: &StepError) -> ErrorChoice {
                ErrorChoice::Cancel
            }
        }

        let (temp, _) = setup("cancel-conflict-before-replace");
        let destination = temp.path().join("dst/a.txt");
        fs::write(&destination, b"old target").unwrap();
        let steps = vec![Step::Copy {
            src: temp.path().join("src/a.txt"),
            dst: destination.clone(),
            size: 5,
        }];
        let control = Control::default();
        let report = execute(
            steps.clone(),
            &crate::platform::StdPlatform,
            Options::default(),
            &control,
            &mut CancelAnswer(&control),
        );
        assert_eq!(
            fs::read(&destination).ok().as_deref(),
            Some(b"old target".as_slice()),
            "cancellation removed the old target on a drive without a Recycle Bin"
        );
        assert!(report.cancelled && !report.irreversible);
        assert_eq!(report.done, 0);
        assert_eq!(report.remaining, steps);
        assert!(report.undo.is_empty());
    }

    struct PanickingObserver(PanicWhen);

    impl Observer for PanickingObserver {
        fn progress(&mut self, progress: &Progress) {
            if (self.0 == PanicWhen::AfterFirst && progress.steps_done == 1)
                || (self.0 == PanicWhen::Verifying && progress.verifying)
            {
                panic!("progress delivery failed");
            }
        }

        fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
            if self.0 == PanicWhen::Conflict {
                panic!("conflict delivery failed");
            }
            (Resolution::Overwrite, false)
        }

        fn error(&mut self, _: &StepError) -> ErrorChoice {
            if self.0 == PanicWhen::Error {
                panic!("error delivery failed");
            }
            ErrorChoice::Skip
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_json_history_retains_guarded_undo_redo_and_display_aliases() {
        use crate::journal::Journal;
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};

        let (temp, platform) = setup("native-json-handoff");
        let name = OsString::from_wide(&[b'p'.into(), 0xd800, b'.'.into(), b' '.into()]);
        let source = temp.path().join("src").join(&name);
        let destination = temp.path().join("dst").join(&name);
        let alias = destination.with_file_name(name.to_string_lossy().as_ref());
        osfs::write(&source, b"native bytes").unwrap();
        osfs::write(&alias, b"foreign alias").unwrap();
        let report = run(
            vec![Step::Copy {
                src: source.clone(),
                dst: destination.clone(),
                size: 12,
            }],
            &platform,
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let mut journal = Journal::default();
        let id = journal.record("native copy".into(), &report).unwrap();
        let history = temp.path().join("journal.json");
        let restart = |journal: &Journal| {
            let json = serde_json::to_string(journal).expect("native journal must serialize");
            fs::write(&history, json).unwrap();
            serde_json::from_slice::<Journal>(&fs::read(&history).unwrap()).unwrap()
        };
        let mut journal = restart(&journal);
        let undone = run(
            journal.next_undo().unwrap().undo.clone(),
            &platform,
            &mut Answers::default(),
        );
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        journal.finish_undo(id, &undone);
        assert!(!osfs::exists(&destination));
        assert_eq!(osfs::read(&alias).unwrap(), b"foreign alias");
        let mut journal = restart(&journal);
        let redone = run(
            journal.next_redo().unwrap().redo.clone(),
            &platform,
            &mut Answers::default(),
        );
        assert!(redone.errors.is_empty(), "{:?}", redone.errors);
        assert!(journal.finish_redo(id, &redone));
        assert_eq!(osfs::read(&source).unwrap(), b"native bytes");
        assert_eq!(osfs::read(&destination).unwrap(), b"native bytes");
        assert_eq!(osfs::read(&alias).unwrap(), b"foreign alias");
        assert_eq!(restart(&journal).next_undo().unwrap().id, id);
    }

    #[cfg(windows)]
    #[test]
    fn planned_directory_merge_never_removes_a_replacement_source_folder() {
        let (temp, platform) = setup("planned-merge-root-replacement");
        let source = temp.path().join("src/sub");
        let destination = temp.path().join("dst");
        let retained = temp.path().join("retained");
        osfs::create_dir(&destination.join("sub")).unwrap();
        let planned = plan(
            Kind::Move,
            std::slice::from_ref(&source),
            &destination,
            &platform,
            &Control::default(),
        );
        assert!(planned.problems.is_empty());
        osfs::rename(&source, &retained).unwrap();
        osfs::create_dir(&source).unwrap();
        let foreign = FileReference::open(&source).unwrap();
        let report = run(planned.steps, &platform, &mut Answers::default());
        assert!(
            osfs::exists(&source),
            "merge cleanup removed a foreign source folder"
        );
        assert_eq!(
            FileReference::open(&source).unwrap().identity(),
            foreign.identity()
        );
        assert_eq!(osfs::read(&retained.join("b.txt")).unwrap(), b"b");
        assert!(!osfs::exists(&destination.join("sub/b.txt")));
        assert!(!report.errors.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn guarded_merge_children_keep_their_source_identity_across_a_progress_callback() {
        struct ReplaceParent {
            source: PathBuf,
            retained: PathBuf,
            child: PathBuf,
            replaced: bool,
        }
        impl Observer for ReplaceParent {
            fn progress(&mut self, progress: &Progress) {
                if !self.replaced && same_path(&progress.current, &self.child) {
                    osfs::rename(&self.source, &self.retained).unwrap();
                    osfs::create_dir(&self.source).unwrap();
                    osfs::write(&self.child, b"foreign child").unwrap();
                    self.replaced = true;
                }
            }
            fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
                (Resolution::KeepBoth, false)
            }
            fn error(&mut self, _: &StepError) -> ErrorChoice {
                ErrorChoice::Skip
            }
        }
        let (temp, platform) = setup("guarded-merge-child-replacement");
        let source = temp.path().join("src/sub");
        let destination = temp.path().join("dst");
        let retained = temp.path().join("retained");
        let original = FileReference::open(&source).unwrap();
        let mut observer = ReplaceParent {
            source: source.clone(),
            retained: retained.clone(),
            child: source.join("b.txt"),
            replaced: false,
        };
        let report = execute(
            vec![Step::MoveOwned {
                src: OwnedFile {
                    path: source.clone(),
                    identity: original.identity(),
                },
                dst: destination.clone(),
                size: 0,
            }],
            &platform,
            Options {
                policy: Policy::Ask,
                verify: true,
            },
            &Control::default(),
            &mut observer,
        );
        assert!(observer.replaced);
        assert_eq!(osfs::read(&source.join("b.txt")).unwrap(), b"foreign child");
        assert_eq!(osfs::read(&retained.join("b.txt")).unwrap(), b"b");
        assert!(!osfs::exists(&destination.join("b.txt")));
        assert!(!report.errors.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn cross_volume_directory_fallback_keeps_the_original_source_after_root_changes() {
        struct ChangeRoot {
            source: PathBuf,
            retained: PathBuf,
            replace: bool,
            calls: RefCell<u32>,
        }
        impl Platform for ChangeRoot {
            fn move_no_replace(&self, src: &Path, _: &Path) -> io::Result<FileIdentity> {
                if same_path(src, &self.source) {
                    let mut calls = self.calls.borrow_mut();
                    *calls += 1;
                    if *calls == 2 {
                        osfs::rename(&self.source, &self.retained)?;
                        if self.replace {
                            osfs::create_dir(&self.source)?;
                            osfs::write(&self.source.join("b.txt"), b"foreign fallback child")?;
                        }
                    }
                }
                Err(io::Error::from_raw_os_error(17))
            }

            fn move_owned_no_replace(&self, src: &OwnedFile, dst: &Path) -> io::Result<()> {
                self.move_no_replace(&src.path, dst).map(|_| ())
            }
        }
        struct RetryOnce(usize);
        impl Observer for RetryOnce {
            fn progress(&mut self, _: &Progress) {}
            fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
                (Resolution::KeepBoth, false)
            }
            fn error(&mut self, _: &StepError) -> ErrorChoice {
                self.0 += 1;
                if self.0 == 1 {
                    ErrorChoice::Retry
                } else {
                    ErrorChoice::Skip
                }
            }
        }
        for replace in [false, true] {
            let (temp, _) = setup(&format!("cross-directory-root-change-{replace}"));
            let source = temp.path().join("src/sub");
            let destination = temp.path().join("dst/moved");
            let original = FileReference::open(&source).unwrap();
            let platform = ChangeRoot {
                source: source.clone(),
                retained: temp.path().join("retained"),
                replace,
                calls: RefCell::new(0),
            };
            let mut observer = RetryOnce(0);
            let report = execute(
                vec![Step::Move {
                    src: source.clone(),
                    dst: destination.clone(),
                    size: 0,
                }],
                &platform,
                Options::default(),
                &Control::default(),
                &mut observer,
            );
            assert!(
                !report.errors.is_empty(),
                "a changed fallback source became empty success"
            );
            assert_eq!(observer.0, 2);
            assert_eq!(report.done, 0);
            assert!(!osfs::exists(&destination));
            assert_eq!(osfs::read(&platform.retained.join("b.txt")).unwrap(), b"b");
            if replace {
                assert_eq!(
                    osfs::read(&source.join("b.txt")).unwrap(),
                    b"foreign fallback child"
                );
            }
            assert!(
                matches!(report.remaining.as_slice(), [Step::MoveOwned { src, .. }] if src.identity == original.identity())
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn partial_directory_merge_history_keeps_guarded_children_and_cleanup_after_restart() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};

        let (temp, platform) = setup("guarded-directory-partial-history");
        let name = OsString::from_wide(&[b's'.into(), 0xd800, b'.'.into(), b' '.into()]);
        let file_name = OsString::from_wide(&[b'f'.into(), 0xd801, b'.'.into(), b' '.into()]);
        let source = temp.path().join("src").join(&name);
        let destination = temp.path().join("dst").join(&name);
        osfs::rename(&temp.path().join("src/sub"), &source).unwrap();
        osfs::rename(&source.join("b.txt"), &source.join(&file_name)).unwrap();
        let moved = run(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 0,
            }],
            &platform,
            &mut Answers::default(),
        );
        assert!(moved.errors.is_empty(), "{:?}", moved.errors);
        let original = FileReference::open(&destination).unwrap().identity();
        let mut journal = Journal::default();
        let id = journal
            .record("Moved native folder".into(), &moved)
            .unwrap();
        osfs::create_dir(&source).unwrap();
        osfs::write(
            &source.join("foreign.txt"),
            b"keep original destination child",
        )
        .unwrap();
        let held = osfs::open_snapshot(&destination.join(&file_name)).unwrap();
        let partial = run(
            journal.next_undo().unwrap().undo.clone(),
            &platform,
            &mut Answers::default(),
        );
        assert_eq!(partial.errors.len(), 1, "{:?}", partial.errors);
        assert!(
            matches!(
                partial.remaining.as_slice(),
                [Step::MoveOwned { .. }, Step::RemoveDirOwnedIfEmpty(dir)]
                    if dir.path == destination && dir.identity == original
            ),
            "{:?}",
            partial.remaining
        );
        journal.finish_undo(id, &partial);
        let mut journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        assert!(
            journal.next_undo().is_some(),
            "guarded partial merge was blocked as path-only history"
        );
        drop(held);
        let resumed = run(
            journal.next_undo().unwrap().undo.clone(),
            &platform,
            &mut Answers::default(),
        );
        assert!(resumed.errors.is_empty(), "{:?}", resumed.errors);
        assert!(resumed.remaining.is_empty());
        journal.finish_undo(id, &resumed);
        assert!(!osfs::exists(&destination));
        assert_eq!(osfs::read(&source.join(&file_name)).unwrap(), b"b");
        assert_eq!(
            osfs::read(&source.join("foreign.txt")).unwrap(),
            b"keep original destination child"
        );
        let mut journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        let redo = run(
            journal.next_redo().unwrap().redo.clone(),
            &platform,
            &mut Answers::default(),
        );
        assert!(redo.errors.is_empty(), "{:?}", redo.errors);
        journal.finish_redo(id, &redo);
        assert_eq!(osfs::read(&destination.join(&file_name)).unwrap(), b"b");
        assert!(!osfs::exists(&source.join(&file_name)));
        assert_eq!(
            osfs::read(&source.join("foreign.txt")).unwrap(),
            b"keep original destination child"
        );
        assert!(journal.next_undo().is_some());
        assert_eq!(osfs::read_dir(&platform.bin).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn same_volume_merge_planning_moves_junctions_without_traversing_their_targets() {
        let (temp, platform) = setup("planned-junction-merge");
        let target = temp.path().join("src/sub");
        let source = temp.path().join("src/junction");
        let destination = temp.path().join("dst");
        lucis_rover_platform::fs::links::create_junction(&target, &source).unwrap();
        osfs::create_dir(&destination.join("junction")).unwrap();
        let planned = plan(
            Kind::Move,
            std::slice::from_ref(&source),
            &destination,
            &platform,
            &Control::default(),
        );
        assert!(planned.problems.is_empty());
        let report = run(planned.steps, &platform, &mut Answers::default());
        assert_eq!(
            osfs::read(&target.join("b.txt")).unwrap(),
            b"b",
            "planning traversed the junction target"
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(
            report
                .results
                .iter()
                .any(|path| platform.link_kind(path) == Some(LinkKind::Junction))
        );
        assert!(!osfs::exists(&destination.join("junction/b.txt")));
    }

    #[cfg(windows)]
    #[test]
    fn created_directory_undo_never_removes_an_empty_foreign_replacement() {
        for redo in [false, true] {
            let (t, platform) = setup(if redo {
                "created-dir-redo-guard"
            } else {
                "created-dir-undo-guard"
            });
            let path = t.path().join("created");
            let displaced = t.path().join("displaced");
            let mut report = run(
                vec![Step::MkDir(path.clone())],
                &platform,
                &mut Answers::default(),
            );
            assert!(report.errors.is_empty());
            if redo {
                let undone = run(report.undo, &platform, &mut Answers::default());
                assert!(undone.errors.is_empty() && !path.exists());
                report = run(undone.undo, &platform, &mut Answers::default());
                assert!(report.errors.is_empty() && path.exists());
            }
            osfs::rename(&path, &displaced).unwrap();
            osfs::create_dir(&path).unwrap();
            let foreign = FileReference::open(&path).unwrap();
            let undo: Vec<Step> =
                serde_json::from_str(&serde_json::to_string(&report.undo).unwrap()).unwrap();
            let report = run(undo, &platform, &mut Answers::default());
            assert!(
                osfs::symlink_metadata(&path).is_ok(),
                "Undo removed a foreign empty directory (redo={redo})"
            );
            assert!(foreign.matches_path(&path).unwrap());
            assert!(!foreign.is_removed().unwrap());
            assert!(displaced.is_dir());
            assert_eq!(report.errors.len(), 1);
            assert!(!report.remaining.is_empty());
        }
    }

    #[test]
    fn uncertain_directory_creation_stops_before_retry_or_dependent_writes() {
        struct UncertainCreation(RefCell<usize>);
        impl Platform for UncertainCreation {
            fn create_directory_owned(
                &self,
                path: &Path,
            ) -> Result<FileIdentity, crate::platform::CreationError> {
                *self.0.borrow_mut() += 1;
                osfs::create_dir(path).unwrap();
                osfs::write(&path.join("retained"), b"unconfirmed").unwrap();
                Err(crate::platform::CreationError {
                    error: io::Error::other("identity and cleanup failed"),
                    uncertain: true,
                })
            }
        }
        let (t, _) = setup("uncertain-directory-creation");
        let path = t.path().join("created");
        let platform = UncertainCreation(RefCell::new(0));
        let mut observer = Answers {
            error: ErrorChoice::Retry,
            ..Answers::default()
        };
        let steps = vec![
            Step::MkDir(path.clone()),
            Step::Copy {
                src: t.path().join("src").join("a.txt"),
                dst: path.join("not-written"),
                size: 5,
            },
        ];
        let report = run(steps.clone(), &platform, &mut observer);
        assert_eq!(*platform.0.borrow(), 1);
        assert_eq!(observer.errors_seen, 1);
        assert!(report.cancelled && report.irreversible && !report.undoable);
        assert_eq!(report.remaining, steps);
        assert_eq!(report.uncertain_paths, vec![path.clone()]);
        assert_eq!(osfs::read(&path.join("retained")).unwrap(), b"unconfirmed");
        assert!(!path.join("not-written").exists());
    }

    #[cfg(windows)]
    #[test]
    fn observer_panic_retains_completed_copy_and_unattempted_work() {
        let (t, platform) = setup("observer-copy-panic");
        let first = Step::Copy {
            src: t.path().join("src/a.txt"),
            dst: t.path().join("dst/a.txt"),
            size: 5,
        };
        let second = Step::Copy {
            src: t.path().join("src/sub/b.txt"),
            dst: t.path().join("dst/b.txt"),
            size: 1,
        };
        let control = Control::default();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute(
                vec![first, second.clone()],
                &platform,
                Options::default(),
                &control,
                &mut PanickingObserver(PanicWhen::AfterFirst),
            )
        }));
        assert!(outcome.is_ok(), "the completed mutation report was dropped");
        let report = outcome.unwrap();
        assert!(control.is_cancelled());
        assert!(report.cancelled && report.undoable && !report.irreversible);
        assert_eq!(report.done, 1);
        assert_eq!(report.remaining, vec![second]);
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.detail.contains("progress delivery failed"))
        );
        assert_eq!(fs::read(t.path().join("dst/a.txt")).unwrap(), b"new a");
        assert!(!t.path().join("dst/b.txt").exists());
        let undone = run(report.undo, &platform, &mut Answers::default());
        assert!(undone.errors.is_empty());
        assert!(!t.path().join("dst/a.txt").exists());
        assert_eq!(fs::read(t.path().join("src/a.txt")).unwrap(), b"new a");
    }

    #[cfg(windows)]
    #[test]
    fn conflict_observer_panic_preserves_the_existing_destination() {
        let (t, platform) = setup("observer-conflict-panic");
        let first = t.path().join("dst").join("a.txt");
        let second = t.path().join("dst").join("b.txt");
        fs::write(&second, b"existing target").unwrap();
        let next = Step::Copy {
            src: t.path().join("src").join("sub").join("b.txt"),
            dst: second.clone(),
            size: 1,
        };
        let report = execute(
            vec![
                Step::Copy {
                    src: t.path().join("src").join("a.txt"),
                    dst: first.clone(),
                    size: 5,
                },
                next.clone(),
            ],
            &platform,
            Options::default(),
            &Control::default(),
            &mut PanickingObserver(PanicWhen::Conflict),
        );
        assert!(report.cancelled && report.undoable && !report.irreversible);
        assert!(report.uncertain_paths.is_empty());
        assert_eq!(report.remaining, vec![next]);
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.detail.contains("conflict delivery failed"))
        );
        assert_eq!(fs::read(&first).unwrap(), b"new a");
        assert_eq!(fs::read(&second).unwrap(), b"existing target");
        let undone = run(report.undo, &platform, &mut Answers::default());
        assert!(undone.errors.is_empty());
        assert!(!first.exists());
        assert_eq!(fs::read(second).unwrap(), b"existing target");
    }

    #[cfg(windows)]
    #[test]
    fn verification_observer_panic_cleans_only_owned_output() {
        let (t, platform) = setup("observer-verify-panic");
        let step = Step::Copy {
            src: t.path().join("src/a.txt"),
            dst: t.path().join("dst/a.txt"),
            size: 5,
        };
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute(
                vec![step.clone()],
                &platform,
                Options {
                    verify: true,
                    ..Options::default()
                },
                &Control::default(),
                &mut PanickingObserver(PanicWhen::Verifying),
            )
        }));
        assert!(outcome.is_ok(), "verification lost its copy ownership");
        let report = outcome.unwrap();
        assert!(report.cancelled && !report.irreversible);
        assert!(report.undo.is_empty());
        assert_eq!(report.remaining, vec![step]);
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.detail.contains("progress delivery failed"))
        );
        assert!(!t.path().join("dst/a.txt").exists());
        assert_eq!(fs::read(t.path().join("src/a.txt")).unwrap(), b"new a");
    }

    #[test]
    fn error_observer_panic_retains_partial_recycle_receipts() {
        let (t, bin) = setup("observer-recycle-panic");
        let first = t.path().join("src/a.txt");
        let second = t.path().join("src/sub/b.txt");
        let platform = FaultBin::new(&bin, Fault::Fail);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute(
                vec![Step::Trash(vec![first.clone(), second.clone()])],
                &platform,
                Options::default(),
                &Control::default(),
                &mut PanickingObserver(PanicWhen::Error),
            )
        }));
        assert!(outcome.is_ok(), "confirmed partial receipts were dropped");
        let report = outcome.unwrap();
        assert!(report.cancelled && report.undoable && !report.irreversible);
        assert_eq!(report.remaining, vec![Step::Trash(vec![second.clone()])]);
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.detail.contains("error delivery failed"))
        );
        assert!(!first.exists());
        assert_eq!(fs::read(&second).unwrap(), b"b");
        let restored = run(report.undo, &bin, &mut Answers::default());
        assert!(restored.errors.is_empty());
        assert_eq!(fs::read(first).unwrap(), b"new a");
        assert_eq!(fs::read(second).unwrap(), b"b");
    }

    struct FailedDiagnostics<'a> {
        bin: &'a BinPlatform,
        panics: bool,
    }

    impl Platform for FailedDiagnostics<'_> {
        fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
            let mut error = TrashError::new(
                paths.last().unwrap().clone(),
                io::ErrorKind::PermissionDenied.into(),
            );
            error.receipts = self.bin.trash(&paths[..1], cancel)?;
            Err(error)
        }

        fn restore(&self, ticket: &Ticket, destination: &Path) -> io::Result<RestoreReceipt> {
            let mut receipt = self.bin.restore(ticket, destination)?;
            receipt.cleanup_error = Some(io::ErrorKind::PermissionDenied.into());
            Ok(receipt)
        }

        fn lock_holders(&self, _: &Path) -> Result<Vec<String>, String> {
            if self.panics {
                panic!("lock-holder diagnostics failed");
            }
            Err("native lock-holder diagnostics failed".into())
        }
    }

    #[test]
    fn diagnostic_panic_preserves_partial_recycle_receipts_and_the_original_error() {
        let (temp, bin) = setup("diagnostic-recycle-panic");
        let first = temp.path().join("src").join("a.txt");
        let second = temp.path().join("src").join("sub").join("b.txt");
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            run(
                vec![Step::Trash(vec![first.clone(), second.clone()])],
                &FailedDiagnostics {
                    bin: &bin,
                    panics: true,
                },
                &mut Answers::default(),
            )
        }));
        assert!(outcome.is_ok(), "diagnostics discarded confirmed receipts");
        let report = outcome.unwrap();
        assert!(report.undoable && !report.irreversible);
        assert_eq!(report.remaining, vec![Step::Trash(vec![second.clone()])]);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.errors[0].kind, FsErrorKind::PermissionDenied);
        assert!(
            report.errors[0]
                .message()
                .contains("lock-holder diagnostics failed")
        );
        assert!(!first.exists());
        assert_eq!(fs::read(&second).unwrap(), b"b");
        let restored = run(report.undo, &bin, &mut Answers::default());
        assert!(restored.errors.is_empty());
        assert_eq!(fs::read(first).unwrap(), b"new a");
        assert_eq!(fs::read(second).unwrap(), b"b");
    }

    #[test]
    fn diagnostic_panic_does_not_make_confirmed_restore_cleanup_uncertain() {
        let (temp, bin) = setup("diagnostic-restore-panic");
        let original = temp.path().join("src").join("a.txt");
        let recycled = run(
            vec![Step::Trash(vec![original.clone()])],
            &bin,
            &mut Answers::default(),
        );
        let report = run(
            recycled.undo,
            &FailedDiagnostics {
                bin: &bin,
                panics: true,
            },
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.done, 1);
        assert!(report.undoable && !report.irreversible && !report.cancelled);
        assert!(report.uncertain_paths.is_empty());
        assert_eq!(report.warnings.len(), 1);
        assert!(
            report.warnings[0]
                .message()
                .contains("lock-holder diagnostics failed")
        );
        assert_eq!(fs::read(&original).unwrap(), b"new a");
        let redone = run(report.undo, &bin, &mut Answers::default());
        assert!(redone.errors.is_empty());
        assert!(!original.exists());
    }

    #[test]
    fn diagnostic_error_preserves_partial_receipts_and_confirmed_restore_cleanup() {
        let (temp, bin) = setup("diagnostic-native-errors");
        let first = temp.path().join("src").join("a.txt");
        let second = temp.path().join("src").join("sub").join("b.txt");
        let platform = FailedDiagnostics {
            bin: &bin,
            panics: false,
        };
        let report = run(
            vec![Step::Trash(vec![first.clone(), second.clone()])],
            &platform,
            &mut Answers::default(),
        );
        assert!(report.undoable && !report.irreversible);
        assert_eq!(report.remaining, vec![Step::Trash(vec![second.clone()])]);
        assert_eq!(report.errors[0].kind, FsErrorKind::PermissionDenied);
        assert!(
            report.errors[0]
                .message()
                .contains("native lock-holder diagnostics failed")
        );
        assert!(report.errors[0].holders.is_empty());
        assert!(!first.exists());
        assert_eq!(fs::read(&second).unwrap(), b"b");
        let restored = run(report.undo, &platform, &mut Answers::default());
        assert_eq!(restored.done, 1);
        assert!(restored.errors.is_empty() && restored.undoable && !restored.irreversible);
        assert!(restored.uncertain_paths.is_empty());
        assert!(
            restored.warnings[0]
                .message()
                .contains("native lock-holder diagnostics failed")
        );
        assert_eq!(fs::read(first).unwrap(), b"new a");
        assert_eq!(fs::read(second).unwrap(), b"b");
    }

    #[cfg(windows)]
    #[test]
    fn platform_panic_retains_prior_inverse_and_blocks_unknown_replay() {
        struct PanickingBin<'a>(&'a BinPlatform);
        impl Platform for PanickingBin<'_> {
            fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
                self.0.trash(&paths[..1], cancel).unwrap();
                panic!("native outcome delivery failed");
            }
        }
        let (t, bin) = setup("platform-recycle-panic");
        let first = t.path().join("src/a.txt");
        let second = t.path().join("src/sub/b.txt");
        let next = Step::MkDir(t.path().join("not-started"));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute(
                vec![
                    Step::Copy {
                        src: first.clone(),
                        dst: t.path().join("dst/a.txt"),
                        size: 5,
                    },
                    Step::Trash(vec![first.clone(), second.clone()]),
                    next.clone(),
                ],
                &PanickingBin(&bin),
                Options::default(),
                &Control::default(),
                &mut Answers::default(),
            )
        }));
        assert!(outcome.is_ok(), "the prior confirmed inverse was dropped");
        let report = outcome.unwrap();
        assert!(report.cancelled && report.irreversible && !report.undoable);
        assert_eq!(report.done, 1);
        assert!(matches!(&report.undo[..], [Step::TrashOwned(_)]));
        assert_eq!(report.uncertain_paths, vec![first.clone(), second.clone()]);
        assert_eq!(
            report.remaining,
            vec![Step::Trash(vec![first.clone(), second.clone()]), next]
        );
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.detail.contains("native outcome delivery failed"))
        );
        let mut journal = crate::journal::Journal::default();
        journal.record("copy and recycle".into(), &report);
        assert!(journal.next_undo().is_none());
        assert_eq!(fs::read(t.path().join("dst/a.txt")).unwrap(), b"new a");
        assert!(!first.exists());
        assert_eq!(fs::read(t.path().join("bin/1")).unwrap(), b"new a");
        assert_eq!(fs::read(second).unwrap(), b"b");
        assert!(!t.path().join("not-started").exists());
    }

    #[cfg(windows)]
    #[test]
    fn copy_verification_never_removes_a_foreign_destination_replacement() {
        struct ReplaceDuringVerify {
            destination: PathBuf,
            moved_copy: PathBuf,
            moved: bool,
        }
        impl Observer for ReplaceDuringVerify {
            fn progress(&mut self, progress: &Progress) {
                if !progress.verifying {
                    return;
                }
                match osfs::rename(&self.destination, &self.moved_copy) {
                    Ok(()) => {
                        self.moved = true;
                        osfs::write(&self.destination, b"foreign replacement").unwrap();
                    }
                    Err(error) => assert_eq!(error.raw_os_error(), Some(32)),
                }
            }
            fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
                (Resolution::Overwrite, false)
            }
            fn error(&mut self, _: &StepError) -> ErrorChoice {
                ErrorChoice::Skip
            }
        }
        let (temp, bin) = setup("exec-copy-verify-replacement");
        let source = temp.path().join("src/a.txt");
        let destination = temp.path().join("dst/a.txt");
        let mut observer = ReplaceDuringVerify {
            destination: destination.clone(),
            moved_copy: temp.path().join("moved-copy"),
            moved: false,
        };
        let report = execute(
            vec![Step::Copy {
                src: source.clone(),
                dst: destination.clone(),
                size: 5,
            }],
            &bin,
            Options {
                policy: Policy::Ask,
                verify: true,
            },
            &Control::default(),
            &mut observer,
        );
        assert_eq!(osfs::read(&source).unwrap(), b"new a");
        if observer.moved {
            assert_eq!(osfs::read(&destination).unwrap(), b"foreign replacement");
            assert_eq!(osfs::read(&observer.moved_copy).unwrap(), b"new a");
            assert!(
                !report
                    .undo
                    .iter()
                    .any(|step| matches!(step, Step::Trash(paths) if paths.contains(&destination)))
            );
        } else {
            assert_eq!(osfs::read(&destination).unwrap(), b"new a");
            assert_eq!(report.done, 1);
            assert!(report.errors.is_empty(), "{:?}", report.errors);
        }
    }

    #[cfg(windows)]
    #[test]
    fn copy_receipt_handoff_never_adopts_or_retries_over_a_foreign_replacement() {
        struct ReplacingCopy {
            moved_copy: PathBuf,
            calls: RefCell<u32>,
        }
        impl Platform for ReplacingCopy {
            fn copy_file(
                &self,
                src: &Path,
                dst: &Path,
                progress: &mut dyn FnMut(u64) -> bool,
            ) -> io::Result<u64> {
                lucis_rover_platform::fs::copy::copied_bytes(
                    self.copy_file_owned(src, dst, progress),
                )
            }
            fn copy_file_owned(
                &self,
                src: &Path,
                dst: &Path,
                progress: &mut dyn FnMut(u64) -> bool,
            ) -> crate::platform::CopyResult {
                *self.calls.borrow_mut() += 1;
                let receipt = crate::platform::copy_file_chunked_owned(src, dst, progress)?;
                osfs::rename(dst, &self.moved_copy).unwrap();
                osfs::write(dst, b"foreign replacement").unwrap();
                Ok(receipt)
            }
        }
        struct RetryOne(u32);
        impl Observer for RetryOne {
            fn progress(&mut self, _: &Progress) {}
            fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
                (Resolution::Overwrite, false)
            }
            fn error(&mut self, _: &StepError) -> ErrorChoice {
                self.0 += 1;
                if self.0 == 1 {
                    ErrorChoice::Retry
                } else {
                    ErrorChoice::Skip
                }
            }
        }
        let (temp, _) = setup("exec-copy-handoff-replacement");
        let source = temp.path().join("src/a.txt");
        let destination = temp.path().join("dst/a.txt");
        let platform = ReplacingCopy {
            moved_copy: temp.path().join("moved-copy"),
            calls: RefCell::new(0),
        };
        let report = execute(
            vec![Step::Copy {
                src: source.clone(),
                dst: destination.clone(),
                size: 5,
            }],
            &platform,
            Options {
                policy: Policy::Overwrite,
                verify: true,
            },
            &Control::default(),
            &mut RetryOne(0),
        );
        assert_eq!(*platform.calls.borrow(), 1);
        assert_eq!(osfs::read(&source).unwrap(), b"new a");
        assert_eq!(osfs::read(&destination).unwrap(), b"foreign replacement");
        assert!(!osfs::exists(&platform.moved_copy));
        assert_eq!(report.done, 0);
        assert_eq!(report.errors.len(), 1);
        assert!(report.undo.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn cross_volume_source_removal_failure_keeps_the_confirmed_copy_inverse() {
        let (temp, bin) = setup("exec-cross-copy-remove-failure");
        let source = temp.path().join("src/a.txt");
        let destination = temp.path().join("dst/a.txt");
        let _held_source = osfs::open_snapshot(&source).unwrap();
        let report = run(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 5,
            }],
            &CrossDevice::default(),
            &mut Answers::default(),
        );
        assert_eq!(osfs::read(&source).unwrap(), b"new a");
        assert_eq!(osfs::read(&destination).unwrap(), b"new a");
        assert_eq!(report.done, 0);
        assert_eq!(report.errors.len(), 1);
        assert!(report.undoable);
        let mut journal = Journal::default();
        journal
            .record("Partially copied move".into(), &report)
            .unwrap();
        let undo = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert_eq!(osfs::read(&source).unwrap(), b"new a");
        assert!(!osfs::exists(&destination));
    }

    #[cfg(windows)]
    #[test]
    fn copy_undo_after_restart_never_recycles_a_foreign_replacement() {
        let (temp, bin) = setup("exec-copy-undo-replacement");
        let source = temp.path().join("src/a.txt");
        let destination = temp.path().join("dst/a.txt");
        let report = run(
            vec![Step::Copy {
                src: source.clone(),
                dst: destination.clone(),
                size: 5,
            }],
            &bin,
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty());
        let mut journal = Journal::default();
        journal.record("Copied file".into(), &report).unwrap();
        let journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        let retained = temp.path().join("retained-copy");
        osfs::rename(&destination, &retained).unwrap();
        osfs::write(&destination, b"foreign replacement").unwrap();
        let undo = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert_eq!(undo.done, 0);
        assert_eq!(undo.errors.len(), 1);
        assert_eq!(osfs::read(&source).unwrap(), b"new a");
        assert_eq!(osfs::read(&retained).unwrap(), b"new a");
        assert_eq!(osfs::read(&destination).unwrap(), b"foreign replacement");
        assert_eq!(osfs::read_dir(&bin.bin).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn copied_folder_undo_and_redo_keep_later_foreign_children() {
        let (temp, bin) = setup("exec-copy-folder-foreign-child");
        let root = temp.path().join(r"dst\src");
        let planned = plan(
            Kind::Copy,
            &[temp.path().join("src")],
            &temp.path().join("dst"),
            &bin,
            &Control::default(),
        );
        assert!(planned.problems.is_empty(), "{:?}", planned.problems);
        let report = run(planned.steps, &bin, &mut Answers::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        osfs::create_dir(&root.join("foreign")).unwrap();
        let foreign = root.join(r"foreign\kept.txt");
        osfs::write(&foreign, b"later child").unwrap();
        let mut journal = Journal::default();
        let id = journal.record("Copied folder".into(), &report).unwrap();
        let undo = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert!(undo.remaining.is_empty(), "{:?}", undo.remaining);
        journal.finish_undo(id, &undo);
        assert_eq!(osfs::read(&foreign).unwrap(), b"later child");
        assert!(!osfs::exists(&root.join("a.txt")));
        assert!(!osfs::exists(&root.join(r"sub\b.txt")));
        let redo = run(
            journal.next_redo().unwrap().redo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(redo.errors.is_empty(), "{:?}", redo.errors);
        assert_eq!(osfs::read(&root.join("a.txt")).unwrap(), b"new a");
        assert_eq!(osfs::read(&root.join(r"sub\b.txt")).unwrap(), b"b");
        assert_eq!(osfs::read(&foreign).unwrap(), b"later child");
    }

    #[cfg(windows)]
    #[test]
    fn failed_cross_volume_moves_retry_only_source_removal_and_reject_changed_data() {
        struct Retry {
            held: Option<fs::File>,
            source: PathBuf,
            destination: PathBuf,
            retained: PathBuf,
            change: u8,
            errors: u32,
        }
        impl Observer for Retry {
            fn progress(&mut self, _: &Progress) {}
            fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
                (Resolution::Overwrite, false)
            }
            fn error(&mut self, _: &StepError) -> ErrorChoice {
                self.errors += 1;
                if self.errors != 1 {
                    return ErrorChoice::Skip;
                }
                drop(self.held.take());
                match self.change {
                    0 => {}
                    1 => {
                        osfs::write(&self.source, b"new b").unwrap();
                        fs::OpenOptions::new()
                            .write(true)
                            .open(osfs::os_path(&self.source))
                            .unwrap()
                            .set_modified(
                                osfs::metadata(&self.destination)
                                    .unwrap()
                                    .modified()
                                    .unwrap(),
                            )
                            .unwrap();
                    }
                    2 => {
                        osfs::rename(&self.destination, &self.retained).unwrap();
                        osfs::write(&self.destination, b"foreign destination").unwrap();
                    }
                    _ => unreachable!(),
                }
                ErrorChoice::Retry
            }
        }
        for change in 0..3 {
            let (temp, _) = setup(&format!("exec-cross-retry-{change}"));
            let source = temp.path().join("src/a.txt");
            let destination = temp.path().join("dst/a.txt");
            let mut observer = Retry {
                held: Some(osfs::open_snapshot(&source).unwrap()),
                source: source.clone(),
                destination: destination.clone(),
                retained: temp.path().join("retained-copy"),
                change,
                errors: 0,
            };
            let platform = CrossDevice::default();
            let report = execute(
                vec![Step::Move {
                    src: source.clone(),
                    dst: destination.clone(),
                    size: 5,
                }],
                &platform,
                Options {
                    policy: Policy::Overwrite,
                    verify: false,
                },
                &Control::default(),
                &mut observer,
            );
            assert_eq!(
                *platform.copies.borrow(),
                1,
                "retry must not copy over the destination"
            );
            if change == 0 {
                assert_eq!(report.done, 1);
                assert!(report.errors.is_empty(), "{:?}", report.errors);
                assert!(report.remaining.is_empty());
                assert!(matches!(report.undo.as_slice(), [Step::MoveOwned { .. }]));
                assert!(!osfs::exists(&source));
                assert_eq!(osfs::read(&destination).unwrap(), b"new a");
            } else {
                assert_eq!(report.done, 0);
                assert_eq!(report.errors.len(), 1);
                assert!(matches!(
                    report.remaining.as_slice(),
                    [Step::FinishMove { .. }]
                ));
                assert!(matches!(report.undo.as_slice(), [Step::TrashOwned(_)]));
                if change == 1 {
                    assert_eq!(osfs::read(&source).unwrap(), b"new b");
                    assert_eq!(osfs::read(&destination).unwrap(), b"new a");
                } else {
                    assert_eq!(osfs::read(&source).unwrap(), b"new a");
                    assert_eq!(osfs::read(&destination).unwrap(), b"foreign destination");
                    assert_eq!(osfs::read(&observer.retained).unwrap(), b"new a");
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn partial_cross_volume_junction_redo_keeps_its_snapshot_and_never_recopies() {
        use std::os::windows::fs::OpenOptionsExt;

        let (temp, bin) = setup("exec-cross-junction-continuation");
        let target = temp.path().join("src/sub");
        let source = temp.path().join("src/junction");
        let destination = temp.path().join("dst/junction");
        lucis_rover_platform::fs::links::create_junction(&target, &source).unwrap();
        let moved = run(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 0,
            }],
            &bin,
            &mut Answers::default(),
        );
        assert!(moved.errors.is_empty(), "{:?}", moved.errors);
        let mut journal = Journal::default();
        let id = journal.record("Moved junction".into(), &moved).unwrap();
        let pending = journal.prepare_undo(id).unwrap();
        let undone = run(pending.steps().to_vec(), &bin, &mut Answers::default());
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        journal.finish(pending, &undone);

        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .custom_flags(0x0200_0000 | 0x0020_0000)
            .open(osfs::os_path(&source))
            .unwrap();
        let platform = CrossDevice::default();
        let pending = journal.prepare_redo().unwrap();
        let partial = run(pending.steps().to_vec(), &platform, &mut Answers::default());
        assert_eq!(partial.errors.len(), 1);
        assert!(matches!(
            partial.remaining.as_slice(),
            [Step::FinishMove { .. }]
        ));
        assert!(matches!(partial.undo.as_slice(), [Step::UnlinkOwned(_)]));
        assert_eq!(osfs::read(&source.join("b.txt")).unwrap(), b"b");
        assert_eq!(osfs::read(&destination.join("b.txt")).unwrap(), b"b");
        journal.finish(pending, &partial);
        let mut journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();

        drop(held);
        let pending = journal.prepare_redo().unwrap();
        let complete = run(pending.steps().to_vec(), &platform, &mut Answers::default());
        assert!(complete.errors.is_empty(), "{:?}", complete.errors);
        assert_eq!(*platform.copies.borrow(), 1);
        journal.finish(pending, &complete);
        assert!(!osfs::exists(&source));
        assert_eq!(osfs::read(&destination.join("b.txt")).unwrap(), b"b");
        assert!(matches!(
            journal.next_undo().unwrap().undo.as_slice(),
            [Step::MoveOwned { .. }]
        ));

        let pending = journal.prepare_undo(id).unwrap();
        let undone = run(pending.steps().to_vec(), &bin, &mut Answers::default());
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        journal.finish(pending, &undone);
        assert_eq!(osfs::read(&source.join("b.txt")).unwrap(), b"b");
        assert!(!osfs::exists(&destination));
        assert_eq!(osfs::read(&target.join("b.txt")).unwrap(), b"b");
    }

    #[cfg(windows)]
    #[test]
    fn unsupported_cross_volume_link_kinds_fail_before_conflict_questions() {
        struct UnsupportedLink;
        impl Platform for UnsupportedLink {
            fn move_no_replace(&self, _: &Path, _: &Path) -> io::Result<FileIdentity> {
                Err(io::Error::from_raw_os_error(17))
            }

            fn link_kind(&self, _: &Path) -> Option<LinkKind> {
                Some(LinkKind::Symbolic)
            }
        }
        struct NoConflicts;
        impl Observer for NoConflicts {
            fn progress(&mut self, _: &Progress) {}
            fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
                panic!("an unsupported copy must not reach overwrite policy");
            }
            fn error(&mut self, _: &StepError) -> ErrorChoice {
                ErrorChoice::Skip
            }
        }
        let (temp, _) = setup("exec-unsupported-link-copy");
        let source = temp.path().join("src/junction");
        let target = temp.path().join("src/sub");
        let destination = temp.path().join("dst/junction");
        lucis_rover_platform::fs::links::create_junction(&target, &source).unwrap();
        osfs::write(&destination, b"existing destination").unwrap();
        let report = execute(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 0,
            }],
            &UnsupportedLink,
            Options::default(),
            &Control::default(),
            &mut NoConflicts,
        );
        assert_eq!(report.errors.len(), 1);
        assert!(
            report.errors[0]
                .detail
                .contains("cannot yet be moved safely")
        );
        assert!(report.undo.is_empty());
        assert_eq!(osfs::read(&destination).unwrap(), b"existing destination");
        assert_eq!(osfs::read(&source.join("b.txt")).unwrap(), b"b");
    }

    #[cfg(windows)]
    #[test]
    fn partial_cross_volume_redo_survives_restart_and_replaces_its_copy_only_inverse() {
        let (temp, bin) = setup("exec-cross-redo-continuation");
        let source = temp.path().join("src/a.txt");
        let destination = temp.path().join("dst/a.txt");
        let moved = run(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 5,
            }],
            &bin,
            &mut Answers::default(),
        );
        let mut journal = Journal::default();
        let id = journal.record("Moved file".into(), &moved).unwrap();
        let undone = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(undone.errors.is_empty());
        journal.finish_undo(id, &undone);
        let held = osfs::open_snapshot(&source).unwrap();
        let platform = CrossDevice::default();
        let partial = run(
            journal.next_redo().unwrap().redo.clone(),
            &platform,
            &mut Answers::default(),
        );
        assert_eq!(partial.errors.len(), 1);
        assert!(matches!(
            partial.remaining.as_slice(),
            [Step::FinishMove { .. }]
        ));
        journal.finish_redo(id, &partial);
        let mut journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        drop(held);
        let complete = run(
            journal.next_redo().unwrap().redo.clone(),
            &platform,
            &mut Answers::default(),
        );
        assert!(complete.errors.is_empty(), "{:?}", complete.errors);
        assert_eq!(*platform.copies.borrow(), 1);
        assert!(journal.finish_redo(id, &complete));
        assert!(matches!(
            journal.next_undo().unwrap().undo.as_slice(),
            [Step::MoveOwned { .. }]
        ));
        let undone = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        assert_eq!(osfs::read(&source).unwrap(), b"new a");
        assert!(!osfs::exists(&destination));
    }

    #[cfg(windows)]
    #[test]
    fn cancelled_copy_cleanup_failure_keeps_a_guarded_partial_file_inverse() {
        #[derive(Default)]
        struct LockedFailure {
            held: RefCell<Option<fs::File>>,
        }
        impl Platform for LockedFailure {
            fn copy_file_owned(
                &self,
                src: &Path,
                dst: &Path,
                _: &mut dyn FnMut(u64) -> bool,
            ) -> crate::platform::CopyResult {
                let result = crate::platform::copy_file_chunked_owned(src, dst, &mut |_| false);
                *self.held.borrow_mut() = Some(osfs::open_snapshot(dst).unwrap());
                result
            }
        }
        let (temp, bin) = setup("exec-copy-cleanup-lock");
        let source = temp.path().join("src/a.txt");
        let destination = temp.path().join("dst/a.txt");
        let contents = vec![7; (2 << 20) + 1];
        osfs::write(&source, &contents).unwrap();
        let platform = LockedFailure::default();
        let report = run(
            vec![Step::Copy {
                src: source.clone(),
                dst: destination.clone(),
                size: contents.len() as u64,
            }],
            &platform,
            &mut Answers::default(),
        );
        assert!(report.cancelled && report.undoable);
        assert!(!report.irreversible);
        assert!(matches!(report.undo.as_slice(), [Step::TrashOwned(_)]));
        assert!(!report.warnings.is_empty());
        assert_eq!(report.uncertain_copy, vec![destination.clone()]);
        assert_eq!(osfs::metadata(&destination).unwrap().len(), 1 << 20);
        assert_eq!(osfs::read(&source).unwrap(), contents);
        drop(platform.held.borrow_mut().take());
        let undo = run(report.undo, &bin, &mut Answers::default());
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert!(!osfs::exists(&destination));
        assert_eq!(osfs::read(&source).unwrap(), contents);
    }

    #[cfg(windows)]
    #[test]
    fn copy_redo_keeps_the_producer_identity_when_restored_data_is_replaced() {
        struct ReplacingRestore<'a> {
            bin: &'a BinPlatform,
            retained: PathBuf,
        }
        impl Platform for ReplacingRestore<'_> {
            fn restore(&self, ticket: &Ticket, dst: &Path) -> io::Result<RestoreReceipt> {
                let receipt = self.bin.restore(ticket, dst)?;
                osfs::rename(dst, &self.retained)?;
                osfs::write(dst, b"foreign after restore")?;
                Ok(receipt)
            }
        }
        let (temp, bin) = setup("exec-copy-redo-owner");
        let source = temp.path().join(r"src\a.txt");
        let destination = temp.path().join(r"dst\a.txt");
        let copied = run(
            vec![Step::Copy {
                src: source.clone(),
                dst: destination.clone(),
                size: 5,
            }],
            &bin,
            &mut Answers::default(),
        );
        let mut journal = Journal::default();
        let id = journal.record("Copied file".into(), &copied).unwrap();
        let undo = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        journal.finish_undo(id, &undo);
        let platform = ReplacingRestore {
            bin: &bin,
            retained: temp.path().join("retained"),
        };
        let redo = run(
            journal.next_redo().unwrap().redo.clone(),
            &platform,
            &mut Answers::default(),
        );
        assert!(redo.errors.is_empty(), "{:?}", redo.errors);
        journal.finish_redo(id, &redo);
        let journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        let undo = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert_eq!(undo.errors.len(), 1);
        assert_eq!(osfs::read(&destination).unwrap(), b"foreign after restore");
        assert_eq!(osfs::read(&platform.retained).unwrap(), b"new a");
        assert_eq!(osfs::read(&source).unwrap(), b"new a");
        assert_eq!(osfs::read_dir(&bin.bin).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn copy_undo_compaction_preserves_overlapping_destination_restore_order() {
        let (temp, bin) = setup("exec-copy-overlap-history");
        let first = temp.path().join(r"src\a.txt");
        let second = temp.path().join("second-source");
        let destination = temp.path().join(r"dst\a.txt");
        osfs::write(&second, b"second file").unwrap();
        let copied = run(
            vec![
                Step::Copy {
                    src: first.clone(),
                    dst: destination.clone(),
                    size: 5,
                },
                Step::Copy {
                    src: second.clone(),
                    dst: destination.clone(),
                    size: 11,
                },
            ],
            &bin,
            &mut Answers::default(),
        );
        assert!(copied.errors.is_empty(), "{:?}", copied.errors);
        assert_eq!(osfs::read(&destination).unwrap(), b"second file");
        let mut journal = Journal::default();
        let id = journal
            .record("Copied overlapping files".into(), &copied)
            .unwrap();
        let undo = run(
            journal.next_undo().unwrap().undo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert!(!osfs::exists(&destination));
        assert_eq!(osfs::read(&first).unwrap(), b"new a");
        assert_eq!(osfs::read(&second).unwrap(), b"second file");
        journal.finish_undo(id, &undo);
        let redo = run(
            journal.next_redo().unwrap().redo.clone(),
            &bin,
            &mut Answers::default(),
        );
        assert!(redo.errors.is_empty(), "{:?}", redo.errors);
        assert_eq!(osfs::read(&destination).unwrap(), b"second file");
    }

    #[cfg(windows)]
    #[test]
    fn partial_folder_move_keeps_its_pending_source_cleanup_and_later_foreign_files() {
        for foreign in [false, true] {
            let (temp, _) = setup(&format!("exec-cross-folder-cleanup-{foreign}"));
            let source = temp.path().join("src");
            let destination = temp.path().join(r"dst\moved");
            let held = osfs::open_snapshot(&source.join("a.txt")).unwrap();
            let platform = CrossDevice::default();
            let partial = run(
                vec![Step::Move {
                    src: source.clone(),
                    dst: destination.clone(),
                    size: 6,
                }],
                &platform,
                &mut Answers::default(),
            );
            assert_eq!(partial.errors.len(), 1);
            assert!(
                partial
                    .remaining
                    .iter()
                    .any(|step| matches!(step, Step::FinishMove { .. }))
            );
            assert!(partial.remaining.iter().any(|step| matches!(
                step, Step::RemoveDirOwnedIfEmpty(dir) if dir.path == source
            )));
            drop(held);
            if foreign {
                osfs::write(&source.join("foreign.txt"), b"later source file").unwrap();
            }
            let remaining: Vec<Step> =
                serde_json::from_slice(&serde_json::to_vec(&partial.remaining).unwrap()).unwrap();
            let complete = run(remaining, &platform, &mut Answers::default());
            assert!(complete.errors.is_empty(), "{:?}", complete.errors);
            assert!(complete.remaining.is_empty(), "{:?}", complete.remaining);
            assert_eq!(*platform.copies.borrow(), 2);
            assert_eq!(osfs::read(&destination.join("a.txt")).unwrap(), b"new a");
            assert_eq!(osfs::read(&destination.join(r"sub\b.txt")).unwrap(), b"b");
            if foreign {
                assert_eq!(
                    osfs::read(&source.join("foreign.txt")).unwrap(),
                    b"later source file"
                );
                assert!(!osfs::exists(&source.join("a.txt")));
            } else {
                assert!(!osfs::exists(&source));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn disagreeing_owned_recycle_guards_fail_before_any_mutation() {
        let (temp, bin) = setup("exec-conflicting-recycle-identities");
        let first = temp.path().join(r"src\a.txt");
        let other = temp.path().join(r"src\sub\b.txt");
        let report = run(
            vec![Step::TrashOwned(vec![
                OwnedFile {
                    path: first.clone(),
                    identity: FileReference::open(&first).unwrap().identity(),
                },
                OwnedFile {
                    path: first.clone(),
                    identity: FileReference::open(&other).unwrap().identity(),
                },
            ])],
            &bin,
            &mut Answers::default(),
        );
        assert_eq!(report.done, 0);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(osfs::read(&first).unwrap(), b"new a");
        assert_eq!(osfs::read(&other).unwrap(), b"b");
        assert_eq!(osfs::read_dir(&bin.bin).unwrap().count(), 0);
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
        let [Step::TrashOwned(files)] = journal.next_redo().unwrap().redo.as_slice() else {
            panic!("remaining redo paths were lost");
        };
        assert_eq!(files.len(), 1, "already-recycled paths were queued again");
        assert!(files[0].path.exists());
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
    fn hard_link_undo_preserves_a_replaced_name() {
        let (temp, platform) = setup("exec-hardlink-replacement");
        let target = temp.path().join("src/a.txt");
        let link = temp.path().join("dst/link.txt");
        let report = run(
            vec![Step::MakeLink {
                target: target.clone(),
                link: link.clone(),
                kind: LinkKind::Hard,
            }],
            &platform,
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        osfs::rename(&link, &temp.path().join("retained-link.txt")).unwrap();
        osfs::write(&link, b"foreign replacement").unwrap();

        let undone = run(report.undo, &platform, &mut Answers::default());
        assert_eq!(osfs::read(&link).unwrap(), b"foreign replacement");
        assert_eq!(osfs::read(&target).unwrap(), b"new a");
        assert_eq!(undone.errors.len(), 1);
        assert!(undone.undo.is_empty());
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
        assert_eq!(
            report.undo,
            vec![Step::TrashOwned(vec![OwnedFile {
                path: link.clone(),
                identity: FileReference::open(&link).unwrap().identity(),
            }])]
        );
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
        let undone = run(report.undo, &platform, &mut Answers::default());
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        assert!(!osfs::exists(&link));
        assert_eq!(fs::read(t.path().join("src/a.txt")).unwrap(), b"new a");
        let redone = run(undone.undo, &platform, &mut Answers::default());
        assert!(redone.errors.is_empty(), "{:?}", redone.errors);
        assert_eq!(
            FileReference::open(&link).unwrap().identity(),
            FileReference::open(&t.path().join("src/a.txt"))
                .unwrap()
                .identity()
        );
    }

    #[cfg(windows)]
    #[test]
    fn symbolic_creation_records_guarded_owned_or_legacy_inverses() {
        use lucis_rover_platform::fs::CreationError;
        struct Injected {
            outcome: fn(&Path) -> Result<FileIdentity, CreationError>,
            legacy: RefCell<u32>,
        }
        impl Platform for Injected {
            fn create_link(&self, _: LinkKind, _: &Path, link: &Path) -> io::Result<()> {
                *self.legacy.borrow_mut() += 1;
                fs::write(link, b"legacy")
            }
            fn create_link_owned(
                &self,
                _: LinkKind,
                _: &Path,
                link: &Path,
            ) -> Result<FileIdentity, CreationError> {
                (self.outcome)(link)
            }
        }
        let (temp, _) = setup("exec-symbolic-owned-routing");
        let make = |name: &str| {
            vec![Step::MakeLink {
                target: temp.path().join("src/a.txt"),
                link: temp.path().join("dst").join(name),
                kind: LinkKind::Symbolic,
            }]
        };
        let owned = Injected {
            outcome: |link| {
                fs::write(link, b"owned stand-in").unwrap();
                Ok(FileReference::open(link).unwrap().identity())
            },
            legacy: RefCell::new(0),
        };
        let report = run(make("owned"), &owned, &mut Answers::default());
        let link = temp.path().join("dst/owned");
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(
            report.undo,
            vec![Step::UnlinkOwned(OwnedFile {
                path: link.clone(),
                identity: FileReference::open(&link).unwrap().identity(),
            })]
        );
        assert_eq!(*owned.legacy.borrow(), 0);

        let unsupported = Injected {
            outcome: |_| {
                Err(CreationError {
                    error: io::ErrorKind::Unsupported.into(),
                    uncertain: false,
                })
            },
            legacy: RefCell::new(0),
        };
        let report = run(make("legacy"), &unsupported, &mut Answers::default());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(
            report.undo,
            vec![Step::Unlink(temp.path().join("dst/legacy"))]
        );
        assert_eq!(*unsupported.legacy.borrow(), 1);

        let uncertain = Injected {
            outcome: |_| {
                Err(CreationError {
                    error: io::Error::other("left in staging"),
                    uncertain: true,
                })
            },
            legacy: RefCell::new(0),
        };
        let report = run(make("uncertain"), &uncertain, &mut Answers::default());
        assert_eq!(report.errors.len(), 1);
        assert!(!report.undoable);
        assert_eq!(
            report.uncertain_paths,
            vec![temp.path().join("dst/uncertain")]
        );
        assert_eq!(*uncertain.legacy.borrow(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn symbolic_copies_use_owned_verified_links_and_guarded_undo() {
        // A junction needs no privilege; the adapter reports it as a symbolic link so the
        // symbolic route, generalized platform copy and verification all run for real.
        struct ReportsSymbolic;
        impl Platform for ReportsSymbolic {
            fn link_kind(&self, _: &Path) -> Option<LinkKind> {
                Some(LinkKind::Symbolic)
            }
        }
        let (temp, _) = setup("exec-symbolic-copy-route");
        let source = temp.path().join("src/link");
        let destination = temp.path().join("dst/link");
        lucis_rover_platform::fs::links::create_junction(&temp.path().join("src/sub"), &source)
            .unwrap();
        let report = run(
            vec![Step::Link {
                src: source.clone(),
                dst: destination.clone(),
            }],
            &ReportsSymbolic,
            &mut Answers::default(),
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let identity = FileReference::open(&destination).unwrap().identity();
        assert_eq!(
            report.undo,
            vec![Step::UnlinkOwned(OwnedFile {
                path: destination.clone(),
                identity,
            })]
        );
        assert_eq!(fs::read(destination.join("b.txt")).unwrap(), b"b");
        let undone = run(report.undo, &ReportsSymbolic, &mut Answers::default());
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        assert!(fs::symlink_metadata(&destination).is_err());
        assert_eq!(fs::read(temp.path().join("src/sub/b.txt")).unwrap(), b"b");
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
        let created = FileReference::open(&link).unwrap().identity();
        assert_eq!(
            report.undo,
            vec![Step::UnlinkOwned(OwnedFile {
                path: link.clone(),
                identity: created,
            })]
        );
        let undo = run(report.undo, &platform, &mut Answers::default());
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(target.join("b.txt").exists());
        let redo = run(undo.undo, &platform, &mut Answers::default());
        assert!(redo.errors.is_empty(), "{:?}", redo.errors);
        assert_eq!(fs::read_to_string(link.join("b.txt")).unwrap(), "b");
        let legacy = run(make.clone(), &platform, &mut Answers::default());
        assert_eq!(
            legacy.errors.len(),
            1,
            "an occupied link name is never replaced"
        );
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
